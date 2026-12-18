use crate::{JanusApp, Language, ServiceMode, ui::design::space, ui::regular_button};
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::{ClipboardItem, Context, Div, ParentElement, Styled, div, px};
use hyper::StatusCode;
use janus_services::{
    AppEvent, Control, SendRequest, SerialLineControl, SessionKey, TransportEvent, TransportState,
};
use janus_tools::{
    mcp_client_config::LocalMcpClient,
    mcp_local_auth::{ClientId, Decision, LocalAuth},
    mcp_local_http::{Call, Listener, Reply},
    mcp_local_rpc::LocalRpc,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    num::NonZeroU16,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, oneshot};

const PORT: u16 = 37387;
const MAX_BYTES: usize = 2048;
const MAX_REQUESTS: usize = 32;
type Grants = Arc<Mutex<LocalAuth>>;
enum Message {
    Online,
    Failed,
    Trust(ClientId),
    Rpc(
        ClientId,
        u64,
        Call,
        oneshot::Sender<Result<Reply, StatusCode>>,
    ),
}

struct Pending {
    client: ClientId,
    id: u64,
    until: Instant,
    state: &'static str,
    lines: Option<janus_services::SerialLineStatus>,
}

#[derive(Default)]
pub(crate) struct Resident {
    grants: Option<Grants>,
    shutdown: Option<oneshot::Sender<()>>,
    rpc: LocalRpc,
    enabled: bool,
    failed: bool,
    binding: Option<SessionKey>,
    tcp: bool,
    bound_port: Option<String>,
    bound_at: Option<Instant>,
    binding_cycle: Arc<AtomicU64>,
    trust_in_progress: bool,
    recent: VecDeque<u8>,
    requests: Vec<Pending>,
}
impl Resident {
    fn stop(&mut self) {
        if let Some(stop) = self.shutdown.take() {
            let _ = stop.send(());
        }
        *self = Self::default();
    }

    fn bind(&mut self, key: SessionKey, port: String, tcp: bool) {
        if self.binding != Some(key) || self.tcp != tcp {
            self.recent.clear();
            self.requests.clear();
            self.bound_at = Some(Instant::now());
            self.binding_cycle.fetch_add(1, Ordering::AcqRel);
        }
        self.binding = Some(key);
        self.tcp = tcp;
        self.bound_port = Some(port);
    }

    pub(crate) fn observe(&mut self, event: &AppEvent) {
        if let AppEvent::Transport { session, event, .. } = event
            && self.binding == Some(*session)
        {
            match event {
                TransportEvent::Data { packet, .. }
                    if packet.direction == janus_core::Direction::Rx
                        && packet.route == janus_services::Route::Default
                        && self.bound_at.is_some_and(|at| packet.timestamp >= at) =>
                {
                    let data = &packet.payload[packet.payload.len().saturating_sub(MAX_BYTES)..];
                    let excess = (self.recent.len() + data.len()).saturating_sub(MAX_BYTES);
                    self.recent.drain(..excess);
                    self.recent.extend(data);
                }
                TransportEvent::Closing | TransportEvent::Closed { .. } => {
                    self.binding = None;
                    self.bound_port = None;
                    self.bound_at = None;
                    self.binding_cycle.fetch_add(1, Ordering::AcqRel);
                    self.recent.clear();
                    self.requests.clear();
                }
                TransportEvent::Data {
                    packet,
                    request_id: Some(id),
                } if packet.direction == janus_core::Direction::Tx => {
                    if let Some(p) = self.requests.iter_mut().find(|p| p.id == *id) {
                        p.state = "completed";
                    }
                }
                TransportEvent::SendFailed { request_id, .. } => {
                    if let Some(p) = self.requests.iter_mut().find(|p| p.id == *request_id) {
                        p.state = "failed";
                    }
                }
                TransportEvent::SerialLinesRead { request_id, status } => {
                    if let Some(p) = self.requests.iter_mut().find(|p| p.id == *request_id) {
                        p.lines = Some(*status);
                    }
                }
                TransportEvent::CommandCompleted { request_id, result } => {
                    if let Some(p) = self.requests.iter_mut().find(|p| p.id == *request_id) {
                        p.state = if result.is_ok() {
                            "completed"
                        } else {
                            "failed"
                        };
                    }
                }
                _ => {}
            }
        }
    }
}

fn tools() -> Value {
    let object = || json!({"type":"object","additionalProperties":false});
    json!([
        {"name":"uart_status","description":"Read counters for the locally selected live UART session.", "inputSchema":object()},
        {"name":"uart_read","description":"Read up to 2048 bytes received after local UART selection, as hex.", "inputSchema":object()},
        {"name":"uart_send","description":"Submit hex bytes to the locally selected live UART session. A request ID is not a device acknowledgment.",
            "inputSchema":{"type":"object","additionalProperties":false,"required":["hex"],"properties":{"hex":{"type":"string","minLength":2,"maxLength":4096}}}},
        {"name":"tcp_status","description":"Read counters for the locally selected TCP client session.", "inputSchema":object()},
        {"name":"tcp_read","description":"Read up to 2048 bytes received after local TCP client selection, as hex.", "inputSchema":object()},
        {"name":"tcp_send","description":"Submit hex bytes to the locally selected TCP client session.",
            "inputSchema":{"type":"object","additionalProperties":false,"required":["hex"],"properties":{"hex":{"type":"string","minLength":2,"maxLength":4096}}}},
        {"name":"tcp_poll","description":"Read completion of the caller's queued TCP operation.", "inputSchema":{
            "type":"object","additionalProperties":false,"required":["id"],"properties":{"id":{"type":"integer","minimum":0}}}},
        {"name":"uart_get_lines","description":"Queue a modem input line read; poll the returned request ID.", "inputSchema":object()},
        {"name":"uart_poll","description":"Read completion for your own queued request.", "inputSchema":{
            "type":"object","additionalProperties":false,"required":["id"],"properties":{"id":{"type":"integer","minimum":0}}}},
        {"name":"uart_set_line","description":"Submit an explicit DTR or RTS change to the locally selected live UART session.",
            "inputSchema":{"type":"object","additionalProperties":false,"required":["line","level"],"properties":{"line":{"enum":["dtr","rts"]},"level":{"type":"boolean"}}}}
    ])
}
fn failure(message: &'static str) -> Value {
    json!({"isError":true,"content":[{"type":"text","text":message}]})
}
fn output(value: Value) -> Value {
    json!({"content":[{"type":"text","text":value.to_string()}]})
}
fn parse_hex(s: &str) -> Option<Vec<u8>> {
    if s.is_empty()
        || s.len() > MAX_BYTES * 2
        || !s.len().is_multiple_of(2)
        || !s.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}
fn track(
    state: &mut Resident,
    client: ClientId,
    result: Result<u64, janus_services::Error>,
    now: Instant,
) -> Value {
    match result {
        Ok(id) => {
            state.requests.push(Pending {
                client,
                id,
                until: now + Duration::from_secs(30),
                state: "pending",
                lines: None,
            });
            output(json!({"queued":id}))
        }
        Err(_) => failure("Transport request rejected"),
    }
}
fn execute(app: &mut JanusApp, client: ClientId, method: &str, args: Value) -> Value {
    let state = &mut app.preferences.mcp_resident;
    let Some(key) = state.binding else {
        return failure("Select a session in Janus");
    };
    let eligible = if state.tcp {
        app.devices_ui
            .mcp_tcp_clients()
            .iter()
            .any(|(candidate, _)| *candidate == key)
    } else {
        app.live_configs.contains_key(&key.session_id)
    };
    if !eligible {
        return failure("Select a live session in Janus");
    }
    execute_bound(state, &mut app.service, client, method, args)
}
fn execute_bound(
    state: &mut Resident,
    service: &mut janus_services::AppService,
    client: ClientId,
    method: &str,
    args: Value,
) -> Value {
    let Some(args) = args.as_object() else {
        return failure("Invalid arguments");
    };
    let Some(key) = state.binding else {
        return failure("Select a session in Janus");
    };
    if service.mode() != ServiceMode::Hardware {
        return failure("Select a live session in Janus");
    }
    let Some(view) = service
        .live_session(key)
        .filter(|s| s.state == TransportState::Open)
    else {
        return failure("Device session closed");
    };
    let method = if state.tcp {
        match method {
            "tcp_status" => "uart_status",
            "tcp_read" => "uart_read",
            "tcp_send" => "uart_send",
            "tcp_poll" => "uart_poll",
            _ => return failure("Not authorized for the selected TCP client"),
        }
    } else {
        method
    };
    let now = Instant::now();
    state.requests.retain(|p| now < p.until);
    if matches!(method, "uart_send" | "uart_set_line" | "uart_get_lines")
        && state.requests.len() >= MAX_REQUESTS
    {
        return failure("Request limit reached");
    }
    match method {
        "uart_get_lines" if args.is_empty() => track(
            state,
            client,
            service.execute(key, Control::ReadSerialLines),
            now,
        ),
        "uart_poll" if args.len() == 1 => {
            let Some(id) = args.get("id").and_then(Value::as_u64) else {
                return failure("Invalid request ID");
            };
            let Some(p) = state
                .requests
                .iter()
                .find(|p| p.id == id && p.client == client)
            else {
                return failure("Request not found");
            };
            let data = p
                .lines
                .map(|s| json!({"cts":s.cts,"dsr":s.dsr,"dcd":s.dcd,"ri":s.ri}));
            output(json!({"status":p.state,"lines":data}))
        }
        "uart_status" if args.is_empty() => {
            output(json!({"rx_bytes":view.rx_bytes,"tx_bytes":view.tx_bytes}))
        }
        "uart_read" if args.is_empty() => {
            let hex: String = state.recent.iter().map(|b| format!("{b:02x}")).collect();
            output(json!({"hex":hex}))
        }
        "uart_send" if args.len() == 1 => {
            let Some(bytes) = args.get("hex").and_then(Value::as_str).and_then(parse_hex) else {
                return failure("Invalid hex bytes");
            };
            track(
                state,
                client,
                service.send_request(key, SendRequest::bytes(bytes)),
                now,
            )
        }
        "uart_set_line" if args.len() == 2 => {
            let control = match (
                args.get("line").and_then(Value::as_str),
                args.get("level").and_then(Value::as_bool),
            ) {
                (Some("dtr"), Some(level)) => SerialLineControl::Dtr(level),
                (Some("rts"), Some(level)) => SerialLineControl::Rts(level),
                _ => return failure("Invalid UART line"),
            };
            track(
                state,
                client,
                service.execute(key, Control::SetSerialLine(control)),
                now,
            )
        }
        _ => failure("Invalid tool arguments"),
    }
}

fn server(
    tx: mpsc::Sender<Message>,
    grants: Grants,
    cycle: Arc<AtomicU64>,
    cancelled: oneshot::Receiver<()>,
) {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        let _ = tx.try_send(Message::Failed);
        return;
    };
    rt.block_on(async move {
        let Ok(listener) = Listener::bind(PORT).await else {
            let _ = tx.try_send(Message::Failed);
            return;
        };
        if tx.send(Message::Online).await.is_err() {
            return;
        }
        let notify = tx.clone();
        let send = tx.clone();
        let result = listener
            .serve(
                move |bearer| {
                    let mut grants = grants.lock().ok()?;
                    match grants.authorize(&format!("Bearer {bearer}"), Instant::now()) {
                        Decision::FirstUse(id) => {
                            if notify.try_send(Message::Trust(id)).is_err() {
                                // Do not leave an invitation that can never be approved.
                                grants.revoke(id);
                            }
                            None
                        }
                        Decision::Trusted(id) => Some(id),
                        _ => None,
                    }
                },
                move |client, call| {
                    let send = send.clone();
                    let expected_cycle = cycle.load(Ordering::Acquire);
                    async move {
                        let (out, response) = oneshot::channel();
                        send.try_send(Message::Rpc(client, expected_cycle, call, out))
                            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                        response
                            .await
                            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
                    }
                },
                cancelled,
            )
            .await;
        if result.is_err() {
            let _ = tx.try_send(Message::Failed);
        }
    });
}

fn start(app: &mut JanusApp, window: &mut gpui_kit::Window, cx: &mut Context<JanusApp>) {
    if app.service.mode() != ServiceMode::Hardware || app.preferences.mcp_resident.grants.is_some()
    {
        return;
    }
    let grants = Grants::default();
    let (tx, mut rx) = mpsc::channel(16);
    let (shutdown, cancelled) = oneshot::channel();
    let worker = grants.clone();
    let s = &mut app.preferences.mcp_resident;
    s.failed = false;
    s.grants = Some(grants.clone());
    s.shutdown = Some(shutdown);
    let cycle = s.binding_cycle.clone();
    if std::thread::Builder::new()
        .name("janus-mcp-local".into())
        .spawn(move || server(tx, worker, cycle, cancelled))
        .is_err()
    {
        s.stop();
        s.failed = true;
        return;
    }
    let handle = window.window_handle();
    cx.spawn(async move |this, cx| {
        while let Some(msg) = rx.recv().await {
            let keep = this
                .update(cx, |app, cx| {
                    if !app
                        .preferences
                        .mcp_resident
                        .grants
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(current, &grants))
                    {
                        return false;
                    }
                    match msg {
                        Message::Online => app.preferences.mcp_resident.enabled = true,
                        Message::Failed => {
                            app.preferences.mcp_resident.stop();
                            app.preferences.mcp_resident.failed = true;
                        }
                        Message::Trust(id) => {
                            if !grants
                                .lock()
                                .is_ok_and(|auth| auth.pending_approval(id, Instant::now()))
                            {
                                return true;
                            }
                            if app.preferences.mcp_resident.trust_in_progress {
                                if let Ok(mut auth) = grants.lock() {
                                    auth.revoke(id);
                                }
                                return true;
                            }
                            app.preferences.mcp_resident.trust_in_progress = true;
                            let en = app.language == Language::English;
                            let auth = grants.clone();
                            let prompt = handle
                                .update(cx, |_, window, cx| {
                                    window.prompt(
                                        crate::gpui::PromptLevel::Info,
                                        if en {
                                            "Trust this local MCP client?"
                                        } else {
                                            "信任此本机 MCP 客户端？"
                                        },
                                        Some(if en {
                                            "It can operate the device session you select in Janus."
                                        } else {
                                            "它可以操作你在 Janus 中选定的设备会话。"
                                        }),
                                        &[
                                            if en { "Deny" } else { "拒绝" },
                                            if en { "Trust" } else { "信任" },
                                        ],
                                        cx,
                                    )
                                })
                                .ok();
                            cx.spawn(async move |this, cx| {
                                let approved = if let Some(prompt) = prompt {
                                    prompt.await.ok() == Some(1)
                                } else {
                                    false
                                };
                                if let Ok(mut auth) = auth.lock() {
                                    if approved {
                                        auth.approve(id, Instant::now());
                                    } else {
                                        auth.revoke(id);
                                    }
                                }
                                let _ = this.update(cx, |app, _| {
                                    if app
                                        .preferences
                                        .mcp_resident
                                        .grants
                                        .as_ref()
                                        .is_some_and(|current| Arc::ptr_eq(current, &auth))
                                    {
                                        app.preferences.mcp_resident.trust_in_progress = false;
                                    }
                                });
                            })
                            .detach();
                        }
                        Message::Rpc(id, expected_cycle, call, response) => {
                            if response.is_closed() {
                                return true;
                            }
                            if app
                                .preferences
                                .mcp_resident
                                .binding_cycle
                                .load(Ordering::Acquire)
                                != expected_cycle
                            {
                                let _ = response.send(Err(StatusCode::CONFLICT));
                                return true;
                            }
                            if !grants.lock().is_ok_and(|auth| auth.is_trusted(id)) {
                                let _ = response.send(Err(StatusCode::UNAUTHORIZED));
                                return true;
                            }
                            let mut rpc = std::mem::take(&mut app.preferences.mcp_resident.rpc);
                            let reply = rpc.handle(
                                id,
                                call.session_id.as_deref(),
                                call.body,
                                Instant::now(),
                                &tools(),
                                |name, args| execute(app, id, name, args),
                            );
                            app.preferences.mcp_resident.rpc = rpc;
                            let status = StatusCode::from_u16(reply.status)
                                .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
                            let reply = if status.is_success() {
                                Ok(Reply {
                                    body: reply.body,
                                    session_id: reply.session_id,
                                })
                            } else {
                                Err(status)
                            };
                            let _ = response.send(reply);
                            return true;
                        }
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !keep {
                break;
            }
        }
    })
    .detach();
}

pub(crate) fn panel(context: &crate::pages::PageContext<'_>, cx: &mut Context<JanusApp>) -> Div {
    let s = &context.preferences.mcp_resident;
    let en = context.language == Language::English;
    let w = |zh, eng| if en { eng } else { zh };
    let mut root = div().flex().flex_col().gap(px(space::SM)).child(
        regular_button(Button::new("resident-mcp-enable"))
            .label(if s.grants.is_some() {
                w("关闭本机 MCP", "Stop local MCP")
            } else {
                w("启用本机 MCP", "Start local MCP")
            })
            .on_click(cx.listener(|app, _, window, cx| {
                if app.preferences.mcp_resident.grants.is_some() {
                    app.preferences.mcp_resident.stop();
                } else {
                    start(app, window, cx);
                }
                cx.notify();
            })),
    );
    if s.failed {
        root = root.child(w("无法启动本机 MCP", "Could not start local MCP"));
    }
    if !s.enabled {
        return root;
    }
    root = root.child(
        regular_button(Button::new("resident-mcp-token"))
            .label(w("生成并复制客户端令牌", "Generate and copy client token"))
            .on_click(cx.listener(|app, _, _, cx| {
                if let Some(auth) = app.preferences.mcp_resident.grants.as_ref()
                    && let Ok(mut auth) = auth.lock()
                    && let Ok((_, token)) = auth.issue(Instant::now())
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(token.expose().to_owned()));
                }
            })),
    );
    let mut templates = div().flex().flex_wrap().gap(px(space::SM));
    for (i, label, client) in [
        (0_usize, "Codex", LocalMcpClient::Codex),
        (1, "Claude Code", LocalMcpClient::ClaudeCode),
        (2, "VS Code", LocalMcpClient::VsCode),
    ] {
        templates = templates.child(
            regular_button(Button::new(("resident-mcp-config", i)))
                .label(label)
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        client.configuration(NonZeroU16::new(PORT).unwrap()),
                    ));
                })),
        );
    }
    root = root.child(templates).child(
        regular_button(Button::new("resident-mcp-revoke"))
            .label(w("撤销所有客户端令牌", "Revoke all client tokens"))
            .on_click(cx.listener(|app, _, _, cx| {
                let state = &mut app.preferences.mcp_resident;
                if let Some(auth) = &state.grants
                    && let Ok(mut auth) = auth.lock()
                {
                    *auth = LocalAuth::default();
                    state.rpc = LocalRpc::default();
                    state.requests.clear();
                }
                cx.notify();
            })),
    );
    let mut ports = div().flex().flex_wrap().gap(px(space::SM));
    for port in context.connected_ports {
        let port = port.clone();
        let selected = !s.tcp && s.bound_port.as_deref() == Some(port.as_str());
        ports = ports.child(
            regular_button({
                let button = Button::new(format!("resident-mcp-port-{port}"));
                if selected {
                    button.primary()
                } else {
                    button.outline()
                }
            })
            .label(port.clone())
            .on_click(cx.listener(move |app, _, _, cx| {
                if !app.preferences.mcp_resident.enabled {
                    return;
                }
                let candidates = app
                    .live_configs
                    .iter()
                    .filter_map(|(id, params)| {
                        (params.port_name == port)
                            .then(|| app.service.session_key(*id))
                            .flatten()
                    })
                    .filter(|key| {
                        app.service
                            .live_session(*key)
                            .is_some_and(|v| v.state == TransportState::Open)
                    })
                    .collect::<Vec<_>>();
                if let [key] = candidates.as_slice() {
                    app.preferences.mcp_resident.bind(*key, port.clone(), false);
                    cx.notify();
                }
            })),
        );
    }
    let mut tcp = div().flex().flex_wrap().gap(px(space::SM));
    for (key, label) in context.devices_ui.mcp_tcp_clients() {
        let selected = s.tcp && s.binding == Some(key);
        tcp = tcp.child(
            regular_button({
                let b = Button::new(("resident-mcp-tcp", key.session_id));
                if selected { b.primary() } else { b.outline() }
            })
            .label(label.clone())
            .on_click(cx.listener(move |app, _, _, cx| {
                if app.preferences.mcp_resident.enabled
                    && app
                        .devices_ui
                        .mcp_tcp_clients()
                        .iter()
                        .any(|(candidate, _)| *candidate == key)
                    && app
                        .service
                        .live_session(key)
                        .is_some_and(|session| session.state == TransportState::Open)
                {
                    app.preferences.mcp_resident.bind(key, label.clone(), true);
                    cx.notify();
                }
            })),
        );
    }
    root.child(w("授权串口", "Authorized UART"))
        .child(ports)
        .child(w("授权 TCP 客户端", "Authorized TCP client"))
        .child(tcp)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uart_capture_is_bounded_and_follows_exact_session_epoch() {
        let mut resident = Resident::default();
        let a = SessionKey {
            session_id: 90,
            epoch: 1,
        };
        let b = SessionKey { epoch: 2, ..a };
        resident.bind(a, "COM9".into(), false);
        let packet = |session, direction, route, data: Vec<u8>| AppEvent::Transport {
            session,
            sequence: 1,
            event: TransportEvent::Data {
                packet: janus_services::Packet {
                    timestamp: Instant::now(),
                    direction,
                    route,
                    boundary: janus_services::Boundary::Stream,
                    payload: data.into(),
                    retain: false,
                    mqtt_qos: None,
                },
                request_id: None,
            },
        };
        use janus_core::Direction::{Rx, Tx};
        use janus_services::Route::{Default, Topic};
        for event in [
            packet(b, Rx, Default, vec![1]),
            packet(a, Tx, Default, vec![2]),
            packet(a, Rx, Topic("x".into()), vec![3]),
        ] {
            resident.observe(&event);
        }
        assert!(resident.recent.is_empty());
        resident.observe(&packet(a, Rx, Default, vec![4; MAX_BYTES]));
        resident.observe(&packet(a, Rx, Default, vec![5]));
        assert_eq!(resident.recent.len(), MAX_BYTES);
        assert_eq!(resident.recent.back(), Some(&5));
        let previous_cycle = resident.binding_cycle.load(Ordering::Acquire);
        resident.observe(&AppEvent::Transport {
            session: a,
            sequence: 2,
            event: TransportEvent::Closing,
        });
        assert!(resident.binding.is_none() && resident.recent.is_empty());
        assert_ne!(
            resident.binding_cycle.load(Ordering::Acquire),
            previous_cycle
        );
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "exclusive virtual JANUS_TEST_PAIR COM9:COM10 required"]
    fn resident_dispatch_com9_com10() {
        assert_eq!(
            std::env::var("JANUS_TEST_PAIR").as_deref(),
            Ok("COM9:COM10")
        );
        let mut service = janus_services::AppService::with_mode(ServiceMode::Hardware);
        let events = service.subscribe(janus_services::EventFilter::all());
        let [a, b] = ["COM9", "COM10"].map(|port| {
            let id = service
                .connect(janus_services::ConnectParams {
                    port_name: port.into(),
                    ..Default::default()
                })
                .unwrap();
            service.session_key(id).unwrap()
        });
        let mut state = Resident::default();
        state.bind(a, "COM9".into(), false);
        let mut grants = LocalAuth::default();
        let (principal, _) = grants.issue(Instant::now()).unwrap();
        let (other, _) = grants.issue(Instant::now()).unwrap();
        let decode = |response: Value| {
            assert_ne!(response["isError"], true, "{response}");
            serde_json::from_str::<Value>(response["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        let submitted = decode(execute_bound(
            &mut state,
            &mut service,
            principal,
            "uart_send",
            json!({"hex":"50494e470a"}),
        ));
        let request = submitted["queued"].as_u64().unwrap();
        assert_eq!(
            execute_bound(
                &mut state,
                &mut service,
                other,
                "uart_poll",
                json!({"id":request})
            )["isError"],
            true
        );
        service
            .send_request(b, SendRequest::bytes(b"PONG\n".to_vec()))
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut peer_rx = Vec::new();
        loop {
            service.pump();
            for event in events.try_iter() {
                state.observe(&event);
                if let AppEvent::Transport {
                    session,
                    event: TransportEvent::Data { packet, .. },
                    ..
                } = event
                    && session == b
                    && packet.direction == janus_core::Direction::Rx
                {
                    peer_rx.extend_from_slice(&packet.payload);
                }
            }
            let value = decode(execute_bound(
                &mut state,
                &mut service,
                principal,
                "uart_poll",
                json!({"id":request}),
            ));
            if value["status"] == "completed"
                && peer_rx == b"PING\n"
                && state.recent.make_contiguous() == b"PONG\n"
            {
                break;
            }
            assert!(Instant::now() < deadline, "UART response timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            decode(execute_bound(
                &mut state,
                &mut service,
                principal,
                "uart_read",
                json!({})
            ))["hex"],
            "504f4e470a"
        );
        service.disconnect(a.session_id).unwrap();
        service.disconnect(b.session_id).unwrap();
    }

    #[test]
    fn resident_dispatch_tcp_localhost() {
        use std::io::{Read, Write};
        use std::net::{Ipv4Addr, TcpListener};
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut service = janus_services::AppService::with_mode(ServiceMode::Hardware);
        let events = service.subscribe(janus_services::EventFilter::all());
        let id = service.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let mut peer = listener.accept().unwrap().0;
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let key = service.session_key(id).unwrap();
        let mut state = Resident::default();
        state.bind(key, "local test".into(), true);
        let mut grants = LocalAuth::default();
        let (principal, _) = grants.issue(Instant::now()).unwrap();
        let decode = |response: Value| {
            assert_ne!(response["isError"], true, "{response}");
            serde_json::from_str::<Value>(response["content"][0]["text"].as_str().unwrap()).unwrap()
        };
        assert_eq!(
            execute_bound(
                &mut state,
                &mut service,
                principal,
                "uart_set_line",
                json!({"line":"dtr","level":true})
            )["isError"],
            true
        );
        let request = decode(execute_bound(
            &mut state,
            &mut service,
            principal,
            "tcp_send",
            json!({"hex":"ab01"}),
        ))["queued"]
            .as_u64()
            .unwrap();
        let mut data = [0u8; 2];
        peer.read_exact(&mut data).unwrap();
        assert_eq!(data, [0xab, 1]);
        peer.write_all(&[0xca, 0xfe]).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            service.pump();
            for event in events.try_iter() {
                state.observe(&event);
            }
            let status = decode(execute_bound(
                &mut state,
                &mut service,
                principal,
                "tcp_poll",
                json!({"id":request}),
            ))["status"]
                .clone();
            if status == "completed" && state.recent.make_contiguous() == [0xca, 0xfe] {
                break;
            }
            assert!(Instant::now() < deadline, "TCP fixture timed out");
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(
            decode(execute_bound(
                &mut state,
                &mut service,
                principal,
                "tcp_read",
                json!({})
            ))["hex"],
            "cafe"
        );
        service.disconnect(id).unwrap();
    }

    #[test]
    fn bounded_hex_is_exact() {
        assert_eq!(parse_hex("0aBC"), Some(vec![0x0a, 0xbc]));
        assert_eq!(parse_hex("abc"), None);
        assert_eq!(parse_hex("你"), None);
        assert_eq!(parse_hex(&"aa".repeat(MAX_BYTES + 1)), None);
    }
}
