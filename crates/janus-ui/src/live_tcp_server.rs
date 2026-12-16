use std::net::SocketAddr;

pub(super) fn listener_address(host: &str, port: &str) -> Option<SocketAddr> {
    let host = host.trim();
    let host = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    let ip: std::net::IpAddr = host.parse().ok()?;
    if ip.is_unspecified() || ip.is_multicast() || ip == std::net::Ipv4Addr::BROADCAST {
        return None;
    }
    Some(SocketAddr::new(ip, port.trim().parse().ok()?))
}

use super::*;

struct Draft {
    host: Entity<InputState>,
    port: Entity<InputState>,
}
struct ListenerTab {
    listener_id: u64,
    endpoint: SocketAddr,
    peers: Vec<(SessionKey, SocketAddr)>,
    stopped: bool,
    failed: bool,
}
#[derive(Default)]
pub(super) struct ServerUi {
    server: bool,
    rfc_client: bool,
    pub(super) rfc_server: bool,
    pub(super) rfc_failure: Option<bool>,
    draft: Option<Draft>,
    error: Option<&'static str>,
    tabs: BTreeMap<u64, ListenerTab>,
}

impl ServerUi {
    pub(super) fn rfc_client_selected(&self) -> bool {
        self.rfc_client
    }
    pub(super) fn ensure(&mut self, w: &mut Window, cx: &mut Cx<'_>) {
        if self.draft.is_none() {
            let host = cx.new(|cx| InputState::new(w, cx).default_value("127.0.0.1"));
            cx.subscribe(&host, |_, _, _: &InputEvent, cx| cx.notify())
                .detach();
            self.draft = Some(Draft {
                host,
                port: cx.new(|cx| InputState::new(w, cx).default_value("9000")),
            });
        }
    }
}
fn retire_unopened_peer(sessions: &mut BTreeMap<u64, Session>, key: SessionKey) {
    if sessions
        .get(&key.session_id)
        .is_some_and(|s| s.epoch == key.epoch && s.hidden_tcp_peer)
    {
        sessions.remove(&key.session_id);
    }
}

#[test]
fn unopened_tcp_peer_churn_preserves_opened_and_outbound_sessions() {
    let mut sessions = BTreeMap::new();
    for id in [1, 2] {
        sessions.insert(id, Session::new(id, "tcp", 0));
    }
    for id in 3..1001 {
        let mut s = Session::new(id, "tcp", 0);
        s.hidden_tcp_peer = true;
        let key = SessionKey {
            session_id: id,
            epoch: s.epoch,
        };
        sessions.insert(id, s);
        retire_unopened_peer(
            &mut sessions,
            SessionKey {
                epoch: key.epoch + 1,
                ..key
            },
        );
        assert_eq!(sessions.len(), 3);
        retire_unopened_peer(&mut sessions, key);
        assert_eq!(sessions.len(), 2);
    }
    for id in [1, 2] {
        let epoch = sessions[&id].epoch;
        retire_unopened_peer(
            &mut sessions,
            SessionKey {
                session_id: id,
                epoch,
            },
        );
    }
    assert_eq!(sessions.len(), 2);
}

impl JanusApp {
    pub(crate) fn poll_tcp_listener_tabs(&mut self) -> bool {
        let Some(net) = self.devices_ui.network.as_mut() else {
            return false;
        };
        let mut changed = net.rfc_server.poll(&self.service);
        for tab in net.tcp_server.tabs.values_mut().filter(|t| !t.stopped) {
            if self.service.poll_tcp_listener(tab.listener_id).is_err() {
                let _ = self.service.stop_tcp_listener(tab.listener_id);
                tab.failed = true;
            }
            let Some(status) = self.service.tcp_listener_status(tab.listener_id) else {
                tab.stopped = true;
                for (key, _) in tab.peers.drain(..) {
                    retire_unopened_peer(&mut self.devices_ui.mock.sessions, key);
                }
                changed = true;
                continue;
            };
            let peers: Vec<_> = status
                .peers
                .into_iter()
                .map(|p| (p.session, p.endpoint))
                .collect();
            changed |= tab.peers != peers;
            for (key, _) in &tab.peers {
                if !peers.iter().any(|(live, _)| live == key) {
                    retire_unopened_peer(&mut self.devices_ui.mock.sessions, *key);
                }
            }
            for (key, endpoint) in &peers {
                if self.devices_ui.mock.sessions.contains_key(&key.session_id) {
                    continue;
                }
                // Register accepted peers before draining transport events, even if
                // their tabs have never been selected.
                let mut s = Session::new(key.session_id, "tcp", 0);
                s.epoch = key.epoch;
                s.hardware = true;
                s.hidden_tcp_peer = true;
                let mut link = Link::new(*key, endpoint.to_string());
                link.tcp_tab_endpoint = Some(*endpoint);
                s.network = Some(link);
                let mut profile = Profile::sample("tcp", 0);
                profile.host = endpoint.ip().to_string();
                profile.port = endpoint.port().to_string();
                s.configure(profile);
                let prefs = self.preferences.applied();
                s.scroll = prefs.scroll;
                s.wrap = prefs.wrap;
                s.stamp = prefs.timestamp;
                s.rx_only = prefs.rx_only;
                s.display_hex = prefs.hex;
                s.max_lines = prefs.lines.max(1) as usize;
                s.max_bytes = (prefs.mib.max(1) as usize).saturating_mul(1024 * 1024);
                self.devices_ui.mock.sessions.insert(s.id, s);
            }
            tab.peers = peers;
        }
        changed
    }
    pub(super) fn stop_tcp_listener_tab(&mut self, id: u64, close: bool) -> bool {
        let Some(net) = self.devices_ui.network.as_mut() else {
            return false;
        };
        let Some(tab) = net.tcp_server.tabs.get_mut(&id) else {
            return false;
        };
        if !tab.stopped {
            let _ = self.service.stop_tcp_listener(tab.listener_id);
            tab.stopped = true;
            for (key, _) in tab.peers.drain(..) {
                retire_unopened_peer(&mut self.devices_ui.mock.sessions, key);
            }
        }
        if close {
            net.tcp_server.tabs.remove(&id);
            self.devices_ui.close_tab("tcp", id);
        }
        true
    }
    fn start_tcp_listener_tab(&mut self, cx: &mut Cx<'_>) {
        if self.is_mock() || self.route != Route::Tcp {
            return;
        }
        let Some(net) = self.devices_ui.network.as_mut() else {
            return;
        };
        if !net.tcp_server.server
            || self
                .devices_ui
                .mock
                .land
                .get("tcp")
                .is_some_and(|t| t.active.is_some())
        {
            return;
        }
        let endpoint = net
            .tcp_server
            .draft
            .as_ref()
            .and_then(|d| listener_address(&d.host.read(cx).value(), &d.port.read(cx).value()));
        net.tcp_server.error = Some(if endpoint.is_none() {
            "invalid"
        } else {
            "bind"
        });
        if let Some(info) = endpoint.and_then(|a| self.service.start_tcp_listener(a).ok()) {
            let Some(id) = (1_u64 << 63)
                .checked_add(info.id)
                .filter(|id| !self.devices_ui.mock.sessions.contains_key(id))
            else {
                let _ = self.service.stop_tcp_listener(info.id);
                cx.notify();
                return;
            };
            let mut session = Session::new(id, "tcp", 0);
            // Navigation-only entry: do not expose as a terminal, automation or record target.
            session.online = false;
            session.listener_name = Some(info.endpoint.to_string());
            self.devices_ui.mock.sessions.insert(id, session);
            net.tcp_server.tabs.insert(
                id,
                ListenerTab {
                    listener_id: info.id,
                    endpoint: info.endpoint,
                    peers: vec![],
                    stopped: false,
                    failed: false,
                },
            );
            net.tcp_server.error = None;
            self.devices_ui.select_tab("tcp", Some(id));
        }
        cx.notify();
    }
    pub(super) fn tcp_listener_footer(&self, en: bool) -> Option<String> {
        let net = self.devices_ui.network.as_ref()?;
        let Some(id) = self.devices_ui.active_tab("tcp") else {
            if net.tcp_server.rfc_server {
                return net.rfc_server.entry_status(en);
            }
            if net.tcp_server.rfc_client_selected() {
                return net.tcp_server.rfc_failure.map(|invalid| {
                    match (invalid, en) {
                        (true, true) => "Invalid RFC 2217 parameters",
                        (true, false) => "RFC 2217 参数无效",
                        (false, true) => "RFC 2217 connection failed",
                        (false, false) => "RFC 2217 连接失败",
                    }
                    .into()
                });
            }
            return net
                .tcp_server
                .error
                .filter(|_| net.tcp_server.server)
                .map(|error| {
                    match (error, en) {
                        ("invalid", true) => "Invalid bind address or port",
                        ("invalid", false) => "监听地址或端口无效",
                        (_, true) => "Listen failed",
                        _ => "监听失败",
                    }
                    .into()
                });
        };
        if let Some(status) = self.rfc2217_server_footer(id, en) {
            return Some(status);
        }
        let tab = net.tcp_server.tabs.get(&id)?;
        Some(if tab.stopped {
            format!(
                "{} · {}",
                tab.endpoint,
                match (tab.failed, en) {
                    (true, true) => "Listen failed",
                    (true, false) => "监听失败",
                    (false, true) => "Stopped",
                    (false, false) => "已停止",
                }
            )
        } else {
            format!(
                "{} · {} {}",
                tab.endpoint,
                tab.peers.len(),
                if en { "clients" } else { "个客户端" }
            )
        })
    }
    pub(crate) fn render_tcp_entry(
        &self,
        t: Tokens,
        client: impl FnOnce(&mut Cx<'_>) -> AnyElement,
        cx: &mut Cx<'_>,
    ) -> AnyElement {
        let en = self.language == Language::English;
        let Some(net) = &self.devices_ui.network else {
            return client(cx);
        };
        let mut modes = div().flex().flex_wrap().gap(px(space::SM));
        for (mode, label) in [
            (0, if en { "Client" } else { "客户端" }),
            (1, if en { "Server" } else { "服务端" }),
            (
                2,
                if en {
                    "RFC 2217 Client"
                } else {
                    "RFC 2217 客户端"
                },
            ),
            (
                3,
                if en {
                    "RFC 2217 Server"
                } else {
                    "RFC 2217 服务端"
                },
            ),
        ] {
            modes = modes.child(
                crate::ui::regular_button(Button::new(("tcp-mode", mode as usize)))
                    .label(label)
                    .toggled(match mode {
                        1 => net.tcp_server.server,
                        2 => net.tcp_server.rfc_client,
                        3 => net.tcp_server.rfc_server,
                        _ => {
                            !net.tcp_server.server
                                && !net.tcp_server.rfc_client
                                && !net.tcp_server.rfc_server
                        }
                    })
                    .disabled(net.busy.contains(&Route::Tcp))
                    .on_click(JanusApp::window_listener(cx, move |app, _, _, cx| {
                        if let Some(net) = &mut app.devices_ui.network {
                            net.tcp_server.server = mode == 1;
                            net.tcp_server.rfc_client = mode == 2;
                            net.tcp_server.rfc_server = mode == 3;
                            if mode == 3 {
                                net.rfc_server.refresh(&app.service);
                            }
                            net.tcp_server.error = None;
                            cx.notify();
                        }
                    })),
            );
        }
        let mut body = col()
            .min_h_0()
            .min_w_0()
            .flex_1()
            .p(px(space::MD))
            .gap(px(space::MD))
            .child(modes);
        if net.tcp_server.rfc_server {
            return body
                .child(super::rfc2217::form(self, t, true, cx))
                .into_any_element();
        }
        if net.tcp_server.rfc_client {
            return body
                .child(super::rfc2217::form(self, t, false, cx))
                .into_any_element();
        }
        if !net.tcp_server.server {
            return body.child(client(cx)).into_any_element();
        }
        if let Some(d) = &net.tcp_server.draft {
            let w = |zh, en_label| if en { en_label } else { zh };
            let action = crate::ui::regular_button(Button::new("tcp-start-listener"))
                .label(w("开始监听", "Start listening"))
                .primary()
                .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                    app.start_tcp_listener_tab(cx)
                }));
            let field = |label: &'static str, state: &Entity<InputState>| {
                col()
                    .flex_1()
                    .min_w_0()
                    .child(text(label, t.ink))
                    .child(crate::ui::regular_input(state).aria_label(label))
            };
            body = body.child(
                col()
                    .gap(px(space::MD))
                    .p(px(space::MD))
                    .rounded(crate::ui::design::corner::LG)
                    .bg(rgb(t.surface))
                    .child(
                        div()
                            .flex()
                            .gap(px(space::MD))
                            .child(field(w("监听地址", "Bind address"), &d.host))
                            .child(field(w("端口", "Port"), &d.port)),
                    )
                    .children(
                        listener_address(&d.host.read(cx).value(), "0")
                            .filter(|addr| !addr.ip().is_loopback())
                            .map(|_| {
                                text(
                                    w(
                                        "此地址允许未验证的客户端连接",
                                        "This address permits unauthenticated clients",
                                    ),
                                    t.ink_muted,
                                )
                            }),
                    )
                    .child(div().flex().justify_end().child(action)),
            );
        }
        body.into_any_element()
    }
    pub(crate) fn render_tcp_listener_tab(&self, t: Tokens, cx: &mut Cx<'_>) -> Option<AnyElement> {
        let id = self.devices_ui.active_tab("tcp")?;
        if let Some(server) = self.render_rfc2217_server_tab(id, t, cx) {
            return Some(server);
        }
        let tab = self.devices_ui.network.as_ref()?.tcp_server.tabs.get(&id)?;
        let en = self.language == Language::English;
        let stop = crate::ui::regular_button(Button::new("tcp-stop-listener"))
            .danger()
            .label(if en { "Stop listening" } else { "停止监听" })
            .disabled(tab.stopped)
            .on_click(JanusApp::window_listener(cx, move |app, _, _, cx| {
                app.stop_tcp_listener_tab(id, false);
                cx.notify();
            }));
        let mut rows = col()
            .id("tcp-listener-peers")
            .min_h_0()
            .flex_1()
            .overflow_y_scroll()
            .gap(px(space::SM));
        for &(key, endpoint) in &tab.peers {
            rows = rows.child(
                crate::ui::regular_button(Button::new(("tcp-listener-peer", key.session_id)))
                    .w_full()
                    .label(endpoint.to_string())
                    .on_click(JanusApp::window_listener(cx, move |app, _, _, cx| {
                        if app.service.session_key(key.session_id) == Some(key)
                            && let Some(peer) =
                                app.devices_ui.mock.sessions.get_mut(&key.session_id)
                        {
                            peer.hidden_tcp_peer = false;
                            app.focus_tcp_peer(key, cx);
                        }
                    })),
            );
        }
        Some(
            col()
                .min_h_0()
                .flex_1()
                .gap(px(space::MD))
                .p(px(space::MD))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .child(text(if en { "Clients" } else { "客户端" }, t.ink))
                        .child(stop),
                )
                .child(rows)
                .into_any_element(),
        )
    }
}

#[test]
fn listener_address_uses_exact_configured_interface() {
    assert_eq!(
        listener_address("127.0.0.1", "0"),
        Some("127.0.0.1:0".parse().unwrap())
    );
    assert_eq!(
        listener_address("::1", "9000"),
        Some("[::1]:9000".parse().unwrap())
    );
    assert_eq!(
        listener_address("192.168.1.9", "9000"),
        Some("192.168.1.9:9000".parse().unwrap())
    );
    for host in ["0.0.0.0", "::", "224.0.0.1", "ff02::1", "255.255.255.255"] {
        assert!(listener_address(host, "9000").is_none(), "{host}");
    }
    assert!(listener_address("", "9000").is_none());
    assert!(listener_address("example.org", "9000").is_none());
    assert!(listener_address("127.0.0.1", "65536").is_none());
}
