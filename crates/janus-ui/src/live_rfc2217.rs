use super::*;
use janus_services::{ConnectParams, Parity};

fn framing(p: &Profile) -> Option<ConnectParams> {
    Some(ConnectParams {
        port_name: String::new(),
        baud_rate: p.baud.trim().parse::<u32>().ok().filter(|&n| n > 0)?,
        data_bits: (5..=8).contains(&p.bits).then_some(p.bits)?,
        parity: *[Parity::None, Parity::Even, Parity::Odd].get(p.parity)?,
        stop_bits: *[1, 2].get(p.stop)?,
    })
}

pub(super) struct Draft {
    host: Entity<InputState>,
    port: Entity<InputState>,
    baud: Entity<InputState>,
    data: u8,
    parity: usize,
    stop: usize,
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
            .child(text(name, t.ink))
            .child(crate::ui::regular_input(input).aria_label(name))
    };
    let pick =
        |idx, caption: &'static str, value, options: Vec<(usize, String)>, cx: &mut Cx<'_>| {
            let mut field = col().flex_1().min_w_0().child(text(caption, t.ink));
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
                            _ => d.stop = value,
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
    col()
        .p(px(space::MD))
        .gap(px(space::MD))
        .rounded(crate::ui::design::corner::LG)
        .bg(rgb(t.surface))
        .child(
            div()
                .flex()
                .gap(px(space::MD))
                .child(field(
                    if server {
                        l("监听地址", "Bind address")
                    } else {
                        l("主机", "Host")
                    },
                    &d.host,
                ))
                .child(field(l("端口", "Port"), &d.port)),
        )
        .child(
            div()
                .flex()
                .gap(px(space::MD))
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
            div()
                .flex()
                .gap(px(space::MD))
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
                .on_click(JanusApp::window_listener(cx, move |app, _, _, cx| {
                    if server {
                        app.start_rfc2217_server_tab(cx);
                    } else {
                        app.connect_network(Route::Tcp, false, cx);
                    }
                })),
            ),
        )
}

fn server_config(p: &Profile, port: Option<&str>) -> Option<(std::net::SocketAddr, ConnectParams)> {
    let port = port.filter(|value| !value.trim().is_empty())?;
    let mut serial = framing(p)?;
    serial.port_name = port.to_owned();
    let bind = super::tcp_server::listener_address(&p.host, &p.port)?;
    let ip = bind.ip().to_canonical();
    if ip.is_unspecified() || ip.is_multicast() || ip == std::net::Ipv4Addr::BROADCAST {
        return None;
    }
    Some((bind, serial))
}

#[test]
fn server_config_requires_exact_selected_port_and_concrete_bind() {
    let mut p = Profile::sample("tcp", 0);
    p.host = "::1".into();
    p.port = "0".into();
    p.baud = "115200".into();
    assert!(server_config(&p, None).is_none());
    let (addr, serial) = server_config(&p, Some("COM24")).unwrap();
    assert_eq!(addr, "[::1]:0".parse().unwrap());
    assert_eq!(serial.port_name, "COM24");
    for host in ["0.0.0.0", "::ffff:0.0.0.0", "::ffff:255.255.255.255"] {
        p.host = host.into();
        assert!(server_config(&p, Some("COM24")).is_none(), "{host}");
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
    error: Option<&'static str>,
    tabs: BTreeMap<u64, BridgeTab>,
}
struct BridgeTab {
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
impl BridgeTab {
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
    pub(super) fn refresh(&mut self, service: &janus_services::AppService) {
        self.apply_scan(service.scan_serial_checked().ok());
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
            self.error = missing.then_some("missing");
        } else {
            self.ports.clear();
            // Keep the exact target for a later successful scan; never open on
            // the failed enumeration or quietly substitute another port.
            self.error = Some("scan");
        }
    }
    pub(super) fn poll(&mut self, service: &janus_services::AppService) -> bool {
        let mut changed = false;
        for tab in self.tabs.values_mut().filter(|t| t.status.is_some()) {
            changed |= tab.update_status(service.rfc2217_server_status(tab.id).map(Into::into));
        }
        changed
    }
    pub(super) fn entry_status(&self, en: bool) -> Option<String> {
        self.error.map(|error| {
            match (error, en) {
                ("invalid", true) => "Invalid RFC 2217 parameters",
                ("invalid", false) => "RFC 2217 参数无效",
                ("scan", true) => "Scan failed",
                ("scan", false) => "扫描失败",
                ("missing", true) => "Port unavailable",
                ("missing", false) => "串口不可用",
                (_, true) => "RFC 2217 server start failed",
                _ => "RFC 2217 服务端启动失败",
            }
            .into()
        })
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
                        .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                            if let Some(n) = app.devices_ui.network.as_mut() {
                                n.rfc_server.refresh(&app.service);
                                cx.notify();
                            }
                        })),
                ),
        )
    }
}
impl JanusApp {
    fn start_rfc2217_server_tab(&mut self, cx: &mut Cx<'_>) {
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
        ui.refresh(&self.service);
        if ui.error.is_some() {
            cx.notify();
            return;
        }
        let request = ui.draft.as_ref().and_then(|d| {
            server_config(
                &d.profile(cx),
                ui.selected
                    .as_deref()
                    .filter(|path| ui.ports.iter().any(|p| p.port_name == *path)),
            )
        });
        ui.error = Some(if request.is_none() { "invalid" } else { "bind" });
        if let Some(info) =
            request.and_then(|(addr, serial)| self.service.start_rfc2217_server(addr, serial).ok())
        {
            let Some(id) = (3_u64 << 62)
                .checked_add(info.id)
                .filter(|id| !self.devices_ui.mock.sessions.contains_key(id))
            else {
                let _ = self.service.stop_rfc2217_server(info.id);
                cx.notify();
                return;
            };
            let mut session = Session::new(id, "tcp", 0);
            session.online = false;
            session.listener_name = Some(info.endpoint.to_string());
            self.devices_ui.mock.sessions.insert(id, session);
            ui.tabs.insert(
                id,
                BridgeTab {
                    id: info.id,
                    endpoint: info.endpoint,
                    serial: info.serial_path.clone(),
                    status: Some(info.into()),
                },
            );
            ui.error = None;
            self.devices_ui.select_tab("tcp", Some(id));
        }
        cx.notify();
    }
    pub(super) fn stop_rfc2217_server_tab(&mut self, id: u64, close: bool) -> bool {
        let Some(n) = self.devices_ui.network.as_mut() else {
            return false;
        };
        let Some(tab) = n.rfc_server.tabs.get_mut(&id) else {
            return false;
        };
        if self.service.rfc2217_server_status(tab.id).is_some() {
            let _ = self.service.stop_rfc2217_server(tab.id);
        }
        tab.update_status(None);
        if close {
            n.rfc_server.tabs.remove(&id);
            self.devices_ui.close_tab("tcp", id);
        }
        true
    }
    pub(super) fn rfc2217_server_footer(&self, id: u64, en: bool) -> Option<String> {
        let tab = self.devices_ui.network.as_ref()?.rfc_server.tabs.get(&id)?;
        use janus_services::Rfc2217ServerState as State;
        let info = tab.status.as_ref();
        let state = info.map(|s| s.state);
        let label = match (state, en) {
            (Some(State::Listening), true) => "Listening",
            (Some(State::Listening), false) => "监听中",
            (Some(State::Negotiating), true) => "Negotiating",
            (Some(State::Negotiating), false) => "协商中",
            (Some(State::Connected), true) => "Connected",
            (Some(State::Connected), false) => "已连接",
            (_, true) => "Stopped",
            (_, false) => "已停止",
        };
        let peer = info
            .as_ref()
            .and_then(|s| s.peer)
            .map(|peer| format!(" · {peer}"))
            .unwrap_or_default();
        let failed = info.is_some_and(|s| s.failed);
        let error = if failed {
            if en {
                " · Bridge error"
            } else {
                " · 桥接错误"
            }
        } else {
            ""
        };
        Some(format!(
            "RFC 2217 · {} · {} · {label}{peer}{error}",
            tab.endpoint, tab.serial
        ))
    }
    pub(super) fn render_rfc2217_server_tab(
        &self,
        id: u64,
        t: Tokens,
        cx: &mut Cx<'_>,
    ) -> Option<AnyElement> {
        let tab = self.devices_ui.network.as_ref()?.rfc_server.tabs.get(&id)?;
        let en = self.language == Language::English;
        // A failed worker may still own the managed service lease until Stop.
        let running = tab.status.is_some();
        let button = crate::ui::regular_button(Button::new("rfc-server-stop"))
            .label(if en { "Stop listening" } else { "停止监听" })
            .danger()
            .disabled(!running)
            .on_click(JanusApp::window_listener(cx, move |app, _, _, cx| {
                app.stop_rfc2217_server_tab(id, false);
                cx.notify();
            }));
        Some(
            col()
                .min_h_0()
                .flex_1()
                .p(px(space::MD))
                .gap(px(space::MD))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .child(text(tab.serial.clone(), t.ink))
                        .child(button),
                )
                .into_any_element(),
        )
    }
}

#[test]
fn bridge_status_repaints_only_meaningful_transitions() {
    use janus_services::Rfc2217ServerState as State;
    let endpoint = "127.0.0.1:2217".parse().unwrap();
    let mut tab = BridgeTab {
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
    assert_eq!(ui.error, Some("scan"));
    assert_eq!(ui.selected.as_deref(), Some("COM9"));
    ui.apply_scan(Some(vec![janus_services::SerialPortInfo {
        port_name: "COM10".into(),
        manufacturer: None,
        product: None,
    }]));
    assert_eq!(ui.error, Some("missing"));
    assert!(ui.selected.is_none());
}
