//! Native transport workspace. Every callback captures its own session identity.
use super::device_mock::{Mock, Panel, Session, matches_query, should_send, targets};
use super::presentation::{fixture_clock, tr};
use super::profiles::{OptionKey, Profile};
use super::recording::Phase;
use crate::components::app_icon::{Icon, IconId};
use crate::ui::design::{control, space};
use crate::{JanusApp, ui::Tokens};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AnyElement, AppContext, Context, Div, Entity, FocusHandle, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, StatefulInteractiveElement, Styled, Window,
    base::input::{InputEvent, InputState, TextareaState},
    component::{
        Disableable, Sizable,
        button::{Button, ButtonCustomVariant, ButtonVariant, ButtonVariants},
        checkbox::Checkbox,
        input::{Input, Textarea},
    },
    div, px, rgb,
};
use janus_services::{Language, ThemeMode};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

fn clean_hex_draft(input: &Entity<TextareaState>, window: &mut Window, cx: &mut Cx<'_>) {
    let state = input.read(cx);
    if !state.is_composing()
        && let Some((text, ranges)) =
            crate::pages::terminal::filtered_hex(&state.value(), state.selections())
    {
        input.update(cx, |state, cx| {
            state.set_value(text, window, cx);
            state.set_selections(ranges, cx);
        });
    }
}

#[path = "capture.rs"]
mod capture;
#[path = "export.rs"]
mod export;
#[path = "hardware.rs"]
mod hardware;
#[path = "log_filter.rs"]
pub(crate) mod log_filter;
#[path = "log_filter_ui.rs"]
mod log_filter_ui;
#[path = "mcp_ble.rs"]
mod mcp_ble;
#[path = "../../live_network.rs"]
pub(super) mod network;
#[allow(unused_imports)]
pub(crate) use mcp_ble::McpBleCandidate;
#[path = "profile_form.rs"]
mod profile_form;
#[path = "../tools/automation/quick_panel.rs"]
mod quick_panel;
#[path = "repeat.rs"]
mod repeat;
#[path = "scenes.rs"]
mod scenes;
#[path = "session_params.rs"]
mod session_params;
#[path = "session_sidebar.rs"]
mod session_sidebar;
#[path = "terminal_encoding.rs"]
mod terminal_encoding;
pub(crate) use terminal_encoding::TerminalEncoding;
#[path = "terminal_ime.rs"]
mod terminal_ime;
#[path = "terminal_screen.rs"]
pub(super) mod terminal_screen;
#[path = "terminal_toolbar.rs"]
mod terminal_toolbar;
#[path = "uart_picker.rs"]
mod uart_picker;
// Geometry specific to this workspace, in logical pixels. Shared control
// heights and spacing come from ui::design, including nested menus and popovers.
use crate::ui::grid::{Columns, Grid};
const DISCOVERY_MIN_WIDTH: f32 = 332.;
const PARAMETERS_MIN_WIDTH: f32 = 342.;
const PORT_MIN_WIDTH: f32 = 96.;
const STATUS_COLUMN_WIDTH: f32 = 70.;
const DIALOG_MAX_WIDTH: f32 = 610.;
const GATT_DIALOG_MAX_WIDTH: f32 = 490.;
const PARAMETER_DIALOG_MAX_WIDTH: f32 = 590.;
const SUBSCRIPTION_FILTER_WIDTH: f32 = 190.;
const SUBSCRIPTION_NAME_WIDTH: [f32; 2] = [152., 116.];
const SUBSCRIPTION_QOS_WIDTH: f32 = 62.;
const SUBSCRIPTION_STATE_WIDTH: f32 = 98.;
const SUBSCRIPTION_RESULTS_HEIGHT: f32 = 2. * (control::TERMINAL + space::SM);
const ROUTE_SELECT_WIDTH: f32 = 180.;
const MODE_SELECT_WIDTH: f32 = 118.;
const EOL_SELECT_WIDTH: f32 = 86.;
const DRAFT_MIN_WIDTH: f32 = 126.;
const DRAFT_CHROME: f32 = 2. * (space::XXS + space::HAIRLINE);
const TERMINAL_LINE_MIN: f32 = control::TERMINAL - DRAFT_CHROME;
const LOG_EXTRA_INSET: f32 = 26.;
const LOG_REFLOW_MIN: f32 = 40.;

struct Editor {
    defaults: Option<Profile>,
    opts: Profile,
    values: Vec<(&'static str, Entity<InputState>)>,
}
impl Editor {
    fn new(k: &str, target: usize, p: Profile, w: &mut Window, cx: &mut Cx<'_>) -> Self {
        let mut fields = vec![];
        let mut push = |title: &'static str, v: &String| {
            fields.push((
                title,
                cx.new(|cx| InputState::new(w, cx).default_value(v.clone())),
            ));
        };
        match (k, target) {
            ("uart", _) | ("ble", 3) => push("波特率", &p.baud),
            ("ble", _) => push("超时 (s)", &p.seconds),
            ("tcp", _) => {
                push(
                    if target == 1 {
                        "绑定地址"
                    } else {
                        "主机"
                    },
                    &p.host,
                );
                push("端口", &p.port);
                push("超时 (s)", &p.seconds)
            }
            _ => {
                push("代理", &p.host);
                push("端口", &p.port);
                push("客户端 ID", &p.client);
                push("心跳 (s)", &p.seconds)
            }
        }
        Self {
            defaults: None,
            opts: p,
            values: fields,
        }
    }
    fn parameter_rows(
        &self,
        mut details: Div,
        grid: Grid,
        rows: &[usize],
        busy: bool,
        en: bool,
        t: &Tokens,
    ) -> Div {
        let mut remaining = self.values.iter();
        for &count in rows {
            let endpoint = count == 2
                && remaining
                    .as_slice()
                    .get(1)
                    .is_some_and(|(label, _)| *label == "端口");
            let port = endpoint_width(grid);
            let row = remaining.by_ref().take(count);
            let mut fields = div().flex().w_full().gap(px(grid.gutter())).flex_shrink_0();
            if endpoint && port.is_none() {
                fields = fields.flex_col();
            }
            for (column, (label, e)) in row.enumerate() {
                let caption = tr(en, label);
                let mut field = col().min_w_0().flex_1().gap(px(space::INSET));
                if endpoint {
                    match port {
                        Some(width) if column == 1 => field = field.flex_none().w(px(width)),
                        None => field = field.flex_none().w_full(),
                        _ => {}
                    }
                }
                fields = fields.child(
                    field.child(text(caption, t.ink_muted)).child(
                        profile_form::parameter_input(e)
                            .aria_label(caption)
                            .disabled(busy),
                    ),
                );
            }
            details = details.child(fields);
        }

        details
    }

    fn snapshot(&self, cx: &Cx<'_>) -> Profile {
        let mut p = self.opts.clone();
        for (label, input) in &self.values {
            let value = input.read(cx).value().to_string();
            match *label {
                "CA" => (),
                "波特率" => p.baud = value,
                "端口" => p.port = value,
                "客户端 ID" => p.client = value,
                "心跳 (s)" | "超时 (s)" => p.seconds = value,
                _ => p.host = value,
            }
        }
        p
    }
}

#[derive(Default)]
struct LogTools {
    uart_lines: session_params::UartLines,
    serial_pending: Option<(
        janus_services::SessionKey,
        janus_services::RequestId,
        Profile,
        janus_services::ConnectParams,
    )>,
    export: export::State,
    editing: Option<usize>,
    advanced: bool,
    ack_pending: Option<u64>,
    ack_done: Option<u64>,
    read_battery: bool,
    command: bool,
    indicate: bool,
    history: bool,
    snapshot: Option<(usize, String)>,
}
struct Fields {
    tcp_next: Option<Editor>,
    sidebar: session_sidebar::Sidebar,
    capture: Option<capture::Capture>,
    repeat_open: bool,
    interval: Entity<InputState>,
    repeat: Option<repeat::Run>,
    log: live_log::LiveLog,
    tools: LogTools,
    log_filter: log_filter_ui::State,
    modal_focus: FocusHandle,
    screen_focus: FocusHandle,
    input_mode_revision: u64,
    applied_serial: Option<janus_services::ConnectParams>,
    draft: Entity<TextareaState>,
    composer_limit: std::rc::Rc<std::cell::Cell<usize>>,
    filter: Entity<InputState>,

    config: Entity<InputState>,
    folder: Entity<InputState>,
}
/// Applied defaults are captured once when a session is created. Lazy field
/// creation, detaching, and rendering must never consult the current settings.
#[derive(Clone, Copy)]
struct TerminalStartup {
    sidebar_open: bool,
    scroll: bool,
    wrap: bool,
    stamp: bool,
    rx_only: bool,
    legacy_hex: bool,
    receive_format: crate::pages::settings::TerminalFormat,
    send_format: crate::pages::settings::TerminalFormat,
    encoding: TerminalEncoding,
    ansi: bool,
    uart_ending: usize,
    lines: u32,
    mib: u32,
}

impl From<&crate::pages::settings::Values> for TerminalStartup {
    fn from(prefs: &crate::pages::settings::Values) -> Self {
        Self {
            sidebar_open: prefs.device_sidebar_expanded,
            scroll: prefs.scroll,
            wrap: prefs.wrap,
            stamp: prefs.timestamp,
            rx_only: prefs.rx_only,
            legacy_hex: prefs.hex,
            receive_format: prefs.receive_format,
            send_format: prefs.send_format,
            encoding: prefs.terminal_encoding,
            ansi: prefs.ansi_colors,
            uart_ending: prefs.session_ending(),
            lines: prefs.lines,
            mib: prefs.mib,
        }
    }
}

impl TerminalStartup {
    fn apply(self, session: &mut Session) {
        session.scroll = self.scroll;
        session.wrap = self.wrap;
        session.stamp = self.stamp;
        session.rx_only = self.rx_only;
        session.max_lines = self.lines.max(1) as usize;
        session.max_bytes = (self.mib.max(1) as usize).saturating_mul(1024 * 1024);
        session.display_hex = self.legacy_hex;
        // MQTTX has independent message format, topic panel and publishing UI.
        if session.hardware && session.kind == "mqtt" {
            return;
        }
        let native_ble = session.hardware && session.kind == "ble";
        session.initial_sidebar_open =
            self.sidebar_open && session_sidebar::supported(session.kind);
        session.display_hex = self.receive_format.select(self.legacy_hex || native_ble);
        session.send_hex = self.send_format.select(native_ble);
        session.encoding = self.encoding;
        session.ansi = self.ansi;
        if session.kind == "uart" || !session.hardware {
            session.eol = self.uart_ending;
        }
    }
}

struct MockDefaults {
    profile: Option<Profile>,
    terminal: TerminalStartup,
    folder: String,
    raw: bool,
    text: bool,
}
impl MockDefaults {
    fn apply(&self, session: &mut Session) {
        // Portable and legacy Documents settings are aliases. This simulated
        // Windows recorder uses its example drive until a concrete path is chosen.
        if self.folder.as_bytes().get(1) == Some(&b':') {
            session.recording.folder.clone_from(&self.folder);
        }
        session.recording.sinks[0].selected = self.raw;
        session.recording.sinks[1].selected = self.text;
        self.terminal.apply(session);
        if let Some(p) = &self.profile {
            session.configure(p.clone())
        }
    }
}
#[derive(Default)]
pub struct DeviceWorkspace {
    mock: Mock,
    network: Option<network::Network>,
    hardware_port: Option<String>,
    detached: BTreeMap<u64, capture::Capture>,
    editors: BTreeMap<(&'static str, usize), Editor>,
    pub(crate) workspace_width: f32,
    port_picker: Option<uart_picker::Picker>,
    search_language: Option<Language>,
    expanded_examples: BTreeMap<&'static str, bool>,
    searches: BTreeMap<&'static str, Entity<InputState>>,
    fields: BTreeMap<u64, Fields>,
    requests: BTreeMap<&'static str, (u64, Instant, MockDefaults)>,
    last: Option<Instant>,
    composer_probe: Option<ComposerProbe>,
    toolbar_probe: Option<terminal_toolbar::Probe>,
}
impl DeviceWorkspace {
    #[cfg(windows)]
    pub(crate) fn busy_for_restart(&self) -> bool {
        !self.requests.is_empty()
            || self
                .network
                .as_ref()
                .is_some_and(|net| net.busy_for_restart())
    }
    // A landing is a draft, never an open request. Only replace an untouched
    // draft when applied defaults change. Recent profiles and edits stay per target.
    fn sync_landing_editor(
        &mut self,
        kind: &'static str,
        prefs: &crate::pages::settings::Preferences,
        w: &mut Window,
        cx: &mut Cx<'_>,
    ) {
        let land = self.mock.land.entry(kind.into()).or_default();
        let i = land.selected;
        if land.pending.is_some() || (land.empty && kind != "uart") {
            return;
        }
        let profile = configured_profile(kind, i, prefs);
        if let Some(editor) = self.editors.get(&(kind, i)) {
            let Some(previous) = editor.defaults.as_ref() else {
                return;
            };
            if previous == &profile || editor.snapshot(cx) != *previous {
                return;
            }
        }
        let mut editor = Editor::new(kind, i, profile.clone(), w, cx);
        editor.defaults = Some(profile);
        self.editors.insert((kind, i), editor);
    }
    pub fn ensure_searches(
        &mut self,
        language: Language,
        window: &mut Window,
        cx: &mut Context<JanusApp>,
    ) {
        self.search_language = Some(language);
        uart_picker::sync(self, window, cx);
        for k in ["ble", "tcp", "mqtt"] {
            if self.searches.contains_key(k) {
                continue;
            }
            let e = cx.new(|cx| InputState::new(window, cx));
            cx.subscribe(&e, move |app, entity, event: &InputEvent, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                let l = app.devices_ui.mock.land.entry(k.into()).or_default();
                l.filter_targets(k, entity.read(cx).value().to_string());
                cx.notify()
            })
            .detach();

            self.searches.insert(k, e);
        }
    }
    pub fn is_modal(&self, kind: &str) -> bool {
        self.active_terminal_id(kind)
            .and_then(|id| self.mock.sessions.get(&id))
            .is_some_and(|s| s.panel.is_some())
    }
    // A delayed backdrop click must never close another panel or confirm a discard.
    fn can_dismiss_backdrop(&self, id: u64, epoch: u64, panel: Panel) -> bool {
        self.mock.sessions.get(&id).is_some_and(|s| {
            self.active_terminal_id(s.workspace_kind()) == Some(id)
                && s.epoch == epoch
                && s.panel == Some(panel)
                && !(panel == Panel::Config && s.discard)
        })
    }
    pub fn escape_modal(
        &mut self,
        kind: &str,
        window: &mut Window,
        cx: &mut Context<JanusApp>,
    ) -> bool {
        let Some(id) = self.active_terminal_id(kind) else {
            return false;
        };
        let Some(s) = self.mock.sessions.get(&id).filter(|s| s.panel.is_some()) else {
            return false;
        };
        self.action(id, s.epoch, Action::Dismiss, window, cx);
        cx.notify();
        true
    }
    pub fn prefill(&mut self, kind: &str, target: &str) -> bool {
        let Some(i) = targets(kind)
            .iter()
            .position(|t| t.name.eq_ignore_ascii_case(target.trim()))
        else {
            return false;
        };
        let l = self.mock.land.entry(kind.into()).or_default();
        if l.pending.is_some() {
            return false;
        }
        if kind == "ble" && l.empty {
            l.set_ble_empty(false);
        }
        l.selected = i;
        l.active = None;
        l.message = "";
        l.empty = false;
        l.query.clear();
        self.searches.remove(kind);
        true
    }

    fn inspect_certificate(&mut self, id: u64, epoch: u64) -> bool {
        if self.active_tab("mqtt") != Some(id) {
            return false;
        }
        let Some(s) = self.mock.sessions.get_mut(&id) else {
            return false;
        };
        if s.epoch != epoch || s.panel.is_some() || s.mqtt_tls_failure().is_none() {
            return false;
        }
        s.panel = Some(Panel::Certificate);
        true
    }

    fn check_uart_port(&mut self, id: u64, epoch: u64) -> bool {
        let Some(session) = self.mock.sessions.get(&id) else {
            return false;
        };
        if self.active_tab("uart") != Some(id)
            || session.epoch != epoch
            || session.panel.is_some()
            || session.uart_open_failure().is_none()
        {
            return false;
        }
        // Only open the pinned port list; do not connect or resend.
        let name = session.name().to_owned();
        self.prefill("uart", &name)
    }
    pub fn tabs(&self, kind: &str, language: Language) -> Vec<(u64, String)> {
        self.matching_tabs(kind, language, false)
    }

    pub(crate) fn recordable_tabs(&self, kind: &str, language: Language) -> Vec<(u64, String)> {
        self.matching_tabs(kind, language, true)
    }

    pub(crate) fn automation_targets(
        &self,
        service: &janus_services::AppService,
    ) -> Vec<(janus_services::SessionKey, String)> {
        self.mock
            .sessions
            .values()
            .filter(|s| s.hardware && s.online && !s.hidden_tcp_peer && s.kind != "udp")
            .filter_map(|s| {
                let key = service
                    .session_key(s.id)
                    .filter(|key| key.epoch == s.epoch)?;
                service
                    .live_session(key)
                    .filter(|live| live.state == janus_services::TransportState::Open)?;
                let applied_link = s.network.as_ref().map(|link| link.label.as_str());
                Some((
                    key,
                    automation_target_title(
                        s.kind,
                        service.live_device_identity(key),
                        applied_link,
                    )?,
                ))
            })
            .collect()
    }
    fn matching_tabs(
        &self,
        kind: &str,
        language: Language,
        online_only: bool,
    ) -> Vec<(u64, String)> {
        self.mock
            .sessions
            .values()
            .filter(|s| {
                s.workspace_kind() == kind && !s.hidden_tcp_peer && (!online_only || s.online)
            })
            .map(|s| (s.id, tcp_tab_label(s, language)))
            .collect()
    }
    pub fn active_tab(&self, kind: &str) -> Option<u64> {
        self.mock.land.get(kind)?.active
    }
    /// The shell keeps the synthetic listener tab selected. The terminal may
    /// instead address one explicitly selected, hidden accepted session.
    pub(crate) fn active_terminal_id(&self, kind: &str) -> Option<u64> {
        let tab = self.active_tab(kind)?;
        if kind == "tcp"
            && let Some((peer, _)) = self
                .network
                .as_ref()
                .and_then(|net| net.tcp_listener_selection(tab))
        {
            let key = peer?;
            return self
                .mock
                .sessions
                .get(&key.session_id)
                .filter(|peer| {
                    peer.hidden_tcp_peer
                        && peer.epoch == key.epoch
                        && peer
                            .network
                            .as_ref()
                            .is_some_and(|link| link.session_key() == key)
                })
                .map(|peer| peer.id);
        }
        Some(tab)
    }

    pub(crate) fn mcp_mqtt_candidates(
        &self,
        service: &janus_services::AppService,
    ) -> Vec<(janus_services::SessionKey, String, Vec<String>, String)> {
        self.mock
            .sessions
            .values()
            .filter_map(|session| network::mqtt::mcp_candidate(session, service))
            .collect()
    }

    /// Snapshot real TCP streams. A listener tab is not itself a stream.
    /// The service validates the exact session generation again on dispatch.
    pub(crate) fn mcp_rtt_sessions(
        &self,
        service: &janus_services::AppService,
    ) -> Vec<(janus_services::SessionKey, String, bool)> {
        self.mock
            .sessions
            .values()
            .filter_map(|session| {
                let link = session.network.as_ref()?;
                let key = service.session_key(session.id)?;
                (session.kind == "rtt"
                    && session.hardware
                    && session.online
                    && !session.disconnect_after_flush
                    && link.rtt_reset_ticket.is_none()
                    && session.epoch == key.epoch
                    && service
                        .live_session(key)
                        .is_some_and(|live| live.state == janus_services::TransportState::Open)
                    && service.stream_binding(key.session_id).is_ok_and(|binding| {
                        binding.transport == janus_services::TransportType::Rtt
                    }))
                .then(|| (key, link.label.clone(), !link.rtt_read_only))
            })
            .collect()
    }

    pub(crate) fn mcp_tcp_sessions(&self) -> Vec<(janus_services::SessionKey, String)> {
        self.mock
            .sessions
            .values()
            .filter(|s| {
                s.kind == "tcp"
                    && s.hardware
                    && s.online
                    && !s.listener()
                    && s.listener_name.is_none()
            })
            .filter_map(|s| {
                let link = s.network.as_ref()?;
                let key = link.session_key();
                if link.rtt_bridge || key.session_id != s.id || key.epoch != s.epoch {
                    return None;
                }
                let label = if s.hidden_tcp_peer {
                    let (server, peer) = self.network.as_ref()?.mcp_tcp_peer(key)?;
                    format!("TCP {server} / {peer}")
                } else if link.rfc2217 {
                    format!("RFC 2217 {}", tcp_tab_label(s, Language::English))
                } else {
                    tcp_tab_label(s, Language::English)
                };
                Some((key, label))
            })
            .collect()
    }

    pub(crate) fn accepted_tcp_peer(&self, id: u64) -> bool {
        self.mock
            .sessions
            .get(&id)
            .is_some_and(|s| s.kind == "tcp" && s.hidden_tcp_peer)
    }

    pub(crate) fn tcp_peer_window_owner(&self, id: u64) -> Option<(u64, u64)> {
        let session = self
            .mock
            .sessions
            .get(&id)
            .filter(|s| s.kind == "tcp" && s.hidden_tcp_peer)?;
        self.network
            .as_ref()?
            .tcp_peer_selection_owner(session.network.as_ref()?.session_key())
    }

    pub fn select_tab(&mut self, kind: &str, id: Option<u64>) {
        if id.is_none_or(|id| {
            self.mock
                .sessions
                .get(&id)
                .is_some_and(|s| s.workspace_kind() == kind)
        }) {
            self.mock.land.entry(kind.into()).or_default().active = id
        }
    }
    pub fn close_tab(&mut self, kind: &str, id: u64) {
        if self.mock.close(kind, id)
            && let Some(rec) = self.fields.remove(&id).and_then(|f| f.capture)
            && rec.has_attempt()
        {
            self.detached.insert(id, rec);
        }
    }
    pub(crate) fn smoke_second_uart(&mut self, window: &mut Window, cx: &mut Cx<'_>) {
        let id = u64::MAX - 1;
        let s = Session::new(id, "uart", 1);
        self.create_fields(&s, window, cx);
        assert!(self.mock.sessions.insert(id, s).is_none());
    }

    pub(crate) fn smoke_detached_terminal(
        app: &Entity<JanusApp>,
        window: &mut Window,
        cx: &mut gpui_kit::App,
        route: crate::Route,
        id: u64,
        verify: bool,
    ) {
        app.update(cx, |app, cx| {
            app.with_session_window(window, cx, |app, window, cx| {
                assert_eq!(app.route, route);
                assert_eq!(app.devices_ui.active_tab(route.key()), Some(id));
                let input = app.devices_ui.fields[&id].draft.clone();
                let epoch = app.devices_ui.mock.sessions[&id].epoch;
                if verify {
                    assert_eq!(input.read(cx).value(), "ABC");
                    app.console_action(id, epoch, Action::Send, window, cx);
                    let s = &app.devices_ui.mock.sessions[&id];
                    assert_eq!(
                        s.lines
                            .iter()
                            .rfind(|l| l.tx)
                            .unwrap_or_else(|| panic!(
                                "detached {route:?} send did not emit: {}",
                                s.error
                            ))
                            .data,
                        [0x0A, 0xBC]
                    );
                } else {
                    if route == crate::Route::Ble {
                        app.console_action(id, epoch, Action::Instance(1), window, cx);
                    }
                    app.console_action(id, epoch, Action::Format(true), window, cx);
                    input.update(cx, |input, cx| input.replace_all("AB_zC", window, cx));
                }
            });
        });
    }

    pub(crate) fn smoke_open_session(
        &mut self,
        kind: &'static str,
        window: &mut Window,
        cx: &mut Context<JanusApp>,
    ) -> bool {
        if let Some(id) = self
            .mock
            .sessions
            .values()
            .find(|s| s.kind == kind)
            .map(|s| s.id)
        {
            self.select_tab(kind, Some(id));
            if let Some(s) = self.mock.sessions.get_mut(&id) {
                s.panel = None;
            }
        } else {
            self.begin(
                kind,
                MockDefaults {
                    profile: None,
                    terminal: TerminalStartup::from(&crate::pages::settings::Values::default()),
                    folder: r"D:\Janus\Fixture".into(),
                    raw: true,
                    text: false,
                },
                window,
                cx,
            );
            let Some((id, _, defaults)) = self.requests.remove(kind) else {
                return false;
            };
            self.mock.complete(kind, id);
            if let Some(session) = self.mock.sessions.get_mut(&id) {
                defaults.apply(session);
            }
        }
        self.active_tab(kind).is_some()
    }
    /// A menu can outlive its session. Never open another active tab by fallback.
    pub(crate) fn open_record_target(&mut self, kind: &str, id: u64) -> bool {
        if self
            .mock
            .sessions
            .get(&id)
            .is_none_or(|s| s.workspace_kind() != kind)
        {
            return false;
        }
        self.select_tab(kind, Some(id));
        self.open_record_panel(kind);
        true
    }

    pub fn open_record_panel(&mut self, kind: &str) {
        if let Some(s) = self
            .active_tab(kind)
            .and_then(|id| self.mock.sessions.get_mut(&id))
            && s.panel.is_none()
        {
            s.panel = Some(Panel::Recorder)
        }
    }
    pub(crate) fn online_count(&self, kind: &str) -> usize {
        self.mock
            .sessions
            .values()
            .filter(|s| s.online && s.workspace_kind() == kind)
            .count()
    }
    pub(crate) fn collapsed_uart_modem_indicators(
        &self,
        key: janus_services::SessionKey,
        width: f32,
        t: Tokens,
        en: bool,
    ) -> Option<Div> {
        let id = key.session_id;
        let s = self.mock.sessions.get(&id)?;
        let f = self.fields.get(&id)?;
        ((s.kind == "uart" && s.hardware && s.online
            || session_params::rfc_line_target(s).is_some_and(|(expected, _)| expected == key))
            && s.panel != Some(Panel::Config)
            && f.sidebar.visible_width(width).is_none())
        .then(|| {
            session_params::uart_modem_indicators(&f.tools.uart_lines, Some(key), t, en, false)
        })
    }

    pub(crate) fn terminal_rx_status(&self, kind: &str, id: u64, total: u64, en: bool) -> String {
        if self.active_terminal_id(kind) != Some(id) {
            return String::new();
        }
        self.mock
            .sessions
            .get(&id)
            .filter(|s| s.workspace_kind() == kind)
            .map_or_else(String::new, |s| status_config::rx_summary(s, total, en))
    }
    pub fn status(&self, kind: &str, language: Language) -> String {
        let en = language == Language::English;
        let Some(s) = self
            .active_tab(kind)
            .and_then(|id| self.mock.sessions.get(&id))
        else {
            return tr(en, "离线演示 · 未访问设备或网络").into();
        };
        format!(
            "{} · {}{}{}    {}    TX {} B    {}    {}",
            tr(en, s.name()),
            tr(
                en,
                if s.uart_open_failure().is_some() {
                    "打开失败"
                } else if s.mqtt_tls_failure().is_some() {
                    "连接失败"
                } else if !s.online {
                    "已断开"
                } else if s.listener() {
                    "监听中"
                } else {
                    "已连接"
                }
            ),
            peer_summary(s, en),
            status_config::summary(s, en),
            status_config::rx_summary(s, s.rx, en),
            s.tx,
            s.recording.summary(en),
            s.effective_encoding().label()
        )
    }
    pub(crate) fn tick(&mut self, cx: &Cx<'_>) -> bool {
        let now = Instant::now();
        let mut changed = false;
        self.requests.retain(|&kind, (id, due, defaults)| {
            if now < *due {
                return true;
            }
            self.mock.complete(kind, *id);
            if let Some(session) = self.mock.sessions.get_mut(id) {
                defaults.apply(session);
            } else {
                self.fields.remove(id);
            }
            changed = true;
            false
        });
        if self
            .last
            .is_none_or(|v| now.duration_since(v) >= Duration::from_millis(750))
        {
            self.last = Some(now);
            self.mock.time += 750;
            if let Some(land) = self.mock.land.get_mut("ble") {
                changed |= land.discovered(land.scan_gen)
            }
            for s in self.mock.sessions.values_mut() {
                let before = (s.seq, s.recording.phase);
                s.tick(self.mock.time);
                changed |= before != (s.seq, s.recording.phase)
            }
        }
        changed | self.poll_repeats(now, cx)
    }
    fn begin(
        &mut self,
        k: &'static str,
        defaults: MockDefaults,
        w: &mut Window,
        cx: &mut Context<JanusApp>,
    ) {
        let idx = self.mock.land.get(k).map_or(0, |l| l.selected);
        let mut defaults = defaults;
        if let Some(editor) = self.editors.get(&(k, idx)) {
            defaults.profile = Some(editor.snapshot(cx))
        }
        let p = defaults
            .profile
            .clone()
            .unwrap_or_else(|| Profile::sample(k, idx));
        let Some(id) = self.mock.begin_profile(k, &p) else {
            return;
        };
        let mut fixture = Session::new(id, k, self.mock.land[k].selected);
        defaults.apply(&mut fixture);
        self.create_fields(&fixture, w, cx);
        self.requests.insert(
            k,
            (id, Instant::now() + Duration::from_millis(550), defaults),
        );
    }
    fn create_fields(&mut self, fixture: &Session, w: &mut Window, cx: &mut Cx<'_>) {
        let (id, k, idx) = (fixture.id, fixture.workspace_kind(), fixture.target);
        let draft = cx.new(|cx| {
            TextareaState::new(w, cx)
                .auto_grow(1, COMPOSER_MAX_ROWS)
                .soft_wrap(true)
                .submit_on_enter(!(fixture.hardware && k == "mqtt"))
        });
        let filter = cx.new(|cx| {
            InputState::new(w, cx).default_value(if fixture.hardware {
                fixture.applied.as_str()
            } else if idx == 1 {
                "qa/+/temp"
            } else {
                "lab/+/temp"
            })
        });
        let config = cx.new(|cx| InputState::new(w, cx).default_value(fixture.applied.clone()));
        if fixture.hardware && k == "mqtt" {
            cx.subscribe(&config, move |app, src, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change)
                    && let Some(f) = app.devices_ui.fields.get_mut(&id)
                    && f.config == src
                {
                    f.repeat = None;
                    cx.notify();
                }
            })
            .detach();
        }
        let folder = cx.new(|cx| {
            InputState::new(w, cx).default_value(if k == "mqtt" && fixture.hardware {
                String::new()
            } else {
                fixture.recording.folder.clone()
            })
        });
        let inline_peer = fixture.hidden_tcp_peer;
        cx.subscribe(&draft, move |app, input, event: &InputEvent, cx| {
            let change = matches!(event, InputEvent::Change);
            let submit = match event {
                InputEvent::PressEnter { shift, .. } if !inline_peer => Some(*shift),
                _ => None,
            };
            if !change && submit.is_none() {
                return;
            }
            let Some(route) = crate::Route::ALL.into_iter().find(|route| route.key() == k) else {
                return;
            };
            let Some((handle, stamp)) = app.terminal_input_window(route, id) else {
                return;
            };
            let Some(mode_revision) = app
                .devices_ui
                .fields
                .get(&id)
                .map(|f| f.input_mode_revision)
            else {
                return;
            };
            let owner = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = owner.update(cx, |app, cx| {
                        // A deferred Enter belongs to the same displayed peer,
                        // selection revision, and owner window that emitted it.
                        if app.terminal_input_window(route, id) != Some((handle, stamp)) {
                            return;
                        }
                        app.with_session_window(window, cx, |app, window, cx| {
                            let ui = &mut app.devices_ui;
                            if app.route != route
                                || ui.active_terminal_id(k) != Some(id)
                                || !ui.fields.get(&id).is_some_and(|f| {
                                    f.draft == input && f.input_mode_revision == mode_revision
                                })
                            {
                                return;
                            }
                            if change {
                                if ui.mock.sessions.get(&id).is_some_and(|s| s.send_hex) {
                                    clean_hex_draft(&input, window, cx);
                                }
                                if let Some(fields) = ui.fields.get_mut(&id) {
                                    fields.repeat = None;
                                }
                                cx.notify();
                            }
                            if let Some(shift) = submit
                                && !(k == "mqtt" && ui.network.is_some())
                                && let Some(s) = ui.mock.sessions.get(&id).filter(|s| {
                                    s.panel.is_none()
                                        && !s.screen_visible()
                                        && should_send(shift, input.read(cx).is_composing())
                                })
                            {
                                if s.send_hex
                                    && s.hex_error(input.read(cx).value().as_ref()).is_some()
                                {
                                    return;
                                }
                                let epoch = s.epoch;
                                app.console_action(id, epoch, Action::Send, window, cx);
                                cx.notify();
                            }
                        });
                    });
                });
            });
        })
        .detach();
        let interval = cx.new(|cx| InputState::new(w, cx).default_value("1000"));
        cx.subscribe(&interval, |_, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                cx.notify()
            }
        })
        .detach();
        let mut tools = LogTools::default();
        if let Some((key, flow)) = session_params::rfc_line_target(fixture) {
            tools.uart_lines.owner = Some(key);
            tools.uart_lines.set_flow(flow);
        }
        self.fields.insert(
            id,
            Fields {
                tcp_next: (fixture.hardware
                    && fixture.kind == "tcp"
                    && !fixture.hidden_tcp_peer
                    && !fixture.network.as_ref().is_some_and(|link| link.rtt_bridge))
                .then(|| Editor::new(k, idx, fixture.profile.clone(), w, cx)),
                sidebar: session_sidebar::Sidebar::initial(fixture.initial_sidebar_open),
                capture: None,
                repeat_open: false,
                interval,
                repeat: None,
                log_filter: Default::default(),
                tools,
                log: live_log::LiveLog::new(id, w, cx),
                modal_focus: cx.focus_handle(),
                screen_focus: cx.focus_handle(),
                input_mode_revision: 0,
                applied_serial: None,
                draft,
                composer_limit: std::rc::Rc::new(std::cell::Cell::new(COMPOSER_MAX_ROWS)),
                filter,
                config,
                folder,
            },
        );
    }
    fn action(
        &mut self,
        id: u64,
        epoch: u64,
        act: Action,
        w: &mut Window,
        cx: &mut Context<JanusApp>,
    ) {
        let Some(s) = self.mock.sessions.get_mut(&id) else {
            return;
        };
        let Some(f) = self.fields.get_mut(&id) else {
            return;
        };
        if epoch != s.epoch || (s.screen_visible() && act.blocks_terminal_screen()) {
            return;
        }
        if s.panel == Some(Panel::Certificate) {
            if matches!(act, Action::Dismiss) {
                s.panel = None;
            }
            return;
        }
        let panel_action = match s.panel {
            Some(Panel::Gatt) => matches!(
                act,
                Action::SetRx(_)
                    | Action::SetWrite(_)
                    | Action::Instance(_)
                    | Action::Read
                    | Action::Notify
            ),
            Some(Panel::Subscriptions) => matches!(
                act,
                Action::EditFilter(_)
                    | Action::ConfirmSub(_)
                    | Action::CancelEdit
                    | Action::Subscribe
                    | Action::Denied
                    | Action::Remove(_)
                    | Action::RequestQos(_)
                    | Action::QueuePublish
                    | Action::Acknowledge
            ),
            Some(Panel::Config) => matches!(
                act,
                Action::Advanced | Action::StageCommand(_) | Action::StageIndicate(_)
            ),
            _ => false,
        };
        if s.panel.is_some()
            && !panel_action
            && !matches!(
                act,
                Action::Dismiss
                    | Action::Apply
                    | Action::Choose(_)
                    | Action::Record
                    | Action::Fault(_)
                    | Action::Preflight
                    | Action::SaveFail
            )
        {
            return;
        }
        let set = |field: &Entity<InputState>,
                   text: String,
                   w: &mut Window,
                   cx: &mut Context<JanusApp>| {
            field.update(cx, |input, cx| input.set_value(text, w, cx));
        };
        match act {
            Action::Pause if !s.screen_visible() => s.pause(),
            Action::Pause => {}
            Action::Clear if s.screen_visible() => s.reset_screen(),
            Action::Clear => s.clear(),
            Action::Display(hex) => s.display_hex = hex,
            Action::TerminalScreen => {
                if s.screen_route().is_some() && !s.display_hex && s.panel.is_none() {
                    f.input_mode_revision = f.input_mode_revision.wrapping_add(1);
                    if s.screen.is_some() {
                        s.screen = None;
                    } else {
                        f.repeat = None;
                        f.repeat_open = false;
                        f.screen_focus.focus(w, cx);
                        s.screen = Some(Box::new(terminal_screen::TerminalScreen::new(
                            s.epoch,
                            s.effective_encoding(),
                        )));
                    }
                }
            }
            Action::Ansi => {
                if !s.display_hex && !s.screen_visible() {
                    s.ansi = !s.ansi;
                }
            }
            Action::Stamp => s.stamp = !s.stamp,
            Action::Scope => {
                s.rx_only = !s.rx_only;
                f.tools.snapshot = None;
            }
            Action::Wrap => s.wrap = !s.wrap,
            Action::Follow => {
                s.scroll = !s.scroll;
                if s.scroll {
                    f.log.latest = true
                }
            }
            Action::Latest => f.log.latest = true,
            Action::Find => {
                if !s.screen_visible() && s.panel.is_none() {
                    f.log_filter.show(s.epoch, w, cx);
                }
                f.tools.snapshot = None;
            }
            Action::ClosePreview => f.tools.snapshot = None,
            Action::Preview => {
                f.tools.snapshot = if f.tools.snapshot.is_some() {
                    None
                } else {
                    Some(export_sample_rows(
                        s,
                        live_log::filtered_rows(s, f.log_filter.applied(s.epoch)),
                    ))
                };
            }
            Action::Format(hex) => {
                s.send_hex = hex;
                if hex {
                    clean_hex_draft(&f.draft, w, cx);
                }
            }
            Action::Eol(n) => {
                if !s.send_hex && n < 4 {
                    s.eol = n;
                }
            }
            Action::StopRepeat => f.repeat = None,
            Action::Repeat => {
                if f.repeat.take().is_none() {
                    f.repeat_open = !f.repeat_open;
                }
            }
            Action::StartRepeat => {
                if f.repeat_open
                    && f.repeat.is_none()
                    && self
                        .mock
                        .land
                        .get(s.workspace_kind())
                        .and_then(|l| l.active)
                        == Some(id)
                {
                    f.repeat = repeat::Run::start(
                        s,
                        &f.draft.read(cx).value(),
                        &f.interval.read(cx).value(),
                        Instant::now(),
                    );
                    if f.repeat.is_some() {
                        f.repeat_open = false;
                    }
                }
            }
            Action::Send => {
                f.repeat = None;
                let text = f.draft.read(cx).value().to_string();
                if s.hex_error(&text).is_some() {
                    return;
                }
                match s.send(epoch, &text, self.mock.time) {
                    Ok(()) => {
                        f.draft
                            .update(cx, |input, cx| input.set_value(String::new(), w, cx));
                    }
                    Err(e) => s.error = e,
                }
            }
            Action::HistoryList => f.tools.history = !f.tools.history,
            Action::Recall(i) => {
                if let Some(entry) = s.history.get(i).cloned() {
                    if s.history_idx.is_none() {
                        s.saved_draft = f.draft.read(cx).value().to_string();
                    }
                    s.history_idx = Some(i);
                    f.draft
                        .update(cx, |input, cx| input.set_value(entry, w, cx));
                    if s.send_hex {
                        clean_hex_draft(&f.draft, w, cx);
                    }
                    f.tools.history = false;
                }
            }
            Action::History | Action::Forward => {
                if let Some(entry) = s.recall(
                    matches!(act, Action::History),
                    f.draft.read(cx).value().to_string(),
                ) {
                    f.draft
                        .update(cx, |input, cx| input.set_value(entry, w, cx));
                    if s.send_hex {
                        clean_hex_draft(&f.draft, w, cx);
                    }
                }
            }
            Action::SetRx(indicate) => s.select_rx(indicate),
            Action::SetWrite(command) => s.select_write(s.route, command),
            Action::Instance(route) => s.select_write(route, s.command),
            Action::Read => {
                f.tools.read_battery = true;
                // Reading battery level must not replace the active write target.
                s.ingest(
                    epoch,
                    false,
                    vec![87],
                    self.mock.time,
                    "180F / 2A19 · 87%".into(),
                )
            }
            Action::Timeout => s.simulate_timeout = !s.simulate_timeout,
            Action::PeerGone => s.close_selected_peer(),
            Action::EditFilter(i) => {
                if let Some(r) = s.subscriptions.get(i) {
                    f.tools.editing = Some(i);
                    s.request_qos = r.requested;
                    set(&f.filter, r.filter.clone(), w, cx);
                }
            }
            Action::CancelEdit => f.tools.editing = None,
            Action::ConfirmSub(i) => s.error = s.suback(i, self.mock.time).err().unwrap_or(""),
            Action::Subscribe => {
                let value = f.filter.read(cx).value();
                if s.panel == Some(Panel::Subscriptions) {
                    match s.request_filter(&value, f.tools.editing) {
                        Ok(_) => {
                            s.error = "";
                            f.tools.editing = None;
                        }
                        Err(e) => s.error = e,
                    }
                } else {
                    s.error = s
                        .subscribe_filter(&value, self.mock.time)
                        .err()
                        .unwrap_or("");
                }
            }
            Action::Denied => {
                s.error = s
                    .subscribe_filter("test/#", self.mock.time)
                    .err()
                    .unwrap_or("")
            }
            Action::Remove(i) => {
                if i < s.subscriptions.len() {
                    s.subscriptions.remove(i);
                    f.tools.editing = None;
                    s.notify = s.subscriptions.iter().any(|r| r.granted.is_some());
                    s.error = ""
                }
            }

            Action::Peer(route) => s.select_peer(route),
            Action::Notify => s.toggle_notifications(),
            Action::RequestQos(q) => s.request_qos = q,
            Action::PublishQos(q) => s.publish_qos = q,
            Action::Retain => s.retain = !s.retain,
            Action::Lost => {
                f.tools.ack_done = None;
                f.tools.ack_pending = None;
                f.tools.read_battery = false;
                s.lost()
            }
            Action::Connection => {
                if s.online {
                    f.tools.ack_done = None;
                    f.tools.ack_pending = None;
                    f.tools.read_battery = false;
                    s.disconnect()
                } else {
                    s.reconnect()
                }
            }
            Action::Advanced => f.tools.advanced = !f.tools.advanced,
            Action::StageCommand(command) => f.tools.command = command,
            Action::StageIndicate(indicate) => f.tools.indicate = indicate,
            Action::Gatt | Action::Subscriptions => {
                let handle = f.modal_focus.clone();
                w.on_next_frame(move |window, cx| window.focus(&handle, cx));
                s.panel = Some(if matches!(act, Action::Gatt) {
                    Panel::Gatt
                } else {
                    Panel::Subscriptions
                });
            }
            Action::QueuePublish => {
                if s.online && f.tools.ack_pending.is_none() {
                    s.ingest(
                        s.epoch,
                        true,
                        b"status".to_vec(),
                        self.mock.time,
                        format!("{} · QoS 1", s.applied),
                    );
                    f.tools.ack_pending = Some(s.seq);
                }
            }
            Action::Acknowledge => {
                if let Some(seq) = f.tools.ack_pending.take() {
                    f.tools.ack_done = Some(seq);
                    s.receipt = "代理已确认 · 非业务应答";
                }
            }
            Action::CheckCertificate => {
                self.inspect_certificate(id, epoch);
                return;
            }
            Action::CheckPort => {
                self.check_uart_port(id, epoch);
                return;
            }
            Action::Config if session_params::available(s) => {
                if s.kind == "uart" {
                    if f.tools.serial_pending.is_some() {
                        return;
                    }
                    s.staged = s.profile.clone();
                    s.config_error = "";
                    set(&f.config, s.applied.clone(), w, cx);
                }
                s.panel = Some(Panel::Config);
                s.config_epoch = s.epoch;
                s.discard = false;
                let handle = f.modal_focus.clone();
                w.on_next_frame(move |window, cx| window.focus(&handle, cx));
            }
            Action::Dismiss if s.panel == Some(Panel::Config) && session_params::available(s) => {
                if f.tools.serial_pending.is_some() {
                    return;
                }
                s.panel = None;
            }
            Action::Config => {
                f.tools.advanced = false;
                f.tools.command = s.command;
                f.tools.indicate = s.indicate;
                let handle = f.modal_focus.clone();
                w.on_next_frame(move |window, cx| window.focus(&handle, cx));
                s.panel = Some(Panel::Config);
                s.config_epoch = s.epoch;
                s.staged = s.profile.clone();
                s.discard = false;
                s.config_error = "";
                set(&f.config, s.applied.clone(), w, cx)
            }
            Action::Dismiss if s.panel == Some(Panel::Recorder) && s.hardware => {
                // The MQTT alias uses f.folder; never reset it to a mock capture path.
                s.panel = None;
            }
            Action::Dismiss => {
                f.tools.editing = None;
                if s.panel == Some(Panel::Config)
                    && !s.discard
                    && (f.config.read(cx).value() != s.applied
                        || s.staged != s.profile
                        || (s.native_ble()
                            && (f.tools.command != s.command || f.tools.indicate != s.indicate)))
                {
                    s.discard = true;
                    s.config_error = "放弃未应用的参数修改？";
                    return;
                }
                if s.panel == Some(Panel::Config) {
                    s.discard = false;
                    s.config_error = "";
                } else {
                    s.error = "";
                }
                s.panel = None;
                s.recording.close_requested = false;
                set(&f.folder, s.recording.folder.clone(), w, cx)
            }
            Action::Apply => {
                let v = f.config.read(cx).value().to_string();
                let mut p = s.staged.clone();
                match s.kind {
                    "uart" => p.baud = v.clone(),
                    "tcp" => p.port = v.clone(),
                    "ble" if s.native_ble() => p.seconds = v.clone(),
                    "ble" => p.baud = v.clone(),
                    _ => {}
                }
                if let Err(e) = p.verify(s.kind, s.target).and_then(|()| s.apply(&v)) {
                    s.discard = false;
                    s.config_error = e
                } else {
                    if s.native_ble() {
                        s.command = f.tools.command;
                        s.select_rx(f.tools.indicate);
                    }
                    s.configure(p)
                }
            }
            Action::Recorder => {
                let handle = f.modal_focus.clone();
                w.on_next_frame(move |window, cx| window.focus(&handle, cx));
                s.panel = Some(Panel::Recorder);
                if !s.hardware {
                    s.error = "";
                }
            }
            Action::Choose(i) => {
                if !s.recording.locked() {
                    let out = &mut s.recording.sinks[i];
                    out.selected = !out.selected
                }
            }
            Action::Record => {
                if s.recording.locked() {
                    s.recording.stop()
                } else {
                    let old = s.recording.folder.clone();
                    s.recording.folder = f.folder.read(cx).value().to_string();
                    if let Err(e) = s.recording.start(s.online) {
                        s.recording.folder = old;
                        s.error = e
                    } else {
                        s.error = ""
                    }
                }
            }
            Action::Fault(i) => s.recording.fail(
                i,
                match i {
                    Some(0) => "写入失败",
                    Some(_) => "队列过载",
                    None => "磁盘满",
                },
            ),
            Action::Preflight => {
                if !s.recording.locked() {
                    s.recording.preflight = (s.recording.preflight + 1) % 4;
                    s.error = ""
                }
            }
            Action::SaveFail => {
                s.recording.stop();
                s.recording.flush(false)
            }
        }
        if f.repeat
            .as_ref()
            .is_some_and(|r| !r.matches(s, &f.draft.read(cx).value()))
        {
            f.repeat = None;
        }
    }
}
#[derive(Clone, Copy, Debug)]
enum Action {
    Repeat,
    StartRepeat,
    StopRepeat,
    Pause,
    Clear,
    Display(bool),
    Stamp,
    Ansi,
    TerminalScreen,
    Scope,
    Wrap,
    Follow,
    Latest,
    Find,
    Preview,
    ClosePreview,
    Format(bool),
    Eol(usize),
    Send,
    History,
    HistoryList,
    Recall(usize),
    Forward,
    SetRx(bool),
    SetWrite(bool),
    Instance(usize),
    Read,
    Timeout,
    PeerGone,
    Subscribe,
    EditFilter(usize),
    ConfirmSub(usize),
    CancelEdit,
    Denied,
    Remove(usize),
    Peer(usize),
    Notify,
    RequestQos(u8),
    PublishQos(u8),
    Retain,
    Lost,
    Connection,
    Config,
    CheckPort,
    CheckCertificate,
    Advanced,
    Gatt,
    Subscriptions,
    QueuePublish,
    Acknowledge,
    StageCommand(bool),
    StageIndicate(bool),
    Dismiss,
    Apply,
    Recorder,
    Choose(usize),
    Record,
    Fault(Option<usize>),
    Preflight,
    SaveFail,
}
fn tcp_tab_label(s: &Session, language: Language) -> String {
    if s.kind == "udp" {
        return s.name().to_owned();
    }
    if s.kind == "tcp" {
        if let Some(endpoint) = &s.listener_name {
            return format!("Server {endpoint}");
        }
        if let Some(link) = &s.network {
            if link.rtt_bridge {
                return link.label.clone();
            }
            return if let Some(endpoint) = link.tcp_tab_endpoint {
                format!("Client {endpoint}")
            } else {
                format!("Client {}", link.label)
            };
        }
    }
    tr(s.listener() && language == Language::English, s.name()).to_owned()
}

#[test]
fn mcp_tcp_candidates_accept_rfc_and_exclude_rtt_listeners_and_stale_sessions() {
    let mut ui = DeviceWorkspace::default();
    for id in 1..=8 {
        let mut session = Session::new(id, if id == 7 { "uart" } else { "tcp" }, 0);
        session.epoch = 12;
        session.hardware = true;
        session.online = id != 2;
        session.hidden_tcp_peer = id == 3;
        if id == 4 {
            session.listener_name = Some("127.0.0.1:9000".into());
        }
        let key = janus_services::SessionKey {
            session_id: id,
            epoch: if id == 6 { 11 } else { 12 },
        };
        let mut link = network::Link::new(key, "127.0.0.1:9000".into());
        link.rfc2217 = id == 5;
        link.rtt_bridge = id == 8;
        session.network = Some(link);
        ui.mock.sessions.insert(id, session);
    }
    assert_eq!(
        ui.mcp_tcp_sessions(),
        vec![
            (
                janus_services::SessionKey {
                    session_id: 1,
                    epoch: 12
                },
                "Client 127.0.0.1:9000".to_owned(),
            ),
            (
                janus_services::SessionKey {
                    session_id: 5,
                    epoch: 12
                },
                "RFC 2217 Client 127.0.0.1:9000".to_owned(),
            )
        ]
    );
}

#[test]
fn rtt_monitor_rows_do_not_mutate_the_primary_vt100_screen() {
    let mut session = Session::new(2, "rtt", 0);
    session.online = true;
    session.screen = Some(Box::new(terminal_screen::TerminalScreen::new(
        session.epoch,
        session.effective_encoding(),
    )));
    session.ingest(session.epoch, false, b"main".to_vec(), 1, "stream".into());
    session.ingest_rtt_monitor(b"aux".to_vec(), 2, "Up 3".into());
    let screen = session.screen.as_ref().unwrap();
    assert!(screen.smoke_starts_with("main"));
    assert!(!screen.smoke_starts_with("mainaux"));
    assert_eq!(session.lines.back().unwrap().route, "Up 3");
    assert_eq!(session.lines.back().unwrap().data, b"aux");
}

#[test]
fn rtt_and_tcp_keep_separate_tab_routes() {
    let mut ui = DeviceWorkspace::default();
    let mut rtt = Session::new(2, "rtt", 0);
    let key = janus_services::SessionKey {
        session_id: 2,
        epoch: 1,
    };
    let mut link = network::Link::new(key, "RTT 127.0.0.1:19021".into());
    link.rtt_bridge = true;
    rtt.network = Some(link);
    ui.mock.sessions.insert(1, Session::new(1, "tcp", 0));
    ui.mock.sessions.insert(2, rtt);
    ui.select_tab("tcp", Some(1));
    ui.select_tab("rtt", Some(2));
    assert_eq!(ui.active_terminal_id("tcp"), Some(1));
    assert_eq!(ui.active_terminal_id("rtt"), Some(2));
    assert_eq!(
        ui.tabs("rtt", Language::English),
        vec![(2, "RTT 127.0.0.1:19021".into())]
    );
    assert_eq!(
        ui.tabs("tcp", Language::English)
            .iter()
            .map(|(id, _)| *id)
            .collect::<Vec<_>>(),
        vec![1]
    );
}

#[test]
fn udp_display_keeps_empty_datagrams_and_distinct_sources() {
    let mut s = Session::new(71, "udp", 0);
    s.stamp = false;
    s.ingest(1, false, vec![], 1, "127.0.0.1:11".into());
    s.ingest(1, false, vec![0xff], 2, "127.0.0.1:12".into());
    s.ingest(1, true, vec![], 3, "127.0.0.1:13".into());
    for hex in [false, true] {
        s.display_hex = hex;
        let text = log_text(&s, "", true, |_| String::new()).text;
        assert!(text.contains("127.0.0.1:11  <empty datagram>"), "{text}");
        assert!(text.contains("127.0.0.1:12"));
        assert!(text.contains("127.0.0.1:13  <empty datagram>"));
    }
    assert_eq!(s.rx_messages, 2);
    assert_eq!(s.tx_packets, 1);
    assert_eq!(s.rx, 1);
    assert_eq!(s.tx, 0);
}

#[test]
fn tcp_titles_label_roles_without_changing_session_names() {
    let mut server = Session::new(1, "tcp", 0);
    server.listener_name = Some("[::1]:9000".into());
    assert_eq!(
        tcp_tab_label(&server, Language::SimplifiedChinese),
        "Server [::1]:9000"
    );
    assert_eq!(server.name(), "[::1]:9000");
    let key = janus_services::SessionKey {
        session_id: 2,
        epoch: 1,
    };
    let mut client = Session::new(2, "tcp", 0);
    client.network = Some(network::Link::new(key, "127.0.0.1:2217".into()));
    assert_eq!(
        tcp_tab_label(&client, Language::English),
        "Client 127.0.0.1:2217"
    );
    assert_eq!(client.name(), "127.0.0.1:2217");
    let mut dns = network::Link::new(key, "localhost:2217".into());
    dns.tcp_tab_endpoint = Some("[::1]:2217".parse().unwrap());
    client.network = Some(dns);
    assert_eq!(
        tcp_tab_label(&client, Language::English),
        "Client [::1]:2217"
    );
    assert_eq!(client.name(), "localhost:2217");
}

type Cx<'a> = Context<'a, JanusApp>;
fn line() -> Div {
    div().flex().items_center().gap(px(space::SM)).flex_wrap()
}
fn col() -> Div {
    div().flex().flex_col().gap(px(space::SM)).w_full()
}
fn text(v: impl Into<String>, color: u32) -> Div {
    div()
        .text_sm()
        .text_color(rgb(color))
        .child(Into::<String>::into(v))
}
fn configured_profile(
    k: &str,
    selected: usize,
    preferences: &crate::pages::settings::Preferences,
) -> Profile {
    let prefs = preferences.applied();
    let mut profile = Profile::sample(k, selected);
    profile.baud = prefs.baud.to_string();
    profile.bits = prefs.data_bits;
    profile.parity = prefs.parity;
    profile.stop = prefs.stop;
    profile.flow = prefs.flow.min(2);
    profile.seconds = match k {
        "ble" => prefs.ble,
        "tcp" => prefs.tcp,
        _ => prefs.mqtt,
    }
    .to_string();

    profile
}
fn pick(k: &'static str, n: usize, label: &str, disabled: bool, cx: &mut Cx<'_>) -> Button {
    crate::ui::regular_button(Button::new(format!("discover-{k}-{n}")))
        .label(label.to_owned())
        .disabled(disabled)
        .on_click(crate::JanusApp::window_listener(
            cx,
            move |app, _, window, cx| {
                let prefs = app.preferences.applied();
                let selected = app.devices_ui.mock.land.get(k).map_or(0, |l| l.selected);
                let profile = configured_profile(k, selected, &app.preferences);
                let defaults = MockDefaults {
                    profile: Some(profile),
                    terminal: TerminalStartup::from(prefs),
                    folder: prefs.path.clone(),
                    raw: prefs.raw,
                    text: prefs.text,
                };
                let ui = &mut app.devices_ui;
                let land = ui.mock.land.entry(k.into()).or_default();
                if land.pending.is_some() && n != 101 {
                    return;
                }
                match n {
                    100 => ui.begin(k, defaults, window, cx),
                    101 => {
                        if let Some((id, _)) = land.pending.take() {
                            ui.requests.remove(k);
                            ui.mock.open_profiles.remove(&id);
                            ui.fields.remove(&id);
                            land.message = "已取消"
                        }
                    }
                    102 => {
                        if k == "ble" {
                            land.toggle_scan();
                            cx.notify();
                            return;
                        }
                        if k == "uart" && land.empty {
                            land.query.clear();
                            ui.searches.remove(k);
                        }
                        land.empty = false;
                        land.message = if k == "uart" { "已刷新" } else { "" };
                    }
                    103 => {
                        ui.expanded_examples
                            .insert(k, !ui.expanded_examples.get(k).copied().unwrap_or(false));
                    }
                    105 => {
                        let idx = land.selected;
                        // Reset only this draft. The next render immediately refills it.
                        ui.editors.remove(&(k, idx));
                        if land.message.is_empty()
                            || !land.empty && targets(k)[idx].failure.is_none()
                        {
                            land.message = "";
                        }
                    }
                    108 if k == "mqtt" && land.target_failure(k) => {
                        land.show_tls_check = !land.show_tls_check;
                    }
                    106 => {
                        land.empty = true;
                        land.message = "扫描失败，请刷新端口并检查访问权限"
                    }
                    107 => {
                        land.message = "所选设备已消失，请重新枚举";
                        land.empty = true;
                    }
                    110..=114 => {
                        if let Some((idx, profile)) = land.recent.get(n - 110).cloned() {
                            land.selected = idx;
                            land.empty = false;
                            land.query.clear();
                            ui.searches.remove(k);
                            ui.editors
                                .insert((k, idx), Editor::new(k, idx, profile, window, cx));
                            land.message = "已回填，尚未连接"
                        }
                    }
                    104 if k == "ble" => land.set_ble_empty(!land.empty),
                    104 => {
                        land.empty = !land.empty;
                        land.selected = 0;
                        if k == "uart" {
                            land.message = if land.empty {
                                "未发现可用串口，请检查数据线和驱动后重新扫描。"
                            } else {
                                ""
                            };
                            land.query.clear();
                            ui.searches.remove(k);
                        }
                    }
                    _ => {
                        land.show_tls_check = false;
                        land.selected = n;
                        land.message = ""
                    }
                }
                cx.notify()
            },
        ))
}
fn result_count(count: usize) -> String {
    if count == 1 {
        "1 result".into()
    } else {
        format!("{count} results")
    }
}

fn target_identity(detail: &str) -> &str {
    // A port's sample settings are not the user's next-open profile.
    detail
        .rsplit_once(" · ")
        .filter(|(_, v)| v.contains(" / "))
        .map_or(detail, |(id, _)| id)
}

// Preserve Editor::new's tab order. The shared profile controls pair the editable
// baud rate with its preset selector, even in the offline serial draft.
fn panel_grid(width: f32, kind: &str) -> Grid {
    Grid::new(
        width - 2. * space::MD,
        if kind == "mqtt" {
            Columns::TwentyFour
        } else {
            Columns::Twelve
        },
    )
}

fn details_width(grid: Grid, kind: &str) -> Option<f32> {
    let unit = if kind == "mqtt" { 2 } else { 1 };
    for right in [5, 6] {
        if grid.fits(&[
            ((12 - right) * unit, DISCOVERY_MIN_WIDTH),
            (right * unit, PARAMETERS_MIN_WIDTH),
        ]) {
            return Some(grid.span(right * unit));
        }
    }
    None
}

fn form_grid(width: f32) -> Grid {
    Grid::new(width - 2. * (space::LG + space::HAIRLINE), Columns::Twelve)
}

fn landing_form_grid(grid: Grid, kind: &str, native: bool, right: Option<f32>) -> Grid {
    let box_cost = 2. * (space::LG + space::HAIRLINE);
    let right = if kind == "tcp" && native { None } else { right };
    let width = if kind == "uart" || (kind == "tcp" && native) {
        grid.width() - box_cost
    } else if let Some(width) = right {
        width - box_cost
    } else if kind == "ble" && native {
        grid.width() - 4. * (space::SM + space::HAIRLINE)
    } else {
        // Compact details is a card inside the discovery card.
        grid.width() - 2. * box_cost
    };
    Grid::new(width, Columns::Twelve)
}

fn endpoint_width(grid: Grid) -> Option<f32> {
    grid.fits(&[(9, 200.), (3, PORT_MIN_WIDTH)])
        .then(|| grid.span(3))
}

fn landing_field_rows(kind: &str, target: usize) -> &'static [usize] {
    match (kind, target) {
        ("uart", _) | ("ble", 3) => &[],
        ("ble", _) => &[1],    // timeout
        ("tcp", _) => &[2, 1], // host + port, then timeout
        _ => &[2, 2],          // broker / port, client ID / keep alive
    }
}

fn landing(
    ui: &DeviceWorkspace,
    k: &'static str,
    t: &Tokens,
    en: bool,
    tcp_entry_grid: Option<Grid>,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let pick = |k: &'static str, n: usize, label: &str, disabled: bool, cx: &mut Cx<'_>| {
        pick(k, n, tr(en, label), disabled, cx)
    };
    let default = Default::default();
    let l = ui.mock.land.get(k).unwrap_or(&default);
    let busy = l.pending.is_some();
    let title = match k {
        "uart" => "连接串口",
        "ble" => "扫描与连接",
        "tcp" => "新建连接",
        "mqtt" => "连接代理",
        _ => "设备",
    };
    let (icon, list, summary) = match k {
        "uart" => (
            IconId::Uart,
            ["本机端口", "Local ports"],
            ["端口参数", "Port settings"],
        ),
        "ble" => (
            IconId::Ble,
            ["附近设备", "Nearby devices"],
            ["设备详情", "Device details"],
        ),
        "tcp" => (
            IconId::Tcp,
            ["连接配置", "Profiles"],
            ["TCP 客户端", "TCP client"],
        ),
        _ => (
            IconId::Mqtt,
            ["代理配置", "Broker profiles"],
            ["代理详情", "Broker details"],
        ),
    };
    let heading = |label: &str, icon| {
        line()
            .flex_shrink_0()
            .child(
                Icon::new(icon)
                    .size(px(control::INLINE_ICON))
                    .text_color(rgb(t.accent)),
            )
            .child(text(label, t.ink).font_weight(gpui_kit::FontWeight::SEMIBOLD))
    };
    let card = || connection_landing_card(t).min_w_0();
    let grid = panel_grid(ui.workspace_width, k);
    let right = details_width(grid, k);
    let compact = right.is_none();
    let root = || {
        div()
            .id(format!("device-discovery-{k}"))
            .flex()
            .flex_col()
            .size_full()
            .overflow_y_scroll()
            .p(px(space::MD))
            .children((!compact && !matches!(k, "uart" | "ble")).then(|| {
                heading(tr(en, title), icon)
                    .mb(px(space::MD))
                    .flex_shrink_0()
            }))
    };
    let layout = |page: Div,
                  details: Div,
                  rows: Div,
                  footer: Div,
                  reset: Button,
                  action: Button,
                  notice: Option<Div>| {
        if tcp_entry_grid.is_some() {
            return details
                .w_full()
                .flex_none()
                .children(notice)
                .child(footer)
                .child(
                    line()
                        .flex_shrink_0()
                        .child(reset)
                        .child(div().flex_1())
                        .child(action),
                )
                .into_any_element();
        }
        // The action row never scrolls with a tall editor or the discovery list.
        let root = root();
        let mut page = page;
        let content = if k == "ble" && ui.network.is_some() {
            let root = div()
                .id("ble-fixed")
                .flex()
                .p(px(space::MD))
                .overflow_hidden()
                .gap(px(grid.gutter()));
            let rows = rows.flex_1().min_h_0().overflow_hidden();
            if compact {
                root.child(
                    page.min_h_0()
                        .min_w_0()
                        .gap(px(space::SM))
                        .p(px(space::SM))
                        .children(notice)
                        .child(details.w_full().gap(px(space::XS)).p(px(space::SM)))
                        .child(rows)
                        .child(footer),
                )
            } else {
                root.child(page.min_h_0().child(rows).child(footer))
                    .child(details.children(notice))
            }
        } else if k == "tcp" && ui.network.is_some() {
            // The TCP entry owns one shared connections/server List below the form.
            root.child(details.w_full().flex_none().children(notice).child(footer))
        } else if k == "uart" {
            page = page
                .flex_none()
                .w_full()
                .children(notice)
                .child(details)
                .child(footer);
            root.child(page)
                .children((!l.recent.is_empty()).then(|| card().mt(px(grid.gutter())).child(rows)))
        } else if compact {
            root.child(
                page.flex_none()
                    .w_full()
                    .children(notice)
                    .child(details.w_full())
                    .child(rows)
                    .child(footer),
            )
        } else {
            root.child(
                div()
                    .flex_grow(1.)
                    .flex_shrink_0()
                    .flex()
                    .flex_wrap()
                    .gap(px(grid.gutter()))
                    .w_full()
                    .child(page.child(rows).child(div().flex_1()).child(footer))
                    .child(details.children(notice)),
            )
        };
        col()
            .size_full()
            .gap_0()
            .child(content.flex_1().min_h_0())
            .child(
                line()
                    .flex_shrink_0()
                    .px(px(space::MD))
                    .py(px(space::SM))
                    .border_t_1()
                    .border_color(rgb(t.line))
                    .child(reset)
                    .child(div().flex_1())
                    .child(action),
            )
            .into_any_element()
    };
    if let Some(net) = &ui.network {
        let page = card()
            .flex_1()
            .min_w_0()
            .child(heading(list[en as usize], icon));
        let details = card()
            .w(px(right.unwrap_or_else(|| grid.width())))
            .flex_shrink_0()
            .children(tcp_entry_grid.is_none().then(|| {
                heading(summary[en as usize], IconId::Settings)
                    .pb(px(space::SM))
                    .border_b_1()
                    .border_color(rgb(t.line))
            }));
        let (page, details, rows, footer, reset, action, notice) =
            net.landing(ui, k, page, details, t, en, tcp_entry_grid, cx);
        return layout(page, details, rows, footer, reset, action, notice);
    }
    let mut bar = heading(list[en as usize], icon)
        .gap(px(space::MD))
        .child(div().flex_1());
    if k == "uart" && !l.empty {
        bar = uart_picker::picker(ui, en, busy, t, l.selected);
    }
    if matches!(k, "uart" | "ble") {
        bar = bar.child(pick(
            k,
            102,
            if k == "uart" {
                if l.empty {
                    "重新扫描"
                } else {
                    "刷新端口"
                }
            } else if l.scan {
                if en { "Pause scan" } else { "暂停扫描" }
            } else if l.scan_paused() {
                if en { "Resume scan" } else { "继续扫描" }
            } else {
                "扫描设备"
            },
            busy,
            cx,
        ));
    }
    let more = ui.expanded_examples.get(k).copied().unwrap_or(false);
    let mut examples = line().child(pick(
        k,
        104,
        if l.empty {
            "恢复列表"
        } else if k == "ble" {
            ["模拟零发现", "Simulate zero devices"][en as usize]
        } else {
            "模拟空列表"
        },
        busy,
        cx,
    ));
    if k == "uart" {
        examples = examples
            .child(pick(k, 106, "扫描错误", busy, cx))
            .child(pick(k, 107, "模拟移除", busy, cx));
    }
    let mut page = card().flex_1().min_w_0().child(bar);
    if compact {
        page = page.gap(px(space::MD));
    }
    if k == "ble" && l.scan_gen > 0 {
        page = page.child(text(l.scan_label(en), t.ink_muted));
    }
    // Keep the denial and its recovery action together above the fold.
    let target_failure = l.target_failure(k);
    if (k == "uart" && l.empty) || target_failure {
        let mut alert = line()
            .flex_shrink_0()
            .px(px(space::SM))
            .py(px(space::XS))
            .child(
                Icon::new(icon)
                    .size(px(control::INLINE_ICON))
                    .text_color(rgb(t.danger)),
            )
            .child(text(tr(en, l.message), t.danger).flex_1().min_w_0());
        if k == "mqtt" {
            alert = alert.child(pick(
                k,
                108,
                if l.show_tls_check {
                    "收起检查"
                } else {
                    "检查证书"
                },
                false,
                cx,
            ));
        }
        page = page.child(alert);
        if k == "mqtt" && l.show_tls_check {
            // Read-only guidance for the rejected fixture, not a network inspection.
            page = page.child(
                col()
                    .flex_shrink_0()
                    .bg(crate::theme::glass::fill(
                        *t,
                        t.background,
                        crate::theme::glass::Layer::Preview,
                    ))
                    .rounded(crate::ui::design::corner::MD)
                    .p(px(space::SM))
                    .child(text(tr(en, "检查证书 · 只读模拟"), t.ink))
                    .child(text(
                        tr(
                            en,
                            "请核对代理地址和证书中的主机名。未建立连接，未发送凭据。",
                        ),
                        t.ink_muted,
                    )),
            );
        }
    }
    if let Some(e) = ui.searches.get(k)
        && k != "uart"
    {
        page = page.child(
            profile_form::parameter_input(e)
                .aria_label(tr(en, "搜索名称、端口或地址"))
                .disabled(busy)
                .cleanable(true),
        )
    }
    let visible = |i: usize| k != "ble" || l.scan_gen == 0 || i < l.results;
    let count = if l.empty {
        0
    } else {
        targets(k)
            .iter()
            .enumerate()
            .filter(|(i, t)| visible(*i) && matches_query(t, &l.query))
            .count()
    };
    let toggle = pick(
        k,
        103,
        match (more, en) {
            (true, true) => "Hide scenarios",
            (true, false) => "收起示例",
            (false, true) => "Scenarios",
            (false, false) => "模拟示例",
        },
        busy,
        cx,
    )
    .ghost();
    let mut footer = line()
        .flex_shrink_0()
        .pt(px(space::SM))
        .border_t_1()
        .border_color(rgb(t.line))
        .child(text(
            if en {
                result_count(count)
            } else {
                format!("{count} 项")
            },
            t.ink_muted,
        ))
        .child(div().flex_1())
        .child(toggle);
    if more || (l.empty && !matches!(k, "uart" | "ble")) {
        footer = footer.child(examples);
    }
    if !busy && count == 0 {
        if k == "uart" && l.empty {
            page = page.child(line().child(pick(
                k,
                105,
                if en { "Reset defaults" } else { "恢复默认" },
                false,
                cx,
            )));
            if let Some(editor) = ui.editors.get(&(k, l.selected)) {
                page = page.child(text(
                    tr(en, "未选择串口 · 离线参数草稿 · 不建立连接"),
                    t.ink,
                ));
                page = page.child(profile_form::editor_controls(
                    editor, k, l.selected, busy, en, cx,
                ));
            }
            return root()
                .child(page.flex_none().w_full().child(footer))
                .into_any_element();
        }
        return root()
            .child(
                page.w_full()
                    .child(footer)
                    .children((l.empty && !l.message.is_empty()).then(|| text(tr(en, l.message), t.danger)))
                    .child(text(
                        if k == "ble" && l.empty {
                            [
                                "模拟扫描未发现设备。请重新扫描或恢复示例列表。",
                                "No devices found in this mock scan. Scan again or restore the demo list.",
                            ][en as usize]
                        } else if k == "ble" && l.scan {
                            [
                                "正在查找附近的匹配设备…",
                                "Looking for matching devices nearby…",
                            ][en as usize]
                        } else if k == "ble" && l.scan_paused() && l.results == 0 {
                            [
                                "继续扫描以查找附近设备。",
                                "Resume scanning to find nearby devices.",
                            ][en as usize]
                        } else if k == "ble" {
                            [
                                "未发现匹配设备，请重新扫描或清除筛选。",
                                "No matching devices. Scan again or clear the filter.",
                            ][en as usize]
                        } else {
                            tr(en, "未发现匹配目标，请刷新或重置筛选。")
                        },
                        t.ink_muted,
                    )),
            )
            .into_any_element();
    }
    let spacing = if compact {
        col().gap(px(space::XS))
    } else {
        col().gap(px(space::MD))
    };
    let mut rows = spacing.flex_shrink_0();
    if k != "uart" {
        rows = rows.child(
            line()
                .bg(crate::theme::glass::fill(
                    *t,
                    t.background,
                    crate::theme::glass::Layer::Preview,
                ))
                .rounded(crate::ui::design::corner::MD)
                .px(px(space::SM))
                .py(px(space::XS))
                .child(text(
                    if en {
                        "Target / Device"
                    } else {
                        "目标 / 设备"
                    },
                    t.ink_muted,
                ))
                .child(div().flex_1())
                .child(
                    text(if en { "Status" } else { "状态" }, t.ink_muted)
                        .w(px(STATUS_COLUMN_WIDTH)),
                ),
        );
        for (i, target) in targets(k).iter().enumerate() {
            if !visible(i) || !matches_query(target, &l.query) {
                continue;
            }
            let identity = if compact {
                div().flex().items_center().gap(px(space::SM))
            } else {
                col().gap(px(space::XS)).items_start()
            };
            rows = rows.child(
                line()
                    .px(px(space::SM))
                    .py(px(t.density.padding(if compact {
                        space::XXS
                    } else {
                        space::SM
                    })))
                    .rounded(crate::ui::design::corner::MD)
                    .bg(crate::theme::glass::fill(
                        *t,
                        if l.selected == i {
                            t.accent_soft
                        } else {
                            t.surface
                        },
                        if l.selected == i {
                            crate::theme::glass::Layer::Input
                        } else {
                            crate::theme::glass::Layer::Preview
                        },
                    ))
                    .child(
                        Icon::new(icon)
                            .size(px(control::INLINE_ICON))
                            .text_color(rgb(t.accent)),
                    )
                    .child(
                        identity
                            .min_w_0()
                            .flex_1()
                            .child(pick(k, i, target.name, busy, cx).ghost().flex_shrink_0())
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(t.ink_muted))
                                    .child(tr(en, target.detail)),
                            ),
                    )
                    .child(
                        text(
                            if target.failure.is_some() {
                                ["状态未知", "Unknown"][en as usize]
                            } else {
                                ["可用", "Available"][en as usize]
                            },
                            if target.failure.is_some() {
                                t.warn
                            } else {
                                t.ok
                            },
                        )
                        .w(px(STATUS_COLUMN_WIDTH)),
                    ),
            )
        }
    }
    let target = &targets(k)[l.selected];
    let mut details = if k == "uart" {
        col().gap(px(space::MD)).flex_shrink_0()
    } else {
        card()
            .w(px(right.unwrap_or_else(|| grid.width())))
            .flex_shrink_0()
            .child(
                heading(summary[en as usize], IconId::Settings)
                    .pb(px(space::SM))
                    .border_b_1()
                    .border_color(rgb(t.line)),
            )
            .child(
                div()
                    .text_lg()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .text_color(rgb(t.ink))
                    .child(tr(en, target.name)),
            )
            .child(text(tr(en, target.detail), t.ink_muted))
    };
    let editor = ui.editors.get(&(k, l.selected));
    if let Some(editor) = editor {
        details = editor.parameter_rows(
            details,
            landing_form_grid(grid, k, ui.network.is_some(), right),
            landing_field_rows(k, l.selected),
            busy,
            en,
            t,
        );
        if k != "ble" || l.selected == 3 {
            details = details.child(profile_form::editor_controls(
                editor, k, l.selected, busy, en, cx,
            ));
        }
    }
    if !l.recent.is_empty() {
        let mut recent = line().child(text(tr(en, "最近 · 点击回填"), t.ink_muted));
        for (i, (index, p)) in l.recent.iter().take(3).enumerate() {
            let brief = match k {
                "uart" => format!(
                    "{} · {} / {}",
                    targets(k)[*index].name,
                    p.baud,
                    p.frame_shorthand()
                ),
                "ble" => targets(k)[*index].name.to_owned(),
                _ => format!("{}:{}", p.host, p.port),
            };
            recent = recent.child(pick(k, 110 + i, &brief, false, cx));
        }
        rows = rows.child(recent)
    }
    let msg = if busy {
        "正在模拟连接…"
    } else {
        l.message
    };
    let action = if busy {
        pick(k, 101, "取消连接", false, cx)
    } else {
        pick(
            k,
            100,
            match (k, l.selected) {
                ("tcp", 1) => "模拟开始监听",
                ("mqtt" | "tcp", _) if target_failure => "模拟重试",
                ("uart", _) => "模拟打开串口",
                _ => "模拟连接",
            },
            !visible(l.selected) || !matches_query(target, &l.query),
            cx,
        )
        .with_variant(ButtonVariant::Primary)
    };
    let reset = pick(
        k,
        105,
        if en { "Reset defaults" } else { "恢复默认" },
        busy,
        cx,
    );
    let notice = (!target_failure && !msg.is_empty()).then(|| {
        text(
            tr(en, msg),
            if busy || matches!(msg, "已刷新" | "已取消" | "已回填，尚未连接") {
                t.ink_muted
            } else {
                t.danger
            },
        )
    });
    layout(page, details, rows, footer, reset, action, notice)
}
fn automation_target_title(
    kind: &str,
    identity: Option<&janus_services::automation_plans::DeviceIdentity>,
    applied_link: Option<&str>,
) -> Option<String> {
    use janus_services::automation_plans::DeviceIdentity;
    match (kind, identity) {
        ("uart", Some(DeviceIdentity::Uart { port })) => Some(port.clone()),
        ("uart", _) => None,
        _ => applied_link.map(str::to_owned),
    }
}
fn automation_button(s: &Session, expanded: bool, en: bool, cx: &mut Cx<'_>) -> AnyElement {
    use gpui_kit::{
        Anchor,
        component::menu::{DropdownMenu, PopupMenuItem},
    };
    let (id, epoch) = (s.id, s.epoch);
    let name = move |zh, english| if en { english } else { zh };
    let label = name("自动化", "Automation");
    let app = cx.weak_entity();
    let b = crate::ui::regular_button(Button::new(format!("automation-open-{id}-{epoch}")))
        .ghost()
        .disabled(!s.online)
        .accessibility_label(label);
    let glyph = Icon::new(IconId::Queue);
    let b = if expanded {
        terminal_toolbar::named_contents(b, glyph, label)
    } else {
        b.w(px(control::FORM))
            .tooltip(label)
            .child(glyph.size(px(control::INLINE_ICON)))
    };
    b.dropdown_menu_with_anchor(Anchor::BottomRight, move |mut menu, w, cx| {
        let Some(model) = app.upgrade() else {
            return menu;
        };
        let model = model.read(cx);
        let items = model.automation_items(id, epoch, cx);
        let lua_available = model.automation_lua_available();
        let saved = quick_panel::saved_actions(model, id, epoch, &items, cx);
        menu = quick_panel::add_catalog(menu, (id, epoch), en, w, cx, app.clone());
        let categories = [
            name("定时发送", "Timer"),
            name("命令与序列", "Commands & sequences"),
            name("自动回复", "Auto reply"),
            name("Lua 脚本", "Lua scripts"),
        ];
        for (section, category) in categories.into_iter().enumerate() {
            if section == 3 && !lua_available {
                continue;
            }
            let category_items: Vec<_> = items
                .iter()
                .filter(|(kind, _, _)| *kind == section)
                .cloned()
                .collect();
            let weak = app.clone();
            let saved = saved.clone();
            menu = menu.submenu(category, w, cx, move |mut list, _, _| {
                if category_items.is_empty() {
                    return list.label(name("暂无已保存项目", "No saved items"));
                }
                list = list.max_h(px(control::FORM * 8.)).scrollable(true);
                for (_, item_id, display) in &category_items {
                    let weak = weak.clone();
                    let item_id = item_id.clone();
                    let intent = saved.get(&item_id).cloned();
                    let display = if intent.is_some() {
                        format!("{} · {}", name("运行", "Run"), display)
                    } else {
                        display.clone()
                    };
                    list = list.item(PopupMenuItem::new(display).on_click(move |_, w, cx| {
                        let _ = weak.update(cx, |app, cx| {
                            app.with_session_window(w, cx, |app, w, cx| {
                                if let Some(intent) = intent.as_ref() {
                                    quick_panel::start_saved(intent, app, cx);
                                } else {
                                    app.open_automation_item(id, epoch, section, &item_id, w, cx);
                                }
                            });
                        });
                    }));
                }
                list
            });
        }
        let weak = app.clone();
        menu.separator().item(
            PopupMenuItem::new(name("添加或管理自动化", "Add or manage automation")).on_click(
                move |_, w, cx| {
                    let _ = weak.update(cx, |app, cx| {
                        app.with_session_window(w, cx, |app, w, cx| {
                            app.open_automation(id, epoch, w, cx)
                        });
                    });
                },
            ),
        )
    })
    .into_any_element()
}

fn action(s: &Session, a: Action, label: &str, disabled: bool, cx: &mut Cx<'_>) -> Button {
    action_with_icon(s, a, label, disabled, None, cx)
}
fn action_with_icon(
    s: &Session,
    a: Action,
    label: &str,
    disabled: bool,
    glyph: Option<IconId>,
    cx: &mut Cx<'_>,
) -> Button {
    let button = Button::new(action_id(s.id, a))
        .small()
        .h(px(control::TERMINAL));
    let icon = match a {
        Action::Pause => Some(if s.paused.is_some() {
            IconId::Resume
        } else {
            IconId::Pause
        }),
        Action::Clear => Some(IconId::ClearScreen),
        Action::Find => Some(IconId::Search),
        Action::Preview => Some(IconId::Export),
        Action::Config => Some(IconId::Settings),
        Action::Recorder => Some(IconId::Record),
        Action::Send => Some(IconId::Send),
        Action::HistoryList => Some(IconId::History),
        Action::Repeat => Some(IconId::Loopback),
        Action::Connection if !s.online => Some(IconId::Retry),
        _ => None,
    };
    let button = match glyph.or(icon) {
        Some(i) => {
            let icon_only = matches!(a, Action::HistoryList | Action::Repeat);
            let b = button
                .accessibility_label(label.to_owned())
                .child(Icon::new(i).size(px(control::INLINE_ICON)));
            if icon_only {
                b.ghost()
                    .w(px(composer_height(TERMINAL_LINE_MIN, 1)))
                    .tooltip(label.to_owned())
            } else {
                b.child(label.to_owned())
            }
        }
        None => button.label(label.to_owned()),
    };
    attach_terminal_action(button, s, a, disabled, cx)
}
fn action_id(id: u64, a: Action) -> String {
    if matches!(a, Action::Display(_)) {
        format!("terminal-{id}-Display")
    } else if matches!(a, Action::Format(_)) {
        format!("terminal-{id}-SendFormat")
    } else {
        format!("terminal-{id}-{a:?}")
    }
}
fn attach_terminal_action(
    button: Button,
    s: &Session,
    a: Action,
    disabled: bool,
    cx: &mut Cx<'_>,
) -> Button {
    let (id, epoch) = (s.id, s.epoch);
    let inline_peer = s.hidden_tcp_peer;
    let stamp = s.network.as_ref().and_then(|link| link.inline_selection);
    let disabled = disabled
        || (s.hardware
            && matches!(a, Action::Config)
            && !session_params::available(s)
            && !s.network.as_ref().is_some_and(|link| link.gatt.is_some()));
    button
        .disabled(disabled)
        .on_click(crate::JanusApp::window_listener(
            cx,
            move |app, _, w, cx| {
                let origin = stamp.map(|stamp| (stamp, w.window_handle()));
                if inline_peer
                    && !origin.is_some_and(|(stamp, handle)| {
                        app.inline_tcp_terminal_origin_current(id, stamp, handle)
                    })
                {
                    return;
                }
                if matches!(a, Action::Find) {
                    log_filter_ui::open_captured(app, id, epoch, w, cx);
                    return;
                }
                if matches!(a, Action::Preview) && !app.is_mock() {
                    export::terminal(app, id, epoch, origin, cx);
                    return;
                }
                app.console_action(id, epoch, a, w, cx);
                cx.notify()
            },
        ))
}
fn panel(s: &Session, f: &Fields, t: &Tokens, en: bool, cx: &mut Cx<'_>) -> AnyElement {
    // Shield the whole card (including padding), but let short viewports scroll.
    let mut content = col()
        .block_mouse_except_scroll()
        .p(px(space::LG))
        .bg(rgb(t.surface))
        .border_1()
        .border_color(rgb(t.line))
        .rounded(crate::ui::design::corner::LG)
        .when(true, |el| {
            crate::theme::glass::surface(el, *t, crate::theme::glass::Layer::Dialog)
        })
        .max_w(px(DIALOG_MAX_WIDTH));
    let b = |act, n: &str, off, cx: &mut Cx<'_>| {
        crate::ui::regular_button(action(s, act, tr(en, n), off, cx))
    };
    if s.panel == Some(Panel::Certificate) {
        content = content
            .child(text(tr(en, "检查证书 · 只读模拟"), t.ink))
            .child(text(
                format!("{}:{} · TLS", s.profile.host, s.profile.port),
                t.ink,
            ))
            .child(text(tr(en, s.mqtt_tls_failure().unwrap_or("")), t.danger))
            .child(text(
                tr(
                    en,
                    "请核对代理地址和证书中的主机名。未建立连接，未发送凭据。",
                ),
                t.ink_muted,
            ))
            .child(b(Action::Dismiss, "返回收发", false, cx));
    } else if s.panel == Some(Panel::Gatt) {
        let (service, rx, tx) = if s.target == 1 {
            ("FFE0", "FFE1", "FFE2")
        } else {
            ("FFF0", "FFF1", "FFF2")
        };
        let section = |title: String| {
            text(title, t.ink)
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .px(px(space::SM))
                .py(px(space::XS))
                .bg(crate::theme::glass::fill(
                    *t,
                    t.background,
                    crate::theme::glass::Layer::Preview,
                ))
                .rounded(crate::ui::design::corner::MD)
        };
        content = content
            .gap(px(space::FORM_GAP))
            .max_w(px(GATT_DIALOG_MAX_WIDTH))
            .child(text(
                format!(
                    "GATT · {} · MTU {} · {}",
                    s.name(),
                    s.mtu(),
                    tr(en, "仅当前设备")
                ),
                t.ink,
            ))
            .child(section("180F   Battery Service".into()))
            .child(
                line()
                    .child(text("2A19   Battery Level · Read only", t.ink))
                    .child(div().flex_1())
                    .child(text(
                        if f.tools.read_battery {
                            "0x57 · 87%"
                        } else {
                            tr(en, "未读取")
                        },
                        t.ok,
                    ))
                    .child(b(Action::Read, "读取", !s.online, cx)),
            )
            .child(section(format!("{service}   UART Service")))
            .child(
                profile_form::row()
                    .items_end()
                    .child(profile_form::field(
                        &format!("{rx}   RX"),
                        panel_selector(s, Field::Rx, en, cx),
                    ))
                    .child(b(
                        Action::Notify,
                        if s.notify {
                            "取消订阅"
                        } else {
                            "订阅通知"
                        },
                        !s.online,
                        cx,
                    )),
            )
            .child(
                profile_form::row()
                    .child(profile_form::field(
                        &format!("{tx}   TX"),
                        panel_selector(s, Field::Route, en, cx),
                    ))
                    .child(profile_form::field(
                        if en { "Write mode" } else { "写入方式" },
                        panel_selector(s, Field::Write, en, cx),
                    )),
            )
            .child(text(
                format!(
                    "{} · {} {} B",
                    route_caption(s, en),
                    tr(en, "单次最多"),
                    s.mtu() - 3
                ),
                t.accent,
            ))
            .child(text(
                tr(en, "Indicate 确认不代表业务应答。切换实例不发送数据。"),
                t.ink_muted,
            ))
            .child(b(Action::Dismiss, "返回收发", false, cx));
    } else if s.panel == Some(Panel::Subscriptions) {
        let frame = content.max_h_full().min_h_0().child(
            div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(space::SM))
                .child(
                    text(
                        format!(
                            "{} · {}",
                            if en {
                                "Subscriptions"
                            } else {
                                "订阅与确认"
                            },
                            s.name()
                        ),
                        t.ink,
                    )
                    .flex_1()
                    .min_w_0()
                    .truncate(),
                )
                .child(b(
                    Action::Dismiss,
                    if en {
                        "Back to terminal"
                    } else {
                        "返回收发"
                    },
                    false,
                    cx,
                )),
        );
        let mut content_body = col()
            .flex_shrink_0()
            .child(profile_form::parameter_input(&f.filter).aria_label(tr(en, "订阅过滤器")))
            .child(
                line()
                    .child(panel_selector(s, Field::Request, en, cx))
                    .child(b(
                        Action::Subscribe,
                        if f.tools.editing.is_some() {
                            "提交修改"
                        } else {
                            "订阅"
                        },
                        !s.online,
                        cx,
                    ))
                    .children(
                        f.tools
                            .editing
                            .map(|_| b(Action::CancelEdit, "取消修改", false, cx)),
                    )
                    .child(b(Action::Denied, "模拟未授权", !s.online, cx)),
            );
        content_body = content_body.child(text(
            tr(en, "+ 独占一层，# 仅可独占末层；发布主题不能含 + 或 #。"),
            t.ink_muted,
        ));
        let columns = |name: String, requested: String, granted: String, state: &str, color| {
            line()
                .child(
                    div()
                        .w(px(SUBSCRIPTION_NAME_WIDTH[en as usize]))
                        .truncate()
                        .text_sm()
                        .child(name),
                )
                .child(text(requested, t.ink_muted).w(px(SUBSCRIPTION_QOS_WIDTH)))
                .child(text(granted, t.ink_muted).w(px(SUBSCRIPTION_QOS_WIDTH)))
                .child(text(state, color).w(px(SUBSCRIPTION_STATE_WIDTH)))
        };
        content_body = content_body.child(
            columns(
                tr(en, "过滤器").into(),
                tr(en, "请求").into(),
                tr(en, "授予").into(),
                "SUBACK",
                t.ink_muted,
            )
            .bg(crate::theme::glass::fill(
                *t,
                t.background,
                crate::theme::glass::Layer::Preview,
            )),
        );
        for (i, r) in s.subscriptions.iter().enumerate() {
            let row = columns(
                r.filter.clone(),
                format!("QoS {}", r.requested),
                r.granted.map_or("—".into(), |n| format!("QoS {n}")),
                tr(en, r.status()),
                if r.pending {
                    t.warn
                } else if r.granted.is_some() {
                    t.ok
                } else {
                    t.danger
                },
            );
            content_body = content_body.child(if r.pending {
                row.child(b(Action::ConfirmSub(i), "模拟 SUBACK", !s.online, cx))
            } else {
                row.child(b(Action::EditFilter(i), "修改", !s.online, cx))
                    .child(b(
                        Action::Remove(i),
                        if r.granted.is_some() {
                            "退订"
                        } else {
                            "移除"
                        },
                        false,
                        cx,
                    ))
            });
        }
        content_body = content_body
            .child(text(tr(en, s.error), t.danger))
            .child(text(
                format!("{} · {} · QoS 1", tr(en, "在途消息"), s.applied),
                t.ink,
            ));
        if let Some(id) = f.tools.ack_done {
            content_body =
                content_body.child(text(format!("#{id} {}", tr(en, "已收到 PUBACK")), t.ok));
        }
        if let Some(id) = f.tools.ack_pending {
            content_body =
                content_body.child(text(format!("#{id} {}", tr(en, "等待 PUBACK")), t.warn));
        }
        content_body = content_body
            .child(
                line()
                    .child(b(
                        Action::QueuePublish,
                        "模拟发布 status",
                        !s.online || f.tools.ack_pending.is_some(),
                        cx,
                    ))
                    .child(b(
                        Action::Acknowledge,
                        "模拟 PUBACK",
                        f.tools.ack_pending.is_none(),
                        cx,
                    )),
            )
            .child(text(
                tr(en, "代理确认不代表应用已处理。QoS 0 不等待 PUBACK。"),
                t.ink_muted,
            ));
        // Scroll one intrinsic-height column, not the header or the individual rows.
        content = frame.child(
            div()
                .id(("mqtt-subscription-body", s.id))
                .w_full()
                .min_h_0()
                .overflow_y_scroll()
                .py(px(space::XS))
                .child(content_body),
        );
    } else if s.panel == Some(Panel::Config) && session_params::available(s) {
        content = session_params::render(content, s, f, t, en, cx);
    } else if s.panel == Some(Panel::Config)
        && let Some(link) = &s.network
        && let Some(gatt) = &link.gatt
    {
        content = content
            .gap(px(space::MD))
            .w_full()
            .child(text(
                if en {
                    "Current GATT route"
                } else {
                    "当前收发特征"
                },
                t.ink_muted,
            ))
            .child(text(link.ble_route.clone().unwrap_or_default(), t.ink))
            .child(text(
                if en {
                    "Next connection"
                } else {
                    "下次连接生效"
                },
                t.ink_muted,
            ))
            .child(gatt.fields(en, false, t, false))
            .child(b(
                Action::Dismiss,
                if en { "Done" } else { "完成" },
                false,
                cx,
            ));
    } else if s.panel == Some(Panel::Config) {
        use gpui_kit::component::{scroll::ScrollableElement, tooltip::Tooltip};
        let serial = s.kind == "uart" || (s.kind == "ble" && !s.native_ble());
        content = content
            .max_w(px(PARAMETER_DIALOG_MAX_WIDTH))
            .px(px(space::LG))
            .py(px(space::MD))
            .gap(px(space::NAV_INSET))
            .max_h_full()
            .min_h_0();
        let (field, note) = match s.kind {
            "uart" => ("波特率", "1.5 停止位仅支持 5 数据位 · 硬件流控接管 RTS"),
            "ble" if s.native_ble() => (
                "连接超时 · 1–120 秒",
                "GATT · 按服务与特征实例选择读写，重连后重新发现",
            ),
            "ble" => ("控制串口波特率", "AT 命令 · CRLF · 异步事件独立显示"),
            "tcp" => ("端口 · 1–65535", "分帧仅影响接收显示 · 不自动补发"),
            _ => (
                "发布主题 · 不允许通配符",
                "TLS 证书与主机名校验 · 身份凭据 ••••••",
            ),
        };
        let field = tr(en, field);
        let mut hint = tr(en, note).to_string();
        if serial {
            hint = format!(
                "{field} · {}{} / {}\n{hint}\n{}",
                tr(en, "当前："),
                s.applied,
                s.profile.frame_shorthand(),
                tr(en, "流控与分帧 · LF 最大 4096 B · 切换分帧清除半帧")
            );
        }
        content = content.child(
            line()
                .justify_between()
                .flex_shrink_0()
                .gap(px(space::FORM_GAP))
                .child(
                    text(
                        format!(
                            "{}  /  {}  ·  {}",
                            tr(en, "参数"),
                            s.kind.to_uppercase(),
                            tr(en, s.name())
                        ),
                        t.ink,
                    )
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .id(("parameter-summary", s.id))
                    .tooltip(move |w, cx| Tooltip::new(hint.clone()).build(w, cx)),
                )
                .child(
                    b(
                        Action::Advanced,
                        if f.tools.advanced {
                            "返回基础参数"
                        } else {
                            "高级参数"
                        },
                        false,
                        cx,
                    )
                    .ghost(),
                ),
        );
        let mut body = col().flex_none().gap(px(space::MD));
        if !serial {
            body = body.child(
                col()
                    .gap(px(space::XS))
                    .child(text(
                        if targets(s.kind)[s.target].failure.is_some() {
                            tr(en, "配置草稿 · 未建立连接")
                        } else {
                            tr(en, targets(s.kind)[s.target].detail)
                        },
                        t.ink_muted,
                    ))
                    .child(text(
                        match s.kind {
                            "tcp" => format!(
                                "{}:{} · {} {} s · {}",
                                s.profile.host,
                                s.profile.port,
                                tr(en, "超时"),
                                s.profile.seconds,
                                tr(en, &s.profile.caption(OptionKey::Keepalive))
                            ),
                            "mqtt" => format!(
                                "{}:{} · {} · {} {} s · {}",
                                s.profile.host,
                                s.profile.port,
                                s.profile.client,
                                tr(en, "心跳"),
                                s.profile.seconds,
                                tr(en, &s.profile.caption(OptionKey::Tls))
                            ),
                            _ => tr(en, note).to_owned(),
                        },
                        t.ink_muted,
                    ))
                    .child(text(
                        format!("{field}    {}{}", tr(en, "当前："), s.applied),
                        t.ink,
                    )),
            );
            body = body.child(profile_form::parameter_input(&f.config).aria_label(field));
        }
        if serial || (f.tools.advanced && !s.native_ble()) {
            body = body.child(profile_form::session_controls(s, f, en, cx));
        }
        if f.tools.advanced && !serial {
            let section = col()
                .gap(px(space::NAV_INSET))
                .border_t_1()
                .border_color(rgb(t.line))
                .pt(px(space::MD));
            body = body.child(match s.kind {
                "ble" if s.native_ble() => section
                    .child(text(
                        format!(
                            "{} · MTU {} · {} {} B · {}",
                            tr(en, "写入与通知"),
                            s.mtu(),
                            tr(en, "单次上限"),
                            s.mtu() - 3,
                            tr(en, "PHY 由系统管理")
                        ),
                        t.accent,
                    ))
                    .child(
                        profile_form::row()
                            .child(profile_form::field(
                                if en { "Write mode" } else { "写入方式" },
                                panel_selector(s, Field::StageWrite(f.tools.command), en, cx),
                            ))
                            .child(profile_form::field(
                                if en {
                                    "Notification mode"
                                } else {
                                    "通知方式"
                                },
                                panel_selector(s, Field::StageRx(f.tools.indicate), en, cx),
                            )),
                    ),
                "mqtt" => section
                    .child(text(
                        tr(en, "身份与 TLS · 系统凭据引用 · 不记录密码或私钥"),
                        t.accent,
                    ))
                    .child(text(
                        if s.staged.tls {
                            tr(en, "证书链与主机名校验 · 系统信任库")
                        } else {
                            tr(en, "明文模式不可携带身份凭据")
                        },
                        t.warn,
                    )),
                "tcp" => section
                    .child(text(
                        tr(en, "超时与分帧 · LF 最大 4096 B · 原始块保留读取边界"),
                        t.accent,
                    ))
                    .child(text(
                        tr(en, "TCP 读取边界不是消息边界，断线不补发。"),
                        t.ink_muted,
                    )),
                _ => section,
            });
        }
        content = content.child(
            div()
                .id(("parameter-body", s.id))
                .min_h_0()
                .w_full()
                .py(px(space::XS))
                .child(body)
                .overflow_y_scrollbar(),
        );
        if !s.hardware
            && let Some(notice) = s.config_notice()
        {
            content = content.child(text(tr(en, notice), t.danger));
        }
        content = content.child(
            line()
                .justify_end()
                .flex_shrink_0()
                .gap(px(space::FORM_GAP))
                .border_t_1()
                .border_color(rgb(t.line))
                .pt(px(space::SM))
                .child(b(
                    Action::Dismiss,
                    if s.discard { "确认放弃" } else { "取消" },
                    false,
                    cx,
                ))
                .child(
                    b(Action::Apply, "应用模拟参数", !s.online, cx)
                        .with_variant(ButtonVariant::Primary),
                ),
        );
    } else if let Some(capture) = &f.capture {
        content = content.child(capture.panel(s, t, en, cx));
    } else {
        let r = &s.recording;
        content = content
            .child(text(
                format!(
                    "{}  /  {} · RX + TX",
                    if en { "Live recording" } else { "实时记录" },
                    s.name()
                ),
                t.ink,
            ))
            .child(text(
                tr(en, "仅模拟，不写磁盘。原始数据和文本可能包含敏感内容。").to_owned(),
                t.warn,
            ));
        for (i, sink) in r.sinks.iter().enumerate() {
            let format = if i == 0 {
                "原始（二进制） .bin + .idx"
            } else {
                "字符串（UTF-8） .txt"
            };
            content = content.child(
                line()
                    .child({
                        let id = s.id;
                        let epoch = s.epoch;
                        Checkbox::new(format!("rec-{id}-{i}"))
                            .h(px(control::FORM))
                            .label(tr(en, format))
                            .checked(sink.selected)
                            .disabled(r.locked())
                            .on_change(crate::JanusApp::window_listener(
                                cx,
                                move |app, _, w, cx| {
                                    app.devices_ui.action(id, epoch, Action::Choose(i), w, cx);
                                    cx.notify();
                                },
                            ))
                    })
                    .child(text(
                        format!(
                            "{:.2} KiB · 段 {} · 确认 #{}",
                            sink.bytes as f64 / 1024.,
                            sink.segment,
                            sink.synced
                        ),
                        t.ink_muted,
                    )),
            );
            if let Some(err) = sink.failure {
                content = content.child(text(format!("{format}：{err}，存在缺口"), t.danger))
            }
        }
        content = content.child(text(
            tr(en, "目标目录 · 运行时锁定").to_owned(),
            t.ink_muted,
        ));
        if r.locked() {
            content = content.child(text(r.folder.clone(), t.ink))
        } else {
            content = content.child(profile_form::parameter_input(&f.folder).aria_label("目标目录"))
        }
        if !r.locked() {
            content = content.child(
                line()
                    .child(b(Action::Preflight, r.preflight_label(), false, cx))
                    .child(text(
                        if r.preflight > 0 {
                            "未创建任何输出"
                        } else {
                            "仅模拟预检"
                        },
                        t.ink_muted,
                    )),
            );
        }
        if r.phase == Phase::Live {
            content = content.child(
                line()
                    .child(b(
                        Action::Fault(Some(0)),
                        "BIN 故障",
                        !r.sinks[0].selected,
                        cx,
                    ))
                    .child(b(
                        Action::Fault(Some(1)),
                        "TXT 过载",
                        !r.sinks[1].selected,
                        cx,
                    ))
                    .child(b(Action::Fault(None), "磁盘满", false, cx))
                    .child(b(Action::SaveFail, "同步失败", false, cx)),
            )
        }
        if r.close_requested {
            content = content.child(text(
                "停止并完成收尾后，请再次关闭会话。取消不会停止记录。",
                t.warn,
            ))
        }
        content = content
            .child(text(
                r.summary(en),
                if r.sync_fault { t.danger } else { t.ink },
            ))
            .children((!s.hardware && !s.error.is_empty()).then(|| text(s.error, t.danger)))
            .child(
                line()
                    .child(b(
                        Action::Dismiss,
                        if r.close_requested {
                            "取消关闭"
                        } else {
                            "返回会话"
                        },
                        false,
                        cx,
                    ))
                    .child(
                        crate::ui::regular_button(action_with_icon(
                            s,
                            Action::Record,
                            tr(
                                en,
                                if r.sync_fault {
                                    "重试同步"
                                } else if r.locked() {
                                    "停止记录"
                                } else {
                                    "开始记录"
                                },
                            ),
                            r.phase == Phase::Draining
                                || (!r.locked()
                                    && (!s.online || !r.sinks.iter().any(|o| o.selected))),
                            Some(if r.sync_fault {
                                IconId::Retry
                            } else if r.locked() {
                                IconId::RecordStop
                            } else {
                                IconId::Record
                            }),
                            cx,
                        ))
                        .with_variant(ButtonVariant::Primary),
                    ),
            );
    }
    let modal = f.modal_focus.clone();
    let dialog = div()
        .track_focus(&f.modal_focus)
        .tab_group()
        .capture_key_down(move |e, window, cx| {
            if e.keystroke.key == "tab" {
                cx.stop_propagation();
                for _ in 0..96 {
                    if e.keystroke.modifiers.shift {
                        window.focus_prev(cx)
                    } else {
                        window.focus_next(cx)
                    }
                    if modal.contains_focused(window, cx) {
                        return;
                    }
                }
                window.focus(&modal, cx)
            }
        })
        .w_full()
        .flex()
        .justify_center()
        .pt(px(space::MD))
        .child(content);
    if matches!(s.panel, Some(Panel::Subscriptions | Panel::Config)) {
        dialog.h_full().items_start()
    } else {
        dialog
    }
    .into_any_element()
}

fn current_row(s: &Session, i: usize) -> Option<&super::device_mock::Line> {
    match &s.paused {
        Some(v) => v.get(i),
        None => s.lines.get(i),
    }
    .map(std::sync::Arc::as_ref)
}
#[cfg(test)]
fn log_filter(s: &Session, query: &str) -> Option<Vec<usize>> {
    let q = query.trim().to_ascii_lowercase();
    let gatt = s
        .network
        .as_ref()
        .map(network::Link::gatt_filter)
        .unwrap_or_default();
    if q.is_empty() && !s.rx_only && gatt.is_empty() {
        return None;
    }
    let count = s.paused.as_ref().map_or(s.lines.len(), Vec::len);
    let compact = q.replace(' ', "");
    let bytes = if compact.len() >= 2
        && compact.len().is_multiple_of(2)
        && compact.bytes().all(|b| b.is_ascii_hexdigit())
    {
        (0..compact.len())
            .step_by(2)
            .filter_map(|i| u8::from_str_radix(&compact[i..i + 2], 16).ok())
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let mut decoder = live_log::LogDecoder::default();
    Some(
        (0..count)
            .filter(|&i| {
                current_row(s, i).is_some_and(|r| {
                    if s.rx_only && r.tx {
                        return false;
                    }
                    if !r.tx && !gatt.is_empty() && !r.gatt.is_some_and(|path| gatt.contains(&path))
                    {
                        return false;
                    }
                    if q == "tx" || q == "rx" {
                        return r.tx == (q == "tx");
                    }
                    let decoded = (!q.is_empty() && !s.display_hex)
                        .then(|| decoder.decode(s, r).to_ascii_lowercase());
                    q.is_empty()
                        || decoded.is_some_and(|value| value.contains(&q))
                        || r.route.to_ascii_lowercase().contains(&q)
                        || r.data
                            .windows(q.len())
                            .any(|chunk| chunk.eq_ignore_ascii_case(q.as_bytes()))
                        || (!bytes.is_empty()
                            && r.data.windows(bytes.len()).any(|chunk| chunk == bytes))
                })
            })
            .collect(),
    )
}
// Only a bounded preview is retained: no file picker, disk writes or clipboard.
#[cfg(test)]
fn export_sample(s: &Session, query: &str) -> (usize, String) {
    export_sample_rows(s, log_filter(s, query))
}
fn export_sample_rows(s: &Session, rows: Option<Vec<usize>>) -> (usize, String) {
    let count = rows.as_ref().map_or_else(
        || s.paused.as_ref().map_or(s.lines.len(), Vec::len),
        Vec::len,
    );
    let sample = if count == 0 {
        String::new()
    } else {
        let index = rows.as_ref().map_or(0, |rows| rows[0]);
        current_row(s, index)
            .map(|row| {
                let hex = row
                    .data
                    .iter()
                    .take(12)
                    .map(|v| format!("{v:02X}"))
                    .collect::<String>();
                format!(
                    "seq,ms,dir,hex  ·  {},{},{},{}{}",
                    row.seq,
                    row.time,
                    if row.tx { "TX" } else { "RX" },
                    hex,
                    if row.data.len() > 12 { "…" } else { "" }
                )
            })
            .unwrap_or_default()
    };
    (count, sample)
}
/// Use the same session and epoch guard as toolbar actions.
// gpui-kit Small textarea: 2 px inset and 1 px border on each side.
// Keep the editor on its intrinsic auto-grow path, never pin its current height.
const COMPOSER_MAX_ROWS: usize = 6;
/// Typography follows applied settings for open tabs without replacing the editors.
struct TerminalType {
    family: gpui_kit::SharedString,
    size: f32,
    line: f32,
}
fn selected_mono(index: usize) -> Option<&'static str> {
    match index {
        0 => Some("Cascadia Mono"),
        1 => Some("Consolas"),
        _ => None,
    }
}
fn terminal_line(size: u8) -> f32 {
    (f32::from(size) * 1.4).ceil().max(TERMINAL_LINE_MIN)
}
impl TerminalType {
    fn applied(prefs: &crate::pages::settings::Preferences, cx: &Cx<'_>) -> Self {
        use gpui_kit::component::theme::ActiveTheme;
        let v = prefs.applied();
        // Follow gpui-component's missing-family fallback probe, not a localized name list.
        let family = selected_mono(v.font)
            .filter(|name| {
                let ts = cx.text_system();
                ts.resolve_font(&gpui_kit::font(*name))
                    != ts.resolve_font(&gpui_kit::font("__JanusMissingMono__"))
            })
            .map(gpui_kit::SharedString::from)
            .unwrap_or_else(|| cx.theme().mono_font_family.clone());
        Self {
            family,
            size: v.terminal_size.into(),
            line: terminal_line(v.terminal_size),
        }
    }
}

const LOG_VIEWPORT_MIN: f32 = 96.;

fn composer_limit(lh: f32, log_height: f32, input_height: f32) -> usize {
    let room = (log_height + input_height - LOG_VIEWPORT_MIN - composer_height(lh, 1)).max(0.);
    (1 + (room / lh).floor() as usize).min(COMPOSER_MAX_ROWS)
}

const fn composer_height(lh: f32, rows: usize) -> f32 {
    let visible = if rows == 0 {
        1
    } else if rows > COMPOSER_MAX_ROWS {
        COMPOSER_MAX_ROWS
    } else {
        rows
    };
    lh * visible as f32 + DRAFT_CHROME
}

#[derive(Clone, Copy, Debug)]
enum Field {
    Route,
    Write,
    Rx,
    StageWrite(bool),
    StageRx(bool),
    Request,
    Publish,
}

// The covered terminal and its dialog may contain the same field. Keep
// separate state and require the originating surface to still be active.
fn selector(s: &Session, field: Field, en: bool, cx: &mut Cx<'_>) -> AnyElement {
    session_choice(s, field, None, en, cx)
}
fn panel_selector(s: &Session, field: Field, en: bool, cx: &mut Cx<'_>) -> AnyElement {
    session_choice(s, field, s.panel, en, cx)
}
fn session_choice(
    s: &Session,
    field: Field,
    panel: Option<Panel>,
    en: bool,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let (key, label, value, blocked, options): (_, _, String, _, Vec<(String, Action)>) =
        match field {
            Field::Route => (
                "route",
                if s.listener() {
                    if en { "Peer" } else { "对端" }
                } else {
                    if en { "Write target" } else { "写入目标" }
                },
                route_caption(s, en),
                !s.online || (s.listener() && s.peer_count() == 0),
                (1..=2)
                    .filter(|&i| !s.listener() || s.peer_connected(i))
                    .map(|i| {
                        (
                            s.route_option(i),
                            if s.listener() {
                                Action::Peer(i)
                            } else {
                                Action::Instance(i)
                            },
                        )
                    })
                    .collect(),
            ),
            Field::Write | Field::StageWrite(_) => {
                let (command, action): (_, fn(bool) -> Action) = match field {
                    Field::StageWrite(v) => (v, Action::StageCommand),
                    _ => (s.command, Action::SetWrite),
                };
                (
                    "write",
                    if en { "Write mode" } else { "写入方式" },
                    if command { "Command" } else { "Request" }.into(),
                    !s.online || !matches!(s.route, 1 | 2),
                    vec![
                        ("Request".into(), action(false)),
                        ("Command".into(), action(true)),
                    ],
                )
            }
            Field::Rx | Field::StageRx(_) => {
                let (indicate, action): (_, fn(bool) -> Action) = match field {
                    Field::StageRx(v) => (v, Action::StageIndicate),
                    _ => (s.indicate, Action::SetRx),
                };
                (
                    "rx",
                    if s.notify {
                        if en {
                            "Unsubscribe before changing mode"
                        } else {
                            "请先取消订阅再更改模式"
                        }
                    } else if en {
                        "Notification mode"
                    } else {
                        "通知方式"
                    },
                    if indicate { "Indicate" } else { "Notify" }.into(),
                    !s.online || s.notify,
                    vec![
                        ("Notify".into(), action(false)),
                        ("Indicate".into(), action(true)),
                    ],
                )
            }
            Field::Request | Field::Publish => {
                let request = matches!(field, Field::Request);
                let label = match (request, en) {
                    (true, true) => "Sub QoS",
                    (true, false) => "请求 QoS",
                    (false, true) => "Pub QoS",
                    (false, false) => "发布 QoS",
                };
                let level = if request {
                    s.request_qos
                } else {
                    s.publish_qos
                };
                (
                    if request { "request" } else { "publish" },
                    label,
                    format!("{label} {level}"),
                    !s.online,
                    (0..=2)
                        .map(|q| {
                            (
                                format!("{label} {q}"),
                                if request {
                                    Action::RequestQos(q)
                                } else {
                                    Action::PublishQos(q)
                                },
                            )
                        })
                        .collect(),
                )
            }
        };
    let presentation = selector_dimensions(panel, field)
        .map_or(profile_form::SelectPresentation::Form, |(width, height)| {
            profile_form::SelectPresentation::Compact { width, height }
        });
    profile_form::session_select(
        s,
        panel,
        key,
        label,
        value,
        options,
        blocked,
        presentation,
        cx,
    )
}

// Stacked fields let the form own width; the subscription dialog keeps its
// selector beside its actions, with their same height rather than the log bar's.
fn selector_dimensions(panel: Option<Panel>, field: Field) -> Option<(f32, f32)> {
    match (panel, field) {
        (Some(Panel::Subscriptions), _) => Some((MODE_SELECT_WIDTH, control::FORM)),
        (Some(_), _) => None,
        (_, Field::Route) => Some((ROUTE_SELECT_WIDTH, control::TERMINAL)),
        _ => Some((MODE_SELECT_WIDTH, control::TERMINAL)),
    }
}

fn send_ending(
    s: &Session,
    presentation: profile_form::SelectPresentation,
    en: bool,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let values = [if en { "None" } else { "无" }, "LF", "CR", "CRLF"];
    let label = if en {
        "Send line ending"
    } else {
        "发送行尾"
    };
    let shown = values[if s.send_hex { 0 } else { s.eol }].to_owned();
    let options = values
        .into_iter()
        .enumerate()
        .map(|(i, value)| (value.to_owned(), Action::Eol(i)))
        .collect();
    profile_form::session_select(
        s,
        None,
        "ending",
        label,
        shown,
        options,
        s.send_hex,
        presentation,
        cx,
    )
}
#[path = "live_log.rs"]
mod live_log;
#[cfg(test)]
use live_log::log_text;

// Every optional row shares the header inset. Wrap groups before splitting
// related controls, and let the session scroll rather than squeezing the log.
fn terminal_row() -> Div {
    line()
        .px(px(space::MD))
        .pb(px(space::SM))
        .gap_x(px(space::MD))
        .gap_y(px(space::SM))
        .flex_shrink_0()
}

fn control_group() -> Div {
    line().flex_shrink_0().max_w_full()
}

fn route_caption(s: &Session, en: bool) -> String {
    if s.listener() && !s.peer_connected(s.route) {
        return match (s.peer_count() > 0, en) {
            (true, true) => "Select peer",
            (true, false) => "选择对端",
            (false, true) => "No peer",
            (false, false) => "无对端",
        }
        .into();
    }
    let label = s.route_label();
    if !en {
        return label;
    }
    match label.as_str() {
        "等待 GATT" => "Waiting for GATT".into(),
        "180F / 2A19 · 只读" => "180F / 2A19 · Read only".into(),
        _ => label,
    }
}

fn connection_action(s: &Session) -> &'static str {
    match (s.listener(), s.online) {
        (true, true) => "停止监听",
        (true, false) => "重新监听",
        (false, true) => "断开",
        (false, false) => "重连",
    }
}

#[path = "status_config.rs"]
mod status_config;

fn peer_summary(s: &Session, en: bool) -> String {
    if !s.listener() || !s.online {
        return String::new();
    }
    let count = s.peer_count();
    if en {
        format!(" · {count} {}", if count == 1 { "peer" } else { "peers" })
    } else {
        format!(" · {count} 个对端")
    }
}

type NativeBox = gpui_kit::Bounds<gpui_kit::Pixels>;
type ComposerProbe = std::rc::Rc<std::cell::Cell<Option<(NativeBox, NativeBox)>>>;

#[derive(Clone, Copy)]
struct SessionHost<'a> {
    ui: &'a DeviceWorkspace,
    app: Option<&'a JanusApp>,
}

fn terminal(
    typography: TerminalType,
    s: &Session,
    f: &Fields,
    t: &Tokens,
    en: bool,
    host: SessionHost<'_>,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let ui = host.ui;
    use crate::theme::glass::Layer;
    // Use this window's existing scoped wallpaper, including its Cover bounds.
    let glass = crate::theme::glass::current()
        .filter(|glass| glass.component_transparency > 0)
        .or_else(|| {
            host.app
                .map(|app| app.preferences.glass_style(app.route, *t))
        })
        .unwrap_or_default()
        .for_session();
    let supported = session_sidebar::supported(s.kind);
    let decoded = s
        .network
        .as_ref()
        .filter(|link| link.show_rtt_defmt && !s.display_hex && !s.screen_visible())
        .and_then(|link| link.rtt_defmt.as_ref());
    let width = f.sidebar.visible_width(ui.workspace_width);
    let expanded = supported && width.is_some();
    let probe = ui.composer_probe.as_ref();
    let b = |act, n: &str, off, cx: &mut Cx<'_>| action(s, act, tr(en, n), off, cx);
    let tool = |act, n: &str, off, cx: &mut Cx<'_>| b(act, n, off, cx).ghost();
    let bar = terminal_row()
        .pt(px(space::SM))
        .items_start()
        .justify_end()
        .child(
            control_group()
                .min_h(px(control::TERMINAL))
                .child(terminal_toolbar::title_switch(s, t, en, ui, cx))
                .child(
                    text(
                        if s.screen_visible() {
                            terminal_screen::screen_label(en).to_owned()
                        } else if s.paused.is_some() && s.online {
                            tr(en, "显示暂停 · 仍在接收").to_owned()
                        } else if s.kind == "ble" && !s.native_ble() {
                            let state = match (s.online, en) {
                                (true, true) => "Open",
                                (false, true) => "Closed",
                                (true, false) => "已打开",
                                (false, false) => "已关闭",
                            };
                            format!(
                                "AT · {state} · {} {}",
                                s.applied,
                                s.profile.frame_shorthand()
                            )
                        } else {
                            tr(en, "收发记录").to_owned()
                        },
                        t.ink,
                    )
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD),
                ),
        );
    let mut bar = bar.child(div().flex_1());
    if !s.screen_visible()
        && !s.display_hex
        && let Some(link) = s.network.as_ref().filter(|link| link.rtt_defmt.is_some())
    {
        let (id, epoch) = (s.id, s.epoch);
        let decode = crate::ui::regular_button(Button::new(("rtt-defmt-view", id))).label("defmt");
        let decode = if link.show_rtt_defmt {
            decode.primary()
        } else {
            decode.ghost()
        };
        bar = bar.child(decode.on_click(JanusApp::window_listener(
            cx,
            move |app, _, window, cx| {
                app.with_session_window(window, cx, |app, _, cx| {
                    if app.route == crate::Route::Rtt
                        && app.devices_ui.active_terminal_id("rtt") == Some(id)
                        && let Some(s) = app
                            .devices_ui
                            .mock
                            .sessions
                            .get_mut(&id)
                            .filter(|s| s.epoch == epoch)
                        && let Some(link) =
                            s.network.as_mut().filter(|link| link.rtt_defmt.is_some())
                    {
                        link.show_rtt_defmt = !link.show_rtt_defmt;
                        cx.notify();
                    }
                });
            },
        )));
    }
    if decoded.is_some() {
        bar = bar.child(tool(Action::Connection, "断开", !s.online, cx));
        if !expanded {
            bar = bar.children(terminal_toolbar::rtt_reset_button(s, t, en, cx));
        }
    } else if !expanded {
        bar = bar.child(terminal_toolbar::render(s, f, t, en, ui, cx));
    }
    let card = || {
        let projection = glass.session_projection(*t, Layer::Panel, crate::ui::design::corner::LG);
        col()
            .gap_0()
            .rounded(crate::ui::design::corner::LG)
            .border_1()
            .border_color(rgb(t.line))
            .bg(rgb(t.surface))
            .when(glass.translucent(), |el| {
                glass.decorate(el, *t, Layer::Panel, crate::ui::design::corner::LG)
            })
            .when(projection.is_some(), |el| el.relative())
            .children(projection)
    };
    // Budget the composer before the log. A zero flex basis keeps intrinsic
    // Textarea measurements from forcing the send row outside the shell.
    let mut page = card().flex_1().min_h_0().child(bar);
    if let Some((n, sample)) = &f.tools.snapshot {
        page = page.child(
            terminal_row()
                .child(text(
                    if en {
                        format!("CSV preview · {n} rows · No file written")
                    } else {
                        format!("CSV 快照预览 · {n} 条 · 未写文件")
                    },
                    t.accent,
                ))
                .child(div().flex_1().text_xs().truncate().child(sample.clone()))
                .child(
                    tool(
                        Action::ClosePreview,
                        if en { "Close" } else { "关闭" },
                        false,
                        cx,
                    )
                    .ghost(),
                ),
        );
    }
    let mut sidebar_routes = None;
    if s.network.is_none() && (s.native_ble() || s.listener()) {
        let mut routes =
            terminal_row().child(control_group().child(selector(s, Field::Route, en, cx)));
        if s.native_ble() {
            let unready = s.route == 0 || !s.online;
            routes = routes
                .child(
                    control_group()
                        .child(tool(Action::Gatt, "GATT", !s.online, cx))
                        .child(tool(Action::Read, "读 2A19", unready, cx))
                        .child(selector(s, Field::Write, en, cx)),
                )
                .child(
                    control_group()
                        .child(selector(s, Field::Rx, en, cx))
                        .child(tool(
                            Action::Notify,
                            if s.notify {
                                "取消订阅"
                            } else {
                                "订阅通知"
                            },
                            !s.online,
                            cx,
                        )),
                )
                .child(text(
                    format!(
                        "MTU {} · PHY {}",
                        s.mtu(),
                        if en { "unknown" } else { "未知" }
                    ),
                    t.ink_muted,
                ));
        } else {
            routes = routes.child(tool(
                Action::PeerGone,
                "模拟对端断开",
                !s.peer_connected(s.route),
                cx,
            ))
        }
        if expanded {
            sidebar_routes = Some(routes);
        } else {
            page = page.child(routes);
        }
    } else if let Some(link) = &s.network {
        page = link.controls(page, t);
    } else if s.kind == "mqtt" {
        page = page.child(
            terminal_row()
                .child(
                    control_group()
                        .child(text(if en { "Filter" } else { "过滤器" }, t.ink_muted))
                        .child(div().w(px(SUBSCRIPTION_FILTER_WIDTH)).children(
                            s.panel.is_none().then(|| {
                                profile_form::terminal_input(&f.filter)
                                    .aria_label(tr(en, "订阅过滤器"))
                            }),
                        )),
                )
                .child(
                    control_group()
                        .child(tool(
                            Action::Subscriptions,
                            if en {
                                "Subscriptions"
                            } else {
                                "订阅与确认"
                            },
                            !s.online,
                            cx,
                        ))
                        .child(selector(s, Field::Request, en, cx))
                        .child(tool(Action::Subscribe, "订阅", !s.online, cx))
                        .child(tool(Action::Denied, "拒绝示例", !s.online, cx)),
                )
                .child(
                    control_group()
                        .child(selector(s, Field::Publish, en, cx))
                        .child(tool(
                            Action::Retain,
                            if s.retain {
                                "保留：开"
                            } else {
                                "保留：关"
                            },
                            false,
                            cx,
                        )),
                )
                .child(
                    text(
                        format!("{}{}", if en { "Publish: " } else { "发布：" }, s.applied),
                        t.ink,
                    )
                    .min_w_0()
                    .truncate(),
                ),
        );
        let mut results = terminal_row();
        for (i, r) in s.subscriptions.iter().enumerate() {
            let filter = &r.filter;
            let state = tr(en, r.status());
            results = results.child(tool(
                Action::Remove(i),
                &format!(
                    "{} · SUBACK {} ×",
                    filter.chars().take(20).collect::<String>(),
                    state
                ),
                false,
                cx,
            ));
        }
        if !s.subscriptions.is_empty() {
            page = page.child(
                div()
                    .id(("subscription-results", s.id))
                    .flex_shrink_0()
                    .max_h(px(SUBSCRIPTION_RESULTS_HEIGHT))
                    .overflow_y_scroll()
                    .child(results),
            )
        }
    }

    let id = s.id;

    let epoch = s.epoch;
    let inline_peer = s.hidden_tcp_peer;
    let stamp = s.network.as_ref().and_then(|link| link.inline_selection);
    let keyboard =
        crate::JanusApp::window_listener(cx, move |app, e: &KeyDownEvent, window, cx| {
            let key = e.keystroke.key.as_str();
            if inline_peer {
                if !stamp.is_some_and(|stamp| {
                    app.inline_tcp_terminal_origin_current(id, stamp, window.window_handle())
                }) {
                    return;
                }
                if key == "enter" && e.keystroke.modifiers == Default::default() && !e.is_held {
                    let Some(fields) = app.devices_ui.fields.get(&id) else {
                        return;
                    };
                    let draft = fields.draft.read(cx);
                    if draft.is_composing()
                        || !draft.has_selection_focus(window, cx)
                        || !app.devices_ui.mock.sessions.get(&id).is_some_and(|s| {
                            s.panel.is_none()
                                && (!s.send_hex || s.hex_error(draft.value().as_ref()).is_none())
                        })
                    {
                        return;
                    }
                    cx.stop_propagation();
                    window.prevent_default();
                    app.console_action(id, epoch, Action::Send, window, cx);
                    cx.notify();
                    return;
                }
            }
            if e.is_held && key == "enter" {
                cx.stop_propagation();
                window.prevent_default();
                return;
            }
            if !matches!(key, "up" | "down")
                || e.keystroke.modifiers != Default::default()
                || e.is_held
            {
                return;
            }
            let ui = &mut app.devices_ui;
            let Some(fields) = ui.fields.get(&id) else {
                return;
            };
            let draft = fields.draft.read(cx);
            if draft.is_composing()
                || !draft.selected_range().is_empty()
                || !draft.has_selection_focus(window, cx)
            {
                return;
            }
            // Arrow keys navigate wrapped lines first, including the hidden rows of
            // a long draft. Never replace it with history at an ambiguous wrap edge.
            let map = draft.display_map();
            let line = map.offset_to_display_row(draft.cursor(), key == "down");
            let Some(s) = ui.mock.sessions.get(&id) else {
                return;
            };
            if !history_boundary(key, line, map.display_row_count())
                || s.history.is_empty()
                || (key == "down" && s.history_idx.is_none())
            {
                return;
            }
            cx.stop_propagation();
            window.prevent_default();
            ui.action(
                id,
                epoch,
                if key == "up" {
                    Action::History
                } else {
                    Action::Forward
                },
                window,
                cx,
            );
            cx.notify();
        });

    let screen_mode = s.screen_visible();
    let min_height = if f.composer_limit.get() == 1 {
        LOG_VIEWPORT_MIN + LOG_EXTRA_INSET
    } else {
        LOG_REFLOW_MIN
    };
    if let Some(screen) = s.screen.as_ref().filter(|_| !s.display_hex) {
        use crate::ui::design::terminal_surface;
        let text = cx.text_system();
        let font = text.resolve_font(&gpui_kit::font(typography.family.clone()));
        let column = text
            .advance(font, px(typography.size), 'M')
            .map_or(px(typography.size * 0.6), |advance| advance.width)
            .max(px(1.));
        let row_height = px((typography.size * 1.4).ceil());
        let id = s.id;
        let epoch = s.epoch;
        let Some(screen_route) = s.screen_route() else {
            unreachable!("screen requires a stream terminal")
        };
        let rendered = screen.grid_size();
        let observation = screen.observation.clone();
        let native_probe = ui.toolbar_probe.clone();
        let resize = std::rc::Rc::new(JanusApp::window_listener(
            cx,
            move |app,
                  (measured_window, size, observation): &(
                gpui_kit::AnyWindowHandle,
                terminal_screen::GridSize,
                terminal_screen::ViewportObservation,
            ),
                  window,
                  cx| {
                let handle = window.window_handle();
                if *measured_window != handle
                    || app.route != screen_route
                    || app.devices_ui.active_terminal_id(screen_route.key()) != Some(id)
                    || app.terminal_input_window(screen_route, id) != Some((handle, None))
                {
                    return;
                }
                let Some(session) = app.devices_ui.mock.sessions.get_mut(&id).filter(|s| {
                    s.screen_route() == Some(screen_route) && s.epoch == epoch && s.screen_visible()
                }) else {
                    return;
                };
                if let Some(screen) = session.screen.as_mut()
                    && std::rc::Rc::ptr_eq(observation, &screen.observation)
                    && observation.get() == Some((handle, *size))
                    && screen.resize_grid(size.columns, size.rows)
                {
                    cx.notify();
                }
            },
        ));
        let pointer_geometry = std::rc::Rc::new(std::cell::Cell::new(None));
        let measured_geometry = pointer_geometry.clone();
        let pointer_owner = observation.clone();
        let pointer = std::rc::Rc::new(JanusApp::window_listener(
            cx,
            move |app,
                  (gesture, position): &(
                terminal_screen::SelectGesture,
                gpui_kit::Point<gpui_kit::Pixels>,
            ),
                  w,
                  cx| {
                if !app.screen_owner(id, epoch, w)
                    || !app.devices_ui.mock.sessions[&id]
                        .screen
                        .as_ref()
                        .is_some_and(|screen| {
                            std::rc::Rc::ptr_eq(&screen.observation, &pointer_owner)
                        })
                {
                    return;
                }
                let Some(viewport) = pointer_geometry.get() else {
                    return;
                };
                let focus = &app.devices_ui.fields[&id].screen_focus;
                if matches!(gesture, terminal_screen::SelectGesture::Begin(_)) {
                    focus.focus(w, cx);
                } else if !focus.is_focused(w) {
                    return;
                }
                if let Some(screen) = app
                    .devices_ui
                    .mock
                    .sessions
                    .get_mut(&id)
                    .and_then(|s| s.screen.as_mut())
                    && screen.select(viewport, *position, *gesture)
                {
                    cx.notify();
                }
            },
        ));
        let pointer_move = pointer.clone();
        let pointer_up = pointer.clone();
        let pointer_out = pointer.clone();
        let terminal_projection =
            glass.session_projection(*t, Layer::Terminal, crate::ui::design::corner::LG);
        let viewport_child = usize::from(terminal_projection.is_some());
        let body = screen
            .render_viewport(
                typography.family.clone(),
                typography.size,
                column,
                row_height,
                (f.screen_focus.clone(), screen_ime_hooks(s, screen, cx)),
                native_probe.clone(),
                glass.fill(*t, Layer::Terminal),
                terminal_projection,
            )
            .on_children_prepainted(move |bounds, window, cx| {
                let Some(content) = bounds.get(viewport_child) else {
                    return;
                };
                let Some(grid) = terminal_screen::GridSize::fit(content.size, column, row_height)
                else {
                    observation.set(None);
                    measured_geometry.set(None);
                    return;
                };
                measured_geometry.set(Some(terminal_screen::TerminalViewport {
                    bounds: *content,
                    column,
                    row_height,
                }));
                terminal_toolbar::probe_terminal_viewport(native_probe.as_ref(), *content);
                let handle = window.window_handle();
                observation.set(Some((handle, grid)));
                if grid != rendered {
                    let resize = resize.clone();
                    let observation = observation.clone();
                    window.defer(cx, move |window, cx| {
                        resize(&(handle, grid, observation), window, cx)
                    });
                }
            });
        use gpui_kit::component::menu::{ContextMenuExt, PopupMenuItem};
        let menu_owner = cx.weak_entity();
        let screen_incarnation = screen.ime.clone();
        let parent_probe = ui.toolbar_probe.clone();
        let frame_probe = ui.toolbar_probe.clone();
        page = page
            .on_children_prepainted(move |bounds, _, _| {
                if let Some(first) = bounds.first() {
                    terminal_toolbar::probe_terminal_parent(parent_probe.as_ref(), *first);
                }
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .px(px(space::SM))
                    .pb(px(space::SM))
                    .child(
                        body.children(glass.edge_layer(
                            *t,
                            Layer::Terminal,
                            crate::ui::design::corner::LG,
                            0.8,
                        ))
                        .id(("stream-terminal-input", id))
                        .aria_label(terminal_screen::screen_label(en))
                        .track_focus(&f.screen_focus)
                        .focus(|style| style.border_color(rgb(terminal_surface::FOCUS_EDGE)))
                        .on_mouse_down(gpui_kit::MouseButton::Left, move |event, w, cx| {
                            pointer(
                                &(
                                    terminal_screen::SelectGesture::Begin(event.click_count),
                                    event.position,
                                ),
                                w,
                                cx,
                            )
                        })
                        .on_mouse_move(move |event, w, cx| {
                            if event.pressed_button == Some(gpui_kit::MouseButton::Left) {
                                pointer_move(
                                    &(terminal_screen::SelectGesture::Extend, event.position),
                                    w,
                                    cx,
                                );
                            }
                        })
                        .on_mouse_up(gpui_kit::MouseButton::Left, move |event, w, cx| {
                            pointer_up(
                                &(terminal_screen::SelectGesture::End, event.position),
                                w,
                                cx,
                            )
                        })
                        .on_mouse_up_out(gpui_kit::MouseButton::Left, move |event, w, cx| {
                            pointer_out(
                                &(terminal_screen::SelectGesture::End, event.position),
                                w,
                                cx,
                            )
                        })
                        .capture_key_down(cx.listener(move |app, event: &KeyDownEvent, w, cx| {
                            app.with_session_window(w, cx, |app, w, cx| {
                                app.screen_key(id, epoch, &event.keystroke, w, cx)
                            });
                        }))
                        .context_menu(move |menu, window, cx| {
                            let Some(owner) = menu_owner.upgrade() else {
                                return menu;
                            };
                            let Some(text) = owner.read(cx).screen_copy_text(
                                id,
                                epoch,
                                &screen_incarnation,
                                window,
                            ) else {
                                return menu;
                            };
                            let owner = owner.downgrade();
                            let origin = window.window_handle();
                            let incarnation = screen_incarnation.clone();
                            menu.item(
                                PopupMenuItem::new(if en { "Copy" } else { "复制" }).on_click(
                                    move |_, window, cx| {
                                        if window.window_handle() != origin {
                                            return;
                                        }
                                        let _ = owner.update(cx, |app, cx| {
                                            app.with_session_window(
                                                window,
                                                cx,
                                                |app, window, cx| {
                                                    if app.screen_owner(id, epoch, window)
                                                        && app
                                                            .screen_copy_text(
                                                                id,
                                                                epoch,
                                                                &incarnation,
                                                                window,
                                                            )
                                                            .as_ref()
                                                            == Some(&text)
                                                    {
                                                        cx.write_to_clipboard(
                                                            gpui_kit::ClipboardItem::new_string(
                                                                text.clone(),
                                                            ),
                                                        );
                                                    }
                                                },
                                            );
                                        });
                                    },
                                ),
                            )
                        })
                        .occlude(true),
                    )
                    .on_children_prepainted(move |bounds, _, _| {
                        if let Some(frame) = bounds.first() {
                            terminal_toolbar::probe_terminal_frame(frame_probe.as_ref(), *frame);
                        }
                    }),
            );
    } else if let Some(log) = decoded {
        page = page.child(
            col()
                .id(("rtt-defmt-log", s.id))
                .flex_1()
                .min_h(px(min_height))
                .overflow_y_scroll()
                .p(px(space::MD))
                .font_family(typography.family.clone())
                .text_size(px(typography.size))
                .children(
                    log.lines()
                        .rev()
                        .take(200)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .map(|row| text(row.to_owned(), t.ink)),
                ),
        );
    } else {
        page = page.child(
            f.log
                .view(s.id, &typography, en, &glass, *t, cx)
                .min_h(px(min_height)),
        );
    }
    if let Some(reason) = s.uart_open_failure() {
        page = page.child(
            terminal_row()
                .child(text(tr(en, reason), t.danger))
                .child(tool(Action::CheckPort, "检查端口", false, cx)),
        );
    } else if let Some(reason) = s.mqtt_tls_failure() {
        page = page.child(
            terminal_row()
                .child(text(tr(en, reason), t.danger))
                .child(tool(Action::CheckCertificate, "检查证书", false, cx)),
        );
    }
    if !s.receipt.is_empty() {
        let notice = text(
            tr(en, s.receipt),
            if s.receipt.contains("超时") {
                t.warn
            } else {
                t.ink_muted
            },
        );
        page = page.child(if s.kind == "mqtt" {
            notice.px(px(space::MD))
        } else {
            notice
        })
    }
    let hex_error = if s.send_hex {
        let value = f.draft.read(cx).value();
        let error = s.hex_error(value.as_ref());
        if !value.is_empty()
            && let Some(reason) = error
        {
            page = page.child(text(tr(en, reason), t.danger).px(px(space::MD)));
        }
        error
    } else {
        None
    };
    if !screen_mode
        && (!s.hardware
            || (s.listener() && s.error == Session::PEER_CLOSED)
            || network::mqtt_empty_send_confirmation(s.error))
        && !s.error.is_empty()
        && s.uart_open_failure() != Some(s.error)
        && s.mqtt_tls_failure() != Some(s.error)
    {
        page = page.child(if s.listener() && s.error == Session::PEER_CLOSED {
            text(tr(en, Session::PEER_CLOSED).to_owned(), t.warn).px(px(space::MD))
        } else {
            text(tr(en, s.error), t.danger).px(px(space::MD))
        })
    }
    // Normally the read-only editor is the only scroll owner. If the
    // optional toolbars alone fill the upper pane, scroll it, not Send.
    let mut upper = div()
        .id(("session-upper", s.id))
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .gap(px(space::SM))
        .overflow_y_scroll()
        .child(page);
    let mut send_details = Vec::new();
    if f.tools.history && !screen_mode {
        let mut menu = card()
            .p(px(space::SM))
            .flex_shrink_0()
            .gap(px(space::XS))
            .child(text(
                if en { "Send history" } else { "发送历史" },
                t.ink_muted,
            ));
        for (i, value) in s.history.iter().enumerate().rev().take(5) {
            menu = menu.child(
                line()
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .text_sm()
                            .child(value.chars().take(100).collect::<String>()),
                    )
                    .child(
                        b(
                            Action::Recall(i),
                            if en { "Recall" } else { "回填" },
                            false,
                            cx,
                        )
                        .ghost(),
                    ),
            );
        }
        if expanded {
            send_details.push(menu);
        } else {
            upper = upper.child(menu);
        }
    }
    let lh = typography.line;
    let compose_button =
        |act, n: &str, off, cx: &mut Cx<'_>| b(act, n, off, cx).h(px(composer_height(lh, 1)));
    let probe = probe.cloned();
    let limit = f.composer_limit.clone();
    let draft = f.draft.clone();
    let editor = f.log.editor.clone();
    let input_index = if expanded { 0 } else { 2 };
    let composer = line().on_children_prepainted(move |children, window, cx| {
        let Some(input) = children.get(input_index) else {
            return;
        };
        if let Some(probe) = &probe {
            probe.set(
                children
                    .get(input_index)
                    .copied()
                    .zip(children.last().copied()),
            );
        }
        // Both panes have settled here. Their combined budget automatically
        // reflects wrapping controls, locale, sidebar, DPI and window height.
        let actual = f32::from(editor.read(cx).input_bounds().size.height);
        let cap = composer_limit(lh, actual, f32::from(input.size.height));
        if limit.replace(cap) != cap {
            draft.update(cx, |state, cx| state.set_auto_grow(1, cap, cx));
            window.refresh();
        }
    });
    let send_grid = width
        .filter(|_| supported)
        .map(|w| session_sidebar::ActionGrid::new(w, en));
    use profile_form::SelectPresentation;
    let (ending_presentation, format_height) = if let Some(grid) = send_grid {
        (
            SelectPresentation::SidebarEnding {
                width: grid.item_width(),
                tokens: *t,
            },
            control::TERMINAL,
        )
    } else {
        let height = composer_height(lh, 1);
        (
            SelectPresentation::Compact {
                width: EOL_SELECT_WIDTH,
                height,
            },
            height,
        )
    };
    let format =
        terminal_toolbar::send_mode(s, t, format_height, en, expanded, cx).into_any_element();
    let ending = send_ending(s, ending_presentation, en, cx);
    let mut after_draft = Vec::new();
    if !expanded
        && let Some(tx) = s
            .network
            .as_ref()
            .and_then(|link| link.tx_control(s.online, composer_height(lh, 1), en, cx))
    {
        after_draft.push(tx);
    }
    let l = |zh, english| if en { english } else { zh };
    if s.hardware && s.kind != "udp" {
        after_draft.push(automation_button(s, expanded, en, cx));
    }
    let repeat_label = if f.repeat.is_some() {
        l("停止循环", "Stop repeat")
    } else {
        l("循环发送", "Repeat")
    };
    let history_label = l("发送历史", "History");
    let forward_label = l("下条", "Next");
    for (act, label, glyph, off) in [
        (
            Action::Repeat,
            repeat_label,
            IconId::Loopback,
            s.kind == "udp",
        ),
        (
            Action::HistoryList,
            history_label,
            IconId::History,
            s.history.is_empty(),
        ),
    ]
    .into_iter()
    .chain(
        s.history_idx
            .map(|_| (Action::Forward, forward_label, IconId::Right, false)),
    ) {
        after_draft.push(
            if expanded {
                terminal_toolbar::sidebar_action(s, act, label, label, glyph, off, cx)
            } else {
                compose_button(act, label, off, cx)
            }
            .into_any_element(),
        );
    }
    let (inline_before, inline_after, send_tools) = if expanded {
        (
            Vec::new(),
            Vec::new(),
            [format, ending]
                .into_iter()
                .chain(after_draft)
                .collect::<Vec<_>>(),
        )
    } else {
        (vec![format, ending], after_draft, Vec::new())
    };
    let repeat = repeat::controls(s, f, t, en, cx);
    let inline_repeat = if expanded {
        send_details.extend(repeat.map(|row| row.px_0().flex_wrap()));
        None
    } else {
        repeat
    };
    let terminal = session_sidebar::observe_terminal(div())
        .when(!expanded, |element| element.w_full())
        .flex_1()
        .min_w_0()
        .h_full()
        .when(!supported, |element| element.p(px(space::SM)))
        .flex()
        .flex_col()
        .gap(px(space::SM))
        .child(upper)
        .children(inline_repeat.filter(|_| !screen_mode))
        .when(!screen_mode, |el| {
            el.child(
                composer
                    .items_end()
                    .flex_shrink_0()
                    .p(px(space::SM))
                    .bg(rgb(t.surface))
                    .border_1()
                    .border_color(rgb(t.line))
                    .rounded(crate::ui::design::corner::LG)
                    .when(glass.translucent(), |el| {
                        glass.decorate(el, *t, Layer::Panel, crate::ui::design::corner::LG)
                    })
                    .relative()
                    .children(glass.session_projection(
                        *t,
                        Layer::Panel,
                        crate::ui::design::corner::LG,
                    ))
                    .children(inline_before)
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(DRAFT_MIN_WIDTH))
                            .capture_key_down(keyboard)
                            .relative()
                            .children(glass.session_projection(
                                *t,
                                Layer::Input,
                                crate::ui::design::corner::MD,
                            ))
                            .child(
                                glass
                                    .style(Textarea::new(&f.draft), *t, Layer::Input)
                                    .when(
                                        glass
                                            .session_projection_opacity(*t, Layer::Input)
                                            .is_some(),
                                        |el| el.bg(gpui_kit::rgba(0)),
                                    )
                                    .small()
                                    .font_family(typography.family)
                                    .text_size(px(typography.size))
                                    .line_height(px(lh))
                                    .min_h(px(composer_height(lh, 1)))
                                    .max_h(px(composer_height(lh, COMPOSER_MAX_ROWS)))
                                    .aria_label(if en {
                                        "Message: Enter to send, Shift+Enter for a new line"
                                    } else {
                                        "发送草稿：Enter 发送，Shift+Enter 换行"
                                    }),
                            )
                            .children(glass.edge_layer(
                                *t,
                                Layer::Input,
                                crate::ui::design::corner::MD,
                                0.55,
                            )),
                    )
                    .children(inline_after)
                    .children((s.kind == "udp").then(|| {
                        let (id, epoch) = (s.id, s.epoch);
                        crate::ui::regular_button(Button::new(("udp-send-empty", id)))
                            .label(if en {
                                "Send empty datagram"
                            } else {
                                "\u{53d1}\u{9001}\u{7a7a}\u{6570}\u{636e}\u{62a5}"
                            })
                            .disabled(!s.can_send())
                            .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                                app.send_empty_udp(id, epoch, w);
                                cx.notify();
                            }))
                    }))
                    .child(
                        compose_button(
                            Action::Send,
                            if s.hardware && s.kind == "mqtt" {
                                if en { "Publish" } else { "发布" }
                            } else if s.hardware {
                                if en { "Send" } else { "发送" }
                            } else if s.kind == "mqtt" {
                                "模拟发布"
                            } else {
                                "模拟发送"
                            },
                            !s.can_send() || hex_error.is_some(),
                            cx,
                        )
                        .with_variant(ButtonVariant::Primary),
                    ),
            )
        })
        .into_any_element();
    let terminal = if supported {
        let sections = width.map(|width| {
            let grid = session_sidebar::ActionGrid::new(width, en);
            let groups = terminal_toolbar::sidebar_groups(s, f, t, en, ui, grid, cx);
            let protocol = host
                .app
                .map(|app| crate::pages::protocols::protocol_sidebar(app, s.id, *t, cx));
            let tx = s
                .network
                .as_ref()
                .and_then(|link| link.sidebar_tx_control(s.online, en, cx));
            session_sidebar::Sections {
                groups,
                routes: sidebar_routes,
                send_tools: if screen_mode { Vec::new() } else { send_tools },
                send_details: if screen_mode {
                    Vec::new()
                } else {
                    send_details
                },
                protocol,
                tx,
                grid,
                width,
            }
        });
        session_sidebar::layout(
            terminal,
            sections,
            session_sidebar::PanelSpec {
                session: s,
                fields: f,
                tokens: t,
                glass: &glass,
                en,
                workspace: ui.workspace_width,
            },
            cx,
        )
    } else {
        terminal
    };
    session_with_panel(terminal, s, f, t, en, cx)
}

fn session_with_panel(
    terminal: AnyElement,
    s: &Session,
    f: &Fields,
    t: &Tokens,
    en: bool,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let mut root = log_filter_ui::drag_surface(div(), s, f)
        .relative()
        .size_full()
        .child(terminal)
        .children(log_filter_ui::panel(s, f, t, en, cx));
    if let Some(active_panel) = s.panel {
        let viewport = div().id("device-panel").size_full().p(px(space::MD));
        let dialog = panel(s, f, t, en, cx);
        let viewport = if matches!(s.panel, Some(Panel::Subscriptions | Panel::Config)) {
            viewport.child(dialog)
        } else {
            viewport
                .overflow_y_scroll()
                .child(div().flex().justify_center().child(dialog))
        };
        let scrim = div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(t.modal_scrim())
            .child(viewport);
        let (id, epoch, kind) = (s.id, s.epoch, s.workspace_kind());
        let inline_peer = s.hidden_tcp_peer;
        let stamp = s.network.as_ref().and_then(|link| link.inline_selection);
        root = root.child(scrim.id(("device-backdrop", id)).on_click(
            crate::JanusApp::window_listener(cx, move |app, _, window, cx| {
                if inline_peer
                    && !stamp.is_some_and(|stamp| {
                        app.inline_tcp_terminal_origin_current(id, stamp, window.window_handle())
                    })
                {
                    return;
                }
                cx.stop_propagation();
                if !app.searching
                    && app.route.key() == kind
                    && app.devices_ui.can_dismiss_backdrop(id, epoch, active_panel)
                {
                    app.devices_ui
                        .action(id, epoch, Action::Dismiss, window, cx);
                    cx.notify();
                }
            }),
        ));
    }
    root.into_any_element()
}

pub fn render_workspace(
    ui: &DeviceWorkspace,
    kind: &str,
    theme: ThemeMode,
    language: Language,
    cx: &mut Cx<'_>,
) -> AnyElement {
    render_workspace_with_tokens(
        ui,
        kind,
        Tokens::for_theme(theme),
        language,
        &crate::pages::settings::Preferences::default(),
        cx,
    )
}
pub fn render_workspace_with_tokens(
    ui: &DeviceWorkspace,
    kind: &str,
    t: Tokens,
    language: Language,
    preferences: &crate::pages::settings::Preferences,
    cx: &mut Cx<'_>,
) -> AnyElement {
    render_workspace_inner(
        SessionHost { ui, app: None },
        kind,
        t,
        language,
        preferences,
        cx,
    )
}

impl JanusApp {
    pub(crate) fn render_inline_tcp_terminal(
        &self,
        t: Tokens,
        cx: &mut Cx<'_>,
    ) -> Option<AnyElement> {
        let ui = &self.devices_ui;
        let id = ui.active_terminal_id("tcp")?;
        let peer = ui.mock.sessions.get(&id).filter(|s| s.hidden_tcp_peer)?;
        let fields = ui.fields.get(&id)?;
        Some(terminal(
            TerminalType::applied(&self.preferences, cx),
            peer,
            fields,
            &t,
            self.language == Language::English,
            SessionHost {
                ui,
                app: Some(self),
            },
            cx,
        ))
    }

    pub(crate) fn render_device_workspace(&self, t: Tokens, cx: &mut Context<Self>) -> AnyElement {
        if self.route == crate::Route::Tcp {
            if let Some(listener) = self.render_tcp_listener_tab(t, cx) {
                return listener;
            }
            if self.devices_ui.active_tab("tcp").is_none() && !self.is_mock() {
                let client = |cx: &mut Cx<'_>| {
                    landing(
                        &self.devices_ui,
                        "tcp",
                        &t,
                        self.language == Language::English,
                        Some(network::tcp_entry_grid(
                            self.devices_ui.workspace_width,
                            self.visual_font_size(),
                        )),
                        cx,
                    )
                };
                return self.render_tcp_entry(t, client, cx);
            }
        }
        render_workspace_inner(
            SessionHost {
                ui: &self.devices_ui,
                app: Some(self),
            },
            self.route.key(),
            t,
            self.language,
            &self.preferences,
            cx,
        )
    }
}

fn render_workspace_inner(
    host: SessionHost<'_>,
    kind: &str,
    t: Tokens,
    language: Language,
    preferences: &crate::pages::settings::Preferences,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let ui = host.ui;
    let k = match kind {
        "uart" => "uart",
        "ble" => "ble",
        "tcp" => "tcp",
        "rtt" => "rtt",
        "mqtt" => "mqtt",
        _ => return text("未知介质", t.danger).into_any_element(),
    };
    if let Some(id) = ui.active_tab(k)
        && let (Some(s), Some(fields)) = (ui.mock.sessions.get(&id), ui.fields.get(&id))
    {
        if k == "mqtt" && s.network.is_some() {
            let p = preferences.applied();
            let terminal = network::mqtt::session(
                s,
                fields,
                &t,
                network::mqtt::Presentation {
                    english: language == Language::English,
                    clock: janus_core::time::DisplayClock::new(p.utc, p.twelve, p.millis),
                },
                panel_grid(ui.workspace_width, "mqtt"),
                preferences.glass_style(crate::Route::Mqtt, t),
                host.app
                    .map(|app| app.session_action_window(crate::Route::Mqtt, id)),
                cx,
            );
            return session_with_panel(terminal, s, fields, &t, language == Language::English, cx);
        }
        return terminal(
            TerminalType::applied(preferences, cx),
            s,
            fields,
            &t,
            language == Language::English,
            host,
            cx,
        );
    }
    if k == "rtt" {
        return rtt_landing(ui, &t, language == Language::English, cx);
    }
    if k == "mqtt" && ui.network.is_some() {
        return network::mqtt::landing(ui, &t, language == Language::English, cx);
    }
    landing(ui, k, &t, language == Language::English, None, cx)
}

fn connection_landing_card(t: &Tokens) -> Div {
    col()
        .border_1()
        .border_color(rgb(t.line))
        .bg(rgb(t.surface))
        .rounded(crate::ui::design::corner::LG)
        .when(true, |el| {
            crate::theme::glass::surface(el, *t, crate::theme::glass::Layer::Panel)
        })
        .gap(px(space::FORM_GAP))
        .p(px(space::LG))
}

fn rtt_landing(ui: &DeviceWorkspace, t: &Tokens, en: bool, cx: &mut Cx<'_>) -> AnyElement {
    let button = if en { "Connect RTT" } else { "连接 RTT" };
    let (port, busy, _error) = ui
        .network
        .as_ref()
        .map_or((None, true, None), |net| net.rtt_entry(en));
    let port_label = if en { "Port" } else { "端口" };
    let usb = ui.network.as_ref().and_then(|net| net.rtt_usb.as_ref());
    use network::rtt::Mode;
    let selected = usb.map_or(Mode::Auto, |draft| draft.mode);
    let use_usb = selected.is_usb();
    let native_hint = (selected == Mode::SeggerNative).then(|| {
        if cfg!(windows) {
            if en {
                "Requires trusted installed SEGGER DLL · explicit RTT address and channels"
            } else {
                "需要可信的本机 SEGGER DLL · 指定地址和通道"
            }
        } else if en {
            "Experimental • verified installed SEGGER library required"
        } else {
            "实验性支持 · 需要受保护的 SEGGER 本机运行库"
        }
    });
    let mode_busy = busy || usb.is_some_and(|draft| draft.mode_busy());
    let driver_hint = ui.network.as_ref().and_then(|net| net.rtt_driver_hint(en));
    let mode = |id, choice: Mode| {
        let button = crate::ui::regular_button(Button::new(id)).label(choice.label(en));
        let button = if selected == choice {
            button.primary()
        } else {
            button
        };
        button
            .disabled(mode_busy || !choice.available())
            .on_click(JanusApp::window_listener(cx, move |app, _, _, cx| {
                app.set_rtt_mode(choice, cx)
            }))
    };
    let modes = line()
        .gap(px(space::SM))
        .flex_wrap()
        .child(mode("rtt-mode-usb", Mode::Auto))
        .child(mode("rtt-mode-probe-rs", Mode::ProbeRs))
        .child(mode("rtt-mode-segger-native", Mode::SeggerNative))
        .child(mode("rtt-mode-bridge", Mode::Bridge));
    col()
        .size_full()
        .p(px(space::MD))
        .child(
            connection_landing_card(t)
                .child(
                    line()
                        .child(
                            Icon::new(IconId::Terminal)
                                .size(px(control::INLINE_ICON))
                                .text_color(rgb(t.accent)),
                        )
                        .child(text("RTT", t.ink).font_weight(gpui_kit::FontWeight::SEMIBOLD)),
                )
                .child(modes)
                .children(
                    usb.filter(|draft| draft.mode.is_usb())
                        .map(|draft| draft.page(busy, t, en, cx)),
                )
                .children((!use_usb).then(|| {
                    line()
                        .w_full()
                        .justify_between()
                        .child(text("J-Link · 127.0.0.1", t.ink))
                        .children(port.map(|port| {
                            line()
                                .gap(px(space::SM))
                                .child(text(port_label, t.ink_muted))
                                .child(
                                    div().w(px(control::COMFORTABLE * 2.)).child(
                                        crate::ui::regular_input(port)
                                            .aria_label(port_label)
                                            .disabled(busy),
                                    ),
                                )
                        }))
                        .child(
                            crate::ui::regular_button(Button::new("network-rtt-bridge"))
                                .label(button)
                                .disabled(busy || port.is_none())
                                .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                                    app.connect_network(crate::Route::Rtt, false, cx)
                                })),
                        )
                }))
                .children(native_hint.map(|hint| text(hint, t.ink_muted)))
                .children(driver_hint.map(|hint| {
                    col().gap(px(space::SM)).child(text(hint,t.ink_muted)).child(
                        line().justify_end().child(crate::ui::regular_button(Button::new("rtt-driver-guide"))
                            .label(if en {"Driver guide"} else {"驱动指南"})
                            .on_click(|_,_,cx|cx.open_url("https://probe.rs/docs/getting-started/probe-setup/#segger-j-link")))
                    )
                })),
        )
        .into_any_element()
}

fn screen_ime_hooks(
    s: &Session,
    screen: &terminal_screen::TerminalScreen,
    cx: &mut Cx<'_>,
) -> terminal_ime::Hooks {
    let (id, epoch) = (s.id, s.epoch);
    let owner = cx.weak_entity();
    let incarnation = screen.ime.clone();
    let paint_incarnation = incarnation.clone();
    let commit = JanusApp::window_listener(cx, move |app, text: &str, w, cx| {
        app.screen_text(id, epoch, &incarnation, text, w, cx);
    });
    terminal_ime::Hooks::new(
        move |window, cx| {
            owner.upgrade().is_some_and(|app| {
                let app = app.read(cx);
                (window.is_window_active() || app.is_mock())
                    && app.screen_input_is_current(id, epoch, &paint_incarnation, window)
                    && app.devices_ui.mock.sessions[&id].can_send()
            })
        },
        commit,
    )
}

impl Action {
    fn blocks_terminal_screen(self) -> bool {
        matches!(self, Self::Send | Self::Repeat | Self::StartRepeat)
    }
}

impl JanusApp {
    pub(crate) fn device_log_filter_key(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Cx<'_>,
    ) -> bool {
        if self.route.is_device()
            && log_filter_ui::shortcut(&event.keystroke)
            && log_filter_ui::open_for_session(self, w, cx)
        {
            cx.stop_propagation();
            true
        } else {
            false
        }
    }

    fn screen_owner(&self, id: u64, epoch: u64, w: &Window) -> bool {
        self.devices_ui.mock.sessions.get(&id).is_some_and(|s| {
            s.screen_route().is_some_and(|route| {
                self.route == route
                    && !self.searching
                    && self.devices_ui.active_terminal_id(route.key()) == Some(id)
                    && self.terminal_input_window(route, id) == Some((w.window_handle(), None))
                    && s.epoch == epoch
                    && s.screen_visible()
                    && s.panel.is_none()
            })
        })
    }

    pub(crate) fn retire_primary_stream_ime(&self) {
        let route = self.route;
        if !matches!(route, crate::Route::Uart | crate::Route::Rtt) || self.in_session_window() {
            return;
        }
        let Some(id) = self.devices_ui.active_terminal_id(route.key()) else {
            return;
        };
        if self.session_windows.away(route, id) {
            return;
        }
        if let Some(screen) = self
            .devices_ui
            .mock
            .sessions
            .get(&id)
            .and_then(|s| s.screen.as_ref())
            && let Some((window, None)) = self.terminal_input_window(route, id)
        {
            screen.ime.retire(window);
        }
    }

    /// Content checks that don't depend on the temporarily scoped route of a
    /// detached window. The commit path also checks that scope after resolving it.
    fn screen_input_is_current(
        &self,
        id: u64,
        epoch: u64,
        incarnation: &terminal_ime::ImeState,
        w: &Window,
    ) -> bool {
        self.devices_ui.mock.sessions.get(&id).is_some_and(|s| {
            s.screen_route().is_some_and(|route| {
                let scoped = self.session_windows.away(route, id)
                    || (self.route == route
                        && !self.searching
                        && self.devices_ui.active_terminal_id(route.key()) == Some(id));
                scoped && self.terminal_input_window(route, id) == Some((w.window_handle(), None))
            }) && s.epoch == epoch
                && s.screen_visible()
                && s.panel.is_none()
                && s.screen
                    .as_ref()
                    .is_some_and(|screen| screen.ime.same_incarnation(incarnation))
        })
    }

    fn screen_copy_text(
        &self,
        id: u64,
        epoch: u64,
        incarnation: &terminal_ime::ImeState,
        w: &Window,
    ) -> Option<String> {
        self.screen_input_is_current(id, epoch, incarnation, w)
            .then(|| {
                self.devices_ui.mock.sessions[&id]
                    .screen
                    .as_ref()?
                    .copy_selection()
            })
            .flatten()
    }

    fn screen_text(
        &mut self,
        id: u64,
        epoch: u64,
        incarnation: &terminal_ime::ImeState,
        text: &str,
        w: &Window,
        cx: &mut Cx<'_>,
    ) {
        if !self.screen_owner(id, epoch, w)
            || !self.screen_input_is_current(id, epoch, incarnation, w)
            || (!w.is_window_active() && !self.is_mock())
            || !self
                .devices_ui
                .fields
                .get(&id)
                .is_some_and(|f| f.screen_focus.is_focused(w))
        {
            return;
        }
        let s = &self.devices_ui.mock.sessions[&id];
        if s.can_send()
            && let Some(bytes) = terminal_ime::text_bytes(text, s.effective_encoding())
        {
            self.send_screen_bytes(id, epoch, bytes, cx);
        }
    }

    fn screen_key(
        &mut self,
        id: u64,
        epoch: u64,
        key: &gpui_kit::Keystroke,
        w: &Window,
        cx: &mut Cx<'_>,
    ) {
        if !self.screen_owner(id, epoch, w)
            || !self
                .devices_ui
                .fields
                .get(&id)
                .is_some_and(|f| f.screen_focus.is_focused(w))
        {
            return;
        }
        let s = &self.devices_ui.mock.sessions[&id];
        if s.screen
            .as_ref()
            .is_some_and(|screen| screen.ime.is_marked(w.window_handle()))
        {
            // GPUI may otherwise treat an unconsumed candidate-navigation
            // Tab as traversal and tear down the marked input surface.
            // Printable keys still propagate to the native text path.
            if terminal_screen::key_bytes(key).is_some() {
                cx.stop_propagation();
            }
            return;
        }
        if terminal_screen::is_copy(key) {
            if let Some(text) = s.screen.as_ref().and_then(|screen| screen.copy_selection()) {
                cx.stop_propagation();
                cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text));
            }
            return;
        }
        if !s.can_send() {
            return;
        }
        // Printable text must propagate to GPUI's native input handler.
        let Some(bytes) = terminal_screen::key_bytes(key) else {
            return;
        };
        cx.stop_propagation();
        self.send_screen_bytes(id, epoch, Ok(bytes.to_vec()), cx);
    }

    fn send_screen_bytes(
        &mut self,
        id: u64,
        epoch: u64,
        bytes: Result<Vec<u8>, &'static str>,
        cx: &mut Cx<'_>,
    ) {
        let s = self.devices_ui.mock.sessions.get_mut(&id).unwrap();
        match bytes {
            Ok(bytes) if s.hardware => {
                let sent = self
                    .service
                    .session_key(id)
                    .filter(|key| key.epoch == epoch)
                    .is_some_and(|key| {
                        self.service
                            .send_request(key, janus_services::SendRequest::bytes(bytes))
                            .is_ok()
                    });
                if !sent {
                    self.set_last_error(if self.language == Language::English {
                        "Write failed; draft preserved"
                    } else {
                        "串口写入失败，草稿已保留"
                    });
                }
            }
            Ok(bytes) => {
                s.ingest(epoch, true, bytes, 0, s.route_label());
            }
            Err(err) => self.set_last_error(err),
        }
        cx.notify();
    }
}

fn history_boundary(key: &str, line: usize, rows: usize) -> bool {
    match key {
        "up" => line == 0,
        "down" => line + 1 == rows,
        _ => false,
    }
}
#[cfg(test)]
mod defaults_tests {
    use super::*;
    #[test]
    fn rtt_landing_card_respects_scoped_material_fill() {
        use crate::theme::glass::{Glass, Layer};
        for t in [Tokens::LIGHT, Tokens::DARK, Tokens::DARK_GRAY] {
            for glass in [
                Glass::default(),
                Glass {
                    component_transparency: 65,
                    ..Default::default()
                },
                Glass {
                    component_transparency: 100,
                    ..Default::default()
                },
                Glass {
                    enabled: true,
                    component_transparency: 65,
                    ..Default::default()
                },
            ] {
                glass.scope(t, 1, || {
                    let expected = if glass.translucent() {
                        glass.fill(t, Layer::Panel)
                    } else {
                        rgb(t.surface)
                    };
                    assert_eq!(
                        connection_landing_card(&t).style().background,
                        Some(expected.into())
                    );
                });
            }
        }
    }

    #[test]
    fn automation_serial_labels_ignore_fixture_name_and_editable_port() {
        use janus_services::automation_plans::DeviceIdentity;
        let confirmed_ports = [9, 10].map(|number| format!("COM{number}"));
        let titles = confirmed_ports.each_ref().map(|port| {
            let mut page = Session::new(71, "uart", 0);
            let fixture = page.name().to_owned();
            page.staged.port = "COM77".into();
            page.profile.port = "COM88".into();
            assert_eq!(page.name(), fixture);
            assert_ne!(page.name(), port);
            automation_target_title(
                page.kind,
                Some(&DeviceIdentity::Uart { port: port.clone() }),
                Some(page.name()),
            )
            .unwrap()
        });
        assert_eq!(titles, confirmed_ports);
        assert_eq!(automation_target_title("uart", None, Some("COM3")), None);
        assert_eq!(
            automation_target_title("ble", None, Some("Applied peripheral")).as_deref(),
            Some("Applied peripheral")
        );
        assert_eq!(automation_target_title("tcp", None, None), None);
    }

    #[test]
    fn backdrop_dismisses_only_the_current_panel_and_never_confirms_discard() {
        for (kind, target) in [("uart", 0), ("ble", 0), ("ble", 3), ("tcp", 0), ("mqtt", 0)] {
            let mut ui = DeviceWorkspace::default();
            let mut s = Session::new(7, kind, target);
            let epoch = s.epoch;
            s.panel = Some(Panel::Recorder);
            ui.mock.sessions.insert(7, s);
            assert!(!ui.can_dismiss_backdrop(7, epoch, Panel::Recorder));
            ui.select_tab(kind, Some(7));
            for panel in [
                Panel::Recorder,
                Panel::Gatt,
                Panel::Certificate,
                Panel::Subscriptions,
                Panel::Config,
            ] {
                ui.mock.sessions.get_mut(&7).unwrap().panel = Some(panel);
                assert!(ui.can_dismiss_backdrop(7, epoch, panel));
                assert!(!ui.can_dismiss_backdrop(7, epoch + 1, panel));
            }
            assert!(!ui.can_dismiss_backdrop(7, epoch, Panel::Recorder));
            ui.mock.sessions.get_mut(&7).unwrap().discard = true;
            assert!(!ui.can_dismiss_backdrop(7, epoch, Panel::Config));
            ui.mock.sessions.get_mut(&7).unwrap().panel = None;
            assert!(!ui.can_dismiss_backdrop(7, epoch, Panel::Config));
        }
    }

    #[test]
    fn rejected_network_target_has_no_tab_and_clears_inspection_on_retarget() {
        for (k, idx, filter) in [("mqtt", 2, "qa.example.org"), ("tcp", 3, "127.0.0.1")] {
            let mut mock = Mock::default();
            mock.land.entry(k.into()).or_default().selected = idx;
            let request = mock.begin(k).unwrap();
            assert!(!mock.land[k].target_failure(k));
            mock.complete(k, request);
            assert!(mock.sessions.is_empty());
            let land = mock.land.get_mut(k).unwrap();
            assert!(land.target_failure(k));
            assert!(land.active.is_none());
            land.show_tls_check = k == "mqtt";
            land.filter_targets(k, filter.into());
            assert!(!land.show_tls_check && !land.target_failure(k));
            assert!(land.message.is_empty());
            assert_eq!(land.selected, 1);
        }
        assert!(tr(true, targets("mqtt")[2].failure.unwrap()).contains("No credentials sent"));
    }

    #[test]
    fn responsive_panels_and_endpoint_use_inner_workspace_width() {
        for kind in ["uart", "ble", "tcp"] {
            let wide = panel_grid(1100., kind);
            assert_eq!(details_width(wide, kind), Some(wide.span(5)));
            let middle = panel_grid(760., kind);
            assert_eq!(details_width(middle, kind), Some(middle.span(6)));
            assert!(details_width(panel_grid(620., kind), kind).is_none());
        }
        let endpoint = form_grid(700.);
        assert_eq!(endpoint_width(endpoint), Some(endpoint.span(3)));
        assert!(endpoint_width(form_grid(350.)).is_none());
        let main = Grid::new(600., Columns::Twelve);
        assert_eq!(landing_form_grid(main, "tcp", false, None).width(), 532.);
        assert_eq!(landing_form_grid(main, "ble", true, None).width(), 564.);
        assert_eq!(
            landing_form_grid(main, "tcp", true, Some(280.)).width(),
            566.
        );
    }

    #[test]
    fn landing_defaults_are_valid_for_every_target_without_connecting_or_scanning() {
        let prefs = crate::pages::settings::Preferences::default();
        let mut ui = DeviceWorkspace::default();
        for k in ["uart", "ble", "tcp", "mqtt"] {
            for i in 0..targets(k).len() {
                let p = configured_profile(k, i, &prefs);
                assert!(p.verify(k, i).is_ok(), "{k}/{i}");
                assert_eq!(p.baud, prefs.applied().baud.to_string());
                assert_eq!(p.host, Profile::sample(k, i).host);
                let land = ui.mock.land.entry(k.into()).or_default();
                land.selected = i;
                assert!(!land.scan && land.pending.is_none());
            }
        }
        assert!(ui.mock.sessions.is_empty() && ui.requests.is_empty());
    }

    #[test]
    fn connection_fields_keep_the_endpoint_and_numeric_fields_grouped() {
        assert_eq!(landing_field_rows("tcp", 0), &[2, 1]);
        assert_eq!(landing_field_rows("tcp", 1), &[2, 1]);
        assert_eq!(landing_field_rows("mqtt", 0), &[2, 2]);
        assert_eq!(landing_field_rows("ble", 0), &[1]);
        assert!(landing_field_rows("ble", 3).is_empty());
        assert!(landing_field_rows("uart", 0).is_empty());
    }

    #[test]
    fn discovery_counts_and_device_identity_do_not_imply_sample_settings() {
        assert_eq!(result_count(0), "0 results");
        assert_eq!(result_count(1), "1 result");
        assert_eq!(result_count(4), "4 results");
        assert_eq!(
            target_identity(targets("uart")[1].detail),
            "CP210x · 10C4:EA60"
        );
        assert_eq!(
            target_identity(targets("uart")[2].detail),
            "CH340 · 1A86:7523"
        );
    }

    #[test]
    fn record_target_checks_route_and_id_and_never_starts_capture() {
        let mut ui = DeviceWorkspace::default();
        let first = ui.mock.begin("uart").unwrap();
        ui.mock.complete("uart", first);
        ui.mock.land.get_mut("uart").unwrap().selected = 1;
        let second = ui.mock.begin("uart").unwrap();
        ui.mock.complete("uart", second);
        let ble = ui.mock.begin("ble").unwrap();
        ui.mock.complete("ble", ble);
        assert!(!ui.open_record_target("uart", ble));
        assert_eq!(ui.active_tab("uart"), Some(second));
        assert!(ui.open_record_target("uart", first));
        assert_eq!(ui.active_tab("uart"), Some(first));
        assert_eq!(ui.mock.sessions[&first].panel, Some(Panel::Recorder));
        assert_eq!(ui.mock.sessions[&first].recording.phase, Phase::Idle);
        assert!(ui.mock.sessions[&second].panel.is_none());
        assert!(ui.mock.sessions[&ble].panel.is_none());
        ui.close_tab("uart", first);
        assert!(!ui.open_record_target("uart", first));
        assert_eq!(ui.active_tab("uart"), Some(second));
        assert!(ui.mock.sessions[&second].panel.is_none());
        assert!(ui.open_record_target("ble", ble));
        assert_eq!(ui.mock.sessions[&ble].panel, Some(Panel::Recorder));
        for s in ui.mock.sessions.values() {
            assert_eq!(s.recording.phase, Phase::Idle);
            assert_eq!(s.recording.serial, 0);
        }
    }

    #[test]
    fn selector_geometry_tracks_the_host_row_instead_of_the_device_kind() {
        for field in [Field::Request, Field::Route, Field::Write, Field::Rx] {
            let (_, height) = selector_dimensions(None, field).unwrap();
            assert_eq!(height, control::TERMINAL);
            for panel in [Panel::Gatt, Panel::Config] {
                assert_eq!(selector_dimensions(Some(panel), field), None);
            }
        }
        let (width, height) =
            selector_dimensions(Some(Panel::Subscriptions), Field::Request).unwrap();
        assert_eq!((width, height), (MODE_SELECT_WIDTH, control::FORM));
    }

    #[test]
    fn compact_terminal_wraps_groups_without_losing_insets_or_row_height() {
        let mut row = terminal_row();
        let mut group = control_group();
        let mut reference = div()
            .px(px(space::MD))
            .pb(px(space::SM))
            .gap_x(px(space::MD))
            .gap_y(px(space::SM))
            .flex_wrap();
        let expected = reference.style();
        let actual = row.style();
        assert_eq!(actual.padding.left, expected.padding.left);
        assert_eq!(actual.padding.right, expected.padding.right);
        assert_eq!(actual.padding.bottom, expected.padding.bottom);
        assert_eq!(actual.gap.width, expected.gap.width);
        assert_eq!(actual.gap.height, expected.gap.height);
        assert_eq!(actual.flex_shrink, Some(0.));
        assert_eq!(actual.flex_wrap, expected.flex_wrap);
        assert_eq!(group.style().flex_wrap, expected.flex_wrap);
        assert_eq!(group.style().gap.width, expected.gap.height);
        assert_eq!(group.style().flex_shrink, Some(0.));
    }

    #[test]
    fn status_counts_only_online_sessions_of_this_transport() {
        let mut ui = DeviceWorkspace::default();
        for (id, kind, online) in [(1, "tcp", true), (2, "ble", true), (3, "ble", false)] {
            let mut session = Session::new(id, kind, 0);
            session.online = online;
            ui.mock.sessions.insert(id, session);
        }
        assert_eq!(ui.online_count("ble"), 1);
        assert_eq!(ui.online_count("mqtt"), 0);
        ui.select_tab("tcp", Some(1));
        ui.select_tab("ble", Some(2));
        assert!(
            ui.status("ble", Language::English)
                .contains(ui.mock.sessions[&2].name())
        );
        ui.select_tab("ble", None);
        assert_eq!(ui.active_tab("tcp"), Some(1));
        assert_eq!(ui.active_tab("ble"), None);
    }

    #[test]
    fn recording_picker_omits_disconnected_tabs_without_hiding_them_in_workspace() {
        let mut ui = DeviceWorkspace::default();
        for (id, kind, online) in [(1, "tcp", true), (2, "ble", true), (3, "ble", false)] {
            let mut session = Session::new(id, kind, 0);
            session.online = online;
            ui.mock.sessions.insert(id, session);
        }
        assert_eq!(ui.tabs("ble", Language::English).len(), 2);
        let recordable = ui.recordable_tabs("ble", Language::English);
        assert_eq!(recordable.len(), 1);
        assert_eq!(recordable[0].0, 2);
        ui.mock.sessions.get_mut(&2).unwrap().online = false;
        assert!(ui.recordable_tabs("ble", Language::English).is_empty());
    }

    #[test]
    fn listener_tab_is_localized_without_renaming_other_session_identifiers() {
        let mut ui = DeviceWorkspace::default();
        ui.mock.sessions.insert(1, Session::new(1, "tcp", 0));
        ui.mock.sessions.insert(2, Session::new(2, "tcp", 1));
        let zh = ui.tabs("tcp", Language::SimplifiedChinese);
        let en = ui.tabs("tcp", Language::English);
        assert_eq!(zh[0], en[0]);
        assert_eq!(zh[1].1, "本地监听");
        assert_eq!(en[1].1, "Local listener");
        assert_eq!(ui.mock.sessions[&2].name(), zh[1].1);
    }

    #[test]
    fn localized_route_captions_preserve_device_identifiers() {
        let mut ble = Session::new(1, "ble", 0);
        ble.route = 0;
        assert_eq!(route_caption(&ble, true), "Waiting for GATT");
        assert_eq!(route_caption(&ble, false), ble.route_label());
        ble.route = 3;
        assert_eq!(route_caption(&ble, true), "180F / 2A19 · Read only");
        let mut tcp = Session::new(2, "tcp", 1);
        tcp.route = 0;
        assert_eq!(route_caption(&tcp, true), "Select peer");
        tcp.route = 1;
        assert_eq!(route_caption(&tcp, true), tcp.route_label());
    }

    #[test]
    fn mock_listener_reports_only_live_peers_and_never_falls_back_to_another_destination() {
        let mut s = Session::new(1, "tcp", 1);
        assert_eq!(tr(true, connection_action(&s)), "Stop listening");
        assert_eq!(peer_summary(&s, true), " · 2 peers");
        assert_eq!(peer_summary(&s, false), " · 2 个对端");
        s.select_peer(2);
        s.close_selected_peer();
        assert!(s.online && !s.can_send() && s.route == 0);
        assert!(s.peer_connected(1) && !s.peer_connected(2));
        assert_eq!(peer_summary(&s, true), " · 1 peer");
        assert_eq!(route_caption(&s, true), "Select peer");
        assert_eq!(route_caption(&s, false), "选择对端");
        s.select_peer(2);
        assert_eq!(s.route, 0);
        assert!(s.send(s.epoch, "GET TEMP", 1).is_err());
        s.select_peer(1);
        assert!(s.can_send());
        s.close_selected_peer();
        assert_eq!(peer_summary(&s, true), " · 0 peers");
        assert_eq!(route_caption(&s, true), "No peer");
        assert_eq!(route_caption(&s, false), "无对端");
        assert!(!s.can_send());
        assert_eq!(s.tx, 0);
        s.disconnect();
        assert_eq!(tr(true, connection_action(&s)), "Restart listening");
        assert_eq!(route_caption(&s, true), "No peer");
        assert!(peer_summary(&s, true).is_empty());
        assert_ne!(s.error, Session::PEER_CLOSED);
        s.reconnect();
        assert_eq!(s.peer_count(), 2);
        assert_eq!(route_caption(&s, true), "Select peer");
        assert!(!s.can_send());
        assert_eq!(s.tx, 0);
        let client = Session::new(2, "tcp", 0);
        assert_eq!(tr(true, connection_action(&client)), "Disconnect");
        assert!(peer_summary(&client, true).is_empty());
    }

    #[test]
    fn find_and_preview_follow_the_frozen_session_without_writing() {
        let mut s = Session::new(1, "uart", 0);
        s.lines.clear();
        s.ingest(s.epoch, false, b"TeMp".to_vec(), 12, "flow".into());
        s.ingest(s.epoch, true, vec![0xff, 0x41], 14, "test".into());
        assert_eq!(log_filter(&s, "temp"), Some(vec![0]));
        assert_eq!(log_filter(&s, "FF 41"), Some(vec![1]));
        assert_eq!(log_filter(&s, "tx"), Some(vec![1]));
        assert_eq!(log_filter(&s, " "), None);
        let old = export_sample(&s, "rx");
        assert!(old.1.contains("54654D70"));
        s.paused = Some(s.lines.iter().cloned().collect());
        s.lines.clear();
        assert_eq!(export_sample(&s, "rx"), old);
        assert_eq!(export_sample(&s, "none"), (0, String::new()));
        s.paused = None;
        assert_eq!(export_sample(&s, "rx").0, 0);
    }
    #[test]
    fn mixed_log_and_rx_only_share_full_selectable_text_without_touching_transport() {
        for kind in ["uart", "tcp", "ble", "mqtt"] {
            let mut s = Session::new(1, kind, 0);
            s.stamp = false;
            s.ingest(1, true, b"outgoing".to_vec(), 0, "a".into());
            s.rx_only = true;
            assert_eq!(log_text(&s, "", false, |_| unreachable!()).text, "");
            s.ingest(
                1,
                false,
                "中🙂\r\n世界\r\n".as_bytes().to_vec(),
                1,
                "b".into(),
            );
            let before = (s.rx, s.tx, s.seq, s.lines.len());
            let rx = log_text(&s, "", false, |_| unreachable!()).text;
            assert!(rx.ends_with("中🙂\n世界"));
            assert!(!rx.contains("TX") && !rx.contains("RX") && !rx.contains("outgoing"));
            assert_eq!(export_sample(&s, "tx").0, 0);
            assert_eq!(export_sample(&s, "").0, 1);
            s.rx_only = false;
            s.stamp = true;
            let mixed = log_text(&s, "", false, |t| format!("clock{t}")).text;
            assert!(mixed.starts_with("clock0  TX  "));
            assert!(mixed.contains("outgoing\nclock1  RX  "));
            assert_eq!(before, (s.rx, s.tx, s.seq, s.lines.len()));
            s.display_hex = true;
            s.ingest(1, false, vec![0xab; 256], 2, "stream".into());
            assert_eq!(
                log_text(&s, "rx", false, |_| String::new())
                    .text
                    .matches("AB")
                    .count(),
                256
            );
        }
    }
    #[test]
    fn only_boundary_arrows_recall_history() {
        for rows in [1, 2, 3, 6, 7, 200] {
            for line in 0..rows {
                assert_eq!(history_boundary("up", line, rows), line == 0);
                assert_eq!(history_boundary("down", line, rows), line + 1 == rows);
            }
        }
    }
    #[test]
    fn terminal_type_follows_preferences_and_keeps_log_visible() {
        assert_eq!(selected_mono(0), Some("Cascadia Mono"));
        assert_eq!(selected_mono(1), Some("Consolas"));
        assert_eq!(selected_mono(2), None);
        for size in 10..=24 {
            let h = terminal_line(size);
            assert!(h >= f32::from(size) * 1.4);
            assert_eq!(
                composer_limit(h, LOG_VIEWPORT_MIN, composer_height(h, 1)),
                1
            );
            assert_eq!(
                composer_limit(h, LOG_VIEWPORT_MIN + h, composer_height(h, 1)),
                2
            );
        }
    }
    #[test]
    fn composer_reserves_visible_log_before_it_uses_another_row() {
        for allowed in 1..=6 {
            for visible in 1..=allowed {
                let log = LOG_VIEWPORT_MIN + terminal_line(14) * (allowed - visible) as f32;
                let input = composer_height(terminal_line(14), visible);
                assert_eq!(composer_limit(terminal_line(14), log, input), allowed);
                assert_eq!(
                    composer_limit(terminal_line(14), log - 1., input),
                    (allowed - 1).max(1)
                );
            }
        }
        assert_eq!(composer_limit(terminal_line(14), 0., control::TERMINAL), 1);
        assert_eq!(
            composer_limit(terminal_line(14), 900., control::TERMINAL),
            6
        );
    }
    #[test]
    fn composer_uses_one_to_six_visible_rows_even_after_reflow() {
        assert_eq!(composer_height(terminal_line(14), 0), control::TERMINAL);
        for rows in 1..=6 {
            assert_eq!(
                composer_height(terminal_line(14), rows),
                control::TERMINAL + (rows - 1) as f32 * terminal_line(14)
            );
        }
        for rows in [7, 8, usize::MAX, 6, 2, 1] {
            assert_eq!(
                composer_height(terminal_line(14), rows),
                DRAFT_CHROME + rows.min(6) as f32 * terminal_line(14)
            );
        }
    }
    #[test]
    fn rejected_uart_survives_modal_cleanup_and_check_preserves_instance() {
        let mut ui = DeviceWorkspace::default();
        let mut failed = Session::new(11, "uart", 2);
        failed.lost();
        failed.saved_draft = "pending".into();
        failed.history.push_back("earlier".into());
        failed.reconnect();
        failed.error = ""; // Cancel clears transient validation.
        let epoch = failed.epoch;
        assert!(failed.uart_open_failure().unwrap().contains("访问被拒绝"));
        ui.mock.sessions.insert(11, failed);
        ui.select_tab("uart", Some(11));
        assert!(ui.status("uart", Language::English).contains("Open failed"));
        assert!(!ui.check_uart_port(11, epoch + 1));
        ui.mock.sessions.get_mut(&11).unwrap().panel = Some(Panel::Config);
        assert!(!ui.check_uart_port(11, epoch));
        ui.mock.sessions.get_mut(&11).unwrap().panel = None;
        assert!(ui.check_uart_port(11, epoch));
        assert_eq!(ui.active_tab("uart"), None);
        assert_eq!(ui.mock.land["uart"].selected, 2);
        assert!(ui.mock.land["uart"].pending.is_none() && ui.requests.is_empty());
        let s = &ui.mock.sessions[&11];
        assert!(!s.online && s.tx == 0 && s.lines.is_empty());
        assert_eq!(s.saved_draft, "pending");
        assert_eq!(s.history[0], "earlier");
        assert!(!ui.check_uart_port(11, epoch));
        ui.select_tab("uart", Some(11));
        assert!(
            ui.status("uart", Language::SimplifiedChinese)
                .contains("打开失败")
        );
    }
    #[test]
    fn rejected_mqtt_certificate_inspection_is_scoped_and_read_only() {
        let mut ui = DeviceWorkspace::default();
        let mut session = Session::new(15, "mqtt", 2);
        let mut p = Profile::sample("mqtt", 2);
        p.host = "broker.example.org".into();
        session.configure(p.clone());
        session.lost();
        session.saved_draft = "keep me".into();
        session.reconnect();
        assert_eq!(session.error, session.mqtt_tls_failure().unwrap());
        session.error = "";
        let epoch = session.epoch;
        ui.mock.sessions.insert(15, session);
        assert!(!ui.inspect_certificate(15, epoch));
        ui.select_tab("mqtt", Some(15));
        assert!(
            ui.status("mqtt", Language::English)
                .contains("Connection failed")
        );
        assert!(!ui.inspect_certificate(15, epoch + 1));
        ui.mock.sessions.get_mut(&15).unwrap().panel = Some(Panel::Config);
        assert!(!ui.inspect_certificate(15, epoch));
        ui.mock.sessions.get_mut(&15).unwrap().panel = None;
        assert!(ui.inspect_certificate(15, epoch));
        let s = &ui.mock.sessions[&15];
        assert_eq!(s.panel, Some(Panel::Certificate));
        assert_eq!(s.profile, p);
        assert_eq!(s.saved_draft, "keep me");
        assert!(!s.online && s.tx == 0 && s.rx == 0 && ui.requests.is_empty());
        assert!(s.mqtt_tls_failure().unwrap().contains("未发送凭据"));
        let mut ordinary = Session::new(17, "mqtt", 0);
        ordinary.disconnect();
        assert!(ordinary.mqtt_tls_failure().is_none());
    }
    #[test]
    fn ordinary_disconnect_is_not_an_open_failure() {
        let mut ui = DeviceWorkspace::default();
        let mut session = Session::new(12, "uart", 0);
        session.disconnect();
        let epoch = session.epoch;
        ui.mock.sessions.insert(12, session);
        ui.select_tab("uart", Some(12));
        assert!(
            ui.status("uart", Language::English)
                .contains("Disconnected")
        );
        assert!(!ui.check_uart_port(12, epoch));
        assert_eq!(ui.active_tab("uart"), Some(12));
    }
    #[test]
    fn recent_link_only_prefills_a_valid_target() {
        let mut ui = DeviceWorkspace::default();
        assert!(ui.prefill("uart", "com7"));
        assert_eq!(ui.mock.land["uart"].selected, 1);
        assert!(!ui.prefill("uart", "missing"));
        assert!(ui.tabs("uart", Language::English).is_empty());
        assert!(!ui.is_modal("uart"));
        assert!(ui.requests.is_empty());
    }
    #[test]
    fn terminal_startup_preserves_legacy_native_transports_and_explicitly_overrides_ble() {
        use crate::pages::settings::{TerminalFormat, Values};
        let mut legacy = Values::default();
        legacy.ending = 1; // A saved UART CRLF must not leak to network clients.
        let native = |kind, id, eol| {
            let mut s = Session::new(id, kind, 0);
            s.hardware = true;
            s.eol = eol;
            s.route = 1;
            TerminalStartup::from(&legacy).apply(&mut s);
            s
        };

        let serial = native("uart", 1, 0);
        let mut ble = native("ble", 2, 0);
        let tcp = native("tcp", 3, 0);
        let accepted = native("tcp", 4, 1);
        assert_eq!(
            serial.validated_payload(serial.epoch, "中").unwrap(),
            b"\xe4\xb8\xad\r\n"
        );
        assert!(ble.display_hex && ble.send_hex);
        assert_eq!(
            ble.validated_payload(ble.epoch, "ABC").unwrap(),
            b"\x0a\xbc"
        );
        assert_eq!(tcp.validated_payload(tcp.epoch, "ping").unwrap(), b"ping");
        assert_eq!(
            accepted.validated_payload(accepted.epoch, "ping").unwrap(),
            b"ping\n"
        );

        // New explicit settings replace BLE's device default; controls never send data.
        legacy.receive_format = TerminalFormat::Text;
        legacy.send_format = TerminalFormat::Text;
        legacy.terminal_encoding = TerminalEncoding::Gbk;
        legacy.ansi_colors = true;
        legacy.device_sidebar_expanded = true;
        TerminalStartup::from(&legacy).apply(&mut ble);
        assert!(ble.initial_sidebar_open && ble.ansi);
        assert!(!ble.display_hex && !ble.send_hex && ble.screen.is_none());
        assert_eq!(ble.tx, 0);
        assert_eq!(ble.validated_payload(ble.epoch, "中").unwrap(), b"\xd6\xd0");
        let row = super::super::device_mock::Line {
            seq: 1,
            tx: false,
            data: vec![0xd6, 0xd0],
            route: "rx".into(),
            gatt: None,
            time: 0,
        };
        assert_eq!(live_log::LogDecoder::default().decode(&ble, &row), "中");

        legacy.receive_format = TerminalFormat::Hex;
        legacy.send_format = TerminalFormat::Hex;
        let mut fresh = Session::new(5, "uart", 0);
        fresh.hardware = true;
        TerminalStartup::from(&legacy).apply(&mut fresh);
        assert!(fresh.display_hex && fresh.send_hex);
        assert_eq!(
            fresh.validated_payload(fresh.epoch, "ABC").unwrap(),
            b"\x0a\xbc"
        );
        assert!(!serial.display_hex && !serial.send_hex && !serial.initial_sidebar_open);

        let mut mqtt = Session::new(6, "mqtt", 0);
        mqtt.hardware = true;
        TerminalStartup::from(&legacy).apply(&mut mqtt);
        assert!(!mqtt.send_hex && !mqtt.ansi && !mqtt.initial_sidebar_open);
        assert_eq!(mqtt.effective_encoding(), TerminalEncoding::Utf8);
    }

    #[test]
    fn new_mock_session_copies_recording_and_display_defaults_without_touching_other_sessions() {
        let existing = Session::new(1, "uart", 0);
        let mut next = Session::new(2, "uart", 1);
        let mut values = crate::pages::settings::Values::default();
        values.timestamp = false;
        values.rx_only = true;
        values.hex = true;
        values.ending = 1;
        MockDefaults {
            profile: None,
            terminal: TerminalStartup::from(&values),
            folder: r"E:\Janus\Fixtures".into(),
            raw: false,
            text: true,
        }
        .apply(&mut next);
        assert!(existing.recording.sinks[0].selected);
        assert!(!existing.recording.sinks[1].selected);
        assert!(existing.stamp && !existing.display_hex);
        assert_eq!(next.recording.folder, r"E:\Janus\Fixtures");
        assert!(!next.recording.sinks[0].selected && next.recording.sinks[1].selected);
        assert!(!next.stamp && next.display_hex && next.rx_only && !existing.rx_only);
        assert_eq!(next.eol, 3);
    }
}
