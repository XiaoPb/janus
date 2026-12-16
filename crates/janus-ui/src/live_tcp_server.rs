use gpui_kit::{Modifiers, Role};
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
struct ListenerRow {
    endpoint: SocketAddr,
    clients: usize,
    stopped: bool,
    failed: bool,
    stop_failed: bool,
}
#[derive(Default)]
pub(super) struct ServerUi {
    server: bool,
    rfc_client: bool,
    pub(super) rfc_server: bool,
    pub(super) rfc_failure: Option<bool>,
    draft: Option<Draft>,
    error: Option<&'static str>,
    rows: BTreeMap<u64, ListenerRow>,
    list: Option<Entity<ListState<ServerList>>>,
    mode_focus: Option<[FocusHandle; 4]>,
}

impl ServerUi {
    fn select_mode(&mut self, mode: usize) {
        self.server = mode == 1;
        self.rfc_client = mode == 2;
        self.rfc_server = mode == 3;
        self.error = None;
    }

    fn add_listener(&mut self, status: janus_services::TcpListenerStatus) {
        self.rows.insert(
            status.id,
            ListenerRow {
                endpoint: status.endpoint,
                clients: 0,
                stopped: false,
                failed: false,
                stop_failed: false,
            },
        );
        self.error = None;
    }

    fn poll_listeners(&mut self, service: &mut janus_services::AppService) -> bool {
        let mut changed = false;
        for (&id, row) in &mut self.rows {
            changed |= row.poll(service, id);
        }
        prune_stopped(&mut self.rows, |row| row.stopped);
        changed
    }

    pub(super) fn rfc_client_selected(&self) -> bool {
        self.rfc_client
    }
    pub(super) fn ensure(&mut self, w: &mut Window, cx: &mut Cx<'_>) {
        self.mode_focus
            .get_or_insert_with(|| std::array::from_fn(|_| cx.focus_handle()));
        if self.list.is_none() {
            let app = cx.weak_entity();
            self.list = Some(cx.new(|cx| {
                ListState::new(
                    ServerList {
                        app,
                        rows: vec![],
                        tokens: None,
                    },
                    w,
                    cx,
                )
                .searchable(false)
                .selectable(false)
            }));
        }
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
impl ListenerRow {
    fn poll(&mut self, service: &mut janus_services::AppService, id: u64) -> bool {
        if self.stopped {
            return false;
        }
        if service.poll_tcp_listener(id).is_err() {
            let _ = service.stop_tcp_listener(id);
            self.failed = true;
        }
        let Some(status) = service.tcp_listener_status(id) else {
            self.stopped = true;
            self.clients = 0;
            return true;
        };
        let clients = status.peers.len();
        let changed = clients != self.clients;
        self.clients = clients;
        changed
    }
}

impl JanusApp {
    pub(crate) fn poll_tcp_listener_tabs(&mut self) -> bool {
        let Some(net) = self.devices_ui.network.as_mut() else {
            return false;
        };
        net.rfc_server.poll(&self.service) | net.tcp_server.poll_listeners(&mut self.service)
    }

    fn manage_tcp_listener_row(&mut self, id: u64, stopped: bool) {
        let Some(net) = self.devices_ui.network.as_mut() else {
            return;
        };
        if let Some(row) = net
            .tcp_server
            .rows
            .get_mut(&id)
            .filter(|row| row.stopped == stopped)
        {
            if row.stopped {
                net.tcp_server.rows.remove(&id);
            } else {
                row.stop_failed = self.service.stop_tcp_listener(id).is_err();
                let status = self.service.tcp_listener_status(id);
                row.stopped = status.is_none();
                row.clients = status.map_or(0, |info| info.peers.len());
            }
        }
    }

    fn start_tcp_listener_row(&mut self, cx: &mut Cx<'_>) {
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
            net.tcp_server.add_listener(info);
        }
        cx.notify();
    }
    pub(super) fn tcp_listener_footer(&self, en: bool) -> Option<String> {
        let net = self.devices_ui.network.as_ref()?;
        if self.devices_ui.active_tab("tcp").is_none() {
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
        }
        None
    }
    fn select_tcp_entry_mode(&mut self, mode: usize, w: &mut Window, cx: &mut Cx<'_>) {
        if self.route != Route::Tcp || self.devices_ui.active_tab("tcp").is_some() || self.searching
        {
            return;
        }
        let Some(net) = self
            .devices_ui
            .network
            .as_mut()
            .filter(|net| !net.busy.contains(&Route::Tcp))
        else {
            return;
        };
        let already_rfc_server = net.tcp_server.rfc_server;
        net.tcp_server.select_mode(mode);
        if mode == 3 && !already_rfc_server {
            net.rfc_server.refresh(&self.service);
        }
        if let Some(handles) = &net.tcp_server.mode_focus {
            handles[mode].focus(w, cx);
        }
        cx.notify();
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
        let Some(handles) = net.tcp_server.mode_focus.as_ref() else {
            return client(cx);
        };
        let busy = net.busy.contains(&Route::Tcp);
        let selected = if net.tcp_server.rfc_server {
            3
        } else if net.tcp_server.rfc_client {
            2
        } else if net.tcp_server.server {
            1
        } else {
            0
        };
        let mut modes = div()
            .id("tcp-mode-navigation")
            .flex()
            .flex_col()
            .w(px(mode_rail_width(self.visual_font_size())))
            .flex_shrink_0()
            .gap(px(space::XXS))
            .pr(px(space::SM))
            .border_r_1()
            .border_color(rgb(t.line))
            .role(Role::TabList);
        for (mode, (zh, eng, icon)) in [
            ("客户端", "TCP client", IconId::Connection),
            ("服务端", "TCP server", IconId::Tcp),
            ("RFC 2217 客户端", "RFC 2217 client", IconId::Terminal),
            ("RFC 2217 服务端", "RFC 2217 server", IconId::Uart),
        ]
        .into_iter()
        .enumerate()
        {
            let label = if en { eng } else { zh };
            let current = selected == mode;
            let mut item = div()
                .id(("tcp-mode", mode))
                .role(Role::Tab)
                .aria_selected(current)
                .aria_label(label)
                .track_focus(&handles[mode])
                .tab_index(0)
                .tab_stop(current)
                .relative()
                .flex()
                .items_center()
                .flex_shrink_0()
                .min_h(px(control::FORM))
                .px(px(space::SM))
                .gap(px(space::SM))
                .rounded(crate::ui::design::corner::MD)
                .focus_visible(move |s| s.bg(rgb(t.surface_hover)))
                .on_key_down(JanusApp::window_listener(
                    cx,
                    move |app, ev: &KeyDownEvent, w, cx| {
                        if ev.is_held || ev.keystroke.modifiers != Modifiers::default() {
                            return;
                        }
                        let to = match ev.keystroke.key.as_str() {
                            "up" => mode.saturating_sub(1),
                            "down" => (mode + 1).min(3),
                            "home" => 0,
                            "end" => 3,
                            "enter" | "space" => mode,
                            _ => return,
                        };
                        app.select_tcp_entry_mode(to, w, cx);
                        cx.stop_propagation();
                    },
                ))
                .child(
                    Icon::new(icon)
                        .size(px(control::INLINE_ICON))
                        .text_color(rgb(if current { t.accent } else { t.ink_muted }))
                        .flex_shrink_0(),
                )
                .child(div().min_w_0().text_sm().child(label))
                .tooltip(move |w, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(label).build(w, cx)
                });
            if !busy {
                item = item
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(t.surface_hover)))
                    .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                        app.select_tcp_entry_mode(mode, w, cx);
                    }));
            }
            if current {
                item = item
                    .bg(rgb(t.surface_hover))
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .child(
                        div()
                            .absolute()
                            .left(px(space::XXS))
                            .top(px(space::SM))
                            .bottom(px(space::SM))
                            .w(px(space::XXS))
                            .rounded(crate::ui::design::corner::FULL)
                            .bg(rgb(t.accent)),
                    );
            }
            modes = modes.child(item);
        }
        let mut body = col().min_h_0().min_w_0().flex_1();
        if net.tcp_server.rfc_server || net.tcp_server.rfc_client {
            body = body.child(super::rfc2217::form(self, t, net.tcp_server.rfc_server, cx));
        } else if !net.tcp_server.server {
            body = body.child(client(cx));
        } else if let Some(d) = &net.tcp_server.draft {
            let w = |zh, en_label| if en { en_label } else { zh };
            let action = crate::ui::regular_button(Button::new("tcp-start-listener"))
                .label(w("开始监听", "Start listening"))
                .primary()
                .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                    app.start_tcp_listener_row(cx)
                }));
            let field = |label: &'static str, state: &Entity<InputState>| {
                col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(space::INSET))
                    .child(text(label, t.ink_muted))
                    .child(crate::ui::regular_input(state).aria_label(label))
            };
            body = body.child(
                entry_card(t)
                    .child(endpoint_fields(
                        entry_grid(self.devices_ui.workspace_width, self.visual_font_size()),
                        field(w("监听地址", "Bind address"), &d.host),
                        field(w("端口", "Port"), &d.port),
                    ))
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
        div()
            .flex()
            .size_full()
            .min_h_0()
            .gap(px(space::MD))
            .p(px(space::MD))
            .child(modes)
            .child(
                div()
                    .id("tcp-entry-scroll")
                    .min_w_0()
                    .min_h_0()
                    .flex_1()
                    .overflow_y_scroll()
                    .child(
                        col()
                            .min_w_0()
                            .min_h(gpui_kit::relative(1.))
                            .child(
                                div()
                                    .id("tcp-mode-body")
                                    .flex_1()
                                    .min_h(px(224.))
                                    .overflow_y_scroll()
                                    .child(body),
                            )
                            .child(self.server_list(t, en, cx)),
                    ),
            )
            .into_any_element()
    }

    pub(crate) fn is_open_tcp_client(&self, key: SessionKey) -> bool {
        self.devices_ui
            .mock
            .sessions
            .get(&key.session_id)
            .is_some_and(|s| {
                s.kind == "tcp"
                    && s.hardware
                    && s.online
                    && s.epoch == key.epoch
                    && s.network.as_ref().is_some_and(|link| link.key == key)
            })
            && self
                .service
                .live_session(key)
                .is_some_and(|s| s.state == janus_services::TransportState::Open)
    }

    fn server_list(&self, t: Tokens, en: bool, cx: &mut Cx<'_>) -> Div {
        let net = self.devices_ui.network.as_ref().expect("TCP network entry");
        let mut rows = Vec::new();
        for (&id, row) in &net.tcp_server.rows {
            let state = match (row.failed, row.stopped, en) {
                (true, _, true) => "Listen failed",
                (true, _, false) => "监听失败",
                (false, true, true) => "Stopped",
                (false, true, false) => "已停止",
                (false, false, true) => "Listening",
                (false, false, false) => "监听中",
            };
            rows.push(ServerItem {
                id: ServerId::Tcp(id),
                name: format!("TCP · {}", row.endpoint),
                detail: format!(
                    "{state} · {} {}{}",
                    row.clients,
                    if en { "clients" } else { "个客户端" },
                    stop_error(row.stop_failed, en),
                ),
                stopped: row.stopped,
                en,
            });
        }
        rows.extend(self.rfc_server_items(en));
        for session in self
            .devices_ui
            .mock
            .sessions
            .values()
            .filter(|s| s.kind == "tcp" && s.hardware && s.online)
        {
            let Some(link) = session.network.as_ref() else {
                continue;
            };
            let key = link.key;
            if !self.is_open_tcp_client(key) {
                continue;
            }
            let kind = if link.rfc2217 { "RFC 2217" } else { "TCP" };
            rows.push(ServerItem {
                id: ServerId::Client(key),
                name: format!(
                    "{kind} · {}",
                    link.tcp_tab_endpoint
                        .map(|a| a.to_string())
                        .unwrap_or_else(|| link.label.clone())
                ),
                detail: if en {
                    "Client · Connected"
                } else {
                    "客户端 · 已连接"
                }
                .into(),
                stopped: false,
                en,
            });
        }
        let count = rows.len();
        let card = col()
            .flex_shrink_0()
            .p(px(space::MD))
            .rounded(crate::ui::design::corner::LG)
            .border_1()
            .border_color(rgb(t.line))
            .bg(rgb(t.surface))
            .child(text(
                if en {
                    "Connections and servers"
                } else {
                    "连接与服务端"
                },
                t.ink,
            ));
        if count == 0 {
            return card;
        }
        let Some(list) = net.tcp_server.list.as_ref() else {
            return card;
        };
        if list.read(cx).delegate().rows != rows || list.read(cx).delegate().tokens != Some(t) {
            list.update(cx, move |state, cx| {
                state.delegate_mut().rows = rows;
                state.delegate_mut().tokens = Some(t);
                cx.notify();
            });
        }
        card.child(
            List::new(list)
                .w_full()
                .h(px(SERVER_ROW_HEIGHT * count.min(3) as f32)),
        )
    }
}

pub(super) fn stop_error(failed: bool, en: bool) -> &'static str {
    match (failed, en) {
        (true, true) => " · Stop failed",
        (true, false) => " · 停止失败",
        _ => "",
    }
}

pub(super) fn mode_rail_width(font: u8) -> f32 {
    (f32::from(font) * 9.5).clamp(148., 224.)
}

pub(crate) fn entry_grid(width: f32, font: u8) -> Grid {
    form_grid(width - mode_rail_width(font) - 3. * space::MD)
}

pub(super) fn entry_card(t: Tokens) -> Div {
    col()
        .min_w_0()
        .border_1()
        .border_color(rgb(t.line))
        .bg(rgb(t.surface))
        .rounded(crate::ui::design::corner::LG)
        .gap(px(space::FORM_GAP))
        .p(px(space::LG))
}

pub(super) fn endpoint_fields(grid: Grid, host: Div, port: Div) -> Div {
    let row = div().flex().gap(px(grid.gutter())).w_full().flex_shrink_0();
    if let Some(width) = endpoint_width(grid) {
        row.child(host.flex_1())
            .child(port.flex_none().w(px(width)))
    } else {
        row.flex_col().child(host.w_full()).child(port.w_full())
    }
}

pub(super) fn server_fields() -> Div {
    div().flex().flex_wrap().gap(px(space::MD))
}

pub(super) fn prune_stopped<T>(rows: &mut BTreeMap<u64, T>, stopped: impl Fn(&T) -> bool) {
    let mut keep = 4;
    let remove: Vec<_> = rows
        .iter()
        .rev()
        .filter(|(_, row)| stopped(row))
        .filter_map(|(&id, _)| {
            if keep == 0 {
                Some(id)
            } else {
                keep -= 1;
                None
            }
        })
        .collect();
    for id in remove {
        rows.remove(&id);
    }
}

const SERVER_ROW_HEIGHT: f32 = 60.;
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ServerId {
    Tcp(u64),
    Rfc(u64),
    Client(SessionKey),
}

#[derive(PartialEq, Eq)]
pub(super) struct ServerItem {
    pub id: ServerId,
    pub name: String,
    pub detail: String,
    pub stopped: bool,
    pub en: bool,
}

struct ServerList {
    app: gpui_kit::WeakEntity<JanusApp>,
    rows: Vec<ServerItem>,
    tokens: Option<Tokens>,
}

impl ListDelegate for ServerList {
    type Item = ListItem;

    fn items_count(&self, _: usize, _: &gpui_kit::App) -> usize {
        self.rows.len()
    }

    fn set_selected_index(
        &mut self,
        _: Option<IndexPath>,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) {
    }

    fn render_item(
        &mut self,
        ix: IndexPath,
        _: &mut Window,
        _: &mut Context<ListState<Self>>,
    ) -> Option<ListItem> {
        let row = self.rows.get(ix.row)?;
        let t = self.tokens?;
        let icon = match row.id {
            ServerId::Tcp(_) => IconId::Tcp,
            ServerId::Rfc(_) => IconId::Uart,
            ServerId::Client(_) => IconId::Connection,
        };
        let app = self.app.clone();
        let id = row.id;
        let was_stopped = row.stopped;
        let button_id = match id {
            ServerId::Tcp(id) => ("tcp-stop-listener", id),
            ServerId::Rfc(id) => ("rfc-server-stop", id),
            ServerId::Client(key) => ("tcp-open-client", key.session_id),
        };
        let button = crate::ui::regular_button(Button::new(button_id))
            .ghost()
            .label(match (id, row.stopped, row.en) {
                (ServerId::Client(_), _, true) => "Open",
                (ServerId::Client(_), _, false) => "打开",
                (_, true, true) => "Dismiss",
                (_, true, false) => "移除",
                (_, false, true) => "Stop",
                (_, false, false) => "停止",
            })
            .on_click(move |_, _, cx| {
                let _ = app.update(cx, |app, cx| {
                    match id {
                        ServerId::Tcp(id) => app.manage_tcp_listener_row(id, was_stopped),
                        ServerId::Rfc(id) => app.manage_rfc2217_server_row(id, was_stopped),
                        ServerId::Client(key) => app.focus_existing_tcp_client(key, cx),
                    }
                    cx.notify();
                });
            });
        let stable_id = match id {
            ServerId::Tcp(id) => ("tcp", id),
            ServerId::Rfc(id) => ("rfc", id),
            ServerId::Client(key) => ("client", key.session_id),
        };
        Some(
            ListItem::new(stable_id)
                .h(px(SERVER_ROW_HEIGHT))
                .px_0()
                .py(px(space::XXS))
                .accessibility_label(format!("{} {}", row.name, row.detail))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .w_full()
                        .gap(px(space::SM))
                        .px(px(space::SM))
                        .py(px(space::XS))
                        .border_1()
                        .border_color(rgb(t.line))
                        .rounded(crate::ui::design::corner::LG)
                        .bg(rgb(t.background))
                        .child(
                            Icon::new(icon)
                                .size(px(control::INLINE_ICON))
                                .text_color(rgb(t.ink_muted))
                                .flex_shrink_0(),
                        )
                        .child(
                            col()
                                .flex_1()
                                .min_w_0()
                                .gap_0()
                                .child(div().text_sm().truncate().child(row.name.clone()))
                                .child(div().text_xs().truncate().child(row.detail.clone())),
                        )
                        .child(div().flex_shrink_0().child(button)),
                ),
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

#[test]
fn tcp_loopback_listener_stays_inline_across_modes_without_touching_outbound_tab() {
    use janus_services::{AppService, ServiceMode};
    use std::{
        net::{TcpListener, TcpStream},
        time::Duration,
    };

    let mut service = AppService::with_mode(ServiceMode::Hardware);
    let mut ui = DeviceWorkspace::default();
    let mut servers = ServerUi::default();
    let external = TcpListener::bind("127.0.0.1:0").unwrap();
    let outbound_id = service.connect_tcp(external.local_addr().unwrap()).unwrap();
    let (outbound_peer, _) = external.accept().unwrap();
    let key = service.session_key(outbound_id).unwrap();
    let mut outbound = Session::new(outbound_id, "tcp", 0);
    outbound.hardware = true;
    outbound.epoch = key.epoch;
    outbound.network = Some(Link::new(
        key,
        outbound_peer.local_addr().unwrap().to_string(),
    ));
    ui.mock.sessions.insert(outbound_id, outbound);
    ui.select_tab("tcp", Some(outbound_id));

    servers.select_mode(1);
    let listener = service
        .start_tcp_listener("127.0.0.1:0".parse().unwrap())
        .unwrap();
    let (id, addr) = (listener.id, listener.endpoint);
    servers.add_listener(listener);
    let inbound = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).unwrap();
    assert!(servers.poll_listeners(&mut service));
    assert_eq!(servers.rows[&id].clients, 1);
    for mode in [0, 2, 3, 1] {
        servers.select_mode(mode);
        assert_eq!(servers.rows[&id].endpoint, addr);
        assert_eq!(servers.rows[&id].clients, 1);
        assert_eq!(ui.tabs("tcp", Language::English).len(), 1);
        assert_eq!(ui.active_tab("tcp"), Some(outbound_id));
    }
    inbound.shutdown(std::net::Shutdown::Both).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while servers.rows[&id].clients != 0 && std::time::Instant::now() < deadline {
        servers.poll_listeners(&mut service);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(servers.rows[&id].clients, 0);
    assert!(!servers.rows[&id].stopped);
    let second = service
        .start_tcp_listener("127.0.0.1:0".parse().unwrap())
        .unwrap();
    let (second_id, second_addr) = (second.id, second.endpoint);
    servers.add_listener(second);
    service.stop_tcp_listener(id).unwrap();
    assert!(servers.poll_listeners(&mut service));
    assert!(servers.rows[&id].stopped);
    assert!(service.tcp_listener_status(id).is_none());
    let second_peer = TcpStream::connect_timeout(&second_addr, Duration::from_secs(2)).unwrap();
    assert!(servers.poll_listeners(&mut service));
    assert_eq!(servers.rows[&second_id].clients, 1);
    assert!(!servers.rows[&second_id].stopped);
    service.stop_tcp_listener(second_id).unwrap();
    drop(second_peer);
    assert!(
        service
            .live_session(key)
            .is_some_and(|state| state.state == janus_services::TransportState::Open)
    );
    assert_eq!(ui.tabs("tcp", Language::English).len(), 1);
    drop(inbound);
}

#[test]
fn stopped_rows_are_bounded_without_pruning_active_servers() {
    let mut rows = (0..20)
        .map(|id| (id, id % 4 == 0))
        .collect::<BTreeMap<_, _>>();
    prune_stopped(&mut rows, |stopped| *stopped);
    assert_eq!(rows.values().filter(|&&stopped| stopped).count(), 4);
    assert_eq!(rows.values().filter(|&&stopped| !stopped).count(), 15);
    assert!(!rows.contains_key(&0));
}

#[test]
fn tcp_entry_endpoint_grid_uses_right_pane_not_workspace_width() {
    let wide = entry_grid(800., 14);
    assert_eq!(wide.width(), 582.);
    assert_eq!(endpoint_width(wide), Some(wide.span(3)));
    assert_eq!(endpoint_width(entry_grid(500., 24)), None);
}
