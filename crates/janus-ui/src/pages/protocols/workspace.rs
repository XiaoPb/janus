//! View leases are independent of device lifetime. Closing a tab never disconnects a device.
use super::*;
const FUNCTION_TOGGLE_WIDTH: f32 = 196.;
const FILE_LABEL_WIDTH: f32 = 148.;

#[path = "commands.rs"]
mod commands;
#[path = "dashboard.rs"]
pub(crate) mod dashboard;
#[path = "simple.rs"]
pub(super) mod simple;
use crate::state::navigation::Tabs;
use gpui_kit::component::checkbox::Checkbox;
use janus_services::SessionKey;
pub(crate) fn local_path(p: &std::path::Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        p.is_absolute()
            && matches!(p.components().next(),Some(Component::Prefix(v)) if matches!(v.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)))
    }
    #[cfg(not(windows))]
    {
        p.is_absolute()
    }
}
fn publish_json(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    publish_local(path, bytes, "json")
}

pub(crate) fn publish_local(
    path: &std::path::Path,
    bytes: &[u8],
    extension: &str,
) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind, Write};
    let invalid = || Error::from(ErrorKind::InvalidInput);
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.contains(':'))
        .ok_or_else(invalid)?;
    if !local_path(path)
        || bytes.is_empty()
        || !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case(extension))
    {
        return Err(invalid());
    }
    let dir = path.parent().ok_or_else(invalid)?.canonicalize()?;
    if !local_path(&dir) {
        return Err(invalid());
    }
    let mut temp = tempfile::NamedTempFile::new_in(&dir)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(dir.join(name))
        .map_err(|e| e.error)?;
    Ok(())
}

#[derive(Default)]
struct Capture {
    functions: std::collections::BTreeSet<u8>,
    feedback: Option<CaptureActionFailure>,
    diagnostic: Option<janus_core::diagnostic::DiagnosticId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaptureActionFailure {
    Directory,
    Start,
    Stop,
}

impl CaptureActionFailure {
    fn label(self, language: Language) -> &'static str {
        let w = |z, e| wf(language, z, e);
        match self {
            Self::Directory => w("请检查保存目录", "Check the save folder"),
            Self::Start => w(
                "无法开始录制，请检查目录和连接",
                "Cannot start; check the save folder and connection",
            ),
            Self::Stop => w(
                "无法停止录制，请检查连接",
                "Cannot stop; check the connection",
            ),
        }
    }
}

impl Capture {
    fn initialized(
        profile: Option<&janus_services::profile::Profile>,
        status: Option<&janus_services::ProtocolCsvStatus>,
    ) -> Self {
        let functions = match status {
            Some(s) => s.selected.iter().copied().collect(),
            None => profile
                .into_iter()
                .flat_map(|p| &p.functions)
                .map(|f| f.id)
                .collect(),
        };
        Self {
            functions,
            feedback: None,
            diagnostic: None,
        }
    }

    fn set_failure(&mut self, failure: Option<CaptureActionFailure>) {
        use janus_core::diagnostic::{Domain, Incident, Operation, Reason, Severity, report};
        self.feedback = failure;
        self.diagnostic = failure.map(|failure| {
            let (operation, reason) = match failure {
                CaptureActionFailure::Directory => (Operation::CaptureStart, Reason::Invalid),
                CaptureActionFailure::Start => (Operation::CaptureStart, Reason::Failed),
                CaptureActionFailure::Stop => (Operation::CaptureStop, Reason::Failed),
            };
            report(Incident::new(
                Domain::Protocol,
                operation,
                reason,
                Severity::Warn,
            ))
        });
    }

    fn take_failure_notice(
        &mut self,
        language: Language,
        window: gpui_kit::AnyWindowHandle,
    ) -> Option<crate::operation_notice::Notice> {
        let failure = self.feedback.take()?;
        let mut notice = crate::operation_notice::Notice::new(
            crate::operation_notice::NoticeKind::Error,
            wf(language, "CSV 录制", "CSV recording"),
            failure.label(language),
        )
        .scope(crate::operation_notice::NoticeScope::Window(window));
        if let Some(id) = self.diagnostic.take() {
            notice = notice.incident(id);
        }
        Some(notice)
    }

    fn after_binding(
        service: &mut janus_services::AppService,
        binding: StreamBinding,
        folder: &str,
        name: &str,
        auto_record: bool,
    ) -> Self {
        // Only a successful new binding arms the writer. Rendering and reopening a
        // tab must never undo a manual stop, including while the writer drains.
        let profile = service.bound_profile(binding).ok();
        let status = service.protocol_csv_status(binding);
        let mut capture = Capture::initialized(profile.as_deref(), status.as_ref());
        if auto_record
            && !crate::protocol_probe_enabled()
            && capture.arm_on_bind(binding.protocol.id, status.as_ref())
        {
            if let Some(path) = capture_root(folder, std::env::home_dir(), None) {
                capture.start(service, binding, &path, name);
            } else {
                capture.set_failure(Some(CaptureActionFailure::Directory));
            }
        }
        capture
    }

    fn arm_on_bind(
        &self,
        protocol: &str,
        status: Option<&janus_services::ProtocolCsvStatus>,
    ) -> bool {
        status.is_none()
            && (simple_schema::builtin(protocol).is_some() || !self.functions.is_empty())
    }

    fn start(
        &mut self,
        service: &mut janus_services::AppService,
        binding: StreamBinding,
        path: &std::path::Path,
        name: &str,
    ) {
        let failure = if simple_schema::builtin(binding.protocol.id).is_some() {
            service.start_simple_protocol_csv(binding, path, name)
        } else {
            let ids = self.functions.iter().copied().collect::<Vec<_>>();
            service.start_named_protocol_csv(binding, path, &ids, name)
        }
        .err()
        .map(|_| CaptureActionFailure::Start);
        self.set_failure(failure);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Lease {
    binding: StreamBinding,
    session: SessionKey,
    route: String,
}
impl Lease {
    pub(super) fn read(app: &JanusApp, b: StreamBinding) -> Option<Self> {
        if !app.binding_open(b) || b.protocol.id == "raw" {
            return None;
        }
        Some(Self {
            binding: b,
            session: app.service.session_key(b.device_id)?,
            route: app.service.protocol_route(b).ok()?,
        })
    }
    fn valid(&self, app: &JanusApp) -> bool {
        Self::read(app, self.binding).as_ref() == Some(self)
    }
}
pub(super) struct Tab {
    board: dashboard::Board,
    id: u64,
    lease: Lease,
    caption: Option<TargetCaption>,
    queries: commands::Queries,
    capture: Capture,
    simple: Option<simple::Draft>,
}
impl Tab {
    pub(super) fn title(&self, language: Language) -> String {
        self.caption.as_ref().map_or_else(
            || protocol_display_name(self.lease.binding.protocol, language).to_owned(),
            |caption| caption.render(language),
        )
    }
}

#[derive(Default)]
pub(super) struct Desk {
    next: u64,
    confirm: Option<StreamBinding>,
    active: Option<u64>,
    pub(super) tabs: Vec<Tab>,
    csv_polled_at: Option<std::time::Instant>,
    csv_observed: std::collections::HashMap<
        (u64, &'static str),
        (StreamBinding, janus_core::diagnostic::DiagnosticId),
    >,
}
impl Desk {
    fn matches_origin(&self, tab: u64, lease: &Lease) -> bool {
        self.tabs.iter().any(|t| t.id == tab && &t.lease == lease)
    }

    fn navigation(&self, language: Language) -> Tabs {
        Tabs::from_items(
            self.tabs
                .iter()
                .map(|tab| (tab.id, tab.title(language)))
                .collect(),
            self.active,
        )
    }
    pub(super) fn current(&self) -> Option<&Tab> {
        self.tabs.iter().find(|tab| Some(tab.id) == self.active)
    }
    pub(super) fn clear_tickets(&mut self) {
        self.confirm = None;
        if let Some(tab) = self.active.and_then(|id| self.lookup(id)) {
            tab.queries.reset();
        }
    }
    pub(super) fn disconnect(&mut self, id: u64) {
        for t in &mut self.tabs {
            if t.lease.binding.device_id == id {
                t.queries.reset();
            }
        }
    }
    pub(super) fn open(&mut self, lease: Lease, caption: Option<TargetCaption>) {
        self.clear_tickets();
        if let Some(tab) = self.tabs.iter().find(|tab| tab.lease == lease) {
            self.active = Some(tab.id);
            return;
        }
        self.next += 1;
        self.active = Some(self.next);
        self.tabs.push(Tab {
            board: Default::default(),
            id: self.next,
            lease,
            caption,
            queries: Default::default(),
            capture: Capture::default(),
            simple: None,
        });
    }
    /// An explicit rebind replaces this session's old view, not another device
    /// or route. Its old preview, fields and output cannot cross generations.
    fn rebound(&mut self, lease: Lease, caption: Option<TargetCaption>) {
        self.clear_tickets();
        if let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|t| t.lease.session == lease.session && t.lease.route == lease.route)
        {
            if tab.lease != lease {
                tab.lease = lease;
                tab.caption = caption;
                tab.queries = Default::default();
                tab.board = Default::default();
                tab.capture = Capture::default();
                tab.simple = None;
            }
            self.active = Some(tab.id);
        } else {
            self.open(lease, caption);
        }
    }

    pub(super) fn lookup(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }
    fn close(&mut self, id: u64) {
        self.tabs.retain(|tab| tab.id != id);
        if self.active == Some(id) {
            self.active = None;
        }
    }
}
// The worker records failures once with a process-local monotonic diagnostic
// ID. Use precisely that validated suffix to distinguish successive recordings
// of the same binding, rather than copying arbitrary error text to UI.
fn csv_incident(error: &str) -> Option<janus_core::diagnostic::DiagnosticId> {
    let (_, suffix) = error.rsplit_once(" [J")?;
    let (process, sequence) = suffix.strip_suffix(']')?.split_once('-')?;
    janus_core::diagnostic::DiagnosticId::from_parts(process.parse().ok()?, sequence.parse().ok()?)
}

impl JanusApp {
    pub(crate) fn dashboard_origin_open(&self, tab: u64, binding: StreamBinding) -> bool {
        Lease::read(self, binding)
            .is_some_and(|lease| self.protocol_panel.live.desk.matches_origin(tab, &lease))
    }
    /// Background worker failures cannot originate from a render callback.
    /// Poll bounded live/owned bindings at low cadence and publish one notice
    /// per recording incident, including while the selected route is elsewhere.
    pub(crate) fn poll_protocol_csv_errors(&mut self) {
        let now = std::time::Instant::now();
        let desk = &mut self.protocol_panel.live.desk;
        if desk
            .csv_polled_at
            .is_some_and(|at| now.duration_since(at) < std::time::Duration::from_millis(250))
        {
            return;
        }
        desk.csv_polled_at = Some(now);
        let mut candidates: Vec<_> = desk
            .tabs
            .iter()
            .map(|tab| (tab.lease.binding, Some(tab.id)))
            .collect();
        for binding in self.service.protocol_bindings() {
            if !candidates.iter().any(|(b, _)| *b == binding) {
                candidates.push((binding, None));
            }
        }
        let mut notices = Vec::new();
        let mut seen = std::collections::HashMap::new();
        for (binding, owner) in candidates {
            let Some(status) = self.service.protocol_csv_status(binding) else {
                continue;
            };
            let Some(id) = status.error.as_deref().and_then(csv_incident) else {
                continue;
            };
            let key = (
                binding.device_id,
                match binding.protocol.id {
                    "ble-gatt" => "ble-gatt",
                    "modbus-read" => "modbus-read",
                    _ => "primary",
                },
            );
            seen.insert(key, (binding, id));
            if desk.csv_observed.get(&key) == Some(&(binding, id)) {
                continue;
            }
            let mut notice = crate::operation_notice::Notice::new(
                crate::operation_notice::NoticeKind::Error,
                wf(self.language, "CSV 录制", "CSV recording"),
                csv_failure(&status, self.language),
            )
            .incident(id);
            if let Some(tab) = owner {
                notice = notice.scope(crate::operation_notice::NoticeScope::Tab(
                    Route::Protocols,
                    tab,
                ));
            }
            notices.push(notice);
        }
        desk.csv_observed = seen;
        for notice in notices {
            self.enqueue_notice(notice);
        }
    }
}

fn protocol_status(mut label: String, s: &janus_services::ProtocolSummary, en: bool) -> String {
    for (zh, english, value, always) in [
        ("缓存帧数", "Cached frames", s.cached_frames, true),
        ("RX 总帧数", "Total RX frames", s.records, true),
        ("控制帧", "Control", s.replies, false),
        ("错误", "Errors", s.errors, false),
        ("未知", "Unknown", s.unknown, false),
        ("未匹配", "Unmatched", s.unmatched, false),
    ] {
        if always || value != 0 {
            label.push_str(" · ");
            label.push_str(if en { english } else { zh });
            label.push(' ');
            label.push_str(&value.to_string());
        }
    }
    label
}

impl ProtocolPanel {
    pub(crate) fn tab_status(&self, app: &JanusApp) -> String {
        let en = app.language == Language::English;
        let Some(tab) = self.live.desk.current() else {
            let n = app
                .service
                .protocol_bindings()
                .into_iter()
                .filter(|&b| Lease::read(app, b).is_some())
                .count();
            if let Some(binding) = self.live.target
                && Lease::read(app, binding).is_some()
                && let Ok(stats) = app.service.protocol_summary(binding)
            {
                return protocol_status(
                    protocol_display_name(binding.protocol, app.language).to_owned(),
                    &stats,
                    en,
                );
            }
            return if en {
                format!("Bound devices · {n}")
            } else {
                format!("已绑定设备 · {n}")
            };
        };
        let id = tab.lease.binding.protocol.id;
        let valid = tab.lease.valid(app);
        let state = if !valid {
            if en {
                "Binding expired"
            } else {
                "绑定已失效"
            }
        } else {
            tab.queries
                .page_title(id, en)
                .unwrap_or(if en { "Bound" } else { "已绑定" })
        };
        let b = tab.lease.binding;
        let title = tab.title(app.language);
        let protocol = protocol_display_name(b.protocol, app.language);
        let mut label = if tab.caption.is_some() {
            format!("{title} · {protocol} · {state}")
        } else {
            format!("{protocol} · {state}")
        };
        if let Some(csv) = app.service.protocol_csv_status(b) {
            label.push_str(" · ");
            label.push_str(&csv_text(Some(&csv), app.language));
        }
        if valid && let Ok(stats) = app.service.protocol_summary(tab.lease.binding) {
            return protocol_status(label, &stats, en);
        }
        label
    }
    pub(crate) fn protocol_tabs(&self, language: Language) -> Tabs {
        self.live.desk.navigation(language)
    }
    pub(crate) fn scoped_protocol(&mut self, id: Option<u64>) -> Option<u64> {
        std::mem::replace(&mut self.live.desk.active, id)
    }
    pub(crate) fn select_protocol(&mut self, id: Option<u64>) {
        self.live.preview = None;
        let desk = &mut self.live.desk;
        if desk.active != id {
            desk.clear_tickets();
        }
        desk.active = id.filter(|id| desk.tabs.iter().any(|tab| tab.id == *id));
    }
    pub(crate) fn close_protocol(&mut self, id: u64, service: &janus_services::AppService) {
        if self
            .live
            .desk
            .lookup(id)
            .is_some_and(|tab| tab.queries.guard_factory_close(service))
        {
            self.live.desk.active = Some(id);
            return;
        }
        self.live.desk.close(id);
    }
}
#[cfg(debug_assertions)]
impl JanusApp {
    pub(crate) fn stage_detached_protocol_test(
        &mut self,
        binding: StreamBinding,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        assert!(self.is_workspace_fixture(binding.device_id));
        let lease = Lease::read(self, binding).expect("bound local fixture");
        let desk = &mut self.protocol_panel.live.desk;
        desk.open(lease, None);
        let tab = desk
            .active
            .and_then(|id| desk.lookup(id))
            .expect("protocol command tab");
        commands::initialize(tab, window, cx);
    }
}

pub(super) fn open_after_binding(
    app: &mut JanusApp,
    binding: StreamBinding,
    window: &mut Window,
    cx: &mut Context<JanusApp>,
) {
    let Some(lease) = Lease::read(app, binding) else {
        return;
    };
    let caption = target_captions(app)
        .into_iter()
        .find_map(|(b, caption)| (b == binding).then_some(caption));
    let applied = app
        .protocol_panel
        .live
        .applied
        .get(&binding.device_id)
        .cloned();
    // GATT is attached with its descriptor already. Opening its existing
    // decode workspace must never start recording without an explicit action.
    let auto_record = binding.transport != janus_services::TransportType::Mqtt
        && !matches!(binding.protocol.id, "ble-gatt" | "modbus-read")
        && (binding.protocol.id != "gh-uprotocol" || app.load_gh3220_auto_csv());
    let mut capture = Capture::after_binding(
        &mut app.service,
        binding,
        &app.preferences.applied().path,
        app.devices_ui.recording_name(lease.session),
        auto_record,
    );
    if let Some(notice) = capture.take_failure_notice(app.language, window.window_handle()) {
        app.enqueue_notice(notice);
    }
    let desk = &mut app.protocol_panel.live.desk;
    desk.rebound(lease, caption);
    if let Some(tab) = desk.active.and_then(|id| desk.lookup(id)) {
        tab.capture = capture;
        commands::initialize(tab, window, cx);
        simple::initialize(tab, applied, window, cx);
    }
}

pub(super) fn list(app: &JanusApp, t: Tokens, cx: &mut Context<JanusApp>) -> Div {
    let w = |z, e| wf(app.language, z, e);
    let mut card = panel(t)
        .gap(px(space::SM))
        .child(heading(w("已绑定设备", "Bound devices")));
    let names = target_captions(app);
    for b in app.service.protocol_bindings() {
        let Some(lease) = Lease::read(app, b) else {
            continue;
        };
        let caption = names
            .iter()
            .find(|(k, _)| *k == b)
            .map(|(_, caption)| caption.clone());
        let protocol = protocol_display_name(b.protocol, app.language);
        let name = caption.as_ref().map_or_else(
            || protocol.to_owned(),
            |caption| caption.render(app.language),
        );
        let id = b.device_id;
        let csv = app.service.protocol_csv_status(b);
        let blocked = csv.as_ref().is_some_and(|s| !s.finished);
        let line = row()
            .flex_wrap()
            .child(
                regular_button(Button::new(format!("open-bound-{id}-{}", b.protocol.id)))
                    .neutral_outline()
                    .label(name)
                    .on_click(crate::JanusApp::window_listener(
                        cx,
                        move |app, _, window, cx| {
                            if lease.valid(app) {
                                let restored = (!app
                                    .protocol_panel
                                    .live
                                    .desk
                                    .tabs
                                    .iter()
                                    .any(|tab| tab.lease == lease))
                                .then(|| {
                                    Capture::initialized(
                                        app.service.bound_profile(b).ok().as_deref(),
                                        app.service.protocol_csv_status(b).as_ref(),
                                    )
                                });
                                app.protocol_panel.live.preview = None;
                                app.protocol_panel
                                    .live
                                    .desk
                                    .open(lease.clone(), caption.clone());
                                let applied =
                                    app.protocol_panel.live.applied.get(&b.device_id).cloned();
                                let desk = &mut app.protocol_panel.live.desk;
                                if let Some(tab) = desk.active.and_then(|id| desk.lookup(id)) {
                                    if let Some(capture) = restored {
                                        tab.capture = capture;
                                    }
                                    commands::initialize(tab, window, cx);
                                    simple::initialize(tab, applied, window, cx);
                                }
                                cx.notify();
                            }
                        },
                    )),
            )
            .child(hint(protocol, t))
            .child(div().flex_1())
            .child(
                regular_button(Button::new(format!("locate-bound-{id}-{}", b.protocol.id)))
                    .label(w("定位", "Locate"))
                    .on_click(crate::JanusApp::window_listener(
                        cx,
                        move |app, _, window, cx| {
                            if app.binding_open(b) {
                                let e = &mut app.protocol_panel.live;
                                e.target = Some(b);
                                e.field = None;
                                e.choose(b.protocol.id, window, cx);
                                cx.notify();
                            }
                        },
                    )),
            );
        if matches!(b.protocol.id, "ble-gatt" | "modbus-read")
            || b.transport == janus_services::TransportType::Mqtt
        {
            card = card.child(line);
            continue;
        }
        let confirm = app.protocol_panel.live.desk.confirm == Some(b);
        let mut line = line.child(
            regular_button(Button::new(format!("unbind-{id}")))
                .disabled(blocked)
                .label(if confirm {
                    w("确认解绑", "Confirm unbind")
                } else {
                    w("解绑", "Unbind")
                })
                .on_click(crate::JanusApp::window_listener(
                    cx,
                    move |app, _, window, cx| {
                        if !app.binding_open(b) {
                            return;
                        }
                        let e = &mut app.protocol_panel.live;
                        if !confirm {
                            e.desk.confirm = Some(b);
                        } else if e.desk.confirm.take() == Some(b) {
                            match app.service.unbind_protocol(b) {
                                Ok(raw) => {
                                    e.desk.disconnect(id);
                                    e.applied.remove(&id);
                                    if e.target == Some(b) {
                                        e.target = Some(raw);
                                        e.field = None;
                                        e.choose("plain-text", window, cx);
                                    }
                                    if let Some(v) = app.views.get_mut(&id) {
                                        v.plot_generation = raw.generation;
                                        v.channels.clear();
                                        v.latest_plot = None;
                                        v.plot_samples = 0;
                                        v.plot_points.clear();
                                    }
                                }
                                Err(_) => protocol_operation_error(
                                    app,
                                    window.window_handle(),
                                    wf(
                                        app.language,
                                        "无法解绑协议，请检查连接状态",
                                        "Cannot unbind; check the connection state",
                                    ),
                                ),
                            }
                        }
                        cx.notify();
                    },
                )),
        );
        if confirm {
            line = line.child(
                regular_button(Button::new(format!("cancel-unbind-{id}")))
                    .label(w("取消", "Cancel"))
                    .on_click(crate::JanusApp::window_listener(cx, |app, _, _, cx| {
                        app.protocol_panel.live.desk.confirm = None;
                        cx.notify();
                    })),
            );
        }
        card = card.child(line);
    }
    card
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Commands,
    LivePlots,
    Capture,
    Simple,
    History,
}

fn sections(valid: bool, gh: bool, simple: bool, declared: bool) -> &'static [Section] {
    use Section::*;
    if !valid {
        return &[History];
    }
    match (gh, simple, declared) {
        (true, true, _) => &[LivePlots, Capture, Simple],
        (false, true, _) => &[Capture, Simple],
        (true, false, true) => &[Commands, LivePlots, Capture, History],
        (false, false, true) => &[Commands, Capture, History],
        (true, false, false) => &[LivePlots],
        (false, false, false) => &[],
    }
}

pub(super) fn render(app: &JanusApp, tab: &Tab, t: Tokens, cx: &mut Context<JanusApp>) -> Div {
    let w = |z, e| wf(app.language, z, e);
    let b = tab.lease.binding;
    let mut root = stack().w_full().gap(px(space::MD));
    let valid = tab.lease.valid(app);
    if valid {
        root = root.children(crate::pages::dashboard::shortcut(app, tab.id, b, cx));
    }
    let declared = valid.then(|| app.service.bound_profile(b).ok()).flatten();
    let form = simple_schema::builtin(b.protocol.id);
    for &section in sections(
        valid,
        b.protocol.id == "gh-uprotocol",
        form.is_some(),
        declared.is_some(),
    ) {
        root = root.child(match section {
            Section::Commands => commands::render(
                app,
                tab,
                declared.as_deref().expect("declared protocol"),
                t,
                cx,
            ),
            Section::LivePlots => panel(t)
                .child(heading(w("实时绘图", "Live plots")))
                .child(app.function_buttons(b, app.language == Language::English, cx)),
            Section::Capture => capture(
                app,
                tab,
                if form.is_some() {
                    None
                } else {
                    declared.as_deref()
                },
                t,
                cx,
            ),
            Section::Simple => simple::render(app, tab, form.expect("simple protocol"), t, cx),
            Section::History => commands::history(app, tab, t, cx),
        });
        if matches!(section, Section::Commands | Section::Simple) {
            root = root.child(dashboard::render(app, tab, t, cx));
        }
    }
    root
}
fn csv_failure(s: &janus_services::ProtocolCsvStatus, l: Language) -> &'static str {
    use janus_services::protocol_csv::CaptureFailure::*;
    use std::io::ErrorKind::*;
    let w = |z, e| wf(l, z, e);
    if s.publish_failed {
        return w(
            "文件收尾失败，请检查 CSV 和临时文件",
            "Could not finalize; check the CSV and partial file",
        );
    }
    match s.failure {
        Some(Io(PermissionDenied | ReadOnlyFilesystem)) => w(
            "Janus 无法写入，请更换保存目录",
            "Janus cannot write here; change the save folder",
        ),
        Some(Io(StorageFull | QuotaExceeded)) => w("请释放磁盘空间", "Free up disk space"),
        Some(Io(InvalidInput | InvalidFilename | NotADirectory | NotFound)) => w(
            "请检查保存目录和路径长度",
            "Check the save folder and path length",
        ),
        Some(Io(AlreadyExists | ResourceBusy)) => w(
            "文件被占用，请更换保存目录",
            "File in use; change the save folder",
        ),
        Some(Projection) => w("请检查协议列映射", "Check protocol column mapping"),
        Some(SegmentBudget) => w(
            "单条记录超出分段预算，已保留之前的记录",
            "A record exceeds the plot segment budget; previous records were retained",
        ),
        Some(Backlog) => w(
            "写入积压，请降低数据速率",
            "Writer overloaded; reduce data rate",
        ),
        Some(Transport) => w(
            "传输中断，请检查连接",
            "Transfer interrupted; check the connection",
        ),
        _ => w(
            "写入失败，请检查保存目录",
            "Write failed; check the save folder",
        ),
    }
}
fn csv_text(status: Option<&janus_services::ProtocolCsvStatus>, l: Language) -> String {
    let w = |z, e| wf(l, z, e);
    let Some(s) = status else {
        return w("未录制", "Not recording").into();
    };
    let state = if s.error.is_some() {
        csv_failure(s, l)
    } else if s.finished {
        w("已结束", "Finished")
    } else if s.active {
        w("录制中", "Recording")
    } else {
        w("排空中", "Draining")
    };
    format!("CSV · {state} · {} {}", w("已同步", "Synced"), s.synced)
}
fn capture_root(
    applied: &str,
    home: Option<std::path::PathBuf>,
    state: Option<&janus_services::ProtocolCsvStatus>,
) -> Option<std::path::PathBuf> {
    if let Some(status) = state.filter(|s| !s.finished) {
        return Some(status.root.clone());
    }
    crate::pages::resolve_recording_root(applied, home).map(|root| root.join("data"))
}
fn stop_csv_button(
    key: &'static str,
    app: &JanusApp,
    tab: &Tab,
    active: bool,
    cx: &mut Context<JanusApp>,
) -> Button {
    let lease = tab.lease.clone();
    let b = lease.binding;
    let id = tab.id;
    regular_button(Button::new(key))
        .label(wf(app.language, "停止录制", "Stop recording"))
        .disabled(!active)
        .on_click(crate::JanusApp::window_listener(
            cx,
            move |app, _, window, cx| {
                if lease.valid(app)
                    && let Some(tab) = app
                        .protocol_panel
                        .live
                        .desk
                        .lookup(id)
                        .filter(|tab| tab.lease == lease)
                {
                    let failure = app
                        .service
                        .stop_protocol_csv(b)
                        .err()
                        .map(|_| CaptureActionFailure::Stop);
                    tab.capture.set_failure(failure);
                    if let Some(notice) = tab
                        .capture
                        .take_failure_notice(app.language, window.window_handle())
                    {
                        app.enqueue_notice(notice);
                    }
                    cx.notify();
                }
            },
        ))
}
fn capture(
    app: &JanusApp,
    tab: &Tab,
    profile: Option<&janus_services::profile::Profile>,
    t: Tokens,
    cx: &mut Context<JanusApp>,
) -> Div {
    let w = |z, e| wf(app.language, z, e);
    let b = tab.lease.binding;
    let id = tab.id;
    let state = app.service.protocol_csv_status(b);
    let busy = state.as_ref().is_some_and(|s| !s.finished);
    let active = state.as_ref().is_some_and(|s| s.active && !s.finished);
    let simple = simple_schema::builtin(b.protocol.id);
    let mut list = row().flex_wrap();
    for f in profile.into_iter().flat_map(|p| &p.functions) {
        let code = f.id;
        let label = f.label.clone();
        let selected = if busy {
            state.as_ref().is_some_and(|s| s.selected.contains(&code))
        } else {
            tab.capture.functions.contains(&code)
        };
        list = list.child(
            div().w(px(FUNCTION_TOGGLE_WIDTH)).child(
                Checkbox::new(format!("cap-{id}-{code}"))
                    .label(label)
                    .checked(selected)
                    .disabled(busy)
                    .on_change(crate::JanusApp::window_listener(
                        cx,
                        move |app, _, _, cx| {
                            if let Some(tab) = app.protocol_panel.live.desk.lookup(id) {
                                if !tab.capture.functions.remove(&code) {
                                    tab.capture.functions.insert(code);
                                }
                                cx.notify();
                            }
                        },
                    )),
            ),
        );
    }
    let root = capture_root(
        &app.preferences.applied().path,
        std::env::home_dir(),
        state.as_ref(),
    );
    let actions = row()
        .flex_wrap()
        .child(
            regular_button(Button::new("csv-start"))
                .primary()
                .label(w("开始录制", "Start recording"))
                .disabled(
                    busy || commands::factory_job::running(app, tab)
                        || root.is_none()
                        || (simple.is_none() && tab.capture.functions.is_empty()),
                )
                .on_click(crate::JanusApp::window_listener(
                    cx,
                    move |app, _, window, cx| {
                        if !app.binding_open(b) {
                            return;
                        }
                        if let Some(tab) = app.protocol_panel.live.desk.lookup(id) {
                            if let Some(path) = capture_root(
                                &app.preferences.applied().path,
                                std::env::home_dir(),
                                None,
                            ) {
                                tab.capture.start(
                                    &mut app.service,
                                    b,
                                    &path,
                                    app.devices_ui.recording_name(tab.lease.session),
                                );
                            } else {
                                tab.capture
                                    .set_failure(Some(CaptureActionFailure::Directory));
                            }
                            if let Some(notice) = tab
                                .capture
                                .take_failure_notice(app.language, window.window_handle())
                            {
                                app.enqueue_notice(notice);
                            }
                            cx.notify();
                        }
                    },
                )),
        )
        .child(stop_csv_button("csv-stop", app, tab, active, cx));
    let mut card = panel(t)
        .gap(px(space::SM))
        .child(heading(if simple.is_some() {
            w("CSV 录制", "CSV recording")
        } else {
            w("功能与 CSV 录制", "Functions and CSV recording")
        }))
        .child(list)
        .child(actions);
    if !busy {
        card = card.child(
            regular_button(Button::new("csv-storage-settings"))
                .label(w("前往保存设置", "Storage settings"))
                .on_click(crate::JanusApp::window_listener(cx, |app, _, _, cx| {
                    crate::pages::settings::open_storage(app, cx)
                })),
        );
    }
    if let Some(status) = state.filter(|s| s.active && !s.finished && !s.active_files.is_empty()) {
        use gpui_kit::{
            InteractiveElement, StatefulInteractiveElement, component::tooltip::Tooltip,
            uniform_list,
        };
        let rows = status
            .active_files
            .into_iter()
            .map(|(code, path)| {
                let label = profile
                    .and_then(|p| p.functions.iter().find(|f| f.id == code))
                    .map(|f| f.label.clone())
                    .or_else(|| simple.as_ref().map(|s| s.function.clone()))
                    .unwrap_or_else(|| code.to_string());
                (label, path.display().to_string())
            })
            .collect::<Vec<_>>();
        const FILE_ROW_HEIGHT: f32 = control::FORM + space::XXS;
        let height = rows.len().min(6) as f32 * FILE_ROW_HEIGHT;
        card = card.child(
            uniform_list(("csv-live-files", id), rows.len(), move |range, _, _| {
                range
                    .map(|index| {
                        let (label, path) = &rows[index];
                        let full = path.clone();
                        row()
                            .w_full()
                            .h(px(FILE_ROW_HEIGHT))
                            .child(
                                div()
                                    .w(px(FILE_LABEL_WIDTH))
                                    .flex_shrink_0()
                                    .truncate()
                                    .child(label.clone()),
                            )
                            .child(
                                hint(path.clone(), t)
                                    .id(("csv-live-path", index))
                                    .min_w_0()
                                    .flex_1()
                                    .truncate()
                                    .tooltip(move |win, cx| {
                                        Tooltip::new(full.clone()).build(win, cx)
                                    }),
                            )
                    })
                    .collect::<Vec<_>>()
            })
            .w_full()
            .h(px(height))
            .flex_shrink_0(),
        );
    }
    card
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_sections_precede_live_plots_and_csv_without_reordering_unbound_or_simple() {
        use Section::*;
        assert_eq!(
            sections(true, true, false, true),
            [Commands, LivePlots, Capture, History]
        );
        assert_eq!(
            sections(true, false, false, true),
            [Commands, Capture, History]
        );
        assert_eq!(sections(true, false, true, true), [Capture, Simple]);
        assert_eq!(sections(true, false, true, false), [Capture, Simple]);
        assert_eq!(sections(true, true, false, false), [LivePlots]);
        assert_eq!(sections(false, true, false, true), [History]);
        assert!(sections(true, false, false, false).is_empty());
    }

    #[test]
    fn capture_actions_explain_failures_before_the_worker_starts() {
        assert!(
            CaptureActionFailure::Directory
                .label(Language::English)
                .contains("save folder")
        );
        assert!(
            CaptureActionFailure::Start
                .label(Language::SimplifiedChinese)
                .contains("无法开始录制")
        );
        assert!(
            CaptureActionFailure::Stop
                .label(Language::SimplifiedChinese)
                .contains("无法停止录制")
        );
    }

    #[test]
    fn csv_worker_notice_uses_recording_incident_not_arbitrary_diagnostic_text() {
        assert_eq!(
            csv_incident("private details [J123-4]").unwrap().parts(),
            (123, 4)
        );
        assert_ne!(
            csv_incident("private details [J123-4]"),
            csv_incident("private details [J123-5]")
        );
        for invalid in [
            "no incident",
            "[J1-2]",
            "x [J0-2]",
            "x [J1-0]",
            "x [J1-2] extra",
            "x [J1-2-3]",
        ] {
            assert!(csv_incident(invalid).is_none());
        }
    }

    #[test]
    fn csv_permission_error_suggests_changing_folder_without_exposing_raw_details() {
        let mut s = janus_services::ProtocolCsvStatus {
            error: Some("internal diagnostic".into()),
            failure: Some(janus_services::protocol_csv::CaptureFailure::Io(
                std::io::ErrorKind::PermissionDenied,
            )),
            ..Default::default()
        };
        for (l, action) in [
            (Language::SimplifiedChinese, "更换保存目录"),
            (Language::English, "change the save folder"),
        ] {
            let msg = csv_text(Some(&s), l);
            assert!(msg.contains(action) && msg.contains("Janus") && !msg.contains("internal"));
        }
        s.publish_failed = true;
        assert!(csv_text(Some(&s), Language::English).contains("partial file"));
    }

    #[test]
    fn binding_callback_starts_lazy_recording_and_tracks_only_live_paths() {
        let dir = std::env::temp_dir().join(format!(
            "janus-csv-bind-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        exercise_capture(&dir.join("data"), dir.to_str().unwrap());
        std::fs::remove_dir(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "copy this test binary to a fresh JANUS_TEST_EXE_DIR, then run from a different CWD"]
    fn portable_binding_saves_beside_the_executable() {
        let scratch = std::path::PathBuf::from(std::env::var_os("JANUS_TEST_EXE_DIR").unwrap());
        let exe = std::env::current_exe().unwrap();
        assert_eq!(exe.parent(), Some(scratch.as_path()));
        assert_ne!(std::env::current_dir().unwrap(), scratch);
        let dir = scratch.join("data");
        assert!(!dir.try_exists().unwrap());
        exercise_capture(&dir, janus_services::SettingsStore::DATA_ALIAS);
    }

    fn exercise_capture(dir: &std::path::Path, folder: &str) {
        use std::{
            io::Write,
            net::{Ipv4Addr, TcpListener},
            time::{Duration, Instant},
        };
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut service = janus_services::AppService::new();
        let device = service.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        let b = service
            .bind_protocol(
                service.stream_binding(device).unwrap(),
                "gh-uprotocol",
                1,
                None,
            )
            .unwrap();
        let capture = Capture::after_binding(&mut service, b, folder, "Bench", false);
        assert!(service.protocol_csv_status(b).is_none());
        assert!(!capture.functions.is_empty());
        let capture = Capture::after_binding(&mut service, b, folder, "Bench", true);
        assert_eq!(capture.feedback, None);
        let status = service.protocol_csv_status(b).unwrap();
        assert!(status.active && status.active_files.is_empty() && !dir.exists());
        assert_eq!(
            status.selected.len(),
            service.bound_profile(b).unwrap().functions.len()
        );
        // Two independently framed notifications: HR, HRV.
        peer.write_all(&[
            170, 17, 11, 14, 1, 0, 0, 0, 0, 1, 0, 6, 1, 0, 1, 2, 1, 0, 202, 170, 17, 11, 14, 2, 0,
            0, 0, 0, 1, 0, 6, 1, 0, 1, 2, 1, 0, 226,
        ])
        .unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        let active = loop {
            service.pump();
            let s = service.protocol_csv_status(b).unwrap();
            if s.active_files.len() == 2 {
                break s;
            }
            assert!(Instant::now() < end, "{s:?}");
            std::thread::sleep(Duration::from_millis(5));
        };
        for (id, name) in [(1, "HR"), (2, "HRV")] {
            let path = &active.active_files[&id];
            assert!(
                path.is_file()
                    && path.starts_with(dir.join(name))
                    && path.to_string_lossy().ends_with(".csv.partial")
            );
        }
        service.stop_protocol_csv(b).unwrap();
        assert!(
            service
                .protocol_csv_status(b)
                .unwrap()
                .active_files
                .is_empty()
        );
        let published = loop {
            let s = service.protocol_csv_status(b).unwrap();
            if s.finished {
                break s;
            }
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
        };
        assert_eq!(published.synced, 2);
        assert_eq!(published.files.len(), 2);
        Capture::after_binding(&mut service, b, folder, "Bench", true);
        assert!(service.protocol_csv_status(b).unwrap().finished);
        for file in published.files {
            assert!(file.starts_with(dir));
            std::fs::remove_file(file).unwrap();
        }
        for name in ["HR", "HRV"] {
            std::fs::remove_dir(dir.join(name)).unwrap();
        }
        std::fs::remove_dir(dir).unwrap();
        service.disconnect(device).unwrap();
    }

    #[test]
    fn disabled_gh3220_auto_recording_still_allows_manual_start() {
        let directory = tempfile::tempdir().unwrap();
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut service = janus_services::AppService::new();
        let id = service.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let _peer = listener.accept().unwrap();
        let binding = service
            .bind_protocol(service.stream_binding(id).unwrap(), "gh-uprotocol", 1, None)
            .unwrap();
        let mut capture = Capture::after_binding(
            &mut service,
            binding,
            directory.path().to_str().unwrap(),
            "Bench",
            false,
        );
        assert!(service.protocol_csv_status(binding).is_none());
        capture.start(&mut service, binding, directory.path(), "Bench");
        assert!(service.protocol_csv_status(binding).unwrap().active);
        service.stop_protocol_csv(binding).unwrap();
        service.disconnect(id).unwrap();
    }

    #[test]
    fn fresh_binding_selects_all_declared_functions_and_reopen_preserves_subset() {
        assert!(Capture::default().arm_on_bind("line-delimited", None));
        assert!(!Capture::default().arm_on_bind("raw", None));
        for id in ["gh-uprotocol", "gh-rpc"] {
            let profile = janus_services::profile::builtin(id).unwrap();
            let fresh = Capture::initialized(Some(&profile), None);
            assert!(fresh.arm_on_bind(id, None));
            assert_eq!(fresh.functions.len(), profile.functions.len());
            assert!(
                profile
                    .functions
                    .iter()
                    .all(|f| fresh.functions.contains(&f.id))
            );
            let stopped = janus_services::ProtocolCsvStatus {
                finished: true,
                selected: vec![profile.functions[0].id],
                ..Default::default()
            };
            let restored = Capture::initialized(Some(&profile), Some(&stopped));
            assert!(!restored.arm_on_bind(id, Some(&stopped)));
            assert_eq!(
                restored.functions.into_iter().collect::<Vec<_>>(),
                stopped.selected
            );
        }
    }

    #[test]
    fn protocol_footer_uses_live_counts_and_omits_empty_diagnostics() {
        let mut stats = janus_services::ProtocolSummary::default();
        assert_eq!(
            protocol_status("设备".into(), &stats, false),
            "设备 · 缓存帧数 0 · RX 总帧数 0"
        );
        stats.records = 13;
        stats.replies = 2;
        stats.errors = 1;
        stats.cached_frames = 9;
        stats.dropped = 4;
        assert_eq!(
            protocol_status("Device".into(), &stats, true),
            "Device · Cached frames 9 · Total RX frames 13 · Control 2 · Errors 1"
        );
    }

    #[test]
    fn capture_path_stays_locked_until_drain_finishes() {
        let home = std::env::temp_dir();
        let original = home.join("original");
        let mut status = janus_services::ProtocolCsvStatus {
            active: true,
            root: original.clone(),
            ..Default::default()
        };
        for active in [true, false] {
            status.active = active;
            assert_eq!(
                capture_root("Documents/Next", Some(home.clone()), Some(&status)),
                Some(original.clone())
            );
        }
        status.finished = true;
        assert_eq!(
            capture_root("Documents/Next", Some(home.clone()), Some(&status)),
            Some(home.join("Documents/Next/data"))
        );
        assert!(capture_root("Next", Some(home.clone()), None).is_none());
        assert!(capture_root("Documents/../Next", Some(home), None).is_none());
        assert!(capture_root("Documents/Next", None, None).is_none());
    }
    #[test]
    fn protocol_tab_caption_follows_locale_without_rebinding() {
        let descriptor = janus_services::AppService::default().protocol_catalog()[0];
        let lease = Lease {
            binding: StreamBinding {
                device_id: 6,
                transport: janus_services::TransportType::Serial,
                generation: 1,
                protocol: descriptor,
            },
            session: SessionKey {
                session_id: 6,
                epoch: 12,
            },
            route: "serial/rx".into(),
        };
        let mut desk = Desk::default();
        desk.open(
            lease.clone(),
            Some(TargetCaption::new(Route::Uart, "COM6".into())),
        );
        let id = desk.active.unwrap();
        for (language, caption) in [
            (Language::SimplifiedChinese, "串口 · COM6"),
            (Language::English, "Serial · COM6"),
            (Language::SimplifiedChinese, "串口 · COM6"),
        ] {
            let tabs = desk.navigation(language);
            assert_eq!(tabs.items, [(id, caption.into())]);
            assert_eq!(tabs.selected, Some(id));
            assert_eq!(desk.current().unwrap().lease, lease);
        }
    }

    #[test]
    fn only_protocol_presentation_is_localized() {
        let service = janus_services::AppService::default();
        let descriptor = service
            .protocol_catalog()
            .iter()
            .find(|d| d.id == "line-regex")
            .copied()
            .unwrap();
        assert_eq!(
            protocol_display_name(descriptor, Language::English),
            "Regular expression"
        );
        assert_eq!(
            protocol_display_name(descriptor, Language::SimplifiedChinese),
            "正则表达式"
        );
        assert_eq!(descriptor.name, "Regex lines");

        let endpoint = "串口 · 用户设备";
        let caption = TargetCaption::new(Route::Uart, endpoint.into());
        assert_eq!(caption.endpoint(), endpoint);
        assert_eq!(
            caption.render(Language::English),
            format!("Serial · {endpoint}")
        );
        assert_eq!(
            caption.render(Language::SimplifiedChinese),
            format!("串口 · {endpoint}")
        );
    }

    #[test]
    fn successful_rebind_updates_one_tab_without_inheriting_device_drafts() {
        let mut desk = Desk::default();
        let service = janus_services::AppService::default();
        let mut lease = Lease {
            binding: StreamBinding {
                device_id: 1,
                transport: janus_services::TransportType::Serial,
                generation: 1,
                protocol: service.protocol_catalog()[0],
            },
            session: SessionKey {
                session_id: 1,
                epoch: 1,
            },
            route: "serial/rx".into(),
        };
        desk.rebound(
            lease.clone(),
            Some(TargetCaption::new(Route::Uart, "COM1".into())),
        );
        let first = desk.active.unwrap();
        desk.tabs[0].capture.functions.insert(4);
        desk.rebound(
            lease.clone(),
            Some(TargetCaption::new(Route::Uart, "COM1".into())),
        );
        assert_eq!(desk.active, Some(first));
        assert!(desk.current().unwrap().capture.functions.contains(&4));
        lease.binding.generation += 1;
        lease.binding.protocol = service.protocol_catalog()[1];
        desk.rebound(
            lease.clone(),
            Some(TargetCaption::new(Route::Uart, "COM1".into())),
        );
        assert_eq!(desk.tabs.len(), 1);
        assert_eq!(desk.active, Some(first));
        assert_eq!(desk.current().unwrap().lease, lease);
        assert!(desk.current().unwrap().capture.functions.is_empty());

        let mut other = lease;
        other.session.epoch += 1;
        desk.rebound(other, Some(TargetCaption::new(Route::Uart, "COM1".into())));
        assert_eq!(desk.tabs.len(), 2);
        assert_ne!(desk.active, Some(first));
    }

    #[test]
    fn dashboard_origin_requires_exact_open_tab_and_lease() {
        let mut desk = Desk::default();
        let service = janus_services::AppService::default();
        let lease = Lease {
            binding: StreamBinding {
                device_id: 1,
                transport: janus_services::TransportType::Serial,
                generation: 1,
                protocol: service.protocol_catalog()[0],
            },
            session: SessionKey {
                session_id: 1,
                epoch: 1,
            },
            route: "serial/rx".into(),
        };
        desk.open(lease.clone(), None);
        let origin = desk.active.unwrap();
        assert!(desk.matches_origin(origin, &lease));
        let mut next = lease.clone();
        next.binding.generation += 1;
        desk.rebound(next.clone(), None);
        assert!(!desk.matches_origin(origin, &lease));
        assert!(desk.matches_origin(origin, &next));
        desk.close(origin);
        assert!(!desk.matches_origin(origin, &next));
        desk.open(next.clone(), None);
        let reopened = desk.active.unwrap();
        assert_ne!(origin, reopened);
        assert!(!desk.matches_origin(origin, &next));
        assert!(desk.matches_origin(reopened, &next));
        next.session.epoch += 1;
        assert!(!desk.matches_origin(reopened, &next));
        next.session.epoch -= 1;
        next.route = "other".into();
        assert!(!desk.matches_origin(reopened, &next));
    }

    #[test]
    fn reuse_requires_exact_route_epoch_and_binding() {
        let mut d = Desk::default();
        let service = janus_services::AppService::default();
        let l = Lease {
            binding: StreamBinding {
                device_id: 1,
                transport: janus_services::TransportType::Serial,
                generation: 1,
                protocol: service.protocol_catalog()[0],
            },
            session: SessionKey {
                session_id: 1,
                epoch: 1,
            },
            route: "a".into(),
        };
        d.open(
            l.clone(),
            Some(TargetCaption::new(Route::Uart, "same".into())),
        );
        d.open(
            l.clone(),
            Some(TargetCaption::new(Route::Uart, "renamed".into())),
        );
        assert_eq!(d.tabs.len(), 1);
        let mut next = l.clone();
        next.session.epoch += 1;
        d.open(next, Some(TargetCaption::new(Route::Uart, "same".into())));
        let mut next = l.clone();
        next.binding.generation += 1;
        d.open(next, Some(TargetCaption::new(Route::Uart, "same".into())));
        let mut next = l.clone();
        next.route = "b".into();
        d.open(next, Some(TargetCaption::new(Route::Uart, "same".into())));
        assert_eq!(d.tabs.len(), 4);
        d.close(2);
        assert_eq!(d.active, Some(4));
        d.close(4);
        assert!(d.current().is_none());
        d.open(l, Some(TargetCaption::new(Route::Uart, "same".into())));
        assert_eq!(d.active, Some(1));
    }
}
