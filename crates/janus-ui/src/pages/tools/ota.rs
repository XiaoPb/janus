//! Two protocol-specific drafts. Only AppService owns a live BLE transport.
use super::*;
use crate::ui::grid::{Columns, Grid};
use gpui_kit::component::Sizable as _;
use gpui_kit::component::checkbox::Checkbox;
use janus_core::diagnostic::{DiagnosticId, Domain, Incident, Operation, Reason, Severity, report};
use janus_services::{OtaEvent, OtaJob, ota::UpgradeOptions};
use janus_services::{
    SessionKey,
    ota::{self, OtaError, Package, Protocol},
};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

#[derive(Default)]
pub(super) struct Pages {
    smp: Draft,
    goodix: Draft,
}
impl Pages {
    fn get(&self, p: Protocol) -> &Draft {
        match p {
            Protocol::Smp => &self.smp,
            Protocol::GoodixNormal => &self.goodix,
        }
    }
    fn edit(&mut self, p: Protocol) -> &mut Draft {
        match p {
            Protocol::Smp => &mut self.smp,
            Protocol::GoodixNormal => &mut self.goodix,
        }
    }
    pub(super) fn init_address(&mut self, window: &mut Window, cx: &mut Context<JanusApp>) {
        self.goodix
            .address
            .get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx)));
    }
    pub(super) fn busy(&self, tool: Tool) -> bool {
        match tool {
            Ota => self.smp.busy(),
            Goodix => self.goodix.busy(),
            _ => false,
        }
    }
    fn running(&self) -> bool {
        self.smp.running.is_some() || self.goodix.running.is_some()
    }
}

#[derive(Default)]
struct Draft {
    target: Option<SessionKey>,
    address: Option<Entity<InputState>>,
    options: Options,
    live: Option<OtaJob>,
    probing: bool,
    cancelling: bool,
    device_info: Option<String>,
    stage: String,
    bytes: Option<(u64, u64)>,
    outcome: Option<Result<String, String>>,
    history: std::collections::VecDeque<(String, String, bool)>,
    pending: bool,
    package: Option<Arc<Package>>,
    error: Option<OtaError>,
    diagnostic: Option<DiagnosticId>,
    running: Option<Arc<Run>>,
    finished: Option<Result<(), OtaError>>,
}
#[derive(Default)]
struct Run {
    cancel: AtomicBool,
    sent: AtomicUsize,
    total: AtomicUsize,
}
struct Options(UpgradeOptions);
impl Default for Options {
    fn default() -> Self {
        Self(UpgradeOptions {
            force_confirm: true,
            upgrade_only: true,
            ..Default::default()
        })
    }
}
impl Draft {
    fn busy(&self) -> bool {
        self.pending || self.running.is_some() || self.live.is_some()
    }
    fn clear_status(&mut self) {
        self.stage.clear();
        self.bytes = None;
        self.outcome = None;
        self.diagnostic = None;
    }
    fn record(&mut self, text: String, error: bool) {
        self.history.push_front((
            janus_core::time::local_now().strftime("%F %T").to_string(),
            text,
            error,
        ));
        self.history.truncate(128);
    }
    fn upgrade_options(&self, p: Protocol, cx: &App) -> UpgradeOptions {
        let mut o = self.options.0.clone();
        if p == Protocol::GoodixNormal && o.bank_mode.as_deref() != Some("single") {
            o.target_address = self
                .address
                .as_ref()
                .map(|a| a.read(cx).value().trim().to_owned())
                .filter(|v| !v.is_empty());
        }
        o
    }
    fn change_target(&mut self, key: SessionKey) {
        if self.target != Some(key) {
            self.target = Some(key);
            self.device_info = None;
            self.clear_status();
        }
    }
    fn replace(&mut self, result: Result<Package, OtaError>) {
        self.clear_status();
        self.finished = None;
        match result {
            Ok(pkg) => {
                self.package = Some(Arc::new(pkg));
                self.error = None;
            }
            Err(err) => {
                self.package = None;
                self.error = Some(err);
                self.diagnostic = ota_package_reason(err).map(|reason| {
                    report(Incident::new(
                        Domain::Ota,
                        Operation::Validate,
                        reason,
                        Severity::Warn,
                    ))
                });
            }
        }
    }
    fn can_rehearse(&self, mock: bool, p: Protocol) -> bool {
        mock && !self.pending
            && self.running.is_none()
            && self
                .package
                .as_ref()
                .is_some_and(|pkg| pkg.info().protocol == p)
    }
    fn selected(&self, options: &[(SessionKey, String)]) -> Option<SessionKey> {
        self.target
            .filter(|k| options.iter().any(|(key, _)| key == k))
    }
}
fn choose(app: &mut JanusApp, p: Protocol, _window: &mut Window, cx: &mut Context<JanusApp>) {
    let draft = app.toolbox.ota.edit(p);
    if draft.busy() {
        return;
    }
    #[cfg(windows)]
    let picker = {
        use crate::pages::file_picker::{Filter, pick};
        pick(
            _window,
            match p {
                Protocol::Smp => Filter::Smp,
                Protocol::GoodixNormal => Filter::Goodix,
            },
        )
    };
    #[cfg(not(windows))]
    let picker = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: None,
    });
    draft.pending = true;
    cx.notify();
    cx.spawn_in(_window, async move |this, cx| {
        let result = match picker.await {
            Ok(Ok(Some(paths))) => match paths.into_iter().next() {
                Some(path) => Some(
                    cx.background_spawn(async move { ota::inspect(p, &path) })
                        .await,
                ),
                None => None,
            },
            Ok(Ok(None)) => None,
            _ => Some(Err(OtaError::Io)),
        };
        if this
            .update_in(cx, |app, window, cx| {
                let draft = app.toolbox.ota.edit(p);
                draft.pending = false;
                if let Some(r) = result {
                    draft.replace(r);
                    if let Some(address) = &draft.address {
                        let value = draft
                            .package
                            .as_ref()
                            .and_then(|pkg| pkg.info().dual_bank_address.clone())
                            .unwrap_or_default();
                        address.update(cx, |input, cx| input.set_value(value, window, cx));
                    }
                    if let Some(error) = draft.error {
                        let id = draft.diagnostic;
                        let en = app.language == janus_services::Language::English;
                        super::operation_failure(
                            app,
                            window.window_handle(),
                            ("固件读取失败", "Firmware load failed"),
                            message(error, en),
                            id,
                        );
                    }
                }
                cx.notify();
            })
            .is_err()
        {
            // A detached picker may have lost its parent while inspecting the image.
            let _ = this.update(cx, |app, cx| {
                app.toolbox.ota.edit(p).pending = false;
                cx.notify();
            });
        }
    })
    .detach();
}
fn rehearse(app: &mut JanusApp, p: Protocol, cx: &mut Context<JanusApp>) {
    let mock = app.is_mock();
    if app.toolbox.ota.running() {
        return;
    }
    let draft = app.toolbox.ota.edit(p);
    if !draft.can_rehearse(mock, p) {
        return;
    }
    let Some(pkg) = draft.package.clone() else {
        return;
    };
    let run = Arc::new(Run::default());
    draft.running = Some(run.clone());
    draft.finished = None;
    let ticker = Arc::downgrade(&run);
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(80))
                .await;
            let keep = this.update(cx, |app, cx| {
                let same = app
                    .toolbox
                    .ota
                    .get(p)
                    .running
                    .as_ref()
                    .is_some_and(|live| ticker.ptr_eq(&Arc::downgrade(live)));
                if same && app.route == crate::Route::Tools {
                    cx.notify();
                }
                same
            });
            if !matches!(keep, Ok(true)) {
                break;
            }
        }
    })
    .detach();
    cx.notify();
    cx.spawn(async move |this, cx| {
        let worker = cx.background_spawn(async move {
            ota::simulate(&pkg, &run.cancel, |progress| {
                run.total.store(progress.total, Ordering::Relaxed);
                run.sent.store(progress.sent, Ordering::Relaxed);
            })
        });
        let result = worker.await;
        let _ = this.update(cx, |app, cx| {
            let draft = app.toolbox.ota.edit(p);
            draft.running = None;
            draft.finished = Some(result);
            cx.notify();
        });
    })
    .detach();
}
fn ota_package_reason(error: OtaError) -> Option<Reason> {
    Some(match error {
        OtaError::Io => Reason::Io,
        OtaError::TooLarge => Reason::ResourceLimit,
        OtaError::InvalidPackage | OtaError::InvalidImage | OtaError::Ambiguous => Reason::Invalid,
        OtaError::Integrity => Reason::Integrity,
        OtaError::Cancelled => return None,
        OtaError::Protocol => Reason::InvalidResponse,
    })
}

fn message(e: OtaError, en: bool) -> &'static str {
    let (zh, eng) = match e {
        OtaError::Io => ("固件读取失败", "Cannot read firmware"),
        OtaError::TooLarge => ("固件过大", "Firmware too large"),
        OtaError::InvalidPackage => ("固件包格式错误", "Invalid package"),
        OtaError::Ambiguous => ("存在多个可用镜像", "Multiple candidate images"),
        OtaError::InvalidImage => ("镜像无效", "Invalid image"),
        OtaError::Integrity => ("校验失败", "Integrity check failed"),
        OtaError::Cancelled => ("模拟已取消", "Simulation cancelled"),
        OtaError::Protocol => ("协议错误", "Protocol error"),
    };
    if en { eng } else { zh }
}
fn stack() -> Div {
    div().min_w_0().flex().flex_col().gap(px(space::MD))
}
fn row() -> Div {
    div()
        .min_w_0()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(space::SM))
}
fn actions() -> Div {
    row().w_full().justify_end()
}

#[derive(Clone, Copy)]
struct FormTracks {
    label: Option<f32>,
    field: f32,
    inset_width: f32,
    gutter: f32,
}

impl FormTracks {
    fn new(card_width: f32, font_size: u8) -> Self {
        let content = (card_width - 2. * (space::LG + space::HAIRLINE)).max(0.);
        let grid = Grid::new(content, Columns::Twelve);
        let font_growth = f32::from(font_size.saturating_sub(14));
        let minimum_label = FORM_LABEL_MIN + font_growth * space::XS;
        let minimum_field = FORM_FIELD_MIN + font_growth * space::XS;
        let aligned = grid.fits(&[(4, minimum_label), (8, minimum_field)]);
        let label = aligned.then(|| grid.span(4));
        // Full-size controls and right-aligned actions share the card’s inner edge.
        let field = label.map_or(content, |left| content - left - grid.gutter());
        Self {
            label,
            field,
            inset_width: content,
            gutter: grid.gutter(),
        }
    }

    fn row(self, label: &'static str, control: impl IntoElement) -> Div {
        let label_view = div().min_w_0().child(label);
        let input = div()
            .min_w_0()
            .w(px(self.field))
            .max_w_full()
            .child(control);
        if let Some(label_width) = self.label {
            div()
                .w(px(self.inset_width))
                .max_w_full()
                .flex()
                .items_center()
                .gap(px(self.gutter))
                .child(label_view.w(px(label_width)).flex_shrink_0())
                .child(input)
        } else {
            stack().gap(px(space::XS)).child(label_view).child(input)
        }
    }
}

const FORM_LABEL_MIN: f32 = 3. * control::FORM;
const FORM_FIELD_MIN: f32 = 6. * control::FORM;

fn stage_label(stage: &str, en: bool) -> &str {
    let (zh, eng) = match stage {
        "preparing" => ("准备", "Preparing"),
        "probing" => ("设备预检", "Device preflight"),
        "transferring" => ("传输", "Transferring"),
        "activating" => ("激活", "Activating"),
        "rebooting" => ("重启", "Rebooting"),
        "verifying" => ("校验", "Verifying"),
        "erasing" => ("擦除", "Erasing"),
        "completed" => ("完成", "Complete"),
        _ => return stage,
    };
    if en { eng } else { zh }
}

impl Draft {
    fn finish(&mut self, r: Result<String, String>, en: bool) {
        self.live = None;
        self.diagnostic = r
            .as_ref()
            .err()
            .filter(|err| !err.eq_ignore_ascii_case("cancelled"))
            .map(|_| {
                report(Incident::new(
                    Domain::Ota,
                    if self.probing {
                        Operation::Probe
                    } else {
                        Operation::Upgrade
                    },
                    Reason::Failed,
                    Severity::Error,
                ))
            });
        let tr = |zh, eng| if en { eng } else { zh };
        let r = r
            .map_err(|err| {
                if err.eq_ignore_ascii_case("cancelled") {
                    tr("已取消", "Cancelled").to_owned()
                } else {
                    err
                }
            })
            .map(|value| {
                if self.probing {
                    self.device_info = Some(value.clone());
                    value
                } else if value.is_empty() {
                    tr("升级流程完成", "Upgrade sequence complete").to_owned()
                } else {
                    value
                }
            });
        self.record(
            match &r {
                Ok(v) | Err(v) => v.clone(),
            },
            r.is_err(),
        );
        self.outcome = Some(r);
        self.cancelling = false;
    }
    fn accept_progress(&mut self, stage: String, bytes: Option<(u64, u64)>, en: bool) {
        if self.stage != stage {
            if self.stage == "erasing" || stage == "erasing" {
                self.bytes = None;
            }
            self.record(stage_label(&stage, en).into(), false);
            self.stage = stage;
        }
        if bytes.is_some() {
            self.bytes = bytes
        }
    }
    fn poll(&mut self, en: bool) -> bool {
        use std::sync::mpsc::TryRecvError;
        while let Some(job) = self.live.as_ref() {
            match job.events.try_recv() {
                Ok(OtaEvent::Progress(stage, bytes)) => self.accept_progress(stage, bytes, en),
                Ok(OtaEvent::Finished(r)) => self.finish(r, en),
                Err(TryRecvError::Empty) => return true,
                Err(TryRecvError::Disconnected) => self.finish(
                    Err(if en {
                        "Upgrade worker stopped"
                    } else {
                        "升级任务中断"
                    }
                    .into()),
                    en,
                ),
            }
        }
        false
    }
}

fn start(
    app: &mut JanusApp,
    p: Protocol,
    probe: bool,
    origin: AnyWindowHandle,
    cx: &mut Context<JanusApp>,
) {
    if app.is_mock() {
        return;
    }
    let devices = app.service.ota_devices(p);
    let d = app.toolbox.ota.edit(p);
    if d.busy() {
        return;
    }
    let Some(key) = d.selected(&devices) else {
        return;
    };
    let en = app.language == janus_services::Language::English;
    let who = app.devices_ui.recording_name(key);
    let (task, file) = if probe {
        (app.service.probe_ota(key, p), String::new())
    } else {
        let Some(pkg) = d.package.as_ref().filter(|pkg| pkg.info().protocol == p) else {
            return;
        };
        let options = d.upgrade_options(p, cx);
        (
            app.service.start_ota(key, pkg.as_ref().clone(), options),
            pkg.info().name.clone(),
        )
    };
    d.clear_status();
    d.device_info = None;
    d.probing = probe;
    d.stage = if probe { "probing" } else { "preparing" }.into();
    d.record(
        format!("{} · {who} {file}", stage_label(&d.stage, en))
            .trim_end()
            .to_owned(),
        false,
    );
    cx.notify();
    match task {
        Err(e) => {
            d.finish(Err(e), en);
            notify_terminal_failure(app, p, origin);
            return;
        }
        Ok(job) => d.live = Some(job),
    }
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(80))
                .await;
            if !matches!(
                this.update(cx, |app, cx| {
                    let active = app
                        .toolbox
                        .ota
                        .edit(p)
                        .poll(app.language == janus_services::Language::English);
                    if !active {
                        notify_terminal_failure(app, p, origin);
                    }
                    cx.notify();
                    active
                }),
                Ok(true)
            ) {
                break;
            }
        }
    })
    .detach();
}

fn notify_terminal_failure(app: &mut JanusApp, p: Protocol, origin: AnyWindowHandle) {
    let draft = app.toolbox.ota.get(p);
    if let (Some(Err(detail)), Some(id)) = (&draft.outcome, draft.diagnostic) {
        let detail = detail.clone();
        let caption = if draft.probing {
            ("设备预检失败", "Device preflight failed")
        } else {
            ("升级失败", "Upgrade failed")
        };
        super::operation_failure(app, origin, caption, detail, Some(id));
    }
}

fn device(
    ctx: &PageContext<'_>,
    p: Protocol,
    tracks: FormTracks,
    protocol_label: &'static str,
    en: bool,
    cx: &mut Context<JanusApp>,
) -> Div {
    let d = ctx.toolbox.ota.get(p);
    let tr = |zh, eng| if en { eng } else { zh };
    let mut devices = ctx.service.ota_devices(p);
    for (key, label) in &mut devices {
        let name = ctx.devices_ui.recording_name(*key);
        if !name.is_empty() {
            *label = format!("{name} · {label}");
        }
    }
    let selected = d.selected(&devices);
    let mut panel = stack().child(tracks.row(tr("协议", "Protocol"), div().child(protocol_label)));
    let title = tr("设备", "Device");
    if d.busy() {
        if let Some((_, name)) = devices.iter().find(|(k, _)| Some(*k) == selected) {
            panel = panel.child(tracks.row(title, div().truncate().child(name.clone())));
        }
    } else {
        let control = crate::pages::choice::select(
            if p == Protocol::Smp {
                "ota-smp-device"
            } else {
                "ota-goodix-device"
            },
            title,
            "",
            selected,
            devices,
            move |app, key, _, _| {
                let d = app.toolbox.ota.edit(p);
                if !d.busy() {
                    d.change_target(key);
                }
            },
            cx,
        );
        panel = panel.child(tracks.row(title, control));
    }
    panel =
        panel.child(
            actions()
                .child(
                    regular_button(Button::new("ota-ble"))
                        .label(tr("扫描与连接", "Scan and connect"))
                        .neutral_outline()
                        .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                            app.goto(crate::Route::Ble);
                            app.select_tab(None);
                            cx.notify();
                        })),
                )
                .child(
                    regular_button(Button::new("ota-probe"))
                        .label(tr("读取版本", "Read version"))
                        .neutral_outline()
                        .disabled(d.busy() || selected.is_none())
                        .on_click(cx.listener(move |app, _, w, cx| {
                            start(app, p, true, w.window_handle(), cx)
                        })),
                ),
        );
    if selected.is_some()
        && let Some(info) = &d.device_info
    {
        panel = panel.child(div().text_sm().child(info.clone()));
    }
    panel
}

fn settings(
    d: &Draft,
    p: Protocol,
    en: bool,
    tracks: FormTracks,
    cx: &mut Context<JanusApp>,
) -> Div {
    let tr = |zh, eng| if en { eng } else { zh };
    let o = &d.options.0;
    let check = |id: &'static str,
                 label: &'static str,
                 checked: bool,
                 change: fn(&mut UpgradeOptions, bool),
                 cx: &mut Context<JanusApp>| {
        Checkbox::new(id)
            .with_size(gpui_kit::component::Size::Large)
            .min_h(px(crate::ui::design::control::FORM))
            .items_center()
            .label(label)
            .checked(checked)
            .disabled(d.busy())
            .on_change(cx.listener(move |app, value: &bool, _, cx| {
                let draft = app.toolbox.ota.edit(p);
                if !draft.busy() {
                    change(&mut draft.options.0, *value);
                    cx.notify();
                }
            }))
    };
    if p == Protocol::Smp {
        return stack()
            .child(check(
                "ota-confirm",
                tr(
                    "升级后直接确认（失败不回滚）",
                    "Confirm immediately (no rollback)",
                ),
                o.force_confirm,
                |o, v| o.force_confirm = v,
                cx,
            ))
            .child(check(
                "ota-upgrade-only",
                tr("禁止降级", "Disallow downgrade"),
                o.upgrade_only,
                |o, v| o.upgrade_only = v,
                cx,
            ));
    }
    let bank = o.bank_mode.as_deref().unwrap_or("dual");
    let route = o.route.as_deref().unwrap_or("auto");
    let mode = o.transfer_mode.as_deref().unwrap_or("auto");
    let mut fields = stack();
    for (id, title, value, choices) in [
        (
            "ota-bank",
            tr("Flash 模式", "Flash mode"),
            bank,
            vec![
                (
                    "dual",
                    tr("双区（后台拷贝）", "Dual bank (background copy)"),
                ),
                ("single", tr("单区（原地升级）", "Single bank (in-place)")),
            ],
        ),
        (
            "ota-route",
            tr("协议路由", "Service"),
            route,
            vec![
                ("auto", tr("自动", "Auto")),
                ("normal", tr("基础服务 (a6ed0401)", "Normal (a6ed0401)")),
                ("fastService", tr("快速服务 (a6ed0701)", "Fast (a6ed0701)")),
            ],
        ),
        (
            "ota-mode",
            tr("传输模式", "Transfer mode"),
            mode,
            vec![
                ("auto", tr("自动", "Auto")),
                ("normal", tr("普通分段传输", "Normal segmented")),
                ("fast", tr("快速流传输", "Fast streaming")),
            ],
        ),
    ] {
        let current = choices.iter().find(|(k, _)| *k == value).copied();
        if d.busy() {
            if let Some((_, label)) = current {
                fields = fields.child(tracks.row(title, div().truncate().child(label)));
            }
        } else {
            let control = crate::pages::choice::select(
                id,
                title,
                "",
                current.map(|(k, _)| k),
                choices
                    .into_iter()
                    .map(|(k, v)| (k, v.to_owned()))
                    .collect(),
                move |app, v, _, _| {
                    let d = app.toolbox.ota.edit(p);
                    if d.busy() {
                        return;
                    }
                    let opt = &mut d.options.0;
                    let dst = match id {
                        "ota-bank" => &mut opt.bank_mode,
                        "ota-route" => &mut opt.route,
                        _ => &mut opt.transfer_mode,
                    };
                    *dst = Some(v.to_owned());
                },
                cx,
            );
            fields = fields.child(tracks.row(title, control));
        }
    }
    let label = tr("写入地址", "Target address");
    if let Some(input) = &d.address {
        fields = fields.child(
            tracks.row(
                label,
                regular_input(input)
                    .w_full()
                    .aria_label(label)
                    .disabled(d.busy() || bank == "single"),
            ),
        );
    }
    fields.child(check(
        "ota-reset",
        tr("完成后立即复位运行", "Reset and run immediately"),
        o.run_immediately.unwrap_or(true),
        |o, v| o.run_immediately = Some(v),
        cx,
    ))
}

fn progress(
    ctx: &PageContext<'_>,
    p: Protocol,
    t: &Tokens,
    en: bool,
    cx: &mut Context<JanusApp>,
) -> Div {
    let d = ctx.toolbox.ota.get(p);
    let tr = |zh, eng| if en { eng } else { zh };
    let mut panel = stack();
    if d.live.is_some() {
        panel = panel.child(
            row()
                .justify_between()
                .child(stage_label(&d.stage, en).to_owned())
                .child(
                    regular_button(Button::new("ota-cancel"))
                        .ml_auto()
                        .neutral_outline()
                        .label(tr("取消", "Cancel"))
                        .disabled(d.cancelling)
                        .on_click(cx.listener(move |app, _, _, cx| {
                            let d = app.toolbox.ota.edit(p);
                            if let Some(job) = &d.live {
                                job.cancel();
                                d.cancelling = true;
                                cx.notify();
                            }
                        })),
                ),
        );
    } else {
        panel = panel.child(
            actions().child(
                regular_button(Button::new("ota-start"))
                    .primary()
                    .label(tr("开始升级", "Start upgrade"))
                    .disabled(
                        d.busy()
                            || d.package.is_none()
                            || d.selected(&ctx.service.ota_devices(p)).is_none(),
                    )
                    .on_click(cx.listener(move |app, _, w, cx| {
                        start(app, p, false, w.window_handle(), cx)
                    })),
            ),
        );
    }
    if let Some((sent, total)) = d.bytes {
        let percent = (100. * sent as f32 / total.max(1) as f32).min(100.);
        panel = panel
            .child(
                row()
                    .justify_between()
                    .child(format!(
                        "{sent} / {total} {}",
                        if d.stage == "erasing" {
                            tr("扇区", "sectors")
                        } else {
                            "B"
                        }
                    ))
                    .child(format!("{percent:.1}%")),
            )
            .child(
                gpui_kit::component::progress::Progress::new("ota-progress")
                    .accessibility_label(tr("升级进度", "Upgrade progress"))
                    .value(percent)
                    .color(rgb(t.accent)),
            );
    }
    match &d.outcome {
        Some(Ok(msg)) if !d.probing => panel.child(div().text_color(rgb(t.ok)).child(msg.clone())),
        Some(Err(msg)) if d.diagnostic.is_none() => {
            panel.child(div().text_color(rgb(t.ink_muted)).child(msg.clone()))
        }
        _ => panel,
    }
}

fn history(d: &Draft, p: Protocol, en: bool, t: &Tokens, cx: &mut Context<JanusApp>) -> Div {
    let tr = |zh, eng| if en { eng } else { zh };
    let mut list = stack().child(
        row()
            .justify_between()
            .child(tr("升级记录", "Upgrade history"))
            .child(
                regular_button(Button::new("ota-clear"))
                    .neutral_outline()
                    .label(tr("清空", "Clear"))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.toolbox.ota.edit(p).history.clear();
                        cx.notify();
                    })),
            ),
    );
    for (timestamp, text, error) in &d.history {
        list = list.child(
            row()
                .text_sm()
                .child(div().text_color(rgb(t.ink_muted)).child(timestamp.clone()))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .text_color(rgb(if *error { t.danger } else { t.ink }))
                        .child(text.clone()),
                ),
        );
    }
    card(t, None, list.into_any_element())
}

fn firmware_field(key: &str, en: bool) -> Option<&'static str> {
    let (zh, eng) = match key {
        "name" => ("应用名", "Application"),
        "board" => ("目标板", "Board"),
        "soc" => ("目标 SoC", "Target SoC"),
        "version_MCUBOOT" => ("MCUboot 版本", "MCUboot version"),
        "format-version" => ("格式版本", "Format version"),
        "loadAddr" => ("加载地址", "Load address"),
        "runAddr" => ("运行地址", "Run address"),
        "checksum" => ("校验和", "Checksum"),
        "signed" => ("签名", "Signed"),
        "encrypted" => ("加密", "Encrypted"),
        "comments" => ("备注", "Comments"),
        _ => return None,
    };
    Some(if en { eng } else { zh })
}

#[inline(never)]
pub(super) fn view(
    ctx: &PageContext<'_>,
    area: f32,
    t: Tokens,
    cx: &mut Context<JanusApp>,
) -> AnyElement {
    let en = ctx.language == janus_services::Language::English;
    let tr = |zh, eng| if en { eng } else { zh };
    let (p, format, mode) = match ctx.toolbox.active {
        Ota => (Protocol::Smp, "ZIP", "SMP / MCUmgr"),
        Goodix => (Protocol::GoodixNormal, "BIN / ZIP", "Goodix DFU"),
        _ => return div().into_any_element(),
    };
    let draft = ctx.toolbox.ota.get(p);
    let grid = Grid::new(area, Columns::Twelve);
    let font_size = ctx.service.settings().font_size();
    let split = grid.span(6)
        >= super::catalog::JOB_MIN_WIDTH
            + f32::from(font_size.saturating_sub(14)) * super::catalog::JOB_FONT_GROWTH;
    let column_width = grid.span(if split { 6 } else { 12 });
    let tracks = FormTracks::new(column_width, font_size);
    let mut firmware = stack().child(
        row().justify_between().child(format).child(
            regular_button(Button::new("ota-file"))
                .label(tr("选择固件", "Choose firmware"))
                .ml_auto()
                .primary()
                .disabled(ctx.toolbox.ota.busy(ctx.toolbox.active))
                .on_click(cx.listener(move |app, _, w, cx| choose(app, p, w, cx))),
        ),
    );
    if draft.pending {
        firmware = firmware.child(tr("读取中", "Reading"));
    } else if draft.error.is_some() {
        firmware = firmware.child(
            div()
                .text_color(rgb(t.warn))
                .child(tr("固件无效", "Invalid firmware")),
        );
    } else if let Some(pkg) = draft.package.as_ref() {
        let info = pkg.info();
        firmware = firmware
            .child(div().min_w_0().truncate().child(info.name.clone()))
            .child(kv_row(
                &t,
                tr("镜像大小", "Image size"),
                format!("{} B", info.size),
            ));
        for (label, value) in [
            (tr("目标板", "Board"), &info.target),
            (tr("固件版本", "Firmware version"), &info.version),
        ] {
            if let Some(s) = value {
                firmware = firmware.child(
                    row()
                        .justify_between()
                        .child(label)
                        .child(div().min_w_0().truncate().child(s.clone())),
                );
            }
        }
        firmware = firmware.child(
            div()
                .text_color(rgb(t.ok))
                .child(tr("校验通过", "Verified")),
        );
        for (key, value) in &info.details {
            if let Some(label) = firmware_field(key, en)
                && !(key == "board" && info.target.is_some())
                && !(key == "version_MCUBOOT" && info.version.as_ref() == Some(value))
            {
                firmware = firmware.child(kv_row(&t, label, value.clone()));
            }
        }
        let mut hash = stack().gap(px(space::XS)).child(
            div()
                .text_sm()
                .text_color(rgb(t.ink_muted))
                .child("SHA-256"),
        );
        for line in info.sha256.as_bytes().chunks(32) {
            hash = hash.child(
                div()
                    .text_sm()
                    .child(String::from_utf8_lossy(line).into_owned()),
            );
        }
        firmware = firmware.child(hash);
    }
    let mut target = stack().child(tracks.row(tr("协议", "Protocol"), div().child(mode)));
    if ctx.mock() {
        if let Some(run) = draft.running.as_ref() {
            let sent = run.sent.load(Ordering::Relaxed);
            let total = run.total.load(Ordering::Relaxed);
            let fraction = (sent as f32 / total.max(1) as f32).min(1.);
            let cancel = run.clone();
            target = target
                .child(
                    row()
                        .justify_between()
                        .child(format!("{sent} / {total} B"))
                        .child(
                            regular_button(Button::new("ota-cancel"))
                                .label(tr("取消", "Cancel"))
                                .neutral_outline()
                                .disabled(run.cancel.load(Ordering::Relaxed))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cancel.cancel.store(true, Ordering::Relaxed);
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    gpui_kit::component::progress::Progress::new("ota-progress")
                        .accessibility_label(tr("模拟升级", "Simulate upgrade"))
                        .value(fraction * 100.)
                        .color(rgb(t.accent)),
                );
        } else {
            target = target.child(
                actions().child(
                    regular_button(Button::new("ota-simulate"))
                        .label(tr("模拟升级", "Simulate upgrade"))
                        .neutral_outline()
                        .disabled(ctx.toolbox.ota.running() || !draft.can_rehearse(ctx.mock(), p))
                        .on_click(cx.listener(move |app, _, _, cx| rehearse(app, p, cx))),
                ),
            );
            if let Some(result) = draft.finished {
                target = target.child(match result {
                    Ok(()) => tr("模拟完成", "Simulation complete"),
                    Err(e) => message(e, en),
                });
            }
        }
    } else {
        target = device(ctx, p, tracks, mode, en, cx);
    }
    let mut columns = div()
        .flex()
        .items_start()
        .gap(px(grid.gutter()))
        .when(!split, |v| v.flex_col());
    let group = |title: &'static str, content: Div| {
        card(&t, Some(title.into()), content.into_any_element())
            .min_w_0()
            .w_full()
    };
    let mut left = stack().child(group(
        if ctx.mock() {
            tr("模拟升级", "Simulate upgrade")
        } else {
            tr("BLE 设备", "BLE devices")
        },
        target,
    ));
    {
        left = left.child(group(
            tr("升级选项", "Upgrade options"),
            settings(draft, p, en, tracks, cx),
        ));
    }
    let mut right = stack().child(group(tr("固件", "Firmware"), firmware));
    if !ctx.mock() {
        right = right.child(group(
            tr("升级进度", "Upgrade progress"),
            progress(ctx, p, &t, en, cx),
        ));
    }
    for column in [left, right] {
        columns = columns.child(column.flex_shrink_0().w(px(column_width)));
    }
    stack()
        .child(columns)
        .when(!draft.history.is_empty(), |v| {
            v.child(history(draft, p, en, &t, cx))
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{Arc, FormTracks, OtaError, Pages, Protocol, SessionKey, message};

    #[test]
    fn ota_fields_share_the_card_edge_when_aligned_or_stacked() {
        for font in [14, 20, 24] {
            for width in [280., 400., 620., 900.] {
                let form = FormTracks::new(width, font);
                let right_edge = form.label.map_or(0., |label| label + form.gutter) + form.field;
                assert!((right_edge - form.inset_width).abs() < 0.001);
            }
        }
        let desktop = FormTracks::new(450., 14);
        assert!(desktop.label.is_some());
        assert!(desktop.field >= super::FORM_FIELD_MIN);
        assert!(FormTracks::new(260., 14).label.is_none());
    }
    #[test]
    fn defaults_match_legacy_and_live_progress_keeps_last_byte_count() {
        let mut pages = Pages::default();
        let d = pages.edit(Protocol::Smp);
        assert!(d.options.0.force_confirm && d.options.0.upgrade_only);
        d.accept_progress("erasing".into(), Some((2, 4)), false);
        d.accept_progress("transferring".into(), None, false);
        assert!(d.bytes.is_none());
        d.accept_progress("transferring".into(), Some((1, 2)), false);
        d.accept_progress("transferring".into(), Some((2, 2)), false);
        d.accept_progress("activating".into(), None, false);
        assert_eq!(d.history.len(), 3);
        assert_eq!(d.bytes, Some((2, 2)));
        d.finish(Err("timeout".into()), false);
        assert_eq!(d.outcome, Some(Err("timeout".into())));
        assert!(d.history[0].2);
        assert!(pages.goodix.history.is_empty());
    }
    #[test]
    fn switching_device_clears_results_but_not_history() {
        let mut pages = Pages::default();
        let d = pages.edit(Protocol::GoodixNormal);
        d.change_target(SessionKey {
            session_id: 3,
            epoch: 1,
        });
        d.probing = true;
        d.finish(Ok("SDK 2.1".into()), true);
        assert_eq!(d.device_info.as_deref(), Some("SDK 2.1"));
        d.change_target(SessionKey {
            session_id: 3,
            epoch: 2,
        });
        assert!(d.device_info.is_none() && d.outcome.is_none());
        assert_eq!(d.history.len(), 1);
    }
    #[test]
    fn drafts_do_not_cross_protocols_or_session_epochs() {
        let mut pages = Pages::default();
        let k = SessionKey {
            session_id: 271,
            epoch: 11,
        };
        let draft = pages.edit(Protocol::Smp);
        draft.target = Some(k);
        assert_eq!(draft.selected(&[(k, "Beacon".to_owned())]), Some(k));
        assert_eq!(
            draft.selected(&[(SessionKey { epoch: 12, ..k }, "Beacon".to_owned())]),
            None
        );
        draft.finished = Some(Ok(()));
        draft.replace(Err(OtaError::InvalidPackage));
        assert!(draft.finished.is_none());
        assert!(!draft.can_rehearse(true, Protocol::Smp));
        let other = pages.get(Protocol::GoodixNormal);
        assert!(other.target.is_none() && other.error.is_none());
    }
    #[test]
    fn rehearsal_lock_is_shared_and_errors_are_localized() {
        let mut pages = Pages::default();
        assert!(!pages.running());
        pages.edit(Protocol::GoodixNormal).running = Some(Arc::default());
        assert!(pages.running());
        for err in [
            OtaError::Io,
            OtaError::TooLarge,
            OtaError::InvalidPackage,
            OtaError::Ambiguous,
            OtaError::InvalidImage,
            OtaError::Integrity,
            OtaError::Cancelled,
            OtaError::Protocol,
        ] {
            assert_ne!(message(err, true), message(err, false));
        }
    }

    #[test]
    fn inspected_goodix_snapshot_is_rehearsable_only_in_mock() {
        use std::{fs, sync::atomic::AtomicBool};
        let dir = std::env::temp_dir().join(format!("janus-ui-ota-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("wearable.bin");
        let mut data = vec![0; 2048 + 48];
        data[2048..2050].copy_from_slice(b"DG");
        data[2050..2052].copy_from_slice(&19u16.to_le_bytes());
        data[2052..2056].copy_from_slice(&2048u32.to_le_bytes());
        data[2060..2064].copy_from_slice(&0x10000u32.to_le_bytes());
        fs::write(&path, &data).unwrap();
        let mut pages = Pages::default();
        let protocol = Protocol::GoodixNormal;
        let draft = pages.edit(protocol);
        draft.replace(super::ota::inspect(protocol, &path));
        fs::remove_file(&path).unwrap();
        fs::remove_dir(&dir).unwrap();
        assert!(draft.can_rehearse(true, protocol));
        assert!(!draft.can_rehearse(false, protocol));
        assert!(!draft.can_rehearse(true, Protocol::Smp));
        let mut sent = 0;
        super::ota::simulate(
            draft.package.as_ref().unwrap(),
            &AtomicBool::new(false),
            |event| {
                sent = event.sent;
            },
        )
        .unwrap();
        assert_eq!(sent, data.len());
    }
}
