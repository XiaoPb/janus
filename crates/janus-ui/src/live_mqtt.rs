//! MQTT-specific parts of the R6 connection and session workspace.
use super::*;
#[path = "live_mqtt/received_format.rs"]
mod received_format;
#[path = "live_mqtt/subscription_colors.rs"]
mod subscription_colors;
#[path = "live_mqtt/subscriptions.rs"]
mod subscriptions;
use gpui_kit::{
    ClipboardItem, PathPromptOptions,
    component::{
        bubble::{Bubble, BubbleContent, BubbleVariant},
        message::{Message, MessageAlignment, MessageContent, MessageHeader},
        message_scroller::{MessageScroller, MessageScrollerState},
    },
};
use janus_core::time::DisplayClock;
use janus_services::{
    MqttMessage, MqttProfile, MqttSnapshot,
    mqtt::{CleartextCredentials, Mqtt311Options, MqttQos, MqttVersion, MqttWill, MqttWillQos},
};
use std::{path::PathBuf, sync::Arc};
use subscription_colors::SubscriptionColors;

// The shared terminal stores a static reason; render it in the locale of this window.
pub(super) const SESSION_DUPLICATE_SUB: &str = "Already subscribed or pending";
const SESSION_INVALID_SUB: &str = "Invalid subscription filter";
pub(super) const SESSION_EXACT_TOPIC: &str = "Exact topic required";
pub(super) const SESSION_INVALID_JSON: &str = "Invalid JSON";
pub(super) const SESSION_CONFIRM_RETAIN: &str = "Confirm clearing retained message";
pub(super) const SESSION_CONFIRM_EMPTY: &str = "Confirm empty payload";

pub(super) fn session_error(reason: &str, en: bool) -> &str {
    match reason {
        SESSION_DUPLICATE_SUB => tr2(en, "已订阅或等待确认", SESSION_DUPLICATE_SUB),
        SESSION_INVALID_SUB => tr2(en, "订阅筛选器无效", SESSION_INVALID_SUB),
        SESSION_EXACT_TOPIC => tr2(en, "请输入非空精确主题", SESSION_EXACT_TOPIC),
        SESSION_INVALID_JSON => tr2(en, "无效 JSON", SESSION_INVALID_JSON),
        SESSION_CONFIRM_RETAIN => tr2(en, "确认清除保留消息", SESSION_CONFIRM_RETAIN),
        SESSION_CONFIRM_EMPTY => tr2(en, "再次点击确认空消息", SESSION_CONFIRM_EMPTY),
        _ => reason,
    }
}

fn has_rail(grid: Grid) -> bool {
    grid.fits(&[(6, 170.), (18, 450.)])
}

#[test]
fn mqtt_rail_folds_when_profiles_cannot_fit() {
    let grid = panel_grid(1000., "mqtt");
    assert!(has_rail(grid));
    assert!((grid.span(6) + grid.gutter() + grid.span(18) - grid.width()).abs() < 0.01);
    assert!(!has_rail(panel_grid(520., "mqtt")));
}
const BROKER_PORT_WIDTH: f32 = 112.;
const NARROW_PROFILE_RAIL_HEIGHT: f32 = 184.;
const TOPIC_MIN_WIDTH: f32 = 112.;
const ENCODING_WIDTH: f32 = 104.;
// The header and the virtual list must agree on all fixed column widths.
const MESSAGE_ROW_HEIGHT: f32 = 36.;
const PAYLOAD_MIN_HEIGHT: f32 = 36.;
const PAYLOAD_MAX_HEIGHT: f32 = 128.;
const PAYLOAD_NARROW_MAX_HEIGHT: f32 = 72.;

fn message_pane_min_height(inspected: bool) -> f32 {
    let fixed_rows = if inspected { 4. } else { 3. };
    fixed_rows * (control::TERMINAL + space::SM) + MESSAGE_ROW_HEIGHT + space::HAIRLINE
}

#[test]
fn message_pane_keeps_a_row_with_inspector_open() {
    assert_eq!(message_pane_min_height(false), 157.);
    assert_eq!(message_pane_min_height(true), 197.);
}

fn tr2(en: bool, zh: &'static str, eng: &'static str) -> &'static str {
    if en { eng } else { zh }
}
fn field(w: &mut Window, cx: &mut Cx<'_>, s: &str) -> Entity<InputState> {
    cx.new(|cx| InputState::new(w, cx).default_value(s.to_owned()))
}
fn value(i: &Entity<InputState>, cx: &Cx<'_>) -> String {
    i.read(cx).value().to_string()
}
fn set(i: &Entity<InputState>, s: &str, w: &mut Window, cx: &mut Cx<'_>) {
    i.update(cx, |i, cx| i.set_value(s.to_owned(), w, cx));
}
fn path() -> Option<PathBuf> {
    crate::platform_paths::config_dir()
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BrokerWire {
    Tcp,
    Tls,
    Ws,
    Wss,
}
impl BrokerWire {
    fn new(tls: bool, websocket: bool) -> Self {
        match (tls, websocket) {
            (false, false) => Self::Tcp,
            (true, false) => Self::Tls,
            (false, true) => Self::Ws,
            (true, true) => Self::Wss,
        }
    }
    fn tls(self) -> bool {
        matches!(self, Self::Tls | Self::Wss)
    }
    fn websocket(self) -> bool {
        matches!(self, Self::Ws | Self::Wss)
    }
    fn label(self) -> &'static str {
        match self {
            Self::Tcp => "TCP",
            Self::Tls => "TLS",
            Self::Ws => "WS",
            Self::Wss => "WSS",
        }
    }
}
fn stack() -> Div {
    div().flex().flex_col().gap(px(space::SM)).min_w_0()
}
fn row() -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(space::SM))
        .min_w_0()
        .flex_shrink_0()
}
fn pane(t: &Tokens) -> Div {
    stack()
        .bg(rgb(t.surface))
        .border_1()
        .border_color(rgb(t.line))
        .rounded(crate::ui::design::corner::LG)
        .when(true, |el| {
            crate::theme::glass::surface(el, *t, crate::theme::glass::Layer::Panel)
        })
        .p(px(space::MD))
}
fn input(i: &Entity<InputState>, label: &'static str, busy: bool, t: &Tokens) -> Div {
    marked_input(i, label, busy, false, t)
}
fn marked_input(
    i: &Entity<InputState>,
    label: &'static str,
    busy: bool,
    required: bool,
    t: &Tokens,
) -> Div {
    stack()
        .flex_1()
        .gap(px(space::XS))
        .child(
            row()
                .gap(px(space::XS))
                .child(text(label, t.ink_muted))
                .children(required.then(|| text("*", t.danger))),
        )
        .child(
            profile_form::parameter_input(i)
                .aria_label(label)
                .disabled(busy),
        )
}
fn required(i: &Entity<InputState>, label: &'static str, busy: bool, t: &Tokens) -> Div {
    marked_input(i, label, busy, true, t)
}
#[derive(PartialEq, Eq)]
struct RecoveryTarget {
    host: String,
    port: String,
    client: String,
    tls: bool,
    ca: String,
    websocket_path: Option<String>,
    mqtt5_expiry: Option<u32>,
}

impl RecoveryTarget {
    fn from_editor(e: &Editor, book: &Book, cx: &Cx<'_>) -> Self {
        let profile = e.snapshot(cx);
        Self {
            host: profile.host,
            port: profile.port,
            client: profile.client,
            tls: profile.tls,
            ca: value(&e.values[3].1, cx),
            websocket_path: book.ws_path(cx),
            mqtt5_expiry: (book.protocol == MqttVersion::V5)
                .then(|| book.mqtt5_expiry(cx))
                .flatten(),
        }
    }
}

struct OneShot {
    recovery: Option<RecoveryTarget>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    will_topic: Entity<InputState>,
    will_payload: Entity<InputState>,
    will_enabled: bool,
    will_qos: usize,
    will_retain: bool,
    cleartext: bool,
    consent_target: Option<RecoveryTarget>,
}
impl OneShot {
    fn new(w: &mut Window, cx: &mut Cx<'_>) -> Self {
        Self {
            username: field(w, cx, ""),
            password: cx.new(|cx| InputState::new(w, cx).masked(true)),
            will_topic: field(w, cx, ""),
            will_payload: field(w, cx, ""),
            will_enabled: false,
            will_qos: 0,
            will_retain: false,
            cleartext: false,
            consent_target: None,
            recovery: None,
        }
    }
}

fn permit_credentials(tls: bool, explicit: bool, username: &str, password: &str) -> bool {
    if username.is_empty() {
        return password.is_empty();
    }
    tls || explicit
}

fn switch_mqtt_version(
    current: &mut MqttVersion,
    next: MqttVersion,
    cleartext: &mut bool,
    recovery: &mut Option<RecoveryTarget>,
) -> bool {
    if *current == next {
        return false;
    }
    *current = next;
    *cleartext = false;
    *recovery = None;
    true
}

#[test]
fn mqtt_version_change_only_invalidates_protocol_specific_permissions() {
    let mut version = MqttVersion::V311;
    let mut cleartext = true;
    let mut recovery = Some(RecoveryTarget {
        host: "fixture".into(),
        port: "1883".into(),
        client: "fixture".into(),
        tls: false,
        ca: "".into(),
        websocket_path: None,
        mqtt5_expiry: None,
    });
    assert!(!switch_mqtt_version(
        &mut version,
        MqttVersion::V311,
        &mut cleartext,
        &mut recovery
    ));
    assert_eq!(version, MqttVersion::V311);
    assert!(cleartext && recovery.is_some());

    assert!(switch_mqtt_version(
        &mut version,
        MqttVersion::V5,
        &mut cleartext,
        &mut recovery
    ));
    assert_eq!(version, MqttVersion::V5);
    assert!(!cleartext && recovery.is_none());
}

#[test]
fn mqtt_credentials_require_explicit_plain_consent_and_username() {
    assert!(permit_credentials(true, false, "broker-user", "secret"));
    assert!(!permit_credentials(false, false, "broker-user", "secret"));
    assert!(permit_credentials(false, true, "broker-user", "secret"));
    assert!(!permit_credentials(true, true, "", "secret"));
}

pub(super) struct Book {
    profiles: Vec<MqttProfile>,
    pub(super) selected: Option<String>,
    name: Entity<InputState>,
    group: Entity<InputState>,
    query: Entity<InputState>,
    open: Option<bool>,
    advanced: bool,
    blocked: bool,
    status: Option<UiNotice>,
    deleting: bool,
    drafts: HashMap<String, SavedDraft>,
    clean_session: bool,
    mqtt5_clean_start: bool,
    mqtt5_session_expiry: Entity<InputState>,
    protocol: MqttVersion,
    keep_alive: Entity<InputState>,
    websocket: bool,
    websocket_path: Entity<InputState>,
    pending_ca_pick: Option<Arc<()>>,
    one_shot: OneShot,
}
impl Book {
    pub(super) fn mcp_tls_login(
        &self,
        editor: &Editor,
        cx: &Cx<'_>,
    ) -> Option<(MqttProfile, String, Option<String>)> {
        let profile = self
            .profiles
            .iter()
            .find(|p| Some(&p.id) == self.selected.as_ref())?;
        let draft = editor.snapshot(cx);
        if profile.plain_tcp
            || !draft.tls
            || draft.host != profile.host
            || draft.port.parse::<u16>().ok() != Some(profile.port)
            || self.protocol != profile.protocol
            || self.ws_path(cx) != profile.websocket_path
        {
            return None;
        }
        if value(&editor.values[3].1, cx).trim() != profile.ca_path {
            return None;
        }
        let username = value(&self.one_shot.username, cx);
        let password = value(&self.one_shot.password, cx);
        if username.is_empty() || username.len() > 1024 || password.len() > 4096 {
            return None;
        }
        Some((
            profile.clone(),
            username,
            (!password.is_empty()).then_some(password),
        ))
    }

    pub(super) fn lua_profiles(&self) -> &[MqttProfile] {
        &self.profiles
    }

    pub(super) fn new(w: &mut Window, cx: &mut Cx<'_>) -> Self {
        let loaded = path().and_then(|p| MqttProfile::load_book(&p).ok());
        let query = field(w, cx, "");
        let mqtt5_session_expiry = field(w, cx, "0");
        cx.subscribe(&mqtt5_session_expiry, |app, source, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change)
                && let Some(book) = app
                    .devices_ui
                    .network
                    .as_mut()
                    .and_then(|n| n.book.as_mut())
                && book.mqtt5_session_expiry == source
            {
                book.one_shot.recovery = None;
                cx.notify();
            }
        })
        .detach();
        let websocket_path = field(w, cx, "/mqtt");
        cx.subscribe(&websocket_path, |app, path, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                if let Some(net) = app.devices_ui.network.as_mut()
                    && let Some(book) = net.book.as_mut()
                    && book.websocket_path == path
                {
                    book.pending_ca_pick = None;
                    net.ca_pick = None;
                }
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&query, |_, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                cx.notify()
            }
        })
        .detach();
        Self {
            blocked: loaded.is_none(),
            profiles: loaded.unwrap_or_default(),
            selected: None,
            name: field(w, cx, ""),
            group: field(w, cx, ""),
            query,
            open: None,
            advanced: true,
            status: None,
            deleting: false,
            drafts: HashMap::new(),
            clean_session: true,
            mqtt5_clean_start: true,
            mqtt5_session_expiry,
            protocol: MqttVersion::V311,
            keep_alive: field(w, cx, "0"),
            websocket: false,
            websocket_path,
            pending_ca_pick: None,
            one_shot: OneShot::new(w, cx),
        }
    }
    pub(super) fn prefill_history(
        &mut self,
        editor: &mut Editor,
        record: &history::Broker,
        w: &mut Window,
        cx: &mut Cx<'_>,
    ) {
        if let Some(old) = self.selected.take() {
            self.drafts.insert(
                old,
                (
                    self.values(editor, cx),
                    BrokerWire::new(editor.opts.tls, self.websocket),
                    self.clean_session,
                    self.mqtt5_clean_start,
                    self.protocol,
                ),
            );
        }
        let mut fresh = super::editor("mqtt", w, cx);
        fresh.opts.tls = record.tls;
        self.protocol = record.protocol;
        self.websocket = record.websocket_path.is_some();
        self.clean_session = record.protocol != MqttVersion::V311 || record.clean;
        self.mqtt5_clean_start = record.protocol != MqttVersion::V5 || record.clean;
        self.pending_ca_pick = None;
        self.one_shot = OneShot::new(w, cx);
        self.status = None;
        self.deleting = false;
        self.assign(
            &fresh,
            [
                String::new(),
                String::new(),
                record.address.host.clone(),
                record.address.port.to_string(),
                record.client_id.clone(),
                record.ca_path.clone(),
                record.keep_alive.to_string(),
                record
                    .websocket_path
                    .clone()
                    .unwrap_or_else(|| "/mqtt".into()),
                record.mqtt5_session_expiry.to_string(),
            ],
            w,
            cx,
        );
        *editor = fresh;
    }

    pub(super) fn verify_history_draft(
        &self,
        editor: &Editor,
        record: &history::Broker,
        cx: &Cx<'_>,
    ) {
        let p = editor.snapshot(cx);
        assert_eq!(
            (p.host, p.port, p.client, p.tls),
            (
                record.address.host.clone(),
                record.address.port.to_string(),
                record.client_id.clone(),
                record.tls
            )
        );
        assert_eq!(self.protocol, record.protocol);
        assert_eq!(self.ws_path(cx), record.websocket_path);
        match record.protocol {
            MqttVersion::V311 => assert_eq!(self.clean_session, record.clean),
            MqttVersion::V5 => {
                assert_eq!(self.mqtt5_clean_start, record.clean);
                assert_eq!(
                    value(&self.mqtt5_session_expiry, cx),
                    record.mqtt5_session_expiry.to_string()
                );
                assert!(self.one_shot.recovery.is_none());
                if !record.clean && record.mqtt5_session_expiry == 0 {
                    assert_eq!(self.mqtt5_expiry(cx), None);
                }
            }
        }
        assert_eq!(value(&self.keep_alive, cx), record.keep_alive.to_string());
        assert!(value(&self.one_shot.username, cx).is_empty());
        assert!(value(&self.one_shot.password, cx).is_empty());
        assert!(self.selected.is_none() && !self.one_shot.will_enabled && !self.one_shot.cleartext);
    }

    pub(super) fn name(&self, cx: &Cx<'_>) -> String {
        value(&self.name, cx).trim().to_owned()
    }
    fn ws_path(&self, cx: &Cx<'_>) -> Option<String> {
        self.websocket.then(|| value(&self.websocket_path, cx))
    }
    fn mqtt5_expiry(&self, cx: &Cx<'_>) -> Option<u32> {
        mqtt5_expiry(
            self.mqtt5_clean_start,
            &value(&self.mqtt5_session_expiry, cx),
        )
    }
    fn recovery_available(&self, cx: &Cx<'_>) -> bool {
        match self.protocol {
            MqttVersion::V311 => !self.clean_session,
            MqttVersion::V5 => self.mqtt5_expiry(cx).is_some_and(|v| v != 0),
        }
    }
    fn values(&self, e: &Editor, cx: &Cx<'_>) -> [String; 9] {
        [
            value(&self.name, cx),
            value(&self.group, cx),
            value(&e.values[0].1, cx),
            value(&e.values[1].1, cx),
            value(&e.values[2].1, cx),
            value(&e.values[3].1, cx),
            value(&self.keep_alive, cx),
            value(&self.websocket_path, cx),
            value(&self.mqtt5_session_expiry, cx),
        ]
    }
    fn assign(&self, e: &Editor, v: [String; 9], w: &mut Window, cx: &mut Cx<'_>) {
        set(&self.name, &v[0], w, cx);
        set(&self.group, &v[1], w, cx);
        set(&self.keep_alive, &v[6], w, cx);
        set(&self.websocket_path, &v[7], w, cx);
        set(&self.mqtt5_session_expiry, &v[8], w, cx);
        for ((_, i), s) in e.values.iter().zip(v.iter().skip(2)) {
            set(i, s, w, cx)
        }
    }
}
fn consume_ca_pick(pending: &mut Option<Arc<()>>, nonce: &Arc<()>) -> bool {
    if pending
        .as_ref()
        .is_some_and(|current| Arc::ptr_eq(current, nonce))
    {
        pending.take();
        true
    } else {
        false
    }
}

#[test]
fn delayed_ca_result_cannot_replace_a_new_route_picker() {
    let stale = Arc::new(());
    let current = Arc::new(());
    let mut pending = None;
    assert!(!consume_ca_pick(&mut pending, &stale));
    pending = Some(current.clone());
    assert!(!consume_ca_pick(&mut pending, &stale));
    assert!(consume_ca_pick(&mut pending, &current));
    assert!(!consume_ca_pick(&mut pending, &current));
}

fn mqtt5_expiry(clean_start: bool, input: &str) -> Option<u32> {
    input
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|expiry| clean_start || *expiry != 0)
}

#[test]
fn mqtt5_expiry_fails_closed_without_a_safe_value() {
    assert_eq!(mqtt5_expiry(true, "0"), Some(0));
    assert_eq!(mqtt5_expiry(false, "300"), Some(300));
    assert_eq!(mqtt5_expiry(false, "0"), None);
    assert_eq!(mqtt5_expiry(false, "4294967295"), Some(u32::MAX));
    for invalid in ["", "1.5", "-1", "4294967296"] {
        assert_eq!(mqtt5_expiry(true, invalid), None);
    }
}

type SavedDraft = ([String; 9], BrokerWire, bool, bool, MqttVersion);

fn emqx_test_draft(version: MqttVersion) -> SavedDraft {
    (
        [
            "EmqxBroker".into(), // Draft name; still independent of any saved profile.
            String::new(),
            "broker.emqx.io".into(),
            "1883".into(),
            defaults("mqtt").client,
            String::new(), // No CA for intentional plaintext TCP.
            "0".into(),
            "/mqtt".into(),
            "0".into(),
        ],
        BrokerWire::Tcp,
        true,
        true,
        version,
    )
}
fn take_open_draft(
    drafts: &mut HashMap<String, SavedDraft>,
    key: Option<&str>,
) -> Option<SavedDraft> {
    drafts.remove(key?)
}
#[test]
fn mqtt_emqx_preset_is_an_independent_insecure_public_draft_with_fresh_client() {
    for version in [MqttVersion::V311, MqttVersion::V5] {
        let (fields, tls, clean, mqtt5_clean, selected_version) = emqx_test_draft(version);
        assert_eq!(
            [fields[0].as_str(), fields[1].as_str(), fields[5].as_str()],
            ["EmqxBroker", "", ""]
        );
        assert_eq!(
            (fields[2].as_str(), fields[3].as_str(), fields[6].as_str()),
            ("broker.emqx.io", "1883", "0")
        );
        assert_eq!(tls, BrokerWire::Tcp);
        assert!(clean && mqtt5_clean);
        assert_eq!(fields[8], "0");
        assert_eq!(selected_version, version);
        assert!(!fields[4].is_empty());
        assert!(fields[4].bytes().all(|byte| byte.is_ascii_alphanumeric()));
    }
}

#[test]
fn mqtt_new_never_resumes_the_anonymous_draft() {
    let mut saved = HashMap::new();
    let prior = (
        std::array::from_fn(|i| format!("field{i}")),
        BrokerWire::Wss,
        false,
        false,
        MqttVersion::V5,
    );
    saved.insert("".into(), prior.clone());
    saved.insert("saved".into(), prior.clone());
    assert_eq!(take_open_draft(&mut saved, None), None);
    assert_eq!(take_open_draft(&mut saved, Some("saved")), Some(prior));
}

enum Edit {
    New,
    EmqxPreset,
    Open(String),
    Copy,
    Save,
    Delete,
    Toggle,
    More,
    Refresh,
    Transport(BrokerWire),
    Clean(bool),
    Version(MqttVersion),
    Recovery(bool),
    Consent(bool),
    Will(bool),
    WillRetain(bool),
}
impl Book {
    pub(super) fn clear_stale_recovery(&mut self, editor: &Editor, cx: &Cx<'_>) {
        let current = RecoveryTarget::from_editor(editor, self, cx);
        if self
            .one_shot
            .recovery
            .as_ref()
            .is_some_and(|target| *target != current)
        {
            self.one_shot.recovery = None;
        }
        if self
            .one_shot
            .consent_target
            .as_ref()
            .is_some_and(|target| *target != current)
        {
            self.one_shot.cleartext = false;
            self.one_shot.consent_target = None;
        }
    }
}

impl JanusApp {
    fn broker_edit(&mut self, act: Edit, w: &mut Window, cx: &mut Cx<'_>) {
        if self.route != Route::Mqtt || self.devices_ui.active_tab("mqtt").is_some() {
            return;
        }
        let en = self.language == Language::English;
        let tokens = self.ui_tokens();
        let ui = &mut self.devices_ui;
        let wide = has_rail(panel_grid(ui.workspace_width, "mqtt"));
        let Some(net) = &mut ui.network else { return };
        if net.busy.contains(&Route::Mqtt) {
            return;
        }
        let Some(book) = &mut net.book else { return };
        let Some(e) = ui.editors.get_mut(&("mqtt", 0)) else {
            return;
        };
        if let Edit::Version(version) = act
            && !switch_mqtt_version(
                &mut book.protocol,
                version,
                &mut book.one_shot.cleartext,
                &mut book.one_shot.recovery,
            )
        {
            return;
        }
        net.errors.remove(&Route::Mqtt);
        book.status = None;
        let profile_notice =
            |book: &mut Book, notice: UiNotice, w: &mut Window, cx: &mut Cx<'_>| {
                use crate::operation_notice::{Notice, NoticeKind, show};
                let kind = if matches!(notice, UiNotice::ProfileSaved) {
                    NoticeKind::Success
                } else {
                    NoticeKind::Error
                };
                show(
                    Notice::new(
                        kind,
                        if en { "MQTT profiles" } else { "MQTT 配置" },
                        notice.localized(en),
                    )
                    .language(en),
                    tokens,
                    w,
                    cx,
                );
                book.status = Some(notice);
            };
        let was_delete = std::mem::take(&mut book.deleting);
        cx.notify();
        match act {
            Edit::Version(_) => book.one_shot.consent_target = None,
            Edit::Clean(v) => {
                if book.protocol == MqttVersion::V311 {
                    book.clean_session = v;
                } else {
                    book.mqtt5_clean_start = v;
                }
                book.one_shot.recovery = None;
            }
            Edit::Recovery(v) => {
                book.one_shot.recovery = (v && book.recovery_available(cx))
                    .then(|| RecoveryTarget::from_editor(e, book, cx));
            }
            Edit::Consent(v) => {
                book.one_shot.cleartext = v && !e.opts.tls;
                book.one_shot.consent_target = book
                    .one_shot
                    .cleartext
                    .then(|| RecoveryTarget::from_editor(e, book, cx));
            }
            Edit::Will(v) => book.one_shot.will_enabled = v,
            Edit::WillRetain(v) => book.one_shot.will_retain = v,
            Edit::Transport(wire) => {
                let tls = wire.tls();
                let next_ws = wire.websocket();
                book.pending_ca_pick = None;
                net.ca_pick = None;
                book.one_shot.cleartext = false;
                book.one_shot.consent_target = None;
                book.one_shot.recovery = None;
                if e.opts.tls != tls {
                    let port = value(&e.values[1].1, cx);
                    if !next_ws
                        && !book.websocket
                        && ((tls && port == "1883") || (!tls && port == "8883"))
                    {
                        set(&e.values[1].1, if tls { "8883" } else { "1883" }, w, cx);
                    }
                    e.opts.tls = tls;
                }
                book.websocket = next_ws;
            }
            Edit::Toggle => book.open = Some(!book.open.unwrap_or(wide)),
            Edit::More => book.advanced = !book.advanced,
            Edit::Refresh => {
                book.one_shot.recovery = None;
                set(&e.values[2].1, &defaults("mqtt").client, w, cx);
            }
            Edit::Open(_) | Edit::New | Edit::Copy | Edit::EmqxPreset => {
                let prior = book.values(e, cx);
                let key = book.selected.clone();
                if matches!(act, Edit::Copy) && book.selected.is_none() {
                    return;
                }
                book.pending_ca_pick = None;
                net.ca_pick = None;
                book.one_shot = OneShot::new(w, cx);
                if let Some(key) = key {
                    book.drafts.insert(
                        key,
                        (
                            prior.clone(),
                            BrokerWire::new(e.opts.tls, book.websocket),
                            book.clean_session,
                            book.mqtt5_clean_start,
                            book.protocol,
                        ),
                    );
                }
                let preset = matches!(act, Edit::EmqxPreset);
                let (id, v) = match act {
                    Edit::EmqxPreset => (None, Some(emqx_test_draft(book.protocol))),
                    Edit::Copy => {
                        let mut v = prior;
                        v[0].push_str(" (2)");
                        v[4] = defaults("mqtt").client;
                        (
                            None,
                            Some((
                                v,
                                BrokerWire::new(e.opts.tls, book.websocket),
                                book.clean_session,
                                book.mqtt5_clean_start,
                                book.protocol,
                            )),
                        )
                    }
                    Edit::Open(_) | Edit::New => {
                        let id = if let Edit::Open(id) = act {
                            Some(id)
                        } else {
                            None
                        };
                        let v = take_open_draft(&mut book.drafts, id.as_deref()).or_else(|| {
                            book.profiles
                                .iter()
                                .find(|p| Some(&p.id) == id.as_ref())
                                .map(|p| {
                                    (
                                        [
                                            p.name.clone(),
                                            p.group.clone(),
                                            p.host.clone(),
                                            p.port.to_string(),
                                            p.client_id.clone(),
                                            p.ca_path.clone(),
                                            p.keep_alive.to_string(),
                                            p.websocket_path
                                                .as_deref()
                                                .unwrap_or("/mqtt")
                                                .to_owned(),
                                            p.mqtt5_session_expiry.to_string(),
                                        ],
                                        BrokerWire::new(!p.plain_tcp, p.websocket_path.is_some()),
                                        p.clean_session,
                                        p.mqtt5_clean_start.unwrap_or(true),
                                        p.protocol,
                                    )
                                })
                        });
                        (id, v)
                    }
                    _ => unreachable!(),
                };
                book.selected = id;
                if let Some((v, wire, clean, mqtt5_clean_start, protocol)) = v {
                    book.protocol = protocol;
                    book.clean_session = clean;
                    book.mqtt5_clean_start = mqtt5_clean_start;
                    book.websocket = wire.websocket();
                    if preset {
                        // Fresh editor identities reject any old async CA picker result.
                        net.ca_pick = None;
                        let mut fresh = editor("mqtt", w, cx);
                        fresh.opts.tls = wire.tls();
                        book.assign(&fresh, v, w, cx);
                        ui.editors.insert(("mqtt", 0), fresh);
                    } else {
                        e.opts.tls = wire.tls();
                        book.assign(e, v, w, cx);
                    }
                } else {
                    ui.editors.insert(("mqtt", 0), editor("mqtt", w, cx));
                    set(&book.name, "", w, cx);
                    set(&book.group, "", w, cx);
                    set(&book.keep_alive, "0", w, cx);
                    set(&book.mqtt5_session_expiry, "0", w, cx);
                    book.mqtt5_clean_start = true;
                    set(&book.websocket_path, "/mqtt", w, cx);
                    book.websocket = false;
                    book.clean_session = true;
                    book.protocol = MqttVersion::V311;
                }
                if !wide {
                    book.open = None
                }
            }
            Edit::Save | Edit::Delete => {
                if book.blocked {
                    return;
                }
                let mut profiles = book.profiles.clone();
                let mut selected = book.selected.clone();
                if matches!(act, Edit::Delete) {
                    let Some(id) = &selected else { return };
                    if ui.mock.sessions.values().any(|s| {
                        s.kind == "mqtt"
                            && s.network.as_ref().and_then(|l| l.profile_id.as_ref()) == Some(id)
                    }) {
                        profile_notice(book, UiNotice::CloseProfileTab, w, cx);
                        return;
                    }
                    if !was_delete {
                        book.deleting = true;
                        return;
                    }
                    profiles.retain(|p| p.id != *id);
                    selected = None;
                } else {
                    let p = e.snapshot(cx);
                    let ca = value(&e.values[3].1, cx);
                    let websocket_path = book.ws_path(cx);
                    let name = book.name(cx);
                    if name.is_empty() {
                        profile_notice(book, UiNotice::ProfileNameRequired, w, cx);
                        return;
                    }
                    if let Err(err) = target("mqtt", &p, &ca, false) {
                        profile_notice(book, err, w, cx);
                        return;
                    }
                    if websocket_path.as_deref().is_some_and(|path| {
                        !MqttProfile::valid_websocket_endpoint(
                            &p.host,
                            p.port.trim().parse().unwrap_or_default(),
                            path,
                            p.tls,
                        )
                    }) {
                        profile_notice(book, UiNotice::InvalidConnection, w, cx);
                        return;
                    }
                    let Some(keep_alive) = value(&book.keep_alive, cx).trim().parse::<u16>().ok()
                    else {
                        profile_notice(book, UiNotice::InvalidConnection, w, cx);
                        return;
                    };
                    let mqtt5_session_expiry = if book.protocol == MqttVersion::V5 {
                        let Some(expiry) = book.mqtt5_expiry(cx) else {
                            profile_notice(book, UiNotice::InvalidConnection, w, cx);
                            return;
                        };
                        expiry
                    } else {
                        0
                    };
                    let id = selected
                        .get_or_insert_with(|| defaults("mqtt").client)
                        .clone();
                    let profile = MqttProfile {
                        id: id.clone(),
                        name,
                        client_id: p.client,
                        group: value(&book.group, cx).trim().to_owned(),
                        host: p.host.trim().to_owned(),
                        port: p.port.trim().parse().unwrap_or_default(),
                        ca_path: ca.trim().to_owned(),
                        plain_tcp: !p.tls,
                        websocket_path,
                        collapsed: false,
                        protocol: book.protocol,
                        clean_session: book.clean_session,
                        mqtt5_clean_start: (book.protocol == MqttVersion::V5)
                            .then_some(book.mqtt5_clean_start),
                        mqtt5_session_expiry,
                        keep_alive,
                    };
                    profiles.retain(|p| p.id != id);
                    profiles.push(profile);
                }
                if !path().is_some_and(|p| MqttProfile::save_book(&p, &profiles).is_ok()) {
                    profile_notice(book, UiNotice::ProfileSaveFailed, w, cx);
                    return;
                }
                book.profiles = profiles;
                book.drafts.remove(book.selected.as_deref().unwrap_or(""));
                if matches!(act, Edit::Delete) {
                    book.one_shot = OneShot::new(w, cx);
                }
                if book.selected != selected {
                    book.pending_ca_pick = None;
                    net.ca_pick = None;
                }
                book.selected = selected;
                profile_notice(book, UiNotice::ProfileSaved, w, cx);
            }
        }
    }
}
pub(in super::super) fn landing(
    ui: &DeviceWorkspace,
    t: &Tokens,
    en: bool,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let l = |cn, eng| tr2(en, cn, eng);
    let net = ui.network.as_ref().unwrap();
    let Some(b) = net.book.as_ref() else {
        return div().into_any_element();
    };
    let e = &ui.editors[&("mqtt", 0)];
    let busy = net.busy.contains(&Route::Mqtt);
    let edit = |id: &'static str, label: &'static str, act: fn() -> Edit, cx: &mut Cx<'_>| {
        crate::ui::regular_button(Button::new(id))
            .label(label)
            .disabled(busy)
            .on_click(crate::JanusApp::window_listener(
                cx,
                move |app, _, w, cx| app.broker_edit(act(), w, cx),
            ))
    };
    let grid = panel_grid(ui.workspace_width, "mqtt");
    let wide = has_rail(grid);
    let open = b.open.unwrap_or(wide);
    let mut body = div()
        .flex()
        .flex_1()
        .min_h_0()
        .gap(px(grid.gutter()))
        .overflow_hidden();
    if open {
        let rail = if wide {
            pane(t).w(px(grid.span(6)))
        } else {
            body = body.flex_col();
            pane(t).w_full().h(px(NARROW_PROFILE_RAIL_HEIGHT))
        };
        let q = value(&b.query, cx).to_lowercase();
        // The scroll viewport itself must include the card inset: GPUI masks
        // both horizontal edges of a vertical scroll viewport. Restore the
        // inset for group headings and give each full-row button its own
        // compensating inner inset. No scrollbar or scroll-height changes.
        let mut list = crate::ui::full_bleed_row(stack().id("mqtt-saved"), space::MD)
            .px(px(space::MD))
            .flex_1()
            .overflow_y_scroll();
        let connected: Vec<_> = ui
            .mock
            .sessions
            .values()
            .filter(|s| s.kind == "mqtt" && s.hardware && s.online && !s.disconnect_after_flush)
            .filter_map(|s| s.network.as_ref().filter(|link| link.key.epoch == s.epoch))
            .collect();
        for link in &connected {
            let saved = b
                .profiles
                .iter()
                .find(|p| Some(&p.id) == link.profile_id.as_ref());
            let searchable = saved.map_or_else(
                || link.label.clone(),
                |p| format!("{} {} {} {}", p.name, p.group, p.host, link.label),
            );
            if !searchable.to_lowercase().contains(&q) {
                continue;
            }
            let key = link.key;
            let label = link.label.clone();
            list = list.child(
                crate::ui::full_bleed_row(
                    crate::ui::regular_button(Button::new(("mqtt-active", key.session_id))).ghost(),
                    space::MD,
                )
                .tooltip(label.clone())
                .child(
                    div()
                        .flex()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .justify_center()
                        .px(px(space::MD))
                        .gap_2()
                        .child(
                            Icon::new(IconId::Connection)
                                .size(px(control::INLINE_ICON))
                                .text_color(rgb(t.ok)),
                        )
                        .child(text(label, t.ink).truncate()),
                )
                .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                    app.focus_connected_mqtt(key, w, cx)
                })),
            );
        }
        let mut sorted = b
            .profiles
            .iter()
            .filter(|p| {
                !connected
                    .iter()
                    .any(|link| link.profile_id.as_ref() == Some(&p.id))
            })
            .filter(|p| {
                format!("{} {} {}", p.name, p.group, p.host)
                    .to_lowercase()
                    .contains(&q)
            })
            .collect::<Vec<_>>();
        sorted.sort_by_key(|p| (&p.group, &p.name));
        let mut prev = None;
        for p in sorted {
            let id = p.id.clone();
            if prev != Some(&p.group) {
                prev = Some(&p.group);
                list = list.child(
                    text(
                        if p.group.is_empty() {
                            l("未分组", "Ungrouped")
                        } else {
                            p.group.as_str()
                        },
                        t.ink_muted,
                    )
                    .truncate(),
                );
            }
            list = list.child(
                crate::ui::full_bleed_row(
                    crate::ui::regular_button(Button::new(format!("broker-{id}"))).ghost(),
                    space::MD,
                )
                .disabled(busy)
                .child(
                    div()
                        .flex()
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .justify_center()
                        .px(px(space::MD))
                        .child(
                            text(
                                p.name.clone(),
                                if b.selected.as_ref() == Some(&p.id) {
                                    t.accent
                                } else {
                                    t.ink
                                },
                            )
                            .truncate(),
                        ),
                )
                .on_click(crate::JanusApp::window_listener(cx, move |a, _, w, cx| {
                    a.broker_edit(Edit::Open(id.clone()), w, cx)
                })),
            );
        }
        body = body.child(
            rail.flex_shrink_0()
                .overflow_hidden()
                .child(
                    text(l("连接管理", "Connections"), t.ink)
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD),
                )
                .child(
                    profile_form::parameter_input(&b.query)
                        .aria_label(l("搜索连接", "Search connections"))
                        .prefix(Icon::new(IconId::Search).size(px(control::INLINE_ICON))),
                )
                .child(edit("mqtt-new", l("+ 新建连接", "+ New"), || Edit::New, cx))
                .child(list),
        )
    }
    let mut main = stack().flex_1().min_h_0();
    let mut form = stack()
        .id("mqtt-editor")
        .flex_1()
        .overflow_y_scroll()
        .gap(px(space::MD))
        .pr(px(space::XS));
    let ca = e.values[3].1.clone();
    let file = crate::ui::regular_button(Button::new("mqtt-pem"))
        .label(l("浏览…", "Browse…"))
        .disabled(busy)
        .on_click(crate::JanusApp::window_listener(
            cx,
            move |app, _, _, cx| {
                let Some(net) = app.devices_ui.network.as_mut() else {
                    return;
                };
                let Some(book) = net.book.as_mut() else {
                    return;
                };
                let nonce = Arc::new(());
                book.pending_ca_pick = Some(nonce.clone());
                net.ca_pick = None;
                let result = cx.prompt_for_paths(PathPromptOptions {
                    files: true,
                    directories: false,
                    multiple: false,
                    prompt: None,
                });
                let ca = ca.clone();
                cx.spawn(async move |this, cx| {
                    if let Ok(Ok(Some(paths))) = result.await
                        && let Some(path) = paths.first()
                    {
                        let _ = this.update(cx, |app, cx| {
                            if let Some(ed) = app.devices_ui.editors.get(&("mqtt", 0))
                                && ed.values[3].1 == ca
                                && ed.opts.tls
                                && let Some(net) = app.devices_ui.network.as_mut()
                                && let Some(book) = net.book.as_mut()
                                && consume_ca_pick(&mut book.pending_ca_pick, &nonce)
                            {
                                net.ca_pick = Some(path.to_string_lossy().into_owned());
                                cx.notify();
                            }
                        });
                    }
                })
                .detach();
            },
        ));
    let title = row()
        .flex_wrap()
        .child(
            edit(
                "mqtt-library",
                if open {
                    l("收起列表", "Hide list")
                } else {
                    l("连接列表", "Profiles")
                },
                || Edit::Toggle,
                cx,
            )
            .ghost(),
        )
        .child(
            text(l("连接配置", "Connection configuration"), t.ink)
                .font_weight(gpui_kit::FontWeight::SEMIBOLD),
        )
        .child(
            edit(
                "mqtt-emqx-preset",
                l("EMQX 测试配置", "EMQX Test Preset"),
                || Edit::EmqxPreset,
                cx,
            )
            .disabled(busy)
            .tooltip(l(
                "仅填入公共明文连接配置，请勿发送敏感数据。",
                "Fills a public, unencrypted connection preset. Do not send sensitive data.",
            )),
        );
    let wire = BrokerWire::new(e.opts.tls, b.websocket);
    let mut name = row()
        .child(input(&b.name, l("名称", "Name"), busy, t))
        .child(
            stack()
                .flex_1()
                .child(text(l("传输", "Transport"), t.ink_muted))
                .child(if busy {
                    text(wire.label(), t.ink).into_any_element()
                } else {
                    crate::pages::choice::select(
                        "mqtt-transport",
                        l("传输", "Transport"),
                        "TLS",
                        Some(wire),
                        [
                            BrokerWire::Tcp,
                            BrokerWire::Tls,
                            BrokerWire::Ws,
                            BrokerWire::Wss,
                        ]
                        .into_iter()
                        .map(|wire| (wire, wire.label().to_owned()))
                        .collect(),
                        |app, wire, w, cx| app.broker_edit(Edit::Transport(wire), w, cx),
                        cx,
                    )
                    .into_any_element()
                }),
        );
    if wide {
        name = name.child(input(&b.group, l("分组", "Group"), busy, t))
    }
    let mut basic = pane(t)
        .gap(px(space::MD))
        .flex_shrink_0()
        .children(
            ui.network
                .as_ref()
                .and_then(|n| n.history.as_ref())
                .filter(|h| !busy && !h.brokers.is_empty())
                .map(|h| {
                    let label = l("连接记录", "Connection history");
                    crate::pages::choice::select(
                        "mqtt-connection-history",
                        label,
                        label,
                        None,
                        h.brokers
                            .iter()
                            .map(|item| (item.clone(), item.caption()))
                            .collect(),
                        |app, record: history::Broker, w, cx| {
                            let ui = &mut app.devices_ui;
                            if app.route != Route::Mqtt || ui.active_tab("mqtt").is_some() {
                                return;
                            }
                            let (Some(net), Some(editor)) =
                                (&mut ui.network, ui.editors.get_mut(&("mqtt", 0)))
                            else {
                                return;
                            };
                            if net.busy.contains(&Route::Mqtt)
                                || !net
                                    .history
                                    .as_ref()
                                    .is_some_and(|h| h.brokers.contains(&record))
                            {
                                return;
                            }
                            net.ca_pick = None;
                            if let Some(book) = &mut net.book {
                                book.prefill_history(editor, &record, w, cx);
                                cx.notify();
                            }
                        },
                        cx,
                    )
                }),
        )
        .child(
            row()
                .child(text(l("协议版本", "Protocol version"), t.ink_muted))
                .child(if busy {
                    text(mqtt_version_label(b.protocol), t.ink).into_any_element()
                } else {
                    div()
                        .w(px(ENCODING_WIDTH))
                        .child(crate::pages::choice::select(
                            "mqtt-version",
                            l("协议版本", "Protocol version"),
                            "3.1.1",
                            Some(b.protocol),
                            [MqttVersion::V311, MqttVersion::V5]
                                .into_iter()
                                .map(|version| (version, mqtt_version_label(version).to_owned()))
                                .collect(),
                            |app, version, w, cx| app.broker_edit(Edit::Version(version), w, cx),
                            cx,
                        ))
                        .into_any_element()
                }),
        )
        .child(
            row()
                .child(required(&e.values[0].1, l("主机", "Host"), busy, t))
                .child(div().w(px(BROKER_PORT_WIDTH)).child(required(
                    &e.values[1].1,
                    l("端口", "Port"),
                    busy,
                    t,
                ))),
        )
        .children(
            wire.websocket()
                .then(|| required(&b.websocket_path, l("路径", "Path"), busy, t)),
        )
        .child(name);
    if !wide {
        basic = basic.child(input(&b.group, l("分组", "Group"), busy, t))
    }
    basic = basic
        .child(
            row()
                .items_end()
                .child(required(&e.values[2].1, "Client ID", busy, t))
                .child(edit(
                    "mqtt-refresh",
                    l("重新生成", "Generate"),
                    || Edit::Refresh,
                    cx,
                )),
        )
        .children(e.opts.tls.then(|| {
            row()
                .items_end()
                .child(required(
                    &e.values[3].1,
                    l("CA 证书路径", "CA certificate path"),
                    busy,
                    t,
                ))
                .child(file)
        }));
    form = form
        .child(text(l("基本信息", "Basic information"), t.ink))
        .child(basic)
        .child(
            edit(
                "mqtt-more",
                if b.advanced {
                    l("认证与心跳  ▴", "Authentication & heartbeat  ▴")
                } else {
                    l("认证与心跳  ▾", "Authentication & heartbeat  ▾")
                },
                || Edit::More,
                cx,
            )
            .ghost(),
        );
    if b.advanced {
        let eopts = &b.one_shot;
        let toggle = |id: &'static str,
                      label: &'static str,
                      state: bool,
                      action: fn(bool) -> Edit,
                      cx: &mut Cx<'_>| {
            crate::ui::regular_button(Button::new(id))
                .label(label)
                .toggled(state)
                .disabled(busy)
                .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                    app.broker_edit(action(!state), w, cx)
                }))
        };
        let mut advanced = stack()
            .gap(px(space::SM))
            .child(
                row()
                    .child(input(
                        &b.keep_alive,
                        l("保活（秒）", "Keep Alive (s)"),
                        busy,
                        t,
                    ))
                    .children((b.protocol == MqttVersion::V5).then(|| input(
                        &b.mqtt5_session_expiry,
                        l("\u{4f1a}\u{8bdd}\u{8fc7}\u{671f}\u{65f6}\u{95f4}\u{ff08}\u{79d2}\u{ff09}", "Session Expiry (s)"), busy, t,
                    )))
                    .child(if b.protocol == MqttVersion::V5 {
                        toggle(
                            "mqtt-clean-start",
                            l("\u{6e05}\u{9664}\u{542f}\u{52a8}", "Clean Start"),
                            b.mqtt5_clean_start,
                            Edit::Clean,
                            cx,
                        ).tooltip(l(
                            "\u{5173}\u{95ed}\u{65f6}\u{ff0c}\u{4f1a}\u{8bdd}\u{8fc7}\u{671f}\u{65f6}\u{95f4}\u{987b}\u{5927}\u{4e8e} 0\u{3002}",
                            "When off, Session Expiry must be greater than zero.",
                        )).into_any_element()
                    } else {
                        toggle(
                            "mqtt-clean",
                            l("\u{6e05}\u{9664}\u{4f1a}\u{8bdd}", "Clean Session"),
                            b.clean_session,
                            Edit::Clean,
                            cx,
                        )
                        .into_any_element()
                    }),
            )
            .child(
                row()
                    .child(marked_input(
                        &eopts.username,
                        l("用户名", "Username"),
                        busy,
                        !value(&eopts.password, cx).is_empty(),
                        t,
                    ))
                    .child(input(&eopts.password, l("密码", "Password"), busy, t)),
            );
        if b.recovery_available(cx) {
            advanced = advanced.child(
                toggle(
                    "mqtt-recovery",
                    l("进程内恢复", "Same-process recovery"),
                    eopts.recovery.as_ref().is_some_and(|target| {
                        *target == RecoveryTarget::from_editor(e, b, cx)
                    }),
                    Edit::Recovery,
                    cx,
                )
                .tooltip(l(
                    "断线后使用同一客户端 ID 尝试恢复一次。重启应用不会恢复。",
                    "Tries once with the same Client ID after connection loss. Does not resume after app restart.",
                )),
            );
        }
        if !e.opts.tls {
            advanced = advanced.child(toggle(
                "mqtt-cleartext",
                l(
                    "允许明文发送凭据",
                    "Allow sending credentials without encryption",
                ),
                eopts.cleartext
                    && eopts
                        .consent_target
                        .as_ref()
                        .is_some_and(|s| *s == RecoveryTarget::from_editor(e, b, cx)),
                Edit::Consent,
                cx,
            ));
        }
        advanced = advanced.child(toggle(
            "mqtt-will",
            l("遗嘱", "Will"),
            eopts.will_enabled,
            Edit::Will,
            cx,
        ));
        if eopts.will_enabled {
            let will = stack()
                .child(required(
                    &eopts.will_topic,
                    l("遗嘱主题", "Will topic"),
                    busy,
                    t,
                ))
                .child(input(
                    &eopts.will_payload,
                    l("遗嘱内容", "Will payload"),
                    busy,
                    t,
                ));
            let mut will_controls = row().flex_wrap();
            if !busy {
                will_controls = will_controls.child(div().w(px(ENCODING_WIDTH)).child(
                    crate::pages::choice::select(
                        "mqtt-will-qos",
                        "QoS",
                        "QoS",
                        Some(eopts.will_qos),
                        (0..3).map(|v| (v, format!("QoS {v}"))).collect(),
                        |app, v, _, cx| {
                            if let Some(book) = app
                                .devices_ui
                                .network
                                .as_mut()
                                .and_then(|n| n.book.as_mut())
                            {
                                book.one_shot.will_qos = v;
                                cx.notify();
                            }
                        },
                        cx,
                    ),
                ));
            } else {
                will_controls =
                    will_controls.child(text(format!("QoS {}", eopts.will_qos), t.ink_muted));
            }
            advanced = advanced.child(will.child(will_controls.child(toggle(
                "mqtt-will-retain",
                l("保留", "Retain"),
                eopts.will_retain,
                Edit::WillRetain,
                cx,
            ))));
        }
        form = form.child(pane(t).flex_shrink_0().child(advanced));
    }
    main = main.child(title).child(form);
    if b.blocked {
        main = main.child(text(
            l(
                "本地配置不可读，已禁止覆盖",
                "Profiles unavailable; overwriting disabled",
            ),
            t.danger,
        ))
    }
    let mut footer = line()
        .flex_shrink_0()
        .border_t_1()
        .border_color(rgb(t.line))
        .pt(px(space::SM));
    if b.selected.is_some() {
        footer = footer
            .child(edit("mqtt-copy", l("复制", "Duplicate"), || Edit::Copy, cx))
            .child(
                edit(
                    "mqtt-delete",
                    if b.deleting {
                        l("确认删除", "Confirm delete")
                    } else {
                        l("删除", "Delete")
                    },
                    || Edit::Delete,
                    cx,
                )
                .disabled(busy || b.blocked),
            )
    }
    let p = e.snapshot(cx);
    let websocket_path = b.ws_path(cx);
    let other = ui
        .mock
        .sessions
        .iter()
        .find(|(_, s)| {
            s.kind == "mqtt"
                && s.online
                && same_mqtt_identity(&s.profile, &p)
                && s.network
                    .as_ref()
                    .and_then(|l| l.mqtt_websocket_path.as_ref())
                    == websocket_path.as_ref()
        })
        .map(|(&id, _)| id);
    footer = footer
        .child(div().flex_1())
        .child(edit("mqtt-save", l("保存", "Save"), || Edit::Save, cx).disabled(busy || b.blocked))
        .child(
            crate::ui::regular_button(Button::new("network-connect"))
                .with_variant(ButtonVariant::Primary)
                .label(if other.is_some() {
                    l("切到会话", "Show session")
                } else if busy {
                    l("连接中…", "Connecting…")
                } else {
                    l("连接", "Connect")
                })
                .disabled(busy)
                .on_click(crate::JanusApp::window_listener(
                    cx,
                    move |app, _, w, cx| {
                        if let Some(id) = other {
                            app.devices_ui.select_tab("mqtt", Some(id));
                            cx.notify()
                        } else {
                            app.connect_mqtt_configured(w, cx)
                        }
                    },
                )),
        );
    body.child(main.child(footer))
        .p(px(space::MD))
        .size_full()
        .into_any_element()
}

/// Live grant candidates only: the publish route is the last applied topic,
/// not the current draft, and the RX list comes from broker-confirmed state.
pub(in super::super) fn mcp_candidate(
    session: &super::super::Session,
    service: &janus_services::AppService,
) -> Option<(SessionKey, String, Vec<String>, String)> {
    if session.kind != "mqtt"
        || !session.hardware
        || !session.online
        || !mcp_exact_topic(&session.applied)
    {
        return None;
    }
    let link = session.network.as_ref()?;
    let key = link.session_key();
    if key.session_id != session.id || key.epoch != session.epoch {
        return None;
    }
    let live = service.live_session(key)?;
    if live.state != janus_services::TransportState::Open || !live.capabilities.topics {
        return None;
    }
    service.mqtt_connack(key)?;
    // Avoid copying any message history into a local grant candidate.
    let snapshot = service.mqtt_snapshot_since(key, u64::MAX)?;
    let rx = mcp_confirmed_topics(&snapshot);
    (!rx.is_empty()).then(|| (key, link.label.clone(), rx, session.applied.clone()))
}

fn mcp_exact_topic(topic: &str) -> bool {
    super::exact(topic) && !topic.starts_with("$share/")
}

fn mcp_confirmed_topics(snapshot: &MqttSnapshot) -> Vec<String> {
    let pending: HashSet<_> = snapshot
        .pending_unsubscribes
        .iter()
        .map(String::as_str)
        .collect();
    snapshot
        .subscriptions
        .iter()
        .filter(|topic| mcp_exact_topic(topic) && !pending.contains(topic.as_str()))
        .cloned()
        .collect()
}

#[cfg(test)]
#[test]
fn mcp_grants_only_confirmed_exact_mqtt_topics() {
    let snapshot = MqttSnapshot {
        subscriptions: vec![
            "test/exact".into(),
            "test/+".into(),
            "test/#".into(),
            "$share/group/test".into(),
            "test/removing".into(),
            "".into(),
            "test/\0".into(),
        ],
        pending: vec!["test/pending".into()],
        pending_unsubscribes: vec!["test/removing".into()],
        ..Default::default()
    };
    assert_eq!(mcp_confirmed_topics(&snapshot), ["test/exact"]);
}

#[derive(Default, Debug)]
pub(super) struct View {
    pub(super) snapshot: MqttSnapshot,
    paused: Option<Vec<Arc<MqttMessage>>>,
    clear: u64,
    dir: u8,
    topic: Option<String>,
    collapsed: Option<bool>,
    reverse: bool,
    selected: Option<u64>,
    transcript: std::cell::RefCell<Option<Transcript>>,
    pub(super) json: bool,
    pub(super) retain: bool,
    pub(super) confirm_empty: Option<String>,
    pub(super) aliases: HashMap<String, String>,
    dashboard_topic: Option<String>,
    dashboard_protocol: Option<String>,
    dashboard_binding: Option<janus_services::StreamBinding>,
    subscription_ui: subscriptions::Ui,
    subscription_colors: std::cell::RefCell<SubscriptionColors>,
    receive_format: received_format::Format,
    large_bodies: std::rc::Rc<std::cell::RefCell<std::collections::VecDeque<LargeBody>>>,
}
#[derive(Clone, Debug)]
struct LargeBody {
    sequence: u64,
    text: Arc<str>,
    ranges: Arc<Vec<std::ops::Range<usize>>>,
    state: gpui_kit::ListState,
}

fn message_body(
    m: &MqttMessage,
    tx: bool,
    format: received_format::Format,
    encoding: TerminalEncoding,
    ink: u32,
    cache: &std::cell::RefCell<std::collections::VecDeque<LargeBody>>,
) -> AnyElement {
    let json = tx || format == received_format::Format::Json;
    if json {
        let cached = {
            let mut entries = cache.borrow_mut();
            entries
                .iter()
                .position(|b| b.sequence == m.sequence)
                .and_then(|i| entries.remove(i))
        };
        let full = if let Some(body) = cached {
            Some(body)
        } else if let Some(json) = received_format::full_json(&m.payload) {
            // The enclosing scroller virtualizes messages, not lines. Small
            // JSON renders inline; huge input gets its own scrollable line list.
            if json.len() <= 8 * 1024
                && json.lines().count() <= 128
                && json.lines().all(|l| l.len() <= 512)
            {
                return text(json, ink)
                    .min_w_0()
                    .max_w_full()
                    .whitespace_normal()
                    .into_any_element();
            }
            let ranges = Arc::new(received_format::layout_ranges(&json));
            Some(LargeBody {
                sequence: m.sequence,
                text: Arc::from(json),
                state: gpui_kit::ListState::new(
                    ranges.len(),
                    gpui_kit::ListAlignment::Top,
                    px(space::PAGE),
                ),
                ranges,
            })
        } else {
            None
        };
        if let Some(body) = full {
            let mut entries = cache.borrow_mut();
            entries.push_back(body.clone());
            while entries.len() > 4 {
                entries.pop_front();
            }
            let LargeBody {
                text: lines,
                ranges,
                state,
                ..
            } = body;
            return gpui_kit::list(state, move |i, _, _| {
                text(lines[ranges[i].clone()].to_string(), ink)
                    .w_full()
                    .min_w_0()
                    .whitespace_normal()
                    .into_any_element()
            })
            .w_full()
            .min_w_0()
            .h(px(control::FORM * 8.0))
            .into_any_element();
        }
    }
    let shown = if tx {
        short(&m.payload, encoding)
    } else {
        format.preview(&m.payload, encoding)
    };
    text(shown, ink)
        .min_w_0()
        .max_w_full()
        .whitespace_normal()
        .into_any_element()
}

fn payload(b: &[u8], encoding: TerminalEncoding) -> String {
    encoding
        .codec()
        .decode_without_bom_handling_and_without_replacement(b)
        .map(|text| text.into_owned())
        .unwrap_or_else(|| b.iter().map(|v| format!("{v:02X} ")).collect())
}
fn short(b: &[u8], encoding: TerminalEncoding) -> String {
    payload(&b[..b.len().min(512)], encoding)
        .chars()
        .take(100)
        .collect::<String>()
        .replace(['\r', '\n'], " ")
}
pub(in super::super) struct Presentation {
    pub english: bool,
    pub clock: DisplayClock,
}

fn message_metadata(clock: &DisplayClock, m: &MqttMessage) -> String {
    let mut meta = clock.format(m.timestamp_ms);
    if !meta.is_empty() {
        meta.push_str(" · ");
    }
    meta.push_str(if m.direction == Direction::Tx {
        "TX"
    } else {
        "RX"
    });
    use std::fmt::Write as _;
    if let Some(q) = m.mqtt_qos {
        let _ = write!(meta, " · QoS {}", qos_number(q));
    }
    let _ = write!(meta, " · {} B", m.payload.len());
    meta
}
fn mutate(app: &mut JanusApp, id: u64, change: impl FnOnce(&mut View), cx: &mut Cx<'_>) {
    if app.route == Route::Mqtt
        && app.devices_ui.active_tab("mqtt") == Some(id)
        && let Some(link) = app
            .devices_ui
            .mock
            .sessions
            .get_mut(&id)
            .and_then(|s| s.network.as_mut())
    {
        change(&mut link.view);
        cx.notify()
    }
}
fn confirmed_filter(v: &View) -> Option<&str> {
    v.topic
        .as_deref()
        .filter(|filter| v.snapshot.subscriptions.iter().any(|topic| topic == filter))
}
// Keep the subscribed identity intact for the list, selection and UNSUBSCRIBE.
fn shared_topic_pattern(filter: &str) -> Option<&str> {
    let (group, pattern) = filter.strip_prefix("$share/")?.split_once('/')?;
    (!group.is_empty()
        && !group.contains(['+', '#'])
        && !pattern.is_empty()
        && janus_services::mqtt::valid_filter(filter))
    .then_some(pattern)
}

fn filter_matches_topic(filter: &str, topic: &str) -> bool {
    let filter = if filter.starts_with("$share/") {
        let Some(pattern) = shared_topic_pattern(filter) else {
            return false;
        };
        pattern
    } else {
        filter
    };
    if topic.starts_with('$') && (filter.starts_with('+') || filter.starts_with('#')) {
        return false;
    }
    let mut names = topic.split('/');
    for level in filter.split('/') {
        if level == "#" {
            return true;
        }
        if !names
            .next()
            .is_some_and(|name| level == "+" || name == level)
        {
            return false;
        }
    }
    names.next().is_none()
}
#[test]
fn mqtt_wildcard_rows_match_actual_topics_without_matching_system_root() {
    assert!(filter_matches_topic("sensors/+/temp", "sensors//temp"));
    assert!(filter_matches_topic("sensors/#", "sensors"));
    assert!(filter_matches_topic("$SYS/#", "$SYS/status"));
    assert!(!filter_matches_topic("#", "$SYS/status"));
    assert!(!filter_matches_topic("sensors/+", "sensors"));
    assert!(!filter_matches_topic("sensors/+", "sensors/a/x"));
}

#[test]
fn mqtt_shared_filters_match_actual_topic_levels_and_keep_system_rules() {
    assert!(filter_matches_topic(
        "$share/group/plant/+/temp",
        "plant/1/temp"
    ));
    assert!(filter_matches_topic(
        "$share/group/plant/1/temp",
        "plant/1/temp"
    ));
    assert!(!filter_matches_topic(
        "$share/group/plant/+/temp",
        "plant/1/humidity"
    ));
    assert!(filter_matches_topic("$share/group/$SYS/#", "$SYS/status"));
    assert!(!filter_matches_topic("$share/group/#", "$SYS/status"));
    assert!(!filter_matches_topic(
        "$share/group/+/status",
        "$SYS/status"
    ));
    assert!(!filter_matches_topic("$share//plant/#", "plant/1"));
    assert!(!filter_matches_topic("$share/group/", "plant/1"));
    assert!(!filter_matches_topic("$share/g/plant/#/invalid", "plant/1"));
    assert!(!filter_matches_topic("$share/g/plant/#/bad\0", "plant/1"));
    assert!(!filter_matches_topic("$share/g\0/plant/#", "plant/1"));
}

fn matches(
    m: &MqttMessage,
    v: &View,
    matcher: Option<&log_filter::Matcher>,
    encoding: TerminalEncoding,
) -> bool {
    m.sequence > v.clear
        && (v.dir == 0 || (v.dir == 1) == (m.direction == Direction::Rx))
        && confirmed_filter(v).is_none_or(|t| filter_matches_topic(t, &m.topic))
        && matcher.is_none_or(|matcher| {
            let payload = encoding
                .codec()
                .decode_without_bom_handling_and_without_replacement(&m.payload);
            matcher.matches_fields(&[
                (Some(m.topic.as_str()), m.topic.as_bytes()),
                (payload.as_deref(), &m.payload),
            ])
        })
}
#[derive(Debug)]
struct Transcript {
    state: Entity<MessageScrollerState>,
    rows: Vec<u64>,
}
/// Keep the same row and pixel offset if possible. When it was removed,
/// the closest next survivor is the natural continuation of the old view.
fn transcript_anchor(old: &[u64], next: &[u64], index: usize) -> Option<(usize, bool)> {
    let selected = *old.get(index)?;
    if let Some(next_index) = next.iter().position(|&key| key == selected) {
        return Some((next_index, true));
    }
    let positions: HashMap<_, _> = next.iter().enumerate().map(|(i, &key)| (key, i)).collect();
    old[index + 1..]
        .iter()
        .chain(old[..index].iter().rev())
        .find_map(|key| positions.get(key).map(|&i| (i, false)))
}
#[test]
fn mqtt_transcript_preserves_reader_identity_through_ring_eviction() {
    assert_eq!(
        transcript_anchor(&[3, 4, 5, 6], &[4, 5, 6, 7], 2),
        Some((1, true))
    );
    assert_eq!(
        transcript_anchor(&[3, 4, 5, 6], &[7, 6, 5, 4], 2),
        Some((2, true))
    );
    assert_eq!(
        transcript_anchor(&[3, 4, 5, 6], &[7, 6, 5, 4], 0),
        Some((3, false))
    );
    assert_eq!(
        transcript_anchor(&[6, 5, 4, 3], &[7, 6, 3], 1),
        Some((2, false))
    );
    assert_eq!(
        transcript_anchor(&[3, 4, 5, 6], &[4, 9], 2),
        Some((0, false))
    );
    assert_eq!(transcript_anchor(&[3, 4, 5, 6], &[7, 8], 2), None);
    assert_eq!(transcript_anchor(&[3, 4], &[3, 4, 5], 2), None);
}
fn scroller(v: &View, rows: &[Arc<MqttMessage>], cx: &mut Cx<'_>) -> Entity<MessageScrollerState> {
    let keys: Vec<_> = rows.iter().map(|m| m.sequence).collect();
    let mut holder = v.transcript.borrow_mut();
    let transcript = holder.get_or_insert_with(|| Transcript {
        state: cx.new(|cx| MessageScrollerState::new(0, cx)),
        rows: vec![],
    });
    if transcript.rows != keys {
        let old = &transcript.rows;
        transcript.state.update(cx, |state, cx| {
            if keys.starts_with(old) && !v.reverse {
                state.append(keys.len() - old.len(), cx);
            } else {
                let mut top = state.logical_scroll_top();
                let anchor = transcript_anchor(old, &keys, top.item_ix);
                let follow = state.is_following_tail();
                state.reset(keys.len(), cx);
                if v.reverse && top.item_ix == 0 {
                    state.scroll_to_item(0, cx);
                } else if !v.reverse && follow {
                    state.scroll_to_end(cx);
                } else if let Some((i, same_row)) = anchor {
                    top.item_ix = i;
                    if !same_row {
                        top.offset_in_item = px(0.);
                    }
                    state.scroll_to_offset(top, cx);
                } else if v.reverse {
                    state.scroll_to_item(0, cx);
                }
            }
        });
        transcript.rows = keys;
    }
    transcript.state.clone()
}
fn visible_messages(
    v: &View,
    matcher: Option<&log_filter::Matcher>,
    encoding: TerminalEncoding,
) -> Vec<Arc<MqttMessage>> {
    let mut rows = v
        .paused
        .as_ref()
        .unwrap_or(&v.snapshot.messages)
        .iter()
        .filter(|m| matches(m, v, matcher, encoding))
        .cloned()
        .collect::<Vec<_>>();
    if v.reverse {
        rows.reverse()
    }
    rows
}
fn stream_tools(
    s: &Session,
    v: &View,
    f: &Fields,
    en: bool,
    export_rows: Arc<Vec<Arc<MqttMessage>>>,
    cx: &mut Cx<'_>,
) -> Div {
    let l = move |zh, eng| tr2(en, zh, eng);
    let id = s.id;
    let epoch = s.epoch;
    row()
        .flex_shrink_0()
        .child(
            Button::new("mqtt-freeze")
                .small()
                .h(px(control::TERMINAL))
                .ghost()
                .label(if v.paused.is_some() {
                    l("恢复显示", "Resume")
                } else {
                    l("暂停显示", "Pause")
                })
                .on_click(crate::JanusApp::window_listener(
                    cx,
                    move |app, _, _, cx| {
                        mutate(
                            app,
                            id,
                            |v| {
                                v.paused = if v.paused.is_some() {
                                    None
                                } else {
                                    Some(v.snapshot.messages.clone())
                                }
                            },
                            cx,
                        )
                    },
                )),
        )
        .child(
            Button::new("mqtt-export")
                .small()
                .h(px(control::TERMINAL))
                .ghost()
                .label(l("导出", "Export"))
                .disabled(export_rows.is_empty() || f.tools.export == export::State::Saving)
                .on_click(crate::JanusApp::window_listener(
                    cx,
                    move |app, _, _, cx| {
                        export::mqtt(app, id, epoch, export_rows.clone(), cx);
                    },
                )),
        )
        .child(
            Button::new("mqtt-clear")
                .small()
                .h(px(control::TERMINAL))
                .ghost()
                .label(l("清屏", "Clear"))
                .on_click(crate::JanusApp::window_listener(
                    cx,
                    move |app, _, _, cx| {
                        mutate(
                            app,
                            id,
                            |v| {
                                v.clear =
                                    v.snapshot.messages.last().map_or(v.clear, |m| m.sequence);
                                v.selected = None
                            },
                            cx,
                        )
                    },
                )),
        )
        .child(terminal_toolbar::encoding_menu(s, en, cx))
}

#[allow(clippy::too_many_arguments)] // Explicit session, presentation, and rendering inputs.
fn stream(
    s: &Session,
    v: &View,
    t: &Tokens,
    Presentation { english: en, clock }: Presentation,
    f: &Fields,
    rows: Arc<Vec<Arc<MqttMessage>>>,
    glass: &crate::theme::glass::Glass,
    cx: &mut Cx<'_>,
) -> Div {
    let l = move |zh, eng| tr2(en, zh, eng);
    let id = s.id;
    let key = s.network.as_ref().unwrap().key;
    let encoding = s.effective_encoding();
    let mut wrap = stack()
        .flex_1()
        .min_h_0()
        .overflow_hidden()
        .when(glass.translucent(), |el| {
            glass.decorate(
                el.rounded(crate::ui::design::corner::LG)
                    .border_1()
                    .p(px(space::SM)),
                *t,
                crate::theme::glass::Layer::Log,
                crate::ui::design::corner::LG,
            )
        });
    let mut header = row().flex_wrap();
    header = header.child(
        div()
            .w(px(ENCODING_WIDTH))
            .flex_shrink_0()
            .child(crate::pages::choice::select(
                format!("mqtt-receive-format-{id}"),
                l("接收格式", "Receive format"),
                "Plaintext",
                Some(v.receive_format),
                received_format::Format::ALL
                    .iter()
                    .map(|item| (*item, item.label().into()))
                    .collect(),
                move |app, format, w, cx| {
                    app.with_session_window(w, cx, |app, w, cx| {
                        if let Some(view) = subscriptions::view_mut(app, key, w) {
                            view.receive_format = format;
                            cx.notify();
                        }
                    });
                },
                cx,
            )),
    );
    if let Some(filter) = confirmed_filter(v) {
        header = header.child(
            crate::ui::regular_button(Button::new(("mqtt-filter-chip", id)))
                .ghost()
                .max_w(px(ENCODING_WIDTH + space::PAGE))
                .overflow_hidden()
                .tooltip(filter.to_owned())
                .accessibility_label(l("清除主题筛选", "Clear topic filter"))
                .child(
                    row()
                        .gap(px(space::XS))
                        .min_w_0()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(text(filter.to_owned(), t.accent).truncate()),
                        )
                        .child(
                            Icon::new(IconId::Close)
                                .size(px(control::INLINE_ICON))
                                .flex_shrink_0(),
                        ),
                )
                .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                    if let Some(view) = subscriptions::view_mut(app, key, w) {
                        view.topic = None;
                        cx.notify();
                    }
                })),
        );
    }
    for (i, name) in [l("全部", "All"), l("接收", "RX"), l("发布", "TX")]
        .into_iter()
        .enumerate()
    {
        header = header.child(
            Button::new(format!("mqtt-dir-{i}"))
                .small()
                .h(px(control::TERMINAL))
                .label(name)
                .with_variant(if v.dir == i as u8 {
                    ButtonVariant::Primary
                } else {
                    ButtonVariant::Ghost
                })
                .on_click(crate::JanusApp::window_listener(
                    cx,
                    move |app, _, _, cx| mutate(app, id, |v| v.dir = i as u8, cx),
                )),
        );
    }
    header = header.child(
        Button::new("mqtt-order")
            .small()
            .h(px(control::TERMINAL))
            .ghost()
            .label(if v.reverse {
                l("时间 ↓", "Time ↓")
            } else {
                l("时间 ↑", "Time ↑")
            })
            .on_click(JanusApp::window_listener(cx, move |app, _, w, cx| {
                if let Some(view) = subscriptions::view_mut(app, key, w) {
                    view.reverse = !view.reverse;
                    cx.notify();
                }
            })),
    );
    header = header
        .child(div().flex_1().min_w_0())
        .child(log_filter_ui::trigger(s, f, en, cx));
    if f.log_filter.applied(s.epoch).is_some() || confirmed_filter(v).is_some() || v.dir != 0 {
        header = header.child(text(
            format!("{} {}", l("匹配", "Matches"), rows.len()),
            t.ink_muted,
        ));
    }
    wrap = wrap.child(header);
    let ink = t.ink;
    let bubble_alpha = glass.bubble_alpha();
    let tokens = *t;
    let receive_format = v.receive_format;
    let large_bodies = v.large_bodies.clone();
    let dark = subscriptions::dark(t);
    let stripes: Vec<_> = {
        let colors = v.subscription_colors.borrow();
        rows.iter()
            .map(|m| {
                if m.direction == Direction::Tx {
                    Some(t.accent)
                } else {
                    colors.topic_color(&m.topic, m.direction, dark)
                }
            })
            .collect()
    };
    let selected = v
        .selected
        .and_then(|seq| rows.iter().find(|m| m.sequence == seq).cloned());
    let state = scroller(v, &rows, cx);
    let selected_id = v.selected;
    let weak = cx.weak_entity();
    wrap = wrap.child(
        MessageScroller::new(("mqtt-stream", id), state, move |index, _, _| {
            let m = &rows[index];
            let seq = m.sequence;
            let tx = m.direction == Direction::Tx;
            let weak = weak.clone();
            let meta = message_metadata(&clock, m);
            let header = MessageHeader::new().child(text(meta, tokens.ink_muted).text_xs());
            let (fill, metadata) = (tokens.surface, tokens.ink_muted);
            let bubble = Bubble::new()
                .with_variant(BubbleVariant::Secondary)
                .content(
                    BubbleContent::new()
                        .relative()
                        .bg(gpui_kit::rgba((fill << 8) | bubble_alpha))
                        .rounded(crate::ui::design::corner::LG)
                        .border_color(rgb(tokens.line))
                        .children(stripes[index].map(|stripe| {
                            div()
                                .absolute()
                                .top(px(space::XS))
                                .bottom(px(space::XS))
                                .w(px(space::XS))
                                .rounded(crate::ui::design::corner::SM)
                                .bg(rgb(stripe))
                                .when(tx, |bar| bar.right(px(space::XXS)))
                                .when(!tx, |bar| bar.left(px(space::XXS)))
                        }))
                        .px(px(space::MD))
                        .py(px(space::SM))
                        .child(
                            stack()
                                .gap(px(space::XS))
                                .child(
                                    row()
                                        .min_w_0()
                                        .child(
                                            text(m.topic.clone(), metadata)
                                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                                .min_w_0()
                                                .truncate()
                                                .text_xs(),
                                        )
                                        .children(m.retain.then(|| {
                                            text(l("保留", "Retain"), metadata)
                                                .flex_shrink_0()
                                                .text_xs()
                                        })),
                                )
                                .child(message_body(
                                    m,
                                    tx,
                                    receive_format,
                                    encoding,
                                    tokens.ink,
                                    &large_bodies,
                                )),
                        ),
                );
            Button::new(("mqtt-row", seq))
                .ghost()
                .w_full()
                .h_auto()
                .px(px(space::SM))
                .py(px(space::XS))
                .toggled(selected_id == Some(seq))
                .accessibility_label(format!(
                    "{} · {}",
                    if tx {
                        l("发送", "Sent")
                    } else {
                        l("接收", "Received")
                    },
                    m.topic
                ))
                .child(
                    Message::new()
                        .alignment(if tx {
                            MessageAlignment::End
                        } else {
                            MessageAlignment::Start
                        })
                        .header(header)
                        .content(MessageContent::new().bubble(bubble)),
                )
                .on_click(move |_, window, cx| {
                    let _ = weak.update(cx, |app, cx| {
                        app.with_session_window(window, cx, |app, _, cx| {
                            mutate(
                                app,
                                id,
                                |v| v.selected = (v.selected != Some(seq)).then_some(seq),
                                cx,
                            );
                        })
                    });
                })
        })
        .jump_button(!v.reverse)
        .with_jump_button_label(l("跳到最新", "Jump to latest"))
        .w_full()
        .flex_1()
        .min_h(px(MESSAGE_ROW_HEIGHT)),
    );
    if let Some(m) = selected {
        let topic = m.topic.clone();
        let input = f.config.clone();
        wrap = wrap.child(
            row()
                .child(text(topic.clone(), ink).flex_1().truncate())
                .child(
                    Button::new("mqtt-use")
                        .small()
                        .h(px(control::TERMINAL))
                        .label(l("填入发布主题", "Use topic"))
                        .on_click(crate::JanusApp::window_listener(cx, move |_, _, w, cx| {
                            set(&input, &topic, w, cx)
                        })),
                )
                .child(
                    Button::new("mqtt-copy-body")
                        .small()
                        .h(px(control::TERMINAL))
                        .label(l("复制负载", "Copy payload"))
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(payload(
                                &m.payload, encoding,
                            )))
                        }),
                ),
        );
    }
    wrap
}
/// MQTT source creation is an explicit local operation, separate from the
/// publisher. Selecting a topic never subscribes or publishes anything.
fn dashboard_feed(s: &Session, t: &Tokens, en: bool, off: bool, cx: &mut Cx<'_>) -> Div {
    let l = |zh, eng| tr2(en, zh, eng);
    let id = s.id;
    let link = s.network.as_ref().unwrap();
    let v = &link.view;
    let key = link.key;
    let topics: Vec<_> = v
        .snapshot
        .granted_qos
        .keys()
        .filter(|topic| {
            !topic.contains(['#', '+'])
                && !topic.starts_with("$share/")
                && !v.snapshot.pending_unsubscribes.contains(topic)
        })
        .map(|topic| (topic.clone(), topic.clone()))
        .collect();
    let chosen = v
        .dashboard_topic
        .clone()
        .filter(|topic| topics.iter().any(|(key, _)| key == topic));
    let decoder = v
        .dashboard_protocol
        .clone()
        .unwrap_or_else(|| "wave-text".into());
    let topic = crate::pages::choice::select(
        format!("mqtt-dashboard-topic-{id}"),
        l("仪表盘订阅主题", "Dashboard RX topic"),
        l("已订阅的具体主题", "Confirmed exact topic"),
        chosen.clone(),
        topics,
        move |a, topic, _, cx| mutate(a, id, |v| v.dashboard_topic = Some(topic), cx),
        cx,
    );
    let protocol = crate::pages::choice::select(
        format!("mqtt-dashboard-protocol-{id}"),
        l("仪表盘协议", "Dashboard protocol"),
        "Text",
        Some(decoder.clone()),
        vec![
            ("wave-text".to_string(), "CSV / Wave text".into()),
            ("justfloat".to_string(), "JustFloat".into()),
            ("plain-text".to_string(), "Plain text".into()),
        ],
        move |a, protocol, _, cx| mutate(a, id, |v| v.dashboard_protocol = Some(protocol), cx),
        cx,
    );
    let can_apply = !off && chosen.is_some();
    let active = v.dashboard_binding;
    row()
        .flex_wrap()
        .child(text(l("仪表盘解析", "Dashboard decode"), t.ink_muted))
        .child(div().flex_1().min_w(px(TOPIC_MIN_WIDTH)).child(topic))
        .child(div().w(px(ENCODING_WIDTH + 48.)).child(protocol))
        .child(
            crate::ui::regular_button(Button::new(("mqtt-dashboard-apply", id)))
                .label(l("应用", "Apply"))
                .disabled(!can_apply)
                .on_click(crate::JanusApp::window_listener(cx, move |a, _, _, cx| {
                    if !can_apply
                        || a.route != Route::Mqtt
                        || a.devices_ui.active_tab("mqtt") != Some(id)
                    {
                        return;
                    }
                    let Some(topic) = chosen.as_ref() else {
                        return;
                    };
                    let config = janus_services::ProtocolConfig {
                        id: decoder.clone(),
                        version: 1,
                        line: None,
                    };
                    match a.service.bind_mqtt_dashboard(key, topic, config) {
                        Ok(binding) => mutate(a, id, |v| v.dashboard_binding = Some(binding), cx),
                        Err(error) => a.report_operation_error(
                            crate::operation_notice::NoticeScope::Tab(Route::Mqtt, id),
                            error.to_string(),
                        ),
                    }
                    cx.notify();
                })),
        )
        .children(active.map(|binding| {
            crate::ui::regular_button(Button::new(("mqtt-dashboard-clear", id)))
                .label(l("关闭解析", "Disable"))
                .on_click(crate::JanusApp::window_listener(cx, move |a, _, _, cx| {
                    if a.route != Route::Mqtt || a.devices_ui.active_tab("mqtt") != Some(id) {
                        return;
                    }
                    if a.service
                        .mqtt_dashboard_binding(binding.device_id)
                        .is_none()
                    {
                        mutate(a, id, |v| v.dashboard_binding = None, cx);
                    } else {
                        match a.service.clear_mqtt_dashboard(binding) {
                            Ok(()) => mutate(a, id, |v| v.dashboard_binding = None, cx),
                            Err(error) => a.report_operation_error(
                                crate::operation_notice::NoticeScope::Tab(Route::Mqtt, id),
                                error.to_string(),
                            ),
                        }
                    }
                    cx.notify();
                }))
        }))
}

#[allow(clippy::too_many_arguments)] // Keep the window owner and material explicit.
pub(in super::super) fn session(
    s: &Session,
    f: &Fields,
    t: &Tokens,
    presentation: Presentation,
    grid: Grid,
    glass: crate::theme::glass::Glass,
    owner: Option<gpui_kit::AnyWindowHandle>,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let en = presentation.english;
    let l = move |zh, eng| tr2(en, zh, eng);
    let id = s.id;
    let epoch = s.epoch;
    let link = s.network.as_ref().unwrap();
    let v = &link.view;
    let wide = has_rail(grid);
    let hidden = v.collapsed.unwrap_or(!wide);
    let off = !s.can_send() || link.mqtt_recovering;
    v.subscription_ui.sync(v);
    let rows = Arc::new(visible_messages(
        v,
        f.log_filter.applied(s.epoch),
        s.effective_encoding(),
    ));
    let toolbar = row()
        .flex_wrap()
        .child(
            crate::ui::regular_button(Button::new("mqtt-rail"))
                .ghost()
                .label(if hidden {
                    l("订阅 ›", "Topics ›")
                } else {
                    l("‹ 收起", "‹ Hide")
                })
                .on_click(crate::JanusApp::window_listener(
                    cx,
                    move |app, _, _, cx| mutate(app, id, |v| v.collapsed = Some(!hidden), cx),
                )),
        )
        .child(div().flex_1())
        .children(hidden.then(|| subscriptions::new_button(s, v, t, en, off, owner, cx)))
        .child(stream_tools(s, v, f, en, rows.clone(), cx))
        .children(
            f.capture
                .as_ref()
                .map(|r| crate::ui::regular_button(r.toolbar_button(s, en, cx))),
        )
        .child(
            crate::ui::regular_button(action(
                s,
                Action::Connection,
                if s.online {
                    l("断开", "Disconnect")
                } else {
                    l("已断开", "Offline")
                },
                !s.can_send(),
                cx,
            ))
            .ghost(),
        );
    let mut body = div()
        .flex()
        .gap(px(grid.gutter()))
        .flex_1()
        .min_h(px(message_pane_min_height(v.selected.is_some())))
        .overflow_hidden();
    if !hidden {
        let rail = subscriptions::rail(
            s,
            v,
            t,
            en,
            off,
            grid.span(if wide { 6 } else { 8 }),
            owner,
            cx,
        );
        body = body.child(rail.when(glass.translucent(), |el| {
            glass.decorate(
                el.rounded(crate::ui::design::corner::LG)
                    .border_1()
                    .p(px(space::SM)),
                *t,
                crate::theme::glass::Layer::Panel,
                crate::ui::design::corner::LG,
            )
        }));
    }
    body = body.child(stream(s, v, t, presentation, f, rows, &glass, cx));
    let mode = if v.json { 2 } else { u8::from(s.send_hex) };
    let format = crate::pages::choice::select(
        format!("mqtt-encoding-{id}"),
        l("发送格式", "Encoding"),
        "Text",
        Some(mode),
        vec![(0, "Text".into()), (1, "HEX".into()), (2, "JSON".into())],
        move |a, v, w, cx| {
            if let Some(f) = a.devices_ui.fields.get_mut(&id) {
                f.repeat = None;
                if v == 1 {
                    super::super::clean_hex_draft(&f.draft, w, cx);
                }
            }
            mutate(a, id, |view| view.json = v == 2, cx);
            if let Some(s) = a.devices_ui.mock.sessions.get_mut(&id) {
                s.send_hex = v == 1
            }
        },
        cx,
    );
    let publisher = row()
        .flex_wrap()
        .border_t_1()
        .border_color(rgb(t.line))
        .pt(px(space::SM))
        .child(text(l("发布主题", "Publish"), t.ink_muted))
        .child(div().flex_1().min_w(px(TOPIC_MIN_WIDTH)).child(
            profile_form::parameter_input(&f.config).aria_label(l("发布主题", "Publish topic")),
        ))
        .child(qos_select(
            s,
            false,
            off || f.repeat.is_some() || f.repeat_open,
            cx,
        ))
        .child(div().w(px(ENCODING_WIDTH)).child(format))
        .child(
            Checkbox::new("mqtt-retain")
                .with_size(gpui_kit::component::Size::Large)
                .min_h(px(crate::ui::design::control::FORM))
                .items_center()
                .checked(v.retain)
                .disabled(off)
                .label(l("保留", "Retain"))
                .on_change(crate::JanusApp::window_listener(
                    cx,
                    move |a, checked, _, cx| {
                        if let Some(f) = a.devices_ui.fields.get_mut(&id) {
                            f.repeat = None;
                        }
                        mutate(
                            a,
                            id,
                            |v| {
                                v.retain = *checked;
                                v.confirm_empty = None;
                            },
                            cx,
                        )
                    },
                )),
        );
    let publish_actions = row()
        .child(super::super::automation_button(s, false, en, cx))
        .flex_shrink_0()
        .justify_end()
        .child(crate::ui::regular_button(action(
            s,
            Action::Repeat,
            match (en, f.repeat.is_some()) {
                (true, true) => "Stop repeating",
                (true, false) => "Repeat send",
                (false, true) => "停止循环发送",
                (false, false) => "循环发送",
            },
            (off || s.publish_qos != 0) && f.repeat.is_none(),
            cx,
        )))
        .child(
            crate::ui::regular_button(action(
                s,
                Action::Send,
                if v.confirm_empty.as_deref() == Some(f.config.read(cx).value().as_ref())
                    && f.draft.read(cx).value().is_empty()
                {
                    if v.retain {
                        l("确认清除", "Clear retained?")
                    } else {
                        l("确认发空消息", "Send empty?")
                    }
                } else {
                    l("发送", "Send")
                },
                off,
                cx,
            ))
            .with_variant(ButtonVariant::Primary),
        );
    let keyboard = crate::JanusApp::window_listener(cx, move |a, ev: &KeyDownEvent, w, cx| {
        if ev.keystroke.key == "enter" && ev.keystroke.modifiers.control {
            cx.stop_propagation();
            w.prevent_default();
            if !ev.is_held
                && a.devices_ui
                    .fields
                    .get(&id)
                    .is_some_and(|f| !f.draft.read(cx).is_composing())
            {
                a.console_action(id, epoch, Action::Send, w, cx);
                cx.notify()
            }
        }
    });
    // Preserve at least one complete message row. If the publisher or editor
    // takes extra vertical space, the workspace scrolls rather than clipping actions.
    let mut page = stack()
        .id(("mqtt-session", id))
        .size_full()
        .p(px(space::MD))
        .overflow_y_scroll()
        .child(toolbar)
        .child(dashboard_feed(s, t, en, off, cx));
    // Empty/retained payload prompts are an intentional safety confirmation,
    // not operation failures. Keep the existing local confirmation affordance.
    if matches!(s.error, SESSION_CONFIRM_RETAIN | SESSION_CONFIRM_EMPTY) {
        page = page.child(text(session_error(s.error, en), t.warn).truncate());
    }
    page.child(body)
        .child(publisher)
        .children(
            (!link.mqtt_recovering)
                .then(|| repeat::controls(s, f, t, en, cx))
                .flatten(),
        )
        .child(
            row()
                .flex_wrap()
                .items_end()
                .child(
                    div()
                        .flex_1()
                        .min_w(px(TOPIC_MIN_WIDTH))
                        .capture_key_down(keyboard)
                        .child(
                            glass
                                .style(
                                    Textarea::new(&f.draft),
                                    *t,
                                    crate::theme::glass::Layer::Input,
                                )
                                .small()
                                .min_h(px(PAYLOAD_MIN_HEIGHT))
                                .max_h(px(if wide {
                                    PAYLOAD_MAX_HEIGHT
                                } else {
                                    PAYLOAD_NARROW_MAX_HEIGHT
                                }))
                                .aria_label(l(
                                    "负载，Ctrl+Enter 发送",
                                    "Payload · Ctrl+Enter to send",
                                )),
                        ),
                )
                .child(publish_actions),
        )
        .into_any_element()
}

// Explicit, local-only smoke. Never resolves a DNS name or loads a saved profile.
#[cfg(debug_assertions)]
impl JanusApp {
    pub(crate) fn mqtt_probe_step(
        &mut self,
        step: &mut usize,
        w: &mut Window,
        cx: &mut Cx<'_>,
    ) -> bool {
        const TOPIC: &str = "janus/test";
        const DATA: &str = r#"{"device":"Janus","temperature":23.5}"#;
        let ui = &mut self.devices_ui;
        if self.route != Route::Mqtt || self.searching {
            return false;
        }
        let Some(net) = &ui.network else { return false };
        if let Some(err) = net.errors.get(&Route::Mqtt) {
            eprintln!("JANUS_MQTT_LOCAL_FAILED {}", err.localized(true));
            return true;
        }
        if net.busy.contains(&Route::Mqtt) {
            return false;
        }
        if *step == 0 || *step == 2 {
            let port = std::env::var("JANUS_LOCAL_MQTT_PORT")
                .unwrap()
                .parse::<u16>()
                .unwrap();
            assert!(port > 0);
            let ca = std::env::var("JANUS_LOCAL_MQTT_CA").unwrap();
            assert!(std::path::Path::new(&ca).is_file());
            let client = if *step == 0 { "JanusRx" } else { "JanusTx" };
            ui.select_tab("mqtt", None);
            let e = &ui.editors[&("mqtt", 0)];
            ui.network.as_ref().unwrap().book.as_ref().unwrap().assign(
                e,
                [
                    client.into(),
                    "Loopback".into(),
                    "127.0.0.1".into(),
                    port.to_string(),
                    client.into(),
                    ca,
                    "0".into(),
                    "/mqtt".into(),
                    "0".into(),
                ],
                w,
                cx,
            );
            assert_eq!(e.snapshot(cx).host, "127.0.0.1");
            self.connect_network(Route::Mqtt, false, cx);
            *step += 1;
            return false;
        }
        let Some(id) = ui.active_tab("mqtt") else {
            return false;
        };
        let s = &ui.mock.sessions[&id];
        let epoch = s.epoch;
        let link = s.network.as_ref().unwrap();
        let Some(f) = ui.fields.get(&id) else {
            return false;
        };
        match *step {
            1 => {
                set(&f.filter, TOPIC, w, cx);
                self.console_action(id, epoch, Action::Subscribe, w, cx);
                *step = 4;
            }
            4 if link.view.snapshot.subscriptions.iter().any(|t| t == TOPIC) => {
                *step = 2;
            }
            3 => {
                set(&f.config, TOPIC, w, cx);
                f.draft.update(cx, |i, cx| i.set_value(DATA, w, cx));
                self.console_action(id, epoch, Action::Send, w, cx);
                *step = 5;
            }
            5 if link.view.snapshot.messages.iter().any(|m| {
                m.direction == Direction::Tx
                    && m.topic == TOPIC
                    && m.payload.as_ref() == DATA.as_bytes()
            }) =>
            {
                let rx = ui
                    .mock
                    .sessions
                    .iter()
                    .find(|(_, s)| s.kind == "mqtt" && s.profile.client == "JanusRx")
                    .unwrap()
                    .0;
                ui.select_tab("mqtt", Some(*rx));
                *step = 6;
                cx.notify()
            }
            6 if link.view.snapshot.messages.iter().any(|m| {
                m.direction == Direction::Rx
                    && m.topic == TOPIC
                    && m.payload.as_ref() == DATA.as_bytes()
            }) =>
            {
                eprintln!(
                    "JANUS_MQTT_LOCAL_OK two TLS clients, SUBACK, matching TX/RX topic and {} bytes",
                    DATA.len()
                );
                return true;
            }
            _ => {}
        }
        false
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retained_mqtt_feedback_follows_the_current_language() {
        let retained = UiNotice::ProfileSaved;
        assert_eq!(retained.localized(false), "已保存到本机");
        assert_eq!(retained.localized(true), "Saved locally");
        assert_eq!(retained.localized(false), "已保存到本机");
        let retained = UiNotice::ProfileNameRequired;
        assert_eq!(retained.localized(false), "请输入连接名称");
        assert_eq!(retained.localized(true), "Enter a connection name");
        for (reason, zh) in [
            (SESSION_DUPLICATE_SUB, "已订阅或等待确认"),
            (SESSION_INVALID_SUB, "订阅筛选器无效"),
            (SESSION_EXACT_TOPIC, "请输入非空精确主题"),
            (SESSION_INVALID_JSON, "无效 JSON"),
            (SESSION_CONFIRM_RETAIN, "确认清除保留消息"),
            (SESSION_CONFIRM_EMPTY, "再次点击确认空消息"),
        ] {
            assert_eq!(session_error(reason, false), zh);
            assert_eq!(session_error(reason, true), reason);
            assert_eq!(session_error(reason, false), zh);
        }
        assert_eq!(session_error("driver: raw", false), "driver: raw");
    }
    #[test]
    fn mqtt_timestamp_uses_event_zone_and_wraps_midnight() {
        let east = DisplayClock::in_zone(jiff::tz::offset(8).to_time_zone(), false, true);
        let west = DisplayClock::in_zone(jiff::tz::offset(-5).to_time_zone(), true, false);
        let msg = |timestamp_ms| MqttMessage {
            timestamp_ms,
            sequence: 1,
            direction: Direction::Rx,
            topic: "sample".into(),
            retain: false,
            mqtt_qos: Some(MqttQos::AtLeastOnce),
            payload: Arc::from(&b"x"[..]),
        };
        assert_eq!(
            message_metadata(&east, &msg(79_200_123)),
            "06:00:00.123 · RX · QoS 1 · 1 B"
        );
        assert_eq!(
            message_metadata(&west, &msg(1_000)),
            "07:00:01 PM · RX · QoS 1 · 1 B"
        );
        let utc = DisplayClock::new(true, false, true);
        assert_eq!(
            message_metadata(&utc, &msg(79_200_123)),
            "22:00:00.123 · RX · QoS 1 · 1 B"
        );
    }

    #[test]
    fn export_snapshot_uses_frozen_visible_order_without_mutating_stream() {
        let message = |sequence, direction, topic: &str| {
            Arc::new(MqttMessage {
                sequence,
                topic: topic.into(),
                timestamp_ms: sequence,
                direction,
                retain: false,
                mqtt_qos: None,
                payload: Arc::from(&b"value"[..]),
            })
        };
        let mut v = View {
            paused: Some(vec![
                message(1, Direction::Rx, "a"),
                message(2, Direction::Rx, "a"),
                message(3, Direction::Tx, "a"),
                message(4, Direction::Rx, "b"),
                message(5, Direction::Rx, "a"),
            ]),
            clear: 1,
            dir: 1,
            topic: Some("a".into()),
            ..Default::default()
        };
        v.snapshot.subscriptions.push("a".into());
        v.snapshot.messages.push(message(6, Direction::Rx, "a"));
        let snap = visible_messages(&v, Some(&test_matcher("val")), TerminalEncoding::Utf8);
        assert_eq!(snap.iter().map(|m| m.sequence).collect::<Vec<_>>(), [2, 5]);
        assert!(
            visible_messages(&v, Some(&test_matcher("missing")), TerminalEncoding::Utf8).is_empty()
        );
        assert_eq!(v.paused.as_ref().unwrap()[0].sequence, 1);
        assert_eq!(v.snapshot.messages[0].sequence, 6);
        v.reverse = true;
        assert_eq!(
            visible_messages(&v, None, TerminalEncoding::Utf8)[0].sequence,
            5
        );
        assert_eq!(snap[0].sequence, 2);
    }

    fn test_matcher(pattern: &str) -> log_filter::Matcher {
        log_filter::Matcher::compile(
            &[log_filter::Rule {
                pattern: pattern.into(),
                mode: log_filter::Mode::Plain,
                case_sensitive: true,
            }],
            log_filter::Logic::All,
            |s| Ok(s.as_bytes().to_vec()),
        )
        .unwrap()
    }

    #[test]
    fn mqttx_direction_filter_search_and_clear_do_not_confuse_echo() {
        let mut v = View::default();
        let m = MqttMessage {
            sequence: 9,
            topic: "a/b".into(),
            timestamp_ms: 0,
            direction: Direction::Rx,
            retain: false,
            mqtt_qos: None,
            payload: Arc::from(&b"sample"[..]),
        };
        assert!(matches(
            &m,
            &v,
            Some(&test_matcher("amp")),
            TerminalEncoding::Utf8
        ));
        assert!(!matches(
            &m,
            &v,
            Some(&test_matcher("absent")),
            TerminalEncoding::Utf8
        ));
        v.dir = 2;
        assert!(!matches(&m, &v, None, TerminalEncoding::Utf8));
        v.dir = 1;
        v.snapshot.subscriptions.push("a".into());
        v.topic = Some("a".into());
        assert!(!matches(&m, &v, None, TerminalEncoding::Utf8));
        v.topic = None;
        v.clear = 9;
        assert!(!matches(&m, &v, None, TerminalEncoding::Utf8));
    }
    #[test]
    fn mqttx_filter_rules_apply_per_field_without_cross_field_regex() {
        use log_filter::{Logic, Matcher, Mode, Rule};
        let mut message = MqttMessage {
            sequence: 1,
            topic: "sensor/temp".into(),
            timestamp_ms: 0,
            direction: Direction::Rx,
            retain: false,
            mqtt_qos: None,
            payload: Arc::from(&b"sample"[..]),
        };
        let rule = |mode, pattern: &str| Rule {
            pattern: pattern.into(),
            mode,
            case_sensitive: true,
        };
        let compile = |rules: &[Rule], logic| {
            Matcher::compile(rules, logic, |text| Ok(text.as_bytes().to_vec())).unwrap()
        };
        let view = View::default();
        let accepts = |message: &MqttMessage, matcher: &Matcher| {
            matches(message, &view, Some(matcher), TerminalEncoding::Utf8)
        };
        let topic = rule(Mode::Plain, "sensor");
        let payload = rule(Mode::Plain, "sample");
        let missing = rule(Mode::Plain, "absent");
        assert!(accepts(
            &message,
            &compile(&[topic.clone(), payload], Logic::All)
        ));
        assert!(!accepts(
            &message,
            &compile(&[topic.clone(), missing.clone()], Logic::All)
        ));
        assert!(accepts(&message, &compile(&[topic, missing], Logic::Any)));
        assert!(!accepts(
            &message,
            &compile(&[rule(Mode::Regex, "temp\\s*sample")], Logic::All)
        ));
        message.payload = Arc::from(&b"\xff\0"[..]);
        assert!(!accepts(
            &message,
            &compile(&[rule(Mode::Regex, "^$")], Logic::All)
        ));
        assert!(accepts(
            &message,
            &compile(&[rule(Mode::Extended, r"\xFF\0")], Logic::All)
        ));
    }

    #[test]
    fn mqttx_preview_preserves_binary() {
        assert_eq!(payload(&[255, 128], TerminalEncoding::Utf8), "FF 80 ");
    }
}

impl JanusApp {
    fn focus_connected_mqtt(&mut self, key: SessionKey, w: &mut Window, cx: &mut Cx<'_>) {
        if self.route != Route::Mqtt
            || self.searching
            || !self
                .devices_ui
                .mock
                .sessions
                .get(&key.session_id)
                .is_some_and(|s| {
                    s.kind == "mqtt"
                        && s.epoch == key.epoch
                        && s.online
                        && !s.disconnect_after_flush
                        && s.network.as_ref().is_some_and(|link| link.key == key)
                })
            || !self
                .service
                .live_session(key)
                .is_some_and(|s| s.state == janus_services::TransportState::Open)
        {
            return;
        }
        let target = self.session_action_window(Route::Mqtt, key.session_id);
        if target == w.window_handle() {
            self.focus_tab(Some(key.session_id), w, cx);
            cx.notify();
        } else if self.layout_probe.is_none() {
            cx.defer(move |cx| {
                let _ = target.update(cx, |_, target, _| target.activate_window());
            });
        }
    }

    fn connect_mqtt_configured(&mut self, w: &mut Window, cx: &mut Cx<'_>) {
        if self.is_mock()
            || self.route != Route::Mqtt
            || self.searching
            || self.devices_ui.active_tab("mqtt").is_some()
        {
            return;
        }
        let Some(net) = self.devices_ui.network.as_mut() else {
            return;
        };
        if net.busy.contains(&Route::Mqtt) {
            return;
        }
        let Some(book) = net.book.as_mut() else {
            return;
        };
        let Some(editor) = self.devices_ui.editors.get(&("mqtt", 0)) else {
            return;
        };
        let p = editor.snapshot(cx);
        let websocket_path = book.ws_path(cx);
        let target_identity = RecoveryTarget::from_editor(editor, book, cx);
        let ephemeral = std::mem::replace(&mut book.one_shot, OneShot::new(w, cx));
        let version = book.protocol;
        let clean = if version == MqttVersion::V5 {
            book.mqtt5_clean_start
        } else {
            book.clean_session
        };
        let mqtt5_expiry = book.mqtt5_expiry(cx);
        let recovery = book.recovery_available(cx)
            && ephemeral
                .recovery
                .as_ref()
                .is_some_and(|target| *target == target_identity);
        let cleartext = ephemeral.cleartext
            && ephemeral
                .consent_target
                .as_ref()
                .is_some_and(|target| *target == target_identity);
        let username = value(&ephemeral.username, cx);
        let password = value(&ephemeral.password, cx);
        let keep_alive = value(&book.keep_alive, cx).trim().parse::<u16>().ok();
        let options = (|| {
            if !permit_credentials(p.tls, cleartext, &username, &password) {
                return None;
            }
            let seconds = keep_alive?;
            let mut options = Mqtt311Options::new(p.client.trim().to_owned())
                .ok()?
                .with_clean_session(clean)
                .with_keep_alive(Duration::from_secs(seconds.into()))
                .ok()?;
            if version == MqttVersion::V5 {
                options = options.with_mqtt5_session(mqtt5_expiry?, recovery).ok()?;
            } else if recovery {
                options = options.with_in_process_recovery().ok()?;
            }
            if !username.is_empty() {
                options = options
                    .with_credentials(
                        username,
                        (!password.is_empty()).then_some(password),
                        if !p.tls && cleartext {
                            CleartextCredentials::Allow
                        } else {
                            CleartextCredentials::Reject
                        },
                    )
                    .ok()?;
            }
            if ephemeral.will_enabled {
                let qos = match ephemeral.will_qos {
                    1 => MqttWillQos::AtLeastOnce,
                    2 => MqttWillQos::ExactlyOnce,
                    _ => MqttWillQos::AtMostOnce,
                };
                options = options.with_will(
                    MqttWill::new(
                        value(&ephemeral.will_topic, cx),
                        value(&ephemeral.will_payload, cx).into_bytes(),
                        qos,
                        ephemeral.will_retain,
                    )
                    .ok()?,
                );
            }
            Some(options)
        })();
        let Some(options) = options else {
            net.record_error(Route::Mqtt, UiNotice::InvalidConnection);
            cx.notify();
            return;
        };
        self.connect_network_source(
            Route::Mqtt,
            false,
            None,
            Some(MqttConnect {
                options,
                clean,
                recovery,
                keep_alive: keep_alive.expect("validated keepalive"),
                mqtt5_session_expiry: if version == MqttVersion::V5 {
                    mqtt5_expiry.expect("validated MQTT 5 expiry")
                } else {
                    0
                },
                version,
                websocket_path,
            }),
            cx,
        );
    }
}

pub(super) const fn mqtt_version_label(version: MqttVersion) -> &'static str {
    match version {
        MqttVersion::V311 => "3.1.1",
        MqttVersion::V5 => "5",
    }
}

pub(super) fn qos_level(n: u8) -> MqttQos {
    match n {
        1 => MqttQos::AtLeastOnce,
        2 => MqttQos::ExactlyOnce,
        _ => MqttQos::AtMostOnce,
    }
}
pub(super) fn qos_number(q: MqttQos) -> u8 {
    match q {
        MqttQos::AtMostOnce => 0,
        MqttQos::AtLeastOnce => 1,
        MqttQos::ExactlyOnce => 2,
    }
}
fn qos_select(s: &Session, subscribe: bool, off: bool, cx: &mut Cx<'_>) -> Div {
    let value = if subscribe {
        s.request_qos
    } else {
        s.publish_qos
    };
    let Some(link) = s.network.as_ref().filter(|_| !off) else {
        return div().child(format!("QoS {value}"));
    };
    if !link.mqtt_high_qos() {
        return div().child(format!("QoS {value}"));
    }
    let key = link.key;
    div()
        .w(px(ENCODING_WIDTH))
        .flex_shrink_0()
        .child(crate::pages::choice::select(
            format!("mqtt-qos-{}-{subscribe}", s.id),
            "QoS",
            "QoS",
            Some(value),
            (0..3u8)
                .map(|level| (level, format!("QoS {level}")))
                .collect(),
            move |app, level, _, cx| {
                if app.route != Route::Mqtt
                    || app.devices_ui.active_tab("mqtt") != Some(key.session_id)
                {
                    return;
                }
                if let Some(s) = app
                    .devices_ui
                    .mock
                    .sessions
                    .get_mut(&key.session_id)
                    .filter(|s| {
                        s.can_send()
                            && s.network
                                .as_ref()
                                .is_some_and(|l| l.key == key && l.mqtt_high_qos())
                    })
                {
                    if subscribe {
                        s.request_qos = level;
                    } else {
                        if app
                            .devices_ui
                            .fields
                            .get(&key.session_id)
                            .is_some_and(|f| f.repeat.is_some() || f.repeat_open)
                        {
                            return;
                        }
                        s.publish_qos = level;
                        if let Some(link) = s.network.as_mut() {
                            link.view.confirm_empty = None;
                        }
                    }
                    cx.notify();
                }
            },
            cx,
        ))
}

fn filter_request(
    snapshot: &MqttSnapshot,
    filter: &str,
    remove: bool,
    qos: MqttQos,
) -> Option<Control> {
    if !janus_services::mqtt::valid_filter(filter) {
        return None;
    }
    let live = snapshot.subscriptions.iter().any(|v| v == filter);
    let waiting = snapshot
        .pending
        .iter()
        .chain(&snapshot.pending_unsubscribes)
        .any(|v| v == filter);
    if waiting || live != remove {
        return None;
    }
    Some(if remove {
        Control::Unsubscribe(filter.into())
    } else {
        Control::MqttSubscribe(filter.into(), qos)
    })
}

#[test]
fn mqtt_pending_unsubscribe_remains_a_confirmed_row_until_ack() {
    let mut snapshot = MqttSnapshot::default();
    assert!(
        matches!(filter_request(&snapshot,"sensor/#",false,MqttQos::ExactlyOnce),Some(Control::MqttSubscribe(s,MqttQos::ExactlyOnce)) if s=="sensor/#")
    );
    assert!(filter_request(&snapshot, "sensor/#/bad", false, MqttQos::AtMostOnce).is_none());
    assert!(filter_request(&snapshot, "sensor/#", true, MqttQos::AtLeastOnce).is_none());
    snapshot.subscriptions.push("sensor/#".into());
    assert!(matches!(
        filter_request(&snapshot, "sensor/#", true, MqttQos::AtLeastOnce),
        Some(Control::Unsubscribe(_))
    ));
    snapshot.pending_unsubscribes.push("sensor/#".into());
    assert!(filter_request(&snapshot, "sensor/#", true, MqttQos::AtLeastOnce).is_none());
    assert!(filter_request(&snapshot, "sensor/#", false, MqttQos::ExactlyOnce).is_none());
    let mut view = View {
        snapshot,
        topic: Some("sensor/#".into()),
        ..Default::default()
    };
    assert_eq!(confirmed_filter(&view), Some("sensor/#"));
    view.snapshot.pending_unsubscribes.clear();
    view.snapshot.subscriptions.clear();
    assert_eq!(confirmed_filter(&view), None);
}
impl JanusApp {
    fn change_mqtt_filter(
        &mut self,
        id: u64,
        epoch: u64,
        remove: Option<&str>,
        add: Option<subscriptions::Submission>,
        cx: &mut Cx<'_>,
    ) -> bool {
        if self.route != Route::Mqtt
            || self.searching
            || self.devices_ui.active_tab("mqtt") != Some(id)
        {
            return false;
        }
        let en = self.language == Language::English;
        let Some(s) = self.devices_ui.mock.sessions.get_mut(&id) else {
            return false;
        };
        if s.epoch != epoch || s.kind != "mqtt" || !s.hardware || !s.can_send() {
            return false;
        }
        let Some(link) = s.network.as_mut() else {
            return false;
        };
        if !link.mqtt_actions_allowed(self.service.mqtt_connack(link.key).is_some()) {
            return false;
        }
        let Some(snapshot) = self.service.mqtt_snapshot(link.key) else {
            return false;
        };
        let filter = remove
            .map(str::to_owned)
            .or_else(|| add.as_ref().map(|draft| draft.filter.clone()))
            .unwrap_or_default();
        let Some(request) = filter_request(
            &snapshot,
            &filter,
            remove.is_some(),
            qos_level(if link.mqtt_high_qos() {
                add.as_ref().map_or(0, |draft| draft.qos)
            } else {
                0
            }),
        ) else {
            s.error = if janus_services::mqtt::valid_filter(&filter) {
                SESSION_DUPLICATE_SUB
            } else {
                SESSION_INVALID_SUB
            };
            let detail = session_error(s.error, en).to_owned();
            self.report_operation_error(
                crate::operation_notice::NoticeScope::Tab(Route::Mqtt, id),
                detail,
            );
            cx.notify();
            return false;
        };
        let request = if remove.is_some() {
            request
        } else {
            let actual_v5 = self.service.mqtt_version(link.key) == Some(MqttVersion::V5)
                && self.service.mqtt_connack(link.key).is_some();
            match (actual_v5, add.as_ref().and_then(|draft| draft.v5.as_ref())) {
                (true, Some(options)) => Control::Mqtt5Subscribe(filter.clone(), options.clone()),
                (false, None) if link.mqtt_version == MqttVersion::V311 => request,
                _ => return false,
            }
        };
        link.view.aliases.retain(|name, _| {
            snapshot.subscriptions.contains(name) || snapshot.pending.contains(name)
        });
        let mut failure = None;
        let accepted = match self.service.execute(link.key, request) {
            Ok(request) => {
                s.error = "";
                link.error = None;
                if let Some(add) = add {
                    if !add.alias.is_empty() {
                        link.view.aliases.insert(filter.clone(), add.alias);
                    }
                    if let Some(choice) = add.choice {
                        link.view
                            .subscription_ui
                            .pending
                            .borrow_mut()
                            .insert(filter.clone(), choice);
                    }
                }
                link.pending.insert(request, filter);
                true
            }
            Err(e) => {
                let detail = e.to_string();
                link.error = Some(detail.clone());
                failure = Some(detail);
                false
            }
        };
        if let Some(snapshot) = self.service.mqtt_snapshot(link.key) {
            link.view.snapshot = snapshot;
        }
        if let Some(detail) = failure {
            self.report_operation_error(
                crate::operation_notice::NoticeScope::Tab(Route::Mqtt, id),
                detail,
            );
        }
        cx.notify();
        accepted
    }
}
