use gpui_kit::{Modifiers, Role};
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

const TCP_ENTRY_BODY_MIN_HEIGHT: f32 = 224.;

pub(super) fn notify_start_failure(
    reason: ListenerStartReason,
    rfc: bool,
    en: bool,
    t: Tokens,
    window: &mut Window,
    cx: &mut Cx<'_>,
) {
    use crate::operation_notice::{Notice, NoticeKind, show};
    let title = match (rfc, en) {
        (false, false) => "TCP 监听失败",
        (false, true) => "TCP listen failed",
        (true, false) => "RFC 2217 监听失败",
        (true, true) => "RFC 2217 listen failed",
    };
    show(
        Notice::new(NoticeKind::Error, title, start_failure_reason(reason, en)).language(en),
        t,
        window,
        cx,
    );
}

use super::*;

struct Draft {
    host: Entity<InputState>,
    port: Entity<InputState>,
}
struct ListenerRow {
    endpoint: SocketAddr,
    peers: Vec<(SessionKey, SocketAddr)>,
    selected: Option<SessionKey>,
    selection_revision: u64,
    owner_revision: u64,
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
    error: Option<ListenerStartReason>,
    rows: BTreeMap<u64, ListenerRow>,
    list: Option<Entity<ListState<ServerList>>>,
    mode_focus: Option<[FocusHandle; 5]>,
    udp: bool,
}

impl ServerUi {
    fn select_mode(&mut self, mode: usize) {
        self.server = mode == 1;
        self.rfc_client = mode == 2;
        self.rfc_server = mode == 3;
        self.udp = mode == 4;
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
                selected: None,
                selection_revision: 0,
                owner_revision: 0,
                stopped: false,
                failed: false,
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
        prefs: &crate::pages::settings::Values,
    ) -> bool {
        let mut changed = false;
        for (&id, row) in &mut self.rows {
            changed |= row.poll(service, ui, prefs, id);
        }
        // Raw listener tabs are user-owned after Start. Only explicit
        // Close/Dismiss may remove them; grouping is a presentation concern.
        changed
    }

    fn pick_peer(
        &mut self,
        id: u64,
        key: SessionKey,
        service: &janus_services::AppService,
        ui: &mut DeviceWorkspace,
    ) -> bool {
        let Some(row) = self.rows.get_mut(&id).filter(|row| !row.stopped) else {
            return false;
        };
        if !row.peers.iter().any(|(peer, _)| *peer == key)
            || !service
                .live_session(key)
                .is_some_and(|s| s.state == janus_services::TransportState::Open)
            || !ui.mock.sessions.get(&key.session_id).is_some_and(|peer| {
                peer.hidden_tcp_peer
                    && peer.epoch == key.epoch
                    && peer.network.as_ref().is_some_and(|link| link.key == key)
            })
        {
            return false;
        }
        if let Some(old) = row.selected.filter(|old| *old != key)
            && let Some(fields) = ui.fields.get_mut(&old.session_id)
        {
            fields.repeat = None;
        }
        if let Some(old) = row.selected.filter(|old| *old != key)
            && let Some(link) = ui
                .mock
                .sessions
                .get_mut(&old.session_id)
                .and_then(|s| s.network.as_mut())
        {
            link.inline_selection = None;
        }
        row.set_selection(Some(key));
        row.stamp_peer(id, ui);
        true
    }

    pub(super) fn udp_selected(&self) -> bool {
        self.udp
    }
    pub(super) fn rfc_client_selected(&self) -> bool {
        self.rfc_client
    }
    pub(super) fn ensure(&mut self, saved: Option<SocketAddr>, w: &mut Window, cx: &mut Cx<'_>) {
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
            let (host, port) = saved
                .map(|addr| (addr.ip().to_string(), addr.port().to_string()))
                .unwrap_or_else(|| ("127.0.0.1".into(), "9000".into()));
            let host = cx.new(|cx| InputState::new(w, cx).default_value(host));
            cx.subscribe(&host, |_, _, _: &InputEvent, cx| cx.notify())
                .detach();
            self.draft = Some(Draft {
                host,
                port: cx.new(|cx| InputState::new(w, cx).default_value(port)),
            });
            if history::startup_probe() {
                let draft = self.draft.as_ref().unwrap();
                assert_eq!(
                    listener_bind(&draft.host.read(cx).value(), &draft.port.read(cx).value()),
                    saved.ok_or(ListenerStartReason::Other)
                );
                assert!(self.rows.is_empty() && !self.server);
                eprintln!("JANUS_TCP_LISTENER_HISTORY_UI_OK");
            }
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

impl Network {
    pub(in crate::pages::connect::workspace) fn mcp_tcp_peer(
        &self,
        key: SessionKey,
    ) -> Option<(SocketAddr, SocketAddr)> {
        self.tcp_server
            .rows
            .values()
            .filter(|row| !row.stopped && !row.failed)
            .find_map(|row| {
                row.peers
                    .iter()
                    .find(|(peer, _)| *peer == key)
                    .map(|(_, endpoint)| (row.endpoint, *endpoint))
            })
    }

    pub(in crate::pages::connect::workspace) fn tcp_listener_selection(
        &self,
        tab: u64,
    ) -> Option<(Option<SessionKey>, u64)> {
        let id = tab.checked_sub(LISTENER_TAB_BASE)?;
        let row = self.tcp_server.rows.get(&id)?;
        Some((row.selected, row.selection_revision))
    }

    pub(in crate::pages::connect::workspace) fn tcp_peer_selection_owner(
        &self,
        key: SessionKey,
    ) -> Option<(u64, u64)> {
        self.tcp_server.rows.iter().find_map(|(&id, row)| {
            (row.selected == Some(key)).then_some((listener_tab_id(id)?, row.selection_revision))
        })
    }
}

impl ListenerRow {
    fn stamp_peer(&self, id: u64, ui: &mut DeviceWorkspace) {
        if let Some(key) = self.selected
            && let Some(link) = ui
                .mock
                .sessions
                .get_mut(&key.session_id)
                .and_then(|s| s.network.as_mut())
            && link.session_key() == key
            && let Some(tab) = listener_tab_id(id)
        {
            link.inline_selection = Some((tab, self.selection_revision));
        }
    }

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

    fn set_selection(&mut self, key: Option<SessionKey>) {
        if self.selected != key {
            self.selected = key;
            self.selection_revision = self.selection_revision.wrapping_add(1);
        }
    }

    fn retire_unopened(&mut self, ui: &mut DeviceWorkspace) {
        self.set_selection(None);
        for (key, _) in self.peers.drain(..) {
            retire_unopened_peer(ui, key);
        }
    }

    fn poll(
        &mut self,
        service: &mut janus_services::AppService,
        ui: &mut DeviceWorkspace,
        prefs: &crate::pages::settings::Values,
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
            TerminalStartup::from(prefs).apply(&mut session);
            slot.insert(session);
        }
        if self
            .selected
            .is_some_and(|key| !peers.iter().any(|(peer, _)| *peer == key))
        {
            self.set_selection(None);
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
        let (rfc_changed, errors) = net.rfc_server.poll(&self.service);
        let changed =
            rfc_changed | tcp.poll_listeners(&mut self.service, ui, self.preferences.applied());
        ui.network.as_mut().expect("TCP registry owner").tcp_server = tcp;
        for detail in errors {
            self.report_operation_error(crate::operation_notice::NoticeScope::Primary, detail);
        }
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
        let mut failure = None;
        if !row.stopped {
            failure = self
                .service
                .stop_tcp_listener(id)
                .err()
                .map(|e| e.to_string());
            row.stopped = self.service.tcp_listener_status(id).is_none();
        }
        if row.stopped {
            row.set_selection(None);
            let peers = std::mem::take(&mut row.peers);
            if close {
                net.tcp_server.rows.remove(&id);
                ui.close_tab("tcp", tab);
            }
            for (key, _) in peers {
                retire_unopened_peer(ui, key);
            }
        }
        if let Some(detail) = failure {
            self.report_operation_error(
                crate::operation_notice::NoticeScope::Tab(Route::Tcp, tab),
                detail,
            );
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
        match request.and_then(|endpoint| {
            self.service
                .start_tcp_listener_detailed(endpoint)
                .map(|info| (endpoint, info))
        }) {
            Ok((requested, info)) => {
                let id = info.id;
                let mut tcp = std::mem::take(&mut net.tcp_server);
                let ui = &mut self.devices_ui;
                let added = tcp.add_listener(info, ui).is_some();
                let net = ui.network.as_mut().expect("TCP registry owner");
                if !added {
                    let _ = self.service.stop_tcp_listener(id);
                    failure = Some(ListenerStartReason::Other);
                } else {
                    // Port 0 is the reusable configuration; not the assigned ephemeral port.
                    super::remember_history(net, history::Completed::Listener(requested), cx);
                }
                net.tcp_server = tcp;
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
            // Entry failures are delivered once via the shared operation notice.
            // Retain typed error state for controller gating, not footer text.
            return None;
        }
        let id = self
            .devices_ui
            .active_tab("tcp")?
            .checked_sub(LISTENER_TAB_BASE)?;
        let row = net.tcp_server.rows.get(&id)?;
        Some(format!(
            "{} · {} · {} {}",
            row.endpoint,
            row.state_label(en),
            row.peers.len(),
            if en { "clients" } else { "个客户端" },
        ))
    }
    /// The dashboard terminal has an exact accepted-session identity. Find
    /// its existing navigation-only listener tab without selecting a peer.
    pub(crate) fn dashboard_tcp_peer_tab(&self, key: SessionKey) -> Option<u64> {
        if self.service.session_key(key.session_id) != Some(key)
            || !self
                .service
                .live_session(key)
                .is_some_and(|s| s.state == janus_services::TransportState::Open)
            || !self
                .devices_ui
                .mock
                .sessions
                .get(&key.session_id)
                .is_some_and(|s| {
                    s.hidden_tcp_peer
                        && s.epoch == key.epoch
                        && s.network.as_ref().is_some_and(|l| l.key == key)
                })
        {
            return None;
        }
        let net = self.devices_ui.network.as_ref()?;
        net.tcp_server.rows.iter().find_map(|(&id, row)| {
            let tab = listener_tab_id(id)?;
            (!row.stopped
                && !row.failed
                && row.peers.iter().any(|(peer, _)| *peer == key)
                && self.has_tcp_listener_tab(tab))
            .then_some(tab)
        })
    }

    /// Reuse the ordinary explicit peer selector, not an open/reconnect path.
    pub(crate) fn select_dashboard_tcp_peer(&mut self, key: SessionKey, tab: u64) -> bool {
        if self.dashboard_tcp_peer_tab(key) != Some(tab) {
            return false;
        }
        let Some(id) = tab.checked_sub(LISTENER_TAB_BASE) else {
            return false;
        };
        let ui = &mut self.devices_ui;
        let Some(net) = ui.network.as_mut() else {
            return false;
        };
        let mut tcp = std::mem::take(&mut net.tcp_server);
        let changed = tcp.pick_peer(id, key, &self.service, ui);
        ui.network.as_mut().expect("TCP registry owner").tcp_server = tcp;
        changed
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

    pub(crate) fn invalidate_tcp_listener_window(&mut self, tab: u64) {
        let Some(id) = tab.checked_sub(LISTENER_TAB_BASE) else {
            return;
        };
        let ui = &mut self.devices_ui;
        let Some(net) = ui.network.as_mut() else {
            return;
        };
        let mut tcp = std::mem::take(&mut net.tcp_server);
        if let Some(row) = tcp.rows.get_mut(&id) {
            row.owner_revision = row.owner_revision.wrapping_add(1);
            row.selection_revision = row.selection_revision.wrapping_add(1);
            row.stamp_peer(id, ui);
        }
        ui.network.as_mut().expect("TCP registry owner").tcp_server = tcp;
    }

    fn tcp_listener_callback_current(
        &self,
        tab: u64,
        owner_revision: u64,
        selection_revision: Option<u64>,
        window: &Window,
    ) -> bool {
        self.owns_active_tcp_listener_window(tab, window.window_handle())
            && tab
                .checked_sub(LISTENER_TAB_BASE)
                .and_then(|id| self.devices_ui.network.as_ref()?.tcp_server.rows.get(&id))
                .is_some_and(|row| {
                    !row.stopped
                        && row.owner_revision == owner_revision
                        && selection_revision.is_none_or(|rev| row.selection_revision == rev)
                })
    }

    pub(crate) fn render_tcp_listener_tab(&self, t: Tokens, cx: &mut Cx<'_>) -> Option<AnyElement> {
        let tab = self.devices_ui.active_tab("tcp")?;
        let id = tab.checked_sub(LISTENER_TAB_BASE)?;
        let row = self.devices_ui.network.as_ref()?.tcp_server.rows.get(&id)?;
        let en = self.language == Language::English;
        let owner_revision = row.owner_revision;
        let selection_revision = row.selection_revision;
        let stop = crate::ui::regular_button(Button::new(("tcp-tab-stop", id)))
            .danger()
            .disabled(row.stopped)
            .label(if en { "Stop listening" } else { "停止监听" })
            .on_click(JanusApp::window_listener(cx, move |app, _, window, cx| {
                if !app.tcp_listener_callback_current(tab, owner_revision, None, window) {
                    return;
                }
                app.close_tcp_listener_tab(tab, false);
                cx.notify();
            }));
        let title = if en { "Clients" } else { "客户端" };
        let picker = if row.peers.is_empty() {
            text(title, t.ink).into_any_element()
        } else {
            crate::pages::choice::select(
                format!("tcp-listener-peer-{id}-{owner_revision}-{selection_revision}"),
                title,
                title,
                row.selected,
                row.peers
                    .iter()
                    .map(|(key, addr)| (*key, addr.to_string()))
                    .collect(),
                move |app, key, window, cx| {
                    if !app.tcp_listener_callback_current(
                        tab,
                        owner_revision,
                        Some(selection_revision),
                        window,
                    ) {
                        return;
                    }
                    let ui = &mut app.devices_ui;
                    let Some(net) = ui.network.as_mut() else {
                        return;
                    };
                    let mut tcp = std::mem::take(&mut net.tcp_server);
                    let changed = tcp.pick_peer(id, key, &app.service, ui);
                    ui.network.as_mut().expect("TCP registry owner").tcp_server = tcp;
                    if changed {
                        cx.notify();
                    }
                },
                cx,
            )
            .into_any_element()
        };
        Some(
            col()
                .size_full()
                .min_h_0()
                .p(px(space::MD))
                .gap(px(space::MD))
                .child(
                    entry_card(t).flex_shrink_0().child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(space::SM))
                            .items_center()
                            .justify_between()
                            .child(picker)
                            .child(stop),
                    ),
                )
                .children(
                    self.render_inline_tcp_terminal(t, cx)
                        .map(|terminal| div().flex_1().min_w_0().min_h_0().child(terminal)),
                )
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
        if net.tcp_server.udp_selected() != (mode == 4) {
            net.errors.remove(&Route::Tcp);
        }
        net.tcp_server.select_mode(mode);
        let failure = if mode == 3 && !already_rfc_server {
            net.rfc_server.refresh(&self.service)
        } else {
            None
        };
        if let Some(handles) = &net.tcp_server.mode_focus {
            handles[mode].focus(w, cx);
        }
        if let Some(reason) = failure {
            notify_start_failure(
                reason,
                true,
                self.language == Language::English,
                self.ui_tokens(),
                w,
                cx,
            );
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
        let selected = if net.tcp_server.udp_selected() {
            4
        } else if net.tcp_server.rfc_server {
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
        .chain([("UDP", "UDP", IconId::Tcp)])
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
                .px(px(space::SM - space::HAIRLINE))
                .gap(px(space::SM))
                .rounded(crate::theme::glass::radius(
                    crate::ui::design::corner::LG,
                    crate::ui::design::glass::CONTROL_RADIUS,
                ))
                .border_1()
                .border_color(gpui_kit::rgba(0))
                .focus_visible(move |s| s.border_color(rgb(t.focus_ring())))
                .child(crate::ui::list_style::highlight(current).hoverable(!busy))
                .on_key_down(JanusApp::window_listener(
                    cx,
                    move |app, ev: &KeyDownEvent, w, cx| {
                        if ev.is_held || ev.keystroke.modifiers != Modifiers::default() {
                            return;
                        }
                        let to = match ev.keystroke.key.as_str() {
                            "up" => mode.saturating_sub(1),
                            "down" => (mode + 1).min(4),
                            "home" => 0,
                            "end" => 4,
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
                item = item.cursor_pointer().on_click(JanusApp::window_listener(
                    cx,
                    move |app, _, w, cx| {
                        app.select_tcp_entry_mode(mode, w, cx);
                    },
                ));
            }
            if current {
                item = item.font_weight(gpui_kit::FontWeight::SEMIBOLD);
            }
            modes = modes.child(item);
        }
        let mut body = col().min_h_0().min_w_0().flex_1();
        if net.tcp_server.udp_selected() {
            body = body.child(super::udp::form(self, t, cx));
        } else if net.tcp_server.rfc_server || net.tcp_server.rfc_client {
            body = body.child(super::rfc2217::form(self, t, net.tcp_server.rfc_server, cx));
        } else if !net.tcp_server.server {
            if !busy
                && let Some(history) = &net.history
                && !history.clients.is_empty()
            {
                let label = if en {
                    "Connection history"
                } else {
                    "连接记录"
                };
                body = body.child(crate::pages::choice::select(
                    "tcp-client-history",
                    label,
                    label,
                    None,
                    history
                        .clients
                        .iter()
                        .map(|item| (item.clone(), item.caption()))
                        .collect(),
                    super::pick_tcp_history,
                    cx,
                ));
            }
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
                    .children(
                        net.history
                            .as_ref()
                            .filter(|h| !h.listeners.is_empty())
                            .map(|h| {
                                let label = w("监听记录", "Listener history");
                                crate::pages::choice::select(
                                    "tcp-listener-history",
                                    label,
                                    label,
                                    None,
                                    h.listeners
                                        .iter()
                                        .map(|endpoint| (*endpoint, endpoint.to_string()))
                                        .collect(),
                                    |app, record: SocketAddr, win, cx| {
                                        let ui = &mut app.devices_ui;
                                        if app.route != Route::Tcp || ui.active_tab("tcp").is_some()
                                        {
                                            return;
                                        }
                                        let Some(net) = &mut ui.network else { return };
                                        if !net.tcp_server.server
                                            || !net
                                                .history
                                                .as_ref()
                                                .is_some_and(|h| h.listeners.contains(&record))
                                        {
                                            return;
                                        }
                                        let Some(d) = &net.tcp_server.draft else {
                                            return;
                                        };
                                        d.host.update(cx, |s, cx| {
                                            s.set_value(record.ip().to_string(), win, cx)
                                        });
                                        d.port.update(cx, |s, cx| {
                                            s.set_value(record.port().to_string(), win, cx)
                                        });
                                        cx.notify();
                                    },
                                    cx,
                                )
                            }),
                    )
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
                                    .min_h(px(TCP_ENTRY_BODY_MIN_HEIGHT))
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
                    && s.network
                        .as_ref()
                        .is_some_and(|link| link.key == key && !link.rtt_bridge)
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
                    "{state} · {} {}",
                    row.peers.len(),
                    if en { "clients" } else { "个客户端" },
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
            .when(true, |el| {
                crate::theme::glass::surface(el, t, crate::theme::glass::Layer::Panel)
            })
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
        .when(true, |el| {
            crate::theme::glass::surface(el, t, crate::theme::glass::Layer::Panel)
        })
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
    type Item = Row;

    fn items_count(&self, _: usize, _: &gpui_kit::App) -> usize {
        self.rows.len()
    }

    fn item_accessibility_label(
        &self,
        ix: IndexPath,
        _: &gpui_kit::App,
    ) -> Option<gpui_kit::SharedString> {
        let row = self.rows.get(ix.row)?;
        Some(format!("{} {}", row.name, row.display_detail()).into())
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
    ) -> Option<Row> {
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
            Row::new(stable_id)
                .h(px(SERVER_ROW_HEIGHT))
                .px_0()
                .py(px(space::XXS))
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
    assert_eq!(crate::operation_notice::TTL.as_secs(), 5);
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

// A successful client connect only establishes the socket handshake. On a
// nonblocking listener the peer may not yet be available to this UI poll.
#[cfg(test)]
fn exact_fixture_tcp_peers(
    peers: &[(SessionKey, SocketAddr)],
    expected: &[SocketAddr],
) -> Result<Option<Vec<SessionKey>>, &'static str> {
    use std::collections::HashSet;
    let mut keys = HashSet::new();
    let mut endpoints = HashSet::new();
    if expected.iter().collect::<HashSet<_>>().len() != expected.len() {
        return Err("duplicate expected TCP peer endpoint");
    }
    for (key, endpoint) in peers {
        if !expected.contains(endpoint) {
            return Err("unexpected accepted TCP peer endpoint");
        }
        if !keys.insert(*key) || !endpoints.insert(*endpoint) {
            return Err("duplicate accepted TCP peer identity");
        }
    }
    Ok(expected
        .iter()
        .map(|endpoint| {
            peers
                .iter()
                .find(|(_, peer)| peer == endpoint)
                .map(|(key, _)| *key)
        })
        .collect())
}

#[cfg(test)]
fn wait_projected_tcp_peers(
    servers: &mut ServerUi,
    service: &mut janus_services::AppService,
    ui: &mut DeviceWorkspace,
    prefs: &crate::pages::settings::Values,
    listener: u64,
    expected: &[SocketAddr],
) -> Vec<SessionKey> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        servers.poll_listeners(service, ui, prefs);
        let row = &servers.rows[&listener];
        assert!(
            !row.stopped && !row.failed,
            "listener {listener} stopped before projection"
        );
        let matched = exact_fixture_tcp_peers(&row.peers, expected).unwrap_or_else(|error| {
            panic!(
                "listener {listener}: {error}; observed {:?}, expected {expected:?}",
                row.peers
            )
        });
        if let Some(keys) = matched {
            for key in &keys {
                assert!(
                    service
                        .live_session(*key)
                        .is_some_and(|live| live.state == janus_services::TransportState::Open),
                    "accepted peer {key:?} is not open"
                );
                assert!(
                    ui.mock
                        .sessions
                        .get(&key.session_id)
                        .is_some_and(|peer| peer.epoch == key.epoch && peer.hidden_tcp_peer),
                    "accepted peer {key:?} was not projected exactly once"
                );
            }
            return keys;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "listener {listener}: timed out waiting for exact accepted peers {expected:?}; observed {:?}",
            row.peers
        );
        std::thread::yield_now();
    }
}

#[test]
fn exact_tcp_fixture_peer_match_waits_for_missing_and_rejects_duplicates() {
    let a = "127.0.0.1:10001".parse().unwrap();
    let b = "127.0.0.1:10002".parse().unwrap();
    let c = "127.0.0.1:10003".parse().unwrap();
    let ka = SessionKey {
        session_id: 1,
        epoch: 1,
    };
    let kb = SessionKey {
        session_id: 2,
        epoch: 1,
    };
    assert_eq!(exact_fixture_tcp_peers(&[], &[a, b]), Ok(None));
    assert_eq!(exact_fixture_tcp_peers(&[(ka, a)], &[a, b]), Ok(None));
    assert_eq!(
        exact_fixture_tcp_peers(&[(kb, b), (ka, a)], &[a, b]),
        Ok(Some(vec![ka, kb]))
    );
    assert!(exact_fixture_tcp_peers(&[(ka, a), (kb, c)], &[a, b]).is_err());
    assert!(exact_fixture_tcp_peers(&[(ka, a), (kb, a)], &[a, b]).is_err());
    assert!(exact_fixture_tcp_peers(&[(ka, a), (ka, b)], &[a, b]).is_err());
}

#[cfg(all(test, feature = "fixture-driver", debug_assertions))]
#[gpui_kit::test]
fn dashboard_jump_selects_exact_accepted_peer_without_opening_any_session(
    cx: &mut gpui_kit::TestAppContext,
) {
    use janus_services::AppService;
    use std::net::TcpStream;
    cx.update(|cx| gpui_kit::init(cx));
    let (app, view) = cx.add_window_view(|win, cx| {
        JanusApp::new(
            win,
            cx,
            AppService::new(),
            crate::pages::settings::Preferences::fixture(),
        )
    });
    view.update(|_, cx| {
        app.update(cx, |app, _| {
            let prefs = crate::pages::settings::Values::default();
            let mut server = ServerUi::default();
            let listener = app
                .service
                .start_tcp_listener("127.0.0.1:0".parse().unwrap())
                .unwrap();
            let (id, endpoint) = (listener.id, listener.endpoint);
            let tab = server.add_listener(listener, &mut app.devices_ui).unwrap();
            let a = TcpStream::connect(endpoint).unwrap();
            let b = TcpStream::connect(endpoint).unwrap();
            let endpoints = [a.local_addr().unwrap(), b.local_addr().unwrap()];
            let peers = wait_projected_tcp_peers(
                &mut server,
                &mut app.service,
                &mut app.devices_ui,
                &prefs,
                id,
                &endpoints,
            );
            let [first, second] = peers.as_slice() else {
                panic!("two exact accepted peers")
            };
            app.devices_ui.network = Some(Network {
                tcp_server: server,
                ..Network::default()
            });
            assert_eq!(app.dashboard_tcp_peer_tab(*first), Some(tab));
            assert_eq!(app.dashboard_tcp_peer_tab(*second), Some(tab));
            assert_eq!(app.devices_ui.active_terminal_id("tcp"), None);
            assert!(app.select_dashboard_tcp_peer(*first, tab));
            assert_eq!(
                app.devices_ui.active_terminal_id("tcp"),
                Some(first.session_id)
            );
            assert!(app.select_dashboard_tcp_peer(*second, tab));
            assert_eq!(
                app.devices_ui.active_terminal_id("tcp"),
                Some(second.session_id)
            );
            assert!(!app.select_dashboard_tcp_peer(*first, tab + 1));
            let stale = SessionKey {
                epoch: first.epoch.wrapping_add(1),
                ..*first
            };
            assert_eq!(app.dashboard_tcp_peer_tab(stale), None);
            assert!(!app.select_dashboard_tcp_peer(stale, tab));
            assert_eq!(
                app.devices_ui.active_terminal_id("tcp"),
                Some(second.session_id)
            );
            assert_eq!(app.devices_ui.tabs("tcp", Language::English).len(), 1);
            assert_eq!(app.devices_ui.mcp_tcp_sessions().len(), 2);
            for key in [*first, *second] {
                assert_eq!(app.service.session_key(key.session_id), Some(key));
                assert_eq!(app.service.live_session(key).unwrap().tx_bytes, 0);
            }
            app.service.disconnect(first.session_id).unwrap();
            assert_eq!(app.dashboard_tcp_peer_tab(*first), None);
            assert!(!app.select_dashboard_tcp_peer(*first, tab));
            assert_eq!(
                app.devices_ui.active_terminal_id("tcp"),
                Some(second.session_id)
            );
        })
    });
}
#[test]
fn raw_tcp_uses_one_server_tab_and_selects_the_exact_peer_inline() {
    use janus_services::{AppService, ServiceMode};
    use std::{
        net::{TcpListener, TcpStream},
        time::Duration,
    };

    let mut service = AppService::with_mode(ServiceMode::Hardware);
    let mut ui = DeviceWorkspace::default();
    let mut servers = ServerUi::default();
    let mut prefs = crate::pages::settings::Values::default();
    prefs.device_sidebar_expanded = true;
    prefs.terminal_encoding = TerminalEncoding::Gbk;
    prefs.ending = 1; // The independent legacy UART CRLF is not a TCP setting.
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
    let expected = inbound.local_addr().unwrap();
    let matched =
        wait_projected_tcp_peers(&mut servers, &mut service, &mut ui, &prefs, id, &[expected]);
    let [peer] = matched.as_slice() else {
        panic!("one exact inbound peer")
    };
    let peer = *peer;
    assert_eq!(servers.rows[&id].peers, vec![(peer, expected)]);
    let accepted = &ui.mock.sessions[&peer.session_id];
    assert!(!ui.fields.contains_key(&peer.session_id));
    assert!(accepted.initial_sidebar_open);
    assert_eq!(
        accepted.validated_payload(peer.epoch, "中").unwrap(),
        b"\xd6\xd0\n"
    );
    // Another applied settings snapshot affects only newly accepted peers,
    // not an existing hidden peer whose GPUI fields have not been created.
    prefs.device_sidebar_expanded = false;
    prefs.terminal_encoding = TerminalEncoding::Utf8;
    assert!(!servers.poll_listeners(&mut service, &mut ui, &prefs));
    assert!(ui.mock.sessions[&peer.session_id].initial_sidebar_open);
    assert_eq!(
        ui.mock.sessions[&peer.session_id].effective_encoding(),
        TerminalEncoding::Gbk
    );
    for mode in [0, 2, 3, 4, 1] {
        servers.select_mode(mode);
        assert_eq!(servers.rows[&id].endpoint, addr);
        assert_eq!(servers.rows[&id].peers.len(), 1);
        assert_eq!(ui.tabs("tcp", Language::English).len(), 2);
        assert_eq!(ui.active_tab("tcp"), Some(tab));
    }
    assert!(!servers.pick_peer(id + 1, peer, &service, &mut ui));
    assert!(!servers.pick_peer(
        id,
        SessionKey {
            epoch: peer.epoch + 1,
            ..peer
        },
        &service,
        &mut ui
    ));
    assert_eq!(ui.tabs("tcp", Language::English).len(), 2);
    assert!(servers.pick_peer(id, peer, &service, &mut ui));
    assert!(servers.pick_peer(id, peer, &service, &mut ui));
    assert_eq!(ui.tabs("tcp", Language::English).len(), 2);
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
    let expected = second_peer.local_addr().unwrap();
    let matched = wait_projected_tcp_peers(
        &mut servers,
        &mut service,
        &mut ui,
        &prefs,
        second_id,
        &[expected],
    );
    let [fresh] = matched.as_slice() else {
        panic!("one exact second-listener peer")
    };
    assert_eq!(servers.rows[&second_id].peers, vec![(*fresh, expected)]);
    let fresh = &ui.mock.sessions[&fresh.session_id];
    assert!(!fresh.initial_sidebar_open);
    assert_eq!(fresh.effective_encoding(), TerminalEncoding::Utf8);
    assert!(!servers.rows[&second_id].stopped);
    assert!(
        service
            .live_session(key)
            .is_some_and(|state| state.state == janus_services::TransportState::Open)
    );
    assert_eq!(ui.tabs("tcp", Language::English).len(), 3);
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

#[test]
fn inline_tcp_selection_routes_real_loopback_both_ways_and_rejects_stale_targets() {
    use janus_services::{AppEvent, AppEventKind, AppService, EventFilter};
    use std::{
        io::{Read, Write},
        net::{Shutdown, TcpStream},
        time::Duration,
    };

    let mut service = AppService::new();
    let events = service.subscribe(EventFilter::all().event_kind(AppEventKind::Transport));
    let prefs = crate::pages::settings::Values::default();
    let mut ui = DeviceWorkspace::default();
    let mut server = ServerUi::default();
    let listener = service
        .start_tcp_listener("127.0.0.1:0".parse().unwrap())
        .unwrap();
    let id = listener.id;
    let address = listener.endpoint;
    let tab = server.add_listener(listener, &mut ui).unwrap();
    let mut a = TcpStream::connect(address).unwrap();
    let mut b = TcpStream::connect(address).unwrap();
    let expected = [a.local_addr().unwrap(), b.local_addr().unwrap()];
    let matched =
        wait_projected_tcp_peers(&mut server, &mut service, &mut ui, &prefs, id, &expected);
    let [a_key, b_key] = matched.as_slice() else {
        panic!("two exact inline peers")
    };
    let (a_key, b_key) = (*a_key, *b_key);
    assert_ne!(a_key, b_key);
    ui.network = Some(Network {
        tcp_server: server,
        ..Network::default()
    });
    let candidates = ui.mcp_tcp_sessions();
    assert_eq!(candidates.len(), 2);
    for (key, stream) in [(a_key, &a), (b_key, &b)] {
        assert!(candidates.contains(&(
            key,
            format!("TCP {address} / {}", stream.local_addr().unwrap())
        )));
    }
    let select = |ui: &mut DeviceWorkspace, service: &AppService, key| {
        let mut tcp = std::mem::take(&mut ui.network.as_mut().unwrap().tcp_server);
        let applied = tcp.pick_peer(id, key, service, ui);
        ui.network.as_mut().unwrap().tcp_server = tcp;
        applied
    };
    let selected = |ui: &DeviceWorkspace| {
        ui.active_terminal_id("tcp")
            .and_then(|id| ui.mock.sessions.get(&id))
            .and_then(|peer| peer.network.as_ref().map(Link::session_key))
    };
    // A new connection isn't consent to send even when there is a live peer.
    assert_eq!(selected(&ui), None);
    assert_eq!(ui.tabs("tcp", Language::English).len(), 1);
    assert!(select(&mut ui, &service, a_key));
    assert_eq!(selected(&ui), Some(a_key));
    assert_eq!(ui.active_tab("tcp"), Some(tab));
    let selection_a = ui.tcp_peer_window_owner(a_key.session_id).unwrap();
    let render_stamp = |ui: &DeviceWorkspace| {
        ui.mock.sessions[&a_key.session_id]
            .network
            .as_ref()
            .unwrap()
            .inline_selection
    };
    assert_eq!(render_stamp(&ui), Some(selection_a));
    assert_eq!(selection_a.0, tab);

    a.write_all(b"RX from A").unwrap();
    b.write_all(b"RX from B").unwrap();
    service
        .send_request(selected(&ui).unwrap(), SendRequest::bytes(b"A".to_vec()))
        .unwrap();
    let mut byte = [0_u8];
    a.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    a.read_exact(&mut byte).unwrap();
    assert_eq!(&byte, b"A");
    b.set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    assert!(matches!(
        b.read(&mut byte).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
    ));

    let deadline = Instant::now() + Duration::from_secs(2);
    while [a_key, b_key]
        .iter()
        .any(|key| ui.mock.sessions[&key.session_id].rx < 9)
    {
        assert!(Instant::now() < deadline, "loopback receive timed out");
        service.pump();
        for event in events.try_iter() {
            if let AppEvent::Transport { session, event, .. } = event {
                ui.observe_network(session, event);
            }
        }
        std::thread::yield_now();
    }
    let rx_bytes = |key: SessionKey| {
        ui.mock.sessions[&key.session_id]
            .lines
            .iter()
            .filter(|line| !line.tx)
            .flat_map(|line| line.data.iter().copied())
            .collect::<Vec<_>>()
    };
    assert_eq!(rx_bytes(a_key), b"RX from A");
    assert_eq!(rx_bytes(b_key), b"RX from B");

    assert!(select(&mut ui, &service, b_key));
    assert_eq!(selected(&ui), Some(b_key));
    assert_eq!(ui.tcp_peer_window_owner(a_key.session_id), None);
    assert_eq!(render_stamp(&ui), None);
    assert!(!select(
        &mut ui,
        &service,
        SessionKey {
            epoch: a_key.epoch + 1,
            ..a_key
        }
    ));
    assert_eq!(selected(&ui), Some(b_key));
    service
        .send_request(selected(&ui).unwrap(), SendRequest::bytes(b"B".to_vec()))
        .unwrap();
    b.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    b.read_exact(&mut byte).unwrap();
    assert_eq!(&byte, b"B");
    assert!(select(&mut ui, &service, a_key));
    assert_ne!(
        ui.tcp_peer_window_owner(a_key.session_id).unwrap(),
        selection_a,
        "a queued callback from previous selection is stale"
    );
    assert_eq!(
        render_stamp(&ui),
        ui.tcp_peer_window_owner(a_key.session_id)
    );
    assert_ne!(render_stamp(&ui), Some(selection_a));

    a.shutdown(Shutdown::Both).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while selected(&ui).is_some() {
        assert!(
            Instant::now() < deadline,
            "closed peer selection not cleared"
        );
        service.pump();
        let mut tcp = std::mem::take(&mut ui.network.as_mut().unwrap().tcp_server);
        tcp.poll_listeners(&mut service, &mut ui, &prefs);
        ui.network.as_mut().unwrap().tcp_server = tcp;
        std::thread::yield_now();
    }
    assert_eq!(ui.active_tab("tcp"), Some(tab));
    assert_eq!(ui.tabs("tcp", Language::English).len(), 1);
    assert!(
        service
            .live_session(b_key)
            .is_some_and(|s| s.state == janus_services::TransportState::Open)
    );
    assert!(!select(&mut ui, &service, a_key));
    assert!(!ui.mcp_tcp_sessions().iter().any(|(key, _)| *key == a_key));
    assert!(ui.mcp_tcp_sessions().iter().any(|(key, _)| *key == b_key));
    service.stop_tcp_listener(id).unwrap();
}

/// Actual UDP sockets and production connect/send/receive UI, rendered in an
/// isolated GPUI window. The test never uses the installed app's history.
#[cfg(all(test, feature = "fixture-driver"))]
#[test]
fn udp_same_tcp_workspace_binds_renders_and_sends_real_datagrams() {
    // Full debug workspace construction and rendering exceeds libtest's
    // default stack on Windows and Linux. Scope a finite stack to this exact
    // fixture; leave the production renderer and the CI test environment alone.
    std::thread::Builder::new()
        .name("udp-workspace-gpui-fixture".into())
        .stack_size(8 * 1024 * 1024)
        .spawn(|| {
            // Match the pinned GPUI sync test macro, including its entity leak
            // check, task draining, application quit and scheduler teardown.
            gpui_kit::run_test(
                1,
                &[],
                0,
                &mut |dispatcher, _seed| {
                    let mut cx = gpui_kit::TestAppContext::build(
                        dispatcher.clone(),
                        Some("udp_same_tcp_workspace_binds_renders_and_sends_real_datagrams"),
                    );
                    let _entity_refcounts = cx.app.borrow().ref_counts_drop_handle();
                    udp_workspace_fixture(&mut cx);
                    cx.run_until_parked();
                    cx.update(|cx| {
                        cx.background_executor().forbid_parking();
                        cx.quit();
                    });
                    cx.run_until_parked();
                    drop(cx);
                    dispatcher.drain_tasks();
                    drop(dispatcher);
                },
                None,
            );
        })
        .expect("start UDP workspace fixture")
        .join()
        .unwrap();
}

#[cfg(all(test, feature = "fixture-driver"))]
fn udp_workspace_fixture(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::{Entity, IntoElement, ParentElement, Render, Styled, VisualTestContext};
    use std::{
        net::UdpSocket,
        time::{Duration, Instant},
    };

    struct Probe {
        owner: Entity<JanusApp>,
    }
    impl Render for Probe {
        fn render(&mut self, _: &mut Window, cx: &mut gpui_kit::Context<Self>) -> impl IntoElement {
            let view = self.owner.update(cx, |app, cx| {
                app.with_page_context(|context| app.render_device_workspace(context.tokens, cx))
            });
            div().size_full().child(view)
        }
    }
    let peer_a = UdpSocket::bind("127.0.0.1:0").unwrap();
    let peer_b = UdpSocket::bind("127.0.0.1:0").unwrap();
    peer_a
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let a = peer_a.local_addr().unwrap();
    let b = peer_b.local_addr().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    cx.update(|cx| gpui_kit::init(cx));
    let (probe, visual) = cx.add_window_view(|w, cx| {
        let owner = cx.new(|cx| {
            JanusApp::new(
                w,
                cx,
                janus_services::AppService::with_mode(janus_services::ServiceMode::Mock),
                crate::pages::settings::Preferences::fixture(),
            )
        });
        Probe { owner }
    });
    let owner = visual.update(|_, cx| probe.read(cx).owner.clone());
    let draw = |visual: &mut VisualTestContext| {
        visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
            assert!(!window.painted_quads().is_empty());
        });
    };
    visual.update(|w, cx| {
        owner.update(cx, |app, cx| {
            // Replace only this fixture's initially isolated mock service.
            app.service = janus_services::AppService::new();
            app.events = app.service.subscribe(janus_services::EventFilter::all());
            let (writer, _results) = history::Writer::new(scratch.path().to_owned()).unwrap();
            app.devices_ui.network = Some(Network {
                history: Some(history::History::default()),
                history_writer: Some(writer),
                ..Default::default()
            });
            app.goto(Route::Tcp);
            app.sync_network(w, cx);
            app.select_tcp_entry_mode(4, w, cx);
            let net = app.devices_ui.network.as_mut().unwrap();
            assert!(net.tcp_server.udp_selected());
            net.udp.as_mut().unwrap().select(
                history::Udp {
                    bind: "127.0.0.1:0".parse().unwrap(),
                    peer: Some(a),
                    fixed: false,
                },
                w,
                cx,
            );
        });
    });
    draw(visual); // The form is on the existing TCP page.
    // The real service replaces the mock service after constructing JanusApp.
    // Its original GUI pump is therefore not observing this new service's
    // wake receiver. Keep an independent reliable observer for this fixture.
    let (ready, observed) = visual.update(|_, cx| {
        owner.update(cx, |app, cx| {
            let ready = app.service.wakeups();
            let observed = app.service.subscribe(
                janus_services::EventFilter::all()
                    .event_kind(janus_services::AppEventKind::Transport),
            );
            app.connect_network(Route::Tcp, false, cx);
            (ready, observed)
        })
    });
    let until = Instant::now() + Duration::from_secs(3);
    let (key, bind) = loop {
        visual.run_until_parked();
        let opened = visual.update(|_, cx| {
            let app = owner.read(cx);
            let id = app.devices_ui.active_tab("tcp")?;
            let s = app.devices_ui.mock.sessions.get(&id)?;
            let link = s.network.as_ref()?;
            Some((link.key, link.udp?.bind))
        });
        if let Some(v) = opened {
            break v;
        }
        assert!(
            Instant::now() < until,
            "production UDP bind did not open a TCP workspace tab"
        );
        std::thread::yield_now();
    };
    assert_ne!(bind.port(), 0);
    // First dispatch the exact current session's startup prefix. A shared
    // coalesced wake is permission to check the raw queue, not proof of RX.
    visual.update(|_, cx| {
        owner.update(cx, |app, _| {
            app.service.dispatch_ready();
            app.drain_event_slice(Instant::now(), Instant::now());
            assert_eq!(
                app.service
                    .live_session(key)
                    .expect("exact UDP epoch")
                    .state,
                janus_services::TransportState::Open,
            );
            assert_eq!(app.service.fixture_queued_l0_events(key), Some(0));
        });
    });
    let startup: Vec<_> = observed.try_iter().collect();
    assert!(
        startup.iter().any(|event| matches!(
            event, janus_services::AppEvent::Transport {
                session, event: janus_services::TransportEvent::Opened, ..
            } if *session == key
        )),
        "no observed Opened event for exact UDP session"
    );
    assert!(
        !startup.iter().any(|event| matches!(
            event,
            janus_services::AppEvent::Transport {
                event: janus_services::TransportEvent::Data { .. },
                ..
            }
        )),
        "unexpected UDP traffic before the fixture sent any datagrams"
    );
    while ready.try_recv().is_ok() {}
    let wait_raw = |visual: &mut VisualTestContext, expected: usize| {
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            let (queued, state) = visual.update(|_, cx| {
                let app = owner.read(cx);
                (
                    app.service.fixture_queued_l0_events(key),
                    app.service.live_session(key).map(|live| live.state),
                )
            });
            assert_eq!(
                state,
                Some(janus_services::TransportState::Open),
                "exact UDP session ended before raw event admission"
            );
            let queued = queued.expect("exact UDP epoch disappeared");
            assert!(
                queued <= expected,
                "unexpected extra raw L0 events: {queued}/{expected}"
            );
            if queued == expected {
                break;
            }
            ready.recv_deadline(until).unwrap_or_else(|error| {
                panic!(
                    "UDP raw event admission: queued {queued}/{expected}, state {state:?}: {error}"
                )
            });
        }
    };
    let dispatch_raw = |visual: &mut VisualTestContext| {
        visual.update(|_, cx| {
            owner.update(cx, |app, _| app.service.dispatch_ready());
        });
        observed
            .try_iter()
            .map(|event| match event {
                janus_services::AppEvent::Transport {
                    session,
                    event: janus_services::TransportEvent::Data { packet, .. },
                    ..
                } => {
                    assert_eq!(session, key, "wrong UDP epoch");
                    assert_eq!(packet.boundary, janus_services::Boundary::Datagram);
                    (packet.direction, packet.route, packet.payload.to_vec())
                }
                other => panic!("unexpected raw UDP service event: {other:?}"),
            })
            .collect::<Vec<_>>()
    };
    // Both real datagrams are still sent once, back-to-back, from different
    // sources. Do not mistake byte counts for empty datagram admission.
    assert_eq!(peer_a.send_to(&[0, 255], bind).unwrap(), 2);
    assert_eq!(peer_b.send_to(&[], bind).unwrap(), 0);
    wait_raw(visual, 2);
    let raw = dispatch_raw(visual);
    assert_eq!(raw.len(), 2, "exactly two real UDP receive events");
    assert!(raw.contains(&(
        janus_services::Direction::Rx,
        janus_services::Route::UdpPeer(a),
        vec![0, 255]
    )));
    assert!(raw.contains(&(
        janus_services::Direction::Rx,
        janus_services::Route::UdpPeer(b),
        Vec::new()
    )));
    let until = Instant::now() + Duration::from_secs(3);
    // Now test the GUI FIFO projection alone; raw transport delivery has
    // already been independently proved. Each slice admits at least one
    // pending event, even under load, so do not busy-wait on OS transport.
    loop {
        let (messages, bytes, online, epoch) = visual.update(|_, cx| {
            owner.update(cx, |app, _cx| {
                app.drain_event_slice(Instant::now(), Instant::now());
                let s = &app.devices_ui.mock.sessions[&key.session_id];
                (s.rx_messages, s.rx, s.online, s.epoch)
            })
        });
        assert!(
            online && epoch == key.epoch && messages <= 2,
            "unexpected UDP GUI projection: messages={messages} bytes={bytes} online={online} epoch={epoch}"
        );
        if messages == 2 {
            break;
        }
        assert!(
            Instant::now() < until,
            "two raw UDP events were delivered but GUI only projected {messages} messages/{bytes} bytes"
        );
    }
    visual.update(|w, cx| {
        owner.update(cx, |app, _cx| {
            let s = &app.devices_ui.mock.sessions[&key.session_id];
            assert_eq!(s.kind, "udp");
            assert_eq!((s.rx_messages, s.rx), (2, 2));
            assert!(
                s.lines
                    .iter()
                    .any(|l| l.route == a.to_string() && l.data == vec![0, 255])
            );
            assert!(
                s.lines
                    .iter()
                    .any(|l| l.route == b.to_string() && l.data.is_empty())
            );
            assert_eq!(s.network.as_ref().unwrap().udp_peer(), Some(a));
            app.send_empty_udp(key.session_id, key.epoch, w);
        });
    });
    let mut one = [0u8; 1];
    assert_eq!(peer_a.recv_from(&mut one).unwrap(), (0, bind));
    // Socket receipt proves the peer got the empty TX, but its terminal
    // completion still belongs to the exact live queue and UI FIFO.
    wait_raw(visual, 1);
    let raw = dispatch_raw(visual);
    assert_eq!(
        raw,
        vec![(
            janus_services::Direction::Tx,
            janus_services::Route::UdpPeer(a),
            Vec::new()
        )]
    );
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        let packets = visual.update(|_, cx| {
            owner.update(cx, |app, _| {
                app.drain_event_slice(Instant::now(), Instant::now());
                app.devices_ui.mock.sessions[&key.session_id].tx_packets
            })
        });
        assert!(packets <= 1, "extra UDP TX projection: {packets}");
        if packets == 1 {
            break;
        }
        assert!(
            Instant::now() < until,
            "exact empty UDP TX completed but GUI did not display it"
        );
    }
    for language in [Language::English, Language::SimplifiedChinese] {
        visual.update(|w, cx| {
            owner.update(cx, |app, cx| {
                app.language = language;
                app.sync_network(w, cx);
                assert_eq!(app.devices_ui.active_tab("tcp"), Some(key.session_id));
            });
        });
        draw(visual);
    }
    visual.update(|_, cx| {
        owner.update(cx, |app, _| {
            app.service.request_disconnect(key).unwrap();
            // Joining just this scratch history writer proves nothing wrote into
            // the real profile path, and lets the temporary directory clean up.
            app.devices_ui
                .network
                .as_mut()
                .unwrap()
                .history_writer
                .take();
        });
    });
    assert_eq!(history::History::load(scratch.path()).unwrap().udp.len(), 1);
}
