use gpui_kit::{
    Anchor, FontWeight, Modifiers, Role,
    component::{
        WindowExt,
        live_region::LiveRegion,
        notification::{Notification, NotificationDelivery},
    },
};
use janus_services::ListenerStartReason;
use std::net::SocketAddr;

pub(super) fn listener_address(host: &str, port: &str) -> Option<SocketAddr> {
    listener_bind(host, port).ok()
}

pub(super) fn listener_bind(host: &str, port: &str) -> Result<SocketAddr, ListenerStartReason> {
    let host = host.trim();
    let host = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    let ip: std::net::IpAddr = host
        .parse()
        .map_err(|_| ListenerStartReason::InvalidAddress)?;
    let canonical = ip.to_canonical();
    if canonical.is_unspecified()
        || canonical.is_multicast()
        || canonical == std::net::Ipv4Addr::BROADCAST
    {
        return Err(ListenerStartReason::InvalidAddress);
    }
    let port = port
        .trim()
        .parse()
        .map_err(|_| ListenerStartReason::InvalidPort)?;
    Ok(SocketAddr::new(ip, port))
}

pub(super) fn start_failure_reason(reason: ListenerStartReason, en: bool) -> &'static str {
    let labels = match reason {
        ListenerStartReason::InvalidAddress => ("监听地址无效", "Invalid bind address"),
        ListenerStartReason::InvalidPort => ("端口必须为 0–65535", "Port must be 0–65535"),
        ListenerStartReason::AddressInUse => (
            "此监听地址和端口已被占用",
            "This address and port are already in use",
        ),
        ListenerStartReason::AddressUnavailable => (
            "本机没有此监听地址",
            "This bind address is not available on this machine",
        ),
        ListenerStartReason::PermissionDenied => (
            "系统拒绝监听此地址和端口",
            "The system denied permission to listen on this address and port",
        ),
        ListenerStartReason::Capacity => ("已达到监听器数量上限", "Listener limit reached"),
        ListenerStartReason::InvalidSerialSettings => ("串口参数无效", "Invalid serial settings"),
        ListenerStartReason::SerialPortLeased => (
            "串口已由 Janus 的另一连接或桥接使用",
            "Another Janus connection or bridge is using this serial port",
        ),
        ListenerStartReason::SerialPortUnavailable => ("串口不可用", "Serial port unavailable"),
        ListenerStartReason::SerialScanFailed => ("无法扫描串口", "Could not scan serial ports"),
        _ => ("无法启动监听器", "Could not start the listener"),
    };
    if en { labels.1 } else { labels.0 }
}

const LISTENER_TOAST_TTL: std::time::Duration = std::time::Duration::from_secs(5);
struct ListenerFailureToast;

pub(super) fn notify_start_failure(
    reason: ListenerStartReason,
    rfc: bool,
    en: bool,
    t: Tokens,
    window: &mut Window,
    cx: &mut Cx<'_>,
) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NOTIFICATION_ID: AtomicUsize = AtomicUsize::new(0);
    let id = NOTIFICATION_ID.fetch_add(1, Ordering::Relaxed);
    let title = match (rfc, en) {
        (false, false) => "TCP 监听失败",
        (false, true) => "TCP listen failed",
        (true, false) => "RFC 2217 监听失败",
        (true, true) => "RFC 2217 listen failed",
    };
    let detail = start_failure_reason(reason, en);
    window.push_notification(
        Notification::new()
            .id1::<ListenerFailureToast>(id)
            .delivery(NotificationDelivery::InApp)
            .placement(Anchor::BottomRight)
            .autohide(false)
            .p(px(0.))
            .border_color(rgb(t.line))
            .bg(rgb(t.surface))
            .rounded(crate::ui::design::corner::LG)
            .content(move |_, _, _| {
                col()
                    .id(("listener-failure-alert", id))
                    .role(Role::Alert)
                    .min_w_0()
                    .child(
                        div()
                            .px(px(space::MD))
                            .pr(px(space::XL + space::SM))
                            .py(px(space::SM))
                            .border_b_1()
                            .border_color(rgb(t.line))
                            .bg(rgb(t.background))
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(t.danger))
                            .child(title),
                    )
                    .child(
                        LiveRegion::new(("listener-failure-reason", id), detail)
                            .assertive()
                            .p(px(space::MD))
                            .whitespace_normal()
                            .text_sm()
                            .text_color(rgb(t.ink)),
                    )
                    .into_any_element()
            }),
        cx,
    );
    // The Kit countdown pauses under focus. This notice has a fixed lifetime
    // and uses an instance ID so a prior timeout cannot dismiss a later notice.
    cx.spawn_in(window, async move |app, cx| {
        cx.background_executor().timer(LISTENER_TOAST_TTL).await;
        let _ = app.update_in(cx, |_, window, cx| {
            window.remove_notification1::<ListenerFailureToast>(id, cx);
        });
    })
    .detach();
}

use super::*;

struct Draft {
    host: Entity<InputState>,
    port: Entity<InputState>,
}
struct ListenerRow {
    endpoint: SocketAddr,
    peers: Vec<(SessionKey, SocketAddr)>,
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
    error: Option<ListenerStartReason>,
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

    fn add_listener(
        &mut self,
        status: janus_services::TcpListenerStatus,
        ui: &mut DeviceWorkspace,
    ) -> Option<u64> {
        let id = listener_tab_id(status.id)?;
        let std::collections::btree_map::Entry::Vacant(slot) = ui.mock.sessions.entry(id) else {
            return None;
        };
        // Navigation-only tab. Accepted peers each own their real network session.
        let mut session = Session::new(id, "tcp", 0);
        session.online = false;
        session.listener_name = Some(status.endpoint.to_string());
        slot.insert(session);
        self.rows.insert(
            status.id,
            ListenerRow {
                endpoint: status.endpoint,
                peers: vec![],
                stopped: false,
                failed: false,
                stop_failed: false,
            },
        );
        self.error = None;
        ui.select_tab("tcp", Some(id));
        Some(id)
    }

    fn poll_listeners(
        &mut self,
        service: &mut janus_services::AppService,
        ui: &mut DeviceWorkspace,
        prefs: &crate::pages::settings::Preferences,
    ) -> bool {
        let mut changed = false;
        for (&id, row) in &mut self.rows {
            changed |= row.poll(service, ui, prefs, id);
        }
        // Raw listener tabs are user-owned after Start. Only explicit
        // Close/Dismiss may remove them; grouping is a presentation concern.
        changed
    }

    fn reveal_peer(
        &self,
        id: u64,
        key: SessionKey,
        service: &janus_services::AppService,
        ui: &mut DeviceWorkspace,
    ) -> bool {
        if !self
            .rows
            .get(&id)
            .is_some_and(|row| !row.stopped && row.peers.iter().any(|(peer, _)| *peer == key))
            || !service
                .live_session(key)
                .is_some_and(|s| s.state == janus_services::TransportState::Open)
        {
            return false;
        }
        if let Some(peer) = ui
            .mock
            .sessions
            .get_mut(&key.session_id)
            .filter(|peer| peer.network.as_ref().is_some_and(|link| link.key == key))
        {
            peer.hidden_tcp_peer = false;
            return true;
        }
        false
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
                        row_width: 0.,
                        font_size: 14,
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
const LISTENER_TAB_BASE: u64 = 1 << 63;

fn listener_tab_id(listener_id: u64) -> Option<u64> {
    LISTENER_TAB_BASE.checked_add(listener_id)
}

fn retire_unopened_peer(ui: &mut DeviceWorkspace, key: SessionKey) {
    if ui
        .mock
        .sessions
        .get(&key.session_id)
        .is_some_and(|s| s.epoch == key.epoch && s.hidden_tcp_peer)
    {
        ui.close_tab("tcp", key.session_id);
    }
}

impl ListenerRow {
    fn state_label(&self, en: bool) -> &'static str {
        match (self.failed, self.stopped, en) {
            (true, _, true) => "Listen failed",
            (true, _, false) => "监听失败",
            (false, true, true) => "Stopped",
            (false, true, false) => "已停止",
            (false, false, true) => "Listening",
            (false, false, false) => "监听中",
        }
    }

    fn retire_unopened(&mut self, ui: &mut DeviceWorkspace) {
        for (key, _) in self.peers.drain(..) {
            retire_unopened_peer(ui, key);
        }
    }

    fn poll(
        &mut self,
        service: &mut janus_services::AppService,
        ui: &mut DeviceWorkspace,
        prefs: &crate::pages::settings::Preferences,
        id: u64,
    ) -> bool {
        if self.stopped {
            return false;
        }
        if service.poll_tcp_listener(id).is_err() {
            let _ = service.stop_tcp_listener(id);
            self.failed = true;
        }
        let Some(status) = service.tcp_listener_status(id) else {
            self.stopped = true;
            self.retire_unopened(ui);
            return true;
        };
        let peers: Vec<_> = status
            .peers
            .into_iter()
            .map(|p| (p.session, p.endpoint))
            .collect();
        let changed = peers != self.peers;
        for &(key, _) in &self.peers {
            if !peers.iter().any(|(current, _)| *current == key) {
                retire_unopened_peer(ui, key);
            }
        }
        for &(key, endpoint) in &peers {
            let std::collections::btree_map::Entry::Vacant(slot) =
                ui.mock.sessions.entry(key.session_id)
            else {
                continue;
            };
            let mut session = Session::new(key.session_id, "tcp", 0);
            session.epoch = key.epoch;
            session.hardware = true;
            session.hidden_tcp_peer = true;
            let mut link = Link::new(key, endpoint.to_string());
            link.tcp_tab_endpoint = Some(endpoint);
            session.network = Some(link);
            let mut profile = Profile::sample("tcp", 0);
            profile.host = endpoint.ip().to_string();
            profile.port = endpoint.port().to_string();
            session.configure(profile);
            let prefs = prefs.applied();
            session.scroll = prefs.scroll;
            session.wrap = prefs.wrap;
            session.stamp = prefs.timestamp;
            session.rx_only = prefs.rx_only;
            session.display_hex = prefs.hex;
            session.max_lines = prefs.lines.max(1) as usize;
            session.max_bytes = (prefs.mib.max(1) as usize).saturating_mul(1024 * 1024);
            slot.insert(session);
        }
        self.peers = peers;
        changed
    }
}

impl JanusApp {
    pub(crate) fn poll_tcp_listener_tabs(&mut self) -> bool {
        let ui = &mut self.devices_ui;
        // Move just the listener registry temporarily so polling can register hidden peers.
        let Some(net) = ui.network.as_mut() else {
            return false;
        };
        let mut tcp = std::mem::take(&mut net.tcp_server);
        let changed = net.rfc_server.poll(&self.service)
            | tcp.poll_listeners(&mut self.service, ui, &self.preferences);
        ui.network.as_mut().expect("TCP registry owner").tcp_server = tcp;
        changed
    }

    fn manage_tcp_listener_row(&mut self, id: u64, stopped: bool) {
        let Some(tab) = listener_tab_id(id) else {
            return;
        };
        if self
            .devices_ui
            .network
            .as_ref()
            .and_then(|net| net.tcp_server.rows.get(&id))
            .is_some_and(|row| row.stopped == stopped)
        {
            self.close_tcp_listener_tab(tab, stopped);
        }
    }

    pub(super) fn close_tcp_listener_tab(&mut self, tab: u64, close: bool) -> bool {
        let Some(id) = tab.checked_sub(LISTENER_TAB_BASE) else {
            return false;
        };
        let ui = &mut self.devices_ui;
        let Some(net) = ui.network.as_mut() else {
            return false;
        };
        let Some(row) = net.tcp_server.rows.get_mut(&id) else {
            return false;
        };
        if !row.stopped {
            row.stop_failed = self.service.stop_tcp_listener(id).is_err();
            row.stopped = self.service.tcp_listener_status(id).is_none();
        }
        if row.stopped {
            let peers = std::mem::take(&mut row.peers);
            if close {
                net.tcp_server.rows.remove(&id);
                ui.close_tab("tcp", tab);
            }
            for (key, _) in peers {
                retire_unopened_peer(ui, key);
            }
        }
        true
    }

    fn start_tcp_listener_row(&mut self, window: &mut Window, cx: &mut Cx<'_>) {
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
        let request = net
            .tcp_server
            .draft
            .as_ref()
            .ok_or(ListenerStartReason::Other)
            .and_then(|d| listener_bind(&d.host.read(cx).value(), &d.port.read(cx).value()));
        let mut failure = None;
        match request.and_then(|endpoint| self.service.start_tcp_listener_detailed(endpoint)) {
            Ok(info) => {
                let id = info.id;
                let mut tcp = std::mem::take(&mut net.tcp_server);
                let ui = &mut self.devices_ui;
                if tcp.add_listener(info, ui).is_none() {
                    let _ = self.service.stop_tcp_listener(id);
                    failure = Some(ListenerStartReason::Other);
                }
                ui.network.as_mut().expect("TCP registry owner").tcp_server = tcp;
            }
            Err(reason) => failure = Some(reason),
        }
        if let Some(reason) = failure {
            if let Some(net) = self.devices_ui.network.as_mut() {
                net.tcp_server.error = Some(reason);
            }
            notify_start_failure(
                reason,
                false,
                self.language == Language::English,
                self.ui_tokens(),
                window,
                cx,
            );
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
                .map(|reason| start_failure_reason(reason, en).into());
        }
        let id = self
            .devices_ui
            .active_tab("tcp")?
            .checked_sub(LISTENER_TAB_BASE)?;
        let row = net.tcp_server.rows.get(&id)?;
        Some(format!(
            "{} · {} · {} {}{}",
            row.endpoint,
            row.state_label(en),
            row.peers.len(),
            if en { "clients" } else { "个客户端" },
            stop_error(row.stop_failed, en)
        ))
    }
    pub(crate) fn has_tcp_listener_tab(&self, tab: u64) -> bool {
        tab.checked_sub(LISTENER_TAB_BASE)
            .and_then(|id| self.devices_ui.network.as_ref()?.tcp_server.rows.get(&id))
            .is_some()
            && self
                .devices_ui
                .mock
                .sessions
                .get(&tab)
                .is_some_and(|s| s.kind == "tcp" && s.listener_name.is_some())
    }

    pub(crate) fn render_tcp_listener_tab(&self, t: Tokens, cx: &mut Cx<'_>) -> Option<AnyElement> {
        let tab = self.devices_ui.active_tab("tcp")?;
        let id = tab.checked_sub(LISTENER_TAB_BASE)?;
        let row = self.devices_ui.network.as_ref()?.tcp_server.rows.get(&id)?;
        let en = self.language == Language::English;
        let stop = crate::ui::regular_button(Button::new(("tcp-tab-stop", id)))
            .danger()
            .disabled(row.stopped)
            .label(if en { "Stop listening" } else { "停止监听" })
            .on_click(JanusApp::window_listener(cx, move |app, _, _, cx| {
                app.close_tcp_listener_tab(tab, false);
                cx.notify();
            }));
        let mut peers = col()
            .id("tcp-listener-peers")
            .min_h_0()
            .flex_1()
            .overflow_y_scroll()
            .gap(px(space::SM));
        for &(key, address) in &row.peers {
            peers = peers.child(
                crate::ui::regular_button(Button::new(("tcp-listener-peer", key.session_id)))
                    .label(address.to_string())
                    .on_click(JanusApp::window_listener(cx, move |app, _, _, cx| {
                        let ui = &mut app.devices_ui;
                        let Some(net) = ui.network.as_mut() else {
                            return;
                        };
                        let tcp = std::mem::take(&mut net.tcp_server);
                        let revealed = tcp.reveal_peer(id, key, &app.service, ui);
                        ui.network.as_mut().expect("TCP registry owner").tcp_server = tcp;
                        if revealed {
                            app.focus_existing_tcp_client(key, cx);
                        }
                    })),
            );
        }
        Some(
            col()
                .size_full()
                .min_h_0()
                .p(px(space::MD))
                .gap(px(space::MD))
                .child(
                    entry_card(t).child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(text(if en { "Clients" } else { "客户端" }, t.ink))
                            .child(stop),
                    ),
                )
                .child(peers)
                .into_any_element(),
        )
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
                .on_click(JanusApp::window_listener(cx, |app, _, window, cx| {
                    app.start_tcp_listener_row(window, cx)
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
            let state = row.state_label(en);
            rows.push(ServerItem {
                id: ServerId::Tcp(id),
                endpoint: Some(EndpointKey::new(TcpProtocol::Raw, row.endpoint)),
                client_jump: None,
                name: format!("TCP · {}", row.endpoint),
                detail: format!(
                    "{state} · {} {}{}",
                    row.peers.len(),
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
            if !self.is_open_tcp_client(key)
                || net
                    .tcp_server
                    .rows
                    .values()
                    .any(|row| row.peers.iter().any(|(peer, _)| *peer == key))
            {
                continue;
            }
            let kind = if link.rfc2217 { "RFC 2217" } else { "TCP" };
            rows.push(ServerItem {
                id: ServerId::Client(key),
                endpoint: link.tcp_tab_endpoint.map(|endpoint| {
                    EndpointKey::new(
                        if link.rfc2217 {
                            TcpProtocol::Rfc2217
                        } else {
                            TcpProtocol::Raw
                        },
                        endpoint,
                    )
                }),
                client_jump: None,
                name: format!(
                    "{kind} · {}",
                    link.tcp_tab_endpoint
                        .map(|a| a.to_string())
                        .unwrap_or_else(|| link.label.clone())
                ),
                detail: client_status(en).into(),
                stopped: false,
                en,
            });
        }
        let rows = grouped_items(rows);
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
        let font_size = self.visual_font_size();
        // Card padding is smaller than form padding. Its measured grid is therefore
        // a conservative budget for text actions in the List.
        let row_width = entry_grid(self.devices_ui.workspace_width, font_size).width();
        let previous = list.read(cx).delegate();
        if previous.rows != rows
            || previous.tokens != Some(t)
            || previous.row_width != row_width
            || previous.font_size != font_size
        {
            list.update(cx, move |state, cx| {
                state.delegate_mut().rows = rows;
                state.delegate_mut().tokens = Some(t);
                state.delegate_mut().row_width = row_width;
                state.delegate_mut().font_size = font_size;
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

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum TcpProtocol {
    Raw,
    Rfc2217,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct EndpointKey(TcpProtocol, SocketAddr);

impl EndpointKey {
    pub(super) fn new(protocol: TcpProtocol, address: SocketAddr) -> Self {
        let address = match address {
            SocketAddr::V6(v6) => match v6.ip().to_ipv4_mapped() {
                Some(v4) => SocketAddr::new(v4.into(), v6.port()),
                None => std::net::SocketAddrV6::new(*v6.ip(), v6.port(), 0, v6.scope_id()).into(),
            },
            other => other,
        };
        Self(protocol, address)
    }
}

#[derive(PartialEq, Eq)]
pub(super) struct ServerItem {
    pub id: ServerId,
    pub endpoint: Option<EndpointKey>,
    pub client_jump: Option<SessionKey>,
    pub name: String,
    pub detail: String,
    pub stopped: bool,
    pub en: bool,
}

impl ServerItem {
    fn listener_shortcut(&self) -> Option<u64> {
        match self.id {
            ServerId::Tcp(id) if !self.stopped => listener_tab_id(id),
            _ => None,
        }
    }

    fn display_detail(&self) -> &str {
        // A stopped server can still offer Dismiss, but its status must not
        // make a separately connected client at the same address look stopped.
        if self.stopped && self.client_jump.is_some() {
            client_status(self.en)
        } else {
            &self.detail
        }
    }

    fn client_key(&self) -> Option<SessionKey> {
        match self.id {
            ServerId::Client(key) => Some(key),
            _ => self.client_jump,
        }
    }
    fn precedence(&self) -> (u8, u64, u64) {
        match self.id {
            ServerId::Tcp(id) | ServerId::Rfc(id) => (if self.stopped { 1 } else { 2 }, id, 0),
            ServerId::Client(key) => (0, key.session_id, key.epoch),
        }
    }
}

fn grouped_items(items: Vec<ServerItem>) -> Vec<ServerItem> {
    let mut grouped: Vec<ServerItem> = Vec::new();
    let mut endpoints = BTreeMap::<EndpointKey, usize>::new();
    for row in items {
        if let Some(endpoint) = row.endpoint {
            match endpoints.entry(endpoint) {
                std::collections::btree_map::Entry::Occupied(existing) => {
                    let current = &mut grouped[*existing.get()];
                    let client = current
                        .client_key()
                        .into_iter()
                        .chain(row.client_key())
                        .max_by_key(|key| (key.session_id, key.epoch));
                    if row.precedence() > current.precedence() {
                        *current = row;
                    }
                    if !matches!(current.id, ServerId::Client(_)) {
                        current.client_jump = client;
                    }
                    continue;
                }
                std::collections::btree_map::Entry::Vacant(new) => {
                    new.insert(grouped.len());
                }
            }
        }
        grouped.push(row);
    }
    grouped
}

fn client_status(en: bool) -> &'static str {
    if en {
        "Client · Connected"
    } else {
        "客户端 · 已连接"
    }
}

fn compact_list_actions(row_width: f32, font_size: u8, action_count: usize) -> bool {
    let endpoint_reserve = 170.;
    let row_chrome = 4. * space::SM + control::INLINE_ICON + 2.;
    let text_action_budget = f32::from(font_size) * 6. + 2. * space::SM;
    let actions = action_count as f32 * text_action_budget
        + action_count.saturating_sub(1) as f32 * space::XS;
    row_width < endpoint_reserve + row_chrome + actions
}

fn list_action(
    id: (&'static str, u64),
    label: &'static str,
    icon: IconId,
    compact: bool,
) -> Button {
    let button = crate::ui::regular_button(Button::new(id)).ghost();
    if compact {
        button
            .w(px(control::ICON_COMPACT))
            .p_0()
            .child(Icon::new(icon).size(px(control::INLINE_ICON)))
            .tooltip(label)
            .accessibility_label(label)
    } else {
        button.label(label)
    }
}

struct ServerList {
    app: gpui_kit::WeakEntity<JanusApp>,
    rows: Vec<ServerItem>,
    tokens: Option<Tokens>,
    row_width: f32,
    font_size: u8,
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
        let compact = compact_list_actions(
            self.row_width,
            self.font_size,
            1 + usize::from(row.listener_shortcut().is_some())
                + usize::from(row.client_jump.is_some()),
        );
        let action_label = match (id, row.stopped, row.en) {
            (ServerId::Client(_), _, true) => "Open",
            (ServerId::Client(_), _, false) => "打开",
            (_, true, true) => "Dismiss",
            (_, true, false) => "移除",
            (_, false, true) => "Stop",
            (_, false, false) => "停止",
        };
        let action_icon = match (id, row.stopped) {
            (ServerId::Client(_), _) => IconId::Connection,
            (_, true) => IconId::Close,
            (_, false) => IconId::RecordStop,
        };
        let button =
            list_action(button_id, action_label, action_icon, compact).on_click(move |_, _, cx| {
                let _ = app.update(cx, |app, cx| {
                    match id {
                        ServerId::Tcp(id) => app.manage_tcp_listener_row(id, was_stopped),
                        ServerId::Rfc(id) => app.manage_rfc2217_server_row(id, was_stopped),
                        ServerId::Client(key) => app.focus_existing_tcp_client(key, cx),
                    }
                    cx.notify();
                });
            });
        let open_server = row.listener_shortcut();
        let open_app = self.app.clone();
        let open_server = open_server.map(|tab| {
            let label = match (row.client_jump.is_some(), row.en) {
                (true, true) => "Open server",
                (true, false) => "打开服务端",
                (false, true) => "Open",
                (false, false) => "打开",
            };
            list_action(("tcp-open-listener", tab), label, IconId::Tcp, compact).on_click(
                move |_, _, cx| {
                    let _ = open_app.update(cx, |app, cx| app.focus_existing_tcp_listener(tab, cx));
                },
            )
        });
        let open_client_app = self.app.clone();
        let open_client = row.client_jump.map(|key| {
            let label = if row.en {
                "Open client"
            } else {
                "打开客户端"
            };
            list_action(
                ("tcp-group-open-client", key.session_id),
                label,
                IconId::Connection,
                compact,
            )
            .on_click(move |_, _, cx| {
                let _ =
                    open_client_app.update(cx, |app, cx| app.focus_existing_tcp_client(key, cx));
            })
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
                .accessibility_label(format!("{} {}", row.name, row.display_detail()))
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
                                .child(
                                    div()
                                        .text_xs()
                                        .truncate()
                                        .child(row.display_detail().to_owned()),
                                )
                                .id(("tcp-row-endpoint", ix.row))
                                .tooltip({
                                    let details =
                                        format!("{} · {}", row.name, row.display_detail());
                                    move |w, cx| {
                                        gpui_kit::component::tooltip::Tooltip::new(details.clone())
                                            .build(w, cx)
                                    }
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(px(space::XS))
                                .flex_shrink_0()
                                .children(open_server)
                                .children(open_client)
                                .child(button),
                        ),
                ),
        )
    }
}

#[test]
fn listener_feedback_is_specific_and_safe_in_both_locales() {
    use ListenerStartReason::*;
    assert_eq!(listener_bind("unknown", "6826"), Err(InvalidAddress));
    assert_eq!(listener_bind("127.0.0.1", "99999"), Err(InvalidPort));
    for en in [false, true] {
        assert_ne!(
            start_failure_reason(AddressInUse, en),
            start_failure_reason(Other, en)
        );
        assert_ne!(
            start_failure_reason(AddressInUse, en),
            start_failure_reason(SerialPortLeased, en)
        );
    }
    assert_eq!(LISTENER_TOAST_TTL.as_secs(), 5);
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
fn raw_tcp_uses_one_server_tab_and_lazily_reveals_the_exact_peer() {
    use janus_services::{AppService, ServiceMode};
    use std::{
        net::{TcpListener, TcpStream},
        time::Duration,
    };

    let mut service = AppService::with_mode(ServiceMode::Hardware);
    let mut ui = DeviceWorkspace::default();
    let mut servers = ServerUi::default();
    let prefs = crate::pages::settings::Preferences::default();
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
    let tab = servers.add_listener(listener.clone(), &mut ui).unwrap();
    assert_eq!(ui.active_tab("tcp"), Some(tab));
    assert_eq!(ui.tabs("tcp", Language::English).len(), 2);
    assert_eq!(listener_tab_id(id), Some(tab));
    assert_eq!(servers.add_listener(listener, &mut ui), None);
    assert!(
        ui.tabs("tcp", Language::English)
            .contains(&(tab, format!("Server {addr}")))
    );
    ui.select_tab("tcp", Some(outbound_id));
    ui.select_tab("tcp", listener_tab_id(id));
    assert_eq!(ui.active_tab("tcp"), Some(tab));
    assert_eq!(ui.tabs("tcp", Language::English).len(), 2);

    let inbound = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).unwrap();
    assert!(servers.poll_listeners(&mut service, &mut ui, &prefs));
    let (peer, endpoint) = servers.rows[&id].peers[0];
    assert_eq!(endpoint, inbound.local_addr().unwrap());
    for mode in [0, 2, 3, 1] {
        servers.select_mode(mode);
        assert_eq!(servers.rows[&id].endpoint, addr);
        assert_eq!(servers.rows[&id].peers.len(), 1);
        assert_eq!(ui.tabs("tcp", Language::English).len(), 2);
        assert_eq!(ui.active_tab("tcp"), Some(tab));
    }
    assert!(!servers.reveal_peer(id + 1, peer, &service, &mut ui));
    assert!(!servers.reveal_peer(
        id,
        SessionKey {
            epoch: peer.epoch + 1,
            ..peer
        },
        &service,
        &mut ui
    ));
    assert_eq!(ui.tabs("tcp", Language::English).len(), 2);
    assert!(servers.reveal_peer(id, peer, &service, &mut ui));
    assert!(servers.reveal_peer(id, peer, &service, &mut ui));
    assert_eq!(ui.tabs("tcp", Language::English).len(), 3);
    assert_eq!(ui.active_tab("tcp"), Some(tab));

    let second = service
        .start_tcp_listener("127.0.0.1:0".parse().unwrap())
        .unwrap();
    let (second_id, second_addr) = (second.id, second.endpoint);
    servers.add_listener(second, &mut ui).unwrap();
    service.stop_tcp_listener(id).unwrap();
    assert!(servers.poll_listeners(&mut service, &mut ui, &prefs));
    assert!(servers.rows[&id].stopped);
    assert!(servers.rows[&id].peers.is_empty());
    assert!(service.tcp_listener_status(id).is_none());
    let second_peer = TcpStream::connect_timeout(&second_addr, Duration::from_secs(2)).unwrap();
    assert!(servers.poll_listeners(&mut service, &mut ui, &prefs));
    assert_eq!(servers.rows[&second_id].peers.len(), 1);
    assert!(!servers.rows[&second_id].stopped);
    assert!(
        service
            .live_session(key)
            .is_some_and(|state| state.state == janus_services::TransportState::Open)
    );
    assert_eq!(ui.tabs("tcp", Language::English).len(), 4);
    service.stop_tcp_listener(second_id).unwrap();
    drop(second_peer);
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

#[test]
fn endpoint_group_keeps_exact_protocol_roles_and_newest_client_shortcut() {
    let key = |session_id| SessionKey {
        session_id,
        epoch: 1,
    };
    let row = |id, proto, addr: &str, stopped| ServerItem {
        id,
        endpoint: Some(EndpointKey::new(proto, addr.parse().unwrap())),
        client_jump: None,
        name: addr.into(),
        detail: String::new(),
        stopped,
        en: true,
    };
    use TcpProtocol::{Raw, Rfc2217};
    let rows = grouped_items(vec![
        row(ServerId::Tcp(1), Raw, "127.0.0.1:6826", true),
        row(ServerId::Tcp(2), Raw, "127.0.0.1:6826", false),
        row(ServerId::Tcp(3), Raw, "127.0.0.1:6826", true),
        row(
            ServerId::Client(key(7)),
            Raw,
            "[::ffff:127.0.0.1]:6826",
            false,
        ),
        row(ServerId::Client(key(8)), Raw, "127.0.0.1:6826", false),
        row(ServerId::Client(key(9)), Raw, "127.0.0.2:6826", false),
        row(ServerId::Rfc(1), Rfc2217, "127.0.0.1:6826", false),
        row(ServerId::Client(key(10)), Rfc2217, "127.0.0.1:6826", false),
    ]);
    assert_eq!(rows.len(), 3);
    assert!(rows[0].id == ServerId::Tcp(2));
    assert_eq!(rows[0].listener_shortcut(), listener_tab_id(2));
    assert_eq!(rows[0].client_jump, Some(key(8)));
    assert!(rows[1].id == ServerId::Client(key(9)));
    assert_eq!(rows[1].listener_shortcut(), None);
    assert!(rows[2].id == ServerId::Rfc(1));
    assert_eq!(
        rows[2].listener_shortcut(),
        None,
        "RFC server never gets a tab"
    );
    assert_eq!(rows[2].client_jump, Some(key(10)));
    let clients = grouped_items(vec![
        row(ServerId::Client(key(12)), Raw, "[fe80::1%2]:6826", false),
        row(ServerId::Client(key(11)), Raw, "[fe80::1%2]:6826", false),
        row(ServerId::Client(key(13)), Raw, "[fe80::1%3]:6826", false),
    ]);
    assert_eq!(clients.len(), 2, "IPv6 interfaces remain separate");
    assert!(clients[0].id == ServerId::Client(key(12)));
}

#[test]
fn grouped_list_preserves_endpoint_space_at_narrow_width() {
    assert!(compact_list_actions(300., 14, 3));
    assert!(compact_list_actions(500., 24, 3));
    assert!(!compact_list_actions(560., 14, 3));
    assert!(!compact_list_actions(340., 14, 1));
}

#[test]
fn stopped_server_does_not_mislabel_connected_client() {
    let endpoint = Some(EndpointKey::new(
        TcpProtocol::Raw,
        "127.0.0.1:6826".parse().unwrap(),
    ));
    let client = SessionKey {
        session_id: 42,
        epoch: 1,
    };
    let row = |id, stopped, detail: &str| ServerItem {
        id,
        endpoint,
        client_jump: None,
        name: "TCP · 127.0.0.1:6826".into(),
        detail: detail.into(),
        stopped,
        en: true,
    };
    let historical = grouped_items(vec![
        row(ServerId::Client(client), false, "Client · Connected"),
        row(ServerId::Tcp(2), true, "Stopped"),
    ]);
    assert_eq!(historical.len(), 1);
    assert!(
        historical[0].id == ServerId::Tcp(2),
        "Dismiss still targets the historical server"
    );
    assert_eq!(historical[0].display_detail(), "Client · Connected");
    assert_eq!(historical[0].client_jump, Some(client));
    let active = grouped_items(vec![
        row(ServerId::Client(client), false, "Client · Connected"),
        row(ServerId::Tcp(3), false, "Listening"),
    ]);
    assert_eq!(active[0].display_detail(), "Listening");
    assert_eq!(active[0].client_jump, Some(client));
}
