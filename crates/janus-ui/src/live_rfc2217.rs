use super::tcp_server::{listener_bind, notify_start_failure};
use super::*;
use janus_services::{ConnectParams, ListenerStartReason, Parity};

const RFC2217_CHOICE_MIN_WIDTH: f32 = 140.;

fn framing(p: &Profile) -> Option<ConnectParams> {
    Some(ConnectParams {
        port_name: String::new(),
        baud_rate: p.baud.trim().parse::<u32>().ok().filter(|&n| n > 0)?,
        data_bits: (5..=8).contains(&p.bits).then_some(p.bits)?,
        parity: *[Parity::None, Parity::Even, Parity::Odd].get(p.parity)?,
        stop_bits: *[1, 2].get(p.stop)?,
        flow_control: p.flow_control()?,
    })
}

pub(super) struct Draft {
    host: Entity<InputState>,
    port: Entity<InputState>,
    baud: Entity<InputState>,
    data: u8,
    parity: usize,
    stop: usize,
    flow: usize,
}
impl Draft {
    pub(super) fn new(w: &mut Window, cx: &mut Cx<'_>) -> Self {
        let mut input = |value| cx.new(|cx| InputState::new(w, cx).default_value(value));
        Self {
            host: input("127.0.0.1"),
            port: input("2217"),
            baud: input("115200"),
            data: 8,
            parity: 0,
            stop: 0,
            flow: 0,
        }
    }
    pub(super) fn profile(&self, cx: &Cx<'_>) -> Profile {
        let mut p = Profile::sample("tcp", 0);
        p.host = self.host.read(cx).value().trim().into();
        p.port = self.port.read(cx).value().trim().into();
        p.baud = self.baud.read(cx).value().trim().into();
        p.bits = self.data;
        p.parity = self.parity;
        p.stop = self.stop;
        p.flow = self.flow;
        p
    }
}

pub(super) fn target(p: &Profile) -> Result<NetworkTarget, String> {
    let NetworkTarget::TcpHost { host, port } = super::target("tcp", p, "", false)? else {
        unreachable!()
    };
    Ok(NetworkTarget::Rfc2217 {
        host,
        port,
        serial: framing(p).ok_or_else(|| "Invalid serial framing".to_string())?,
    })
}

pub(super) fn form(app: &JanusApp, t: Tokens, server: bool, cx: &mut Cx<'_>) -> Div {
    let en = app.language == Language::English;
    let l = |zh, en_text| if en { en_text } else { zh };
    let Some(net) = &app.devices_ui.network else {
        return div();
    };
    let Some(d) = (if server {
        net.rfc_server.draft.as_ref()
    } else {
        net.rfc_client.as_ref()
    }) else {
        return div();
    };
    let field = |name: &'static str, input: &Entity<InputState>| {
        col()
            .flex_1()
            .min_w_0()
            .gap(px(space::INSET))
            .child(text(name, t.ink_muted))
            .child(crate::ui::regular_input(input).aria_label(name))
    };
    let pick =
        |idx, caption: &'static str, value, options: Vec<(usize, String)>, cx: &mut Cx<'_>| {
            let mut field = col()
                .flex_1()
                .min_w(px(RFC2217_CHOICE_MIN_WIDTH))
                .max_w_full()
                .child(text(caption, t.ink));
            field = field.child(crate::pages::choice::select(
                format!("rfc-2217-{server}-{idx}"),
                caption,
                caption,
                Some(value),
                options,
                move |app, value, _, cx| {
                    if let Some(d) = app.devices_ui.network.as_mut().and_then(|n| {
                        if server {
                            n.rfc_server.draft.as_mut()
                        } else {
                            n.rfc_client.as_mut()
                        }
                    }) {
                        match idx {
                            0 => d.data = value as u8,
                            1 => d.parity = value,
                            2 => d.stop = value,
                            3 if value < 3 => d.flow = value,
                            _ => {}
                        }
                        cx.notify();
                    }
                },
                cx,
            ));
            field
        };
    let digits =
        |values: std::ops::RangeInclusive<usize>| values.map(|v| (v, v.to_string())).collect();
    super::tcp_server::entry_card(t)
        .child(super::tcp_server::endpoint_fields(
            super::tcp_server::entry_grid(app.devices_ui.workspace_width, app.visual_font_size()),
            field(
                if server {
                    l("监听地址", "Bind address")
                } else {
                    l("主机", "Host")
                },
                &d.host,
            ),
            field(l("端口", "Port"), &d.port),
        ))
        .child(
            super::tcp_server::server_fields()
                .child(field(l("波特率", "Baud rate"), &d.baud))
                .child(pick(
                    0,
                    l("数据位", "Data bits"),
                    d.data as usize,
                    digits(5..=8),
                    cx,
                )),
        )
        .child(
            super::tcp_server::server_fields()
                .child(pick(
                    1,
                    l("校验位", "Parity"),
                    d.parity,
                    [l("无", "None"), l("偶", "Even"), l("奇", "Odd")]
                        .into_iter()
                        .enumerate()
                        .map(|(i, s)| (i, s.to_owned()))
                        .collect(),
                    cx,
                ))
                .child(pick(
                    2,
                    l("停止位", "Stop bits"),
                    d.stop,
                    vec![(0, "1".into()), (1, "2".into())],
                    cx,
                )),
        )
        .child(super::tcp_server::server_fields().child(pick(
            3,
            l("流控", "Flow control"),
            d.flow,
            vec![
                (0, l("无", "None").into()),
                (1, "RTS/CTS".into()),
                (2, "XON/XOFF".into()),
            ],
            cx,
        )))
        .children(server.then(|| net.rfc_server.serial_picker(t, en, cx)))
        .child(text(
            l(
                "无加密或认证，仅用于可信网络或 VPN",
                "No encryption or authentication. Use a trusted network or VPN.",
            ),
            t.ink_muted,
        ))
        .child(
            div().flex().justify_end().child(
                crate::ui::regular_button(Button::new(if server {
                    "rfc-start"
                } else {
                    "rfc-connect"
                }))
                .label(if server {
                    l("开始监听", "Start listening")
                } else {
                    l("连接", "Connect")
                })
                .primary()
                .disabled(
                    net.busy.contains(&Route::Tcp) || server && net.rfc_server.selected.is_none(),
                )
                .on_click(JanusApp::window_listener(
                    cx,
                    move |app, _, window, cx| {
                        if server {
                            app.start_rfc2217_server_row(window, cx);
                        } else {
                            app.connect_network(Route::Tcp, false, cx);
                        }
                    },
                )),
            ),
        )
}

fn server_config(
    p: &Profile,
    port: Option<&str>,
) -> Result<(std::net::SocketAddr, ConnectParams), ListenerStartReason> {
    let bind = listener_bind(&p.host, &p.port)?;
    let port = port
        .filter(|s| !s.trim().is_empty())
        .ok_or(ListenerStartReason::SerialPortUnavailable)?;
    let mut serial = framing(p).ok_or(ListenerStartReason::InvalidSerialSettings)?;
    serial.port_name = port.to_owned();
    Ok((bind, serial))
}

#[test]
fn server_config_requires_exact_selected_port_and_concrete_bind() {
    let mut p = Profile::sample("tcp", 0);
    p.host = "::1".into();
    p.port = "0".into();
    p.baud = "115200".into();
    assert!(server_config(&p, None).is_err());
    let (addr, serial) = server_config(&p, Some("COM24")).unwrap();
    assert_eq!(addr, "[::1]:0".parse().unwrap());
    assert_eq!(serial.port_name, "COM24");
    for host in ["0.0.0.0", "::ffff:0.0.0.0", "::ffff:255.255.255.255"] {
        p.host = host.into();
        assert!(server_config(&p, Some("COM24")).is_err(), "{host}");
    }
}

#[test]
fn rfc2217_never_substitutes_invalid_framing() {
    let mut p = Profile::sample("tcp", 0);
    p.baud = "57600".into();
    p.bits = 7;
    p.parity = 1;
    p.stop = 1;
    let params = framing(&p).unwrap();
    assert_eq!(
        (params.baud_rate, params.data_bits, params.stop_bits),
        (57600, 7, 2)
    );
    p.host = "::1".into();
    p.port = "2217".into();
    assert!(
        matches!(target(&p).unwrap(), NetworkTarget::Rfc2217 {host, port:2217, serial}
        if host=="::1" && serial.parity==Parity::Even)
    );
    p.bits = 9;
    assert!(framing(&p).is_none());
    assert!(target(&p).is_err());
}

// A bridge owns its serial lease in L2 and never exposes a second send target.
#[derive(Default)]
pub(super) struct ServerUi {
    draft: Option<Draft>,
    ports: Vec<janus_services::SerialPortInfo>,
    selected: Option<String>,
    error: Option<ListenerStartReason>,
    rows: BTreeMap<u64, BridgeRow>,
}
struct BridgeRow {
    id: u64,
    endpoint: std::net::SocketAddr,
    serial: String,
    status: Option<BridgeStatus>,
}
#[derive(PartialEq, Eq)]
struct BridgeStatus {
    state: janus_services::Rfc2217ServerState,
    peer: Option<std::net::SocketAddr>,
    failed: bool,
}
impl From<janus_services::Rfc2217ServerStatus> for BridgeStatus {
    fn from(info: janus_services::Rfc2217ServerStatus) -> Self {
        Self {
            state: info.state,
            peer: info.peer,
            failed: info.last_error.is_some(),
        }
    }
}
impl BridgeRow {
    fn update_status(&mut self, next: Option<BridgeStatus>) -> bool {
        if self.status == next {
            return false;
        }
        self.status = next;
        true
    }
}
impl ServerUi {
    pub(super) fn ensure(&mut self, w: &mut Window, cx: &mut Cx<'_>) {
        self.draft.get_or_insert_with(|| Draft::new(w, cx));
    }
    pub(super) fn refresh(
        &mut self,
        service: &janus_services::AppService,
    ) -> Option<ListenerStartReason> {
        self.apply_scan(service.scan_serial_checked().ok());
        self.error
    }
    fn apply_scan(&mut self, ports: Option<Vec<janus_services::SerialPortInfo>>) {
        if let Some(ports) = ports {
            self.ports = ports;
            let missing = self
                .selected
                .as_ref()
                .is_some_and(|path| !self.ports.iter().any(|p| &p.port_name == path));
            if missing {
                self.selected = None;
            }
            self.error = missing.then_some(ListenerStartReason::SerialPortUnavailable);
        } else {
            self.ports.clear();
            // Keep the exact target for a later successful scan; never open on
            // the failed enumeration or quietly substitute another port.
            self.error = Some(ListenerStartReason::SerialScanFailed);
        }
    }
    pub(super) fn poll(&mut self, service: &janus_services::AppService) -> (bool, Vec<String>) {
        let mut changed = false;
        let mut errors = Vec::new();
        for tab in self.rows.values_mut().filter(|t| t.status.is_some()) {
            let status = service.rfc2217_server_status(tab.id);
            if !tab.status.as_ref().is_some_and(|s| s.failed) {
                if let Some(detail) = status.as_ref().and_then(|s| s.last_error.as_ref()) {
                    errors.push(detail.clone());
                }
            }
            changed |= tab.update_status(status.map(Into::into));
        }
        super::tcp_server::prune_stopped(&mut self.rows, |row| row.status.is_none());
        (changed, errors)
    }
    fn serial_picker(&self, t: Tokens, en: bool, cx: &mut Cx<'_>) -> Div {
        let label = if en { "Serial port" } else { "串口" };
        let options = self
            .ports
            .iter()
            .map(|info| {
                let mut label = info.port_name.clone();
                if let Some(v) = &info.manufacturer
                    && !v.trim().is_empty()
                {
                    label.push_str(" · ");
                    label.push_str(v.trim());
                }
                (info.port_name.clone(), label)
            })
            .collect();
        col().child(text(label, t.ink)).child(
            div()
                .flex()
                .items_center()
                .gap(px(space::SM))
                .child(div().flex_1().min_w_0().child(crate::pages::choice::select(
                    "rfc-server-port",
                    label,
                    label,
                    self.selected.clone(),
                    options,
                    |app, port, _, cx| {
                        if let Some(n) = app.devices_ui.network.as_mut()
                            && n.tcp_server.rfc_server
                            && n.rfc_server.ports.iter().any(|p| p.port_name == port)
                        {
                            n.rfc_server.selected = Some(port);
                            n.rfc_server.error = None;
                            cx.notify();
                        }
                    },
                    cx,
                )))
                .child(
                    crate::ui::regular_button(Button::new("rfc-server-rescan"))
                        .label(if en { "Refresh" } else { "刷新" })
                        .on_click(JanusApp::window_listener(cx, |app, _, window, cx| {
                            let failure = app
                                .devices_ui
                                .network
                                .as_mut()
                                .and_then(|n| n.rfc_server.refresh(&app.service));
                            if let Some(reason) = failure {
                                notify_start_failure(
                                    reason,
                                    true,
                                    app.language == Language::English,
                                    app.ui_tokens(),
                                    window,
                                    cx,
                                );
                            }
                            cx.notify();
                        })),
                ),
        )
    }
}
impl JanusApp {
    fn start_rfc2217_server_row(&mut self, window: &mut Window, cx: &mut Cx<'_>) {
        if self.is_mock() || self.route != Route::Tcp || self.devices_ui.active_tab("tcp").is_some()
        {
            return;
        }
        let Some(n) = self.devices_ui.network.as_mut() else {
            return;
        };
        if !n.tcp_server.rfc_server {
            return;
        }
        let ui = &mut n.rfc_server;
        let _ = ui.refresh(&self.service);
        let request = match ui.error {
            Some(reason) => Err(reason),
            None => ui
                .draft
                .as_ref()
                .ok_or(ListenerStartReason::Other)
                .and_then(|d| server_config(&d.profile(cx), ui.selected.as_deref())),
        };
        match request
            .and_then(|(addr, serial)| self.service.start_rfc2217_server_detailed(addr, serial))
        {
            Ok(info) => {
                ui.rows.insert(
                    info.id,
                    BridgeRow {
                        id: info.id,
                        endpoint: info.endpoint,
                        serial: info.serial_path.clone(),
                        status: Some(info.into()),
                    },
                );
                ui.error = None;
            }
            Err(reason) => {
                ui.error = Some(reason);
                notify_start_failure(
                    reason,
                    true,
                    self.language == Language::English,
                    self.ui_tokens(),
                    window,
                    cx,
                );
            }
        }
        cx.notify();
    }
    pub(super) fn manage_rfc2217_server_row(&mut self, id: u64, stopped: bool) {
        let Some(n) = self.devices_ui.network.as_mut() else {
            return;
        };
        let mut failure = None;
        if let Some(row) = n
            .rfc_server
            .rows
            .get_mut(&id)
            .filter(|row| row.status.is_none() == stopped)
        {
            if row.status.is_none() {
                n.rfc_server.rows.remove(&id);
            } else {
                failure = self
                    .service
                    .stop_rfc2217_server(row.id)
                    .err()
                    .map(|e| e.to_string());
                row.update_status(self.service.rfc2217_server_status(row.id).map(Into::into));
            }
        }
        if let Some(detail) = failure {
            self.report_operation_error(crate::operation_notice::NoticeScope::Primary, detail);
        }
    }

    pub(super) fn rfc_server_items(&self, en: bool) -> Vec<super::tcp_server::ServerItem> {
        use super::tcp_server::{EndpointKey, ServerId, ServerItem, TcpProtocol};
        let Some(net) = self.devices_ui.network.as_ref() else {
            return vec![];
        };
        let mut rows = Vec::new();
        use janus_services::Rfc2217ServerState as State;
        for (&id, row) in &net.rfc_server.rows {
            let status = row.status.as_ref();
            let detail = match (status.map(|s| s.state), en) {
                (Some(State::Listening), true) => "Listening",
                (Some(State::Listening), false) => "监听中",
                (Some(State::Negotiating), true) => "Negotiating",
                (Some(State::Negotiating), false) => "协商中",
                (Some(State::Connected), true) => "Connected",
                (Some(State::Connected), false) => "已连接",
                (_, true) => "Stopped",
                (_, false) => "已停止",
            };
            let peer = status.and_then(|s| s.peer);
            let clients = usize::from(peer.is_some());
            let mut summary = format!(
                "{detail} · {clients} {}",
                if en { "clients" } else { "个客户端" }
            );
            if let Some(peer) = peer {
                summary.push_str(&format!(" · {peer}"));
            }
            rows.push(ServerItem {
                id: ServerId::Rfc(id),
                endpoint: Some(EndpointKey::new(TcpProtocol::Rfc2217, row.endpoint)),
                client_jump: None,
                name: format!("RFC 2217 · {} · {}", row.endpoint, row.serial),
                detail: summary,
                stopped: status.is_none(),
                en,
            });
        }
        rows
    }
}

#[test]
fn bridge_status_repaints_only_meaningful_transitions() {
    use janus_services::Rfc2217ServerState as State;
    let endpoint = "127.0.0.1:2217".parse().unwrap();
    let mut tab = BridgeRow {
        id: 1,
        endpoint,
        serial: "COM9".into(),
        status: None,
    };
    let listening = || {
        Some(BridgeStatus {
            state: State::Listening,
            peer: None,
            failed: false,
        })
    };
    assert!(tab.update_status(listening()));
    assert!(!tab.update_status(listening()));
    assert!(tab.update_status(Some(BridgeStatus {
        state: State::Connected,
        peer: Some(endpoint),
        failed: false
    })));
    assert!(tab.update_status(None));
    assert!(!tab.update_status(None));
}

#[test]
fn bridge_rescan_distinguishes_failed_scan_from_missing_exact_port() {
    let mut ui = ServerUi {
        selected: Some("COM9".into()),
        ..Default::default()
    };
    ui.apply_scan(None);
    assert_eq!(ui.error, Some(ListenerStartReason::SerialScanFailed));
    assert_eq!(ui.selected.as_deref(), Some("COM9"));
    ui.apply_scan(Some(vec![janus_services::SerialPortInfo {
        port_name: "COM10".into(),
        manufacturer: None,
        product: None,
    }]));
    assert_eq!(ui.error, Some(ListenerStartReason::SerialPortUnavailable));
    assert!(ui.selected.is_none());
}

#[test]
fn rfc_client_server_flow_modes_are_identical_and_strict() {
    use janus_core::SerialFlowControl;
    let mut p = Profile::sample("tcp", 0);
    p.host = "127.0.0.1".into();
    p.port = "2217".into();
    for (index, flow) in [
        (0, SerialFlowControl::None),
        (1, SerialFlowControl::RtsCts),
        (2, SerialFlowControl::XonXoff),
    ] {
        p.flow = index;
        assert!(
            matches!(target(&p), Ok(NetworkTarget::Rfc2217 { serial, .. }) if serial.flow_control == flow)
        );
        assert_eq!(
            server_config(&p, Some("COM9")).unwrap().1.flow_control,
            flow
        );
    }
    p.flow = 3;
    assert!(target(&p).is_err());
    assert!(server_config(&p, Some("COM9")).is_err());
}
