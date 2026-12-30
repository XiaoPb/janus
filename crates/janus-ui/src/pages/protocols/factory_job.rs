//! Binding-scoped preflight. The ordinary build only reads local files.
use super::*;
use janus_services::{
    factory::{
        Item, MAX_INPUT_BYTES,
        profile::{Chip, Pathway, Profile as Plan},
        registers,
    },
    factory_mpt::{Owner, Phase, Recovery},
};
use std::{io::Read, path::Path};

#[path = "factory_threshold.rs"]
mod threshold;
pub(in super::super) use threshold::threshold_text;

struct Input {
    directory: std::path::PathBuf,
    bytes: Vec<u8>,
    plan: Plan,
    tables: Vec<registers::Table>,
}
impl Input {
    fn supports(&self, sample: Option<Item>) -> bool {
        let Some(item) = sample else {
            return self.supports_run();
        };
        self.plan.chip == Chip::Gh3036
            && self.plan.pathway == Pathway::Probe
            && self.tables.iter().any(|t| t.item == item)
            && janus_services::factory::capture::Capture::new(&self.plan, item, (), 0, 0).is_ok()
    }
    fn supports_run(&self) -> bool {
        match (self.plan.chip, self.plan.pathway) {
            (Chip::Gh3220, Pathway::Mcu) => self.tables.is_empty(),
            (Chip::Gh3036, Pathway::Probe) => {
                self.plan.steps.iter().all(|s| s.thresholds.len() <= 20)
                    && self.tables.len() + 2 == self.plan.steps.len()
            }
            _ => false,
        }
    }
}
#[derive(Default)]
pub(super) struct Draft {
    closing: bool,
    pending: bool,
    input: Option<Input>,
    error: Option<Failure>,
    owner: Option<Owner>,
    threshold: Option<threshold::Editor>,
    threshold_saved: bool,
}
impl Draft {
    pub(super) fn guard_close(&mut self, service: &janus_services::AppService) -> bool {
        self.closing = self
            .owner
            .as_ref()
            .and_then(|o| service.factory_task(o))
            .is_some_and(|r| r.phase() != Phase::Finished);
        self.closing
    }
}
#[derive(Clone, Copy)]
enum Failure {
    Export(ReportFormat),
    Read,
    Plan,
    Registers,
    Start,
}
fn load(path: &Path, chip: Chip) -> Result<Input, Failure> {
    if !path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("yaml") || s.eq_ignore_ascii_case("yml"))
    {
        return Err(Failure::Plan);
    }
    let file = std::fs::File::open(path).map_err(|_| Failure::Read)?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err(Failure::Read);
    }
    let mut bytes = Vec::new();
    file.take(MAX_INPUT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Failure::Read)?;
    let plan = Plan::parse(&bytes, chip).map_err(|_| Failure::Plan)?;
    let tables = if plan.pathway == Pathway::Mcu {
        vec![]
    } else {
        registers::load(&plan, path.parent().ok_or(Failure::Read)?)
            .map_err(|_| Failure::Registers)?
    };
    Ok(Input {
        directory: path.parent().ok_or(Failure::Read)?.to_owned(),
        bytes,
        plan,
        tables,
    })
}
pub(in super::super) fn running(app: &JanusApp, tab: &Tab) -> bool {
    tab.queries
        .factory
        .owner
        .as_ref()
        .and_then(|o| app.service.factory_task(o))
        .is_some_and(|r| r.phase() != Phase::Finished)
}
#[derive(Clone, Copy)]
enum ReportFormat {
    Json,
    Csv,
}
impl ReportFormat {
    fn extension(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Csv => "csv",
        }
    }
}
fn export(
    format: ReportFormat,
    app: &mut JanusApp,
    id: u64,
    lease: Lease,
    owner: Owner,
    cx: &mut Context<JanusApp>,
) {
    if !selected(app, id, &lease) {
        return;
    }
    let Some(tab) = app.protocol_panel.live.desk.lookup(id) else {
        return;
    };
    let d = &mut tab.queries.factory;
    if d.pending || d.owner.as_ref() != Some(&owner) {
        return;
    }
    let Some(input) = &d.input else { return };
    let Some(bytes) = app
        .service
        .factory_task(&owner)
        .and_then(|r| r.engineering_report())
    else {
        d.error = Some(Failure::Export(format));
        cx.notify();
        return;
    };
    let name = format!(
        "{}-{}-{}.{}",
        if input.plan.chip == Chip::Gh3036 {
            "gh3036-rpc"
        } else {
            "gh3220-mpt"
        },
        janus_core::time::unix_now_ms(),
        owner.run_id,
        format.extension()
    );
    let picker = cx.prompt_for_new_path(&input.directory, Some(&name));
    d.pending = true;
    d.error = None;
    cx.notify();
    cx.spawn(async move |this, cx| {
        let failed = match picker.await {
            Ok(Ok(Some(path))) => {
                cx.background_spawn(async move {
                    let data = match format {
                        ReportFormat::Json => bytes,
                        ReportFormat::Csv => {
                            let Some(csv) = janus_services::FactoryTask::engineering_csv(&bytes)
                            else {
                                return true;
                            };
                            csv
                        }
                    };
                    publish_local(&path, &data, format.extension()).is_err()
                })
                .await
            }
            Ok(Ok(None)) => false,
            _ => true,
        };
        let _ = this.update(cx, |app, cx| {
            let Some(tab) = app
                .protocol_panel
                .live
                .desk
                .lookup(id)
                .filter(|t| t.lease == lease)
            else {
                return;
            };
            let d = &mut tab.queries.factory;
            if d.owner.as_ref() == Some(&owner) {
                d.pending = false;
                d.error = failed.then_some(Failure::Export(format));
                cx.notify()
            }
        });
    })
    .detach();
}
fn selected(app: &JanusApp, id: u64, lease: &Lease) -> bool {
    !app.is_mock()
        && app.route == Route::Protocols
        && lease.valid(app)
        && app.protocol_panel.live.desk.current().is_some_and(|tab| {
            tab.id == id
                && &tab.lease == lease
                && janus_services::command_schema::builtin(lease.binding.protocol.id)
                    .ok()
                    .and_then(|schema| schema.pages.get(tab.queries.page))
                    .is_some_and(|page| page.id == "factory")
        })
}
fn choose(app: &mut JanusApp, id: u64, lease: Lease, cx: &mut Context<JanusApp>) {
    if !selected(app, id, &lease) {
        return;
    }
    let Some(tab) = app.protocol_panel.live.desk.current() else {
        return;
    };
    if running(app, tab) || tab.queries.factory.pending || tab.queries.factory.threshold.is_some() {
        return;
    }
    let chip = if lease.binding.protocol.id == "gh-rpc" {
        Chip::Gh3036
    } else {
        Chip::Gh3220
    };
    let picker = cx.prompt_for_paths(gpui_kit::PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: None,
    });
    let draft = &mut app
        .protocol_panel
        .live
        .desk
        .lookup(id)
        .unwrap()
        .queries
        .factory;
    draft.pending = true;
    cx.notify();
    cx.spawn(async move |this, cx| {
        let result = match picker.await {
            Ok(Ok(Some(mut paths))) => {
                if let Some(path) = paths.pop() {
                    Some(cx.background_spawn(async move { load(&path, chip) }).await)
                } else {
                    None
                }
            }
            Ok(Ok(None)) => None,
            _ => Some(Err(Failure::Read)),
        };
        let _ = this.update(cx, |app, cx| {
            let valid = lease.valid(app);
            let Some(tab) = app
                .protocol_panel
                .live
                .desk
                .lookup(id)
                .filter(|t| t.lease == lease)
            else {
                return;
            };
            let d = &mut tab.queries.factory;
            if !d.pending {
                return;
            }
            d.pending = false;
            if let Some(result) = result.filter(|_| valid) {
                d.owner = None;
                d.threshold = None;
                d.threshold_saved = false;
                match result {
                    Ok(input) => {
                        d.input = Some(input);
                        d.error = None
                    }
                    Err(e) => {
                        d.input = None;
                        d.error = Some(e)
                    }
                }
            }
            cx.notify()
        });
    })
    .detach();
}
pub(in super::super) fn name(item: Item, en: bool) -> &'static str {
    match item {
        Item::ChipInit => {
            if en {
                "Chip Init"
            } else {
                "芯片初始化"
            }
        }
        Item::ChipUid => {
            if en {
                "Chip UID"
            } else {
                "芯片标识"
            }
        }
        Item::BaseNoise => {
            if en {
                "Base Noise"
            } else {
                "底噪"
            }
        }
        Item::PpgNoise => "PPG Noise",
        Item::Lpctr => "LPCTR",
        Item::Lplctr => "LPLCTR",
    }
}
fn run_blocked(
    pending: bool,
    valid: bool,
    recovery: Option<Recovery>,
    csv: Option<&janus_services::ProtocolCsvStatus>,
) -> bool {
    pending || !valid || recovery == Some(Recovery::Unknown) || csv.is_some_and(|s| !s.finished)
}
fn start(
    app: &mut JanusApp,
    id: u64,
    lease: Lease,
    sample: Option<Item>,
    window: &mut Window,
    cx: &mut Context<JanusApp>,
) {
    if !cfg!(feature = "factory-engineering") || !selected(app, id, &lease) {
        return;
    }
    let Some(tab) = app.protocol_panel.live.desk.current() else {
        return;
    };
    let d = &tab.queries.factory;
    let Some(input) = &d.input else { return };
    let recovery = d
        .owner
        .as_ref()
        .and_then(|o| app.service.factory_task(o))
        .map(|r| r.recovery());
    if run_blocked(
        d.pending || d.threshold.is_some(),
        true,
        recovery,
        app.service.protocol_csv_status(lease.binding).as_ref(),
    ) || running(app, tab)
        || !input.supports(sample)
    {
        return;
    }
    let en = app.language == Language::English;
    let mut target = format!(
        "{} · {} · {}",
        tab.title(app.language),
        input.plan.project,
        input.plan.version
    );
    if let Some(item) = sample {
        target.push_str(&format!(" · {}", name(item, en)))
    }
    let prompt = window.prompt(
        crate::gpui::PromptLevel::Info,
        match (sample,input.plan.chip,en) {
            (Some(_),_,true) => "Write this register table and capture TEST1 on a drained, echo-free GH3036 connection?",
            (Some(_),_,false) => "确认在已排空且无回显的 GH3036 上写入本项寄存器表并采集 TEST1？",
            (None,Chip::Gh3220, true) => "Start GH3220 MCU test on an echo-free connection?",
            (None,Chip::Gh3220, false) => "确认在无回显连接上启动 GH3220 MCU 产测？",
            (None,Chip::Gh3036, true) => "Start GH3036 MCU test and write the selected register tables?",
            (None,Chip::Gh3036, false) => "确认启动 GH3036 MCU 产测并写入所选寄存器表？",
        },
        Some(&target),
        &[
            if en { "Cancel" } else { "取消" },
            if en { "Run" } else { "运行" },
        ],
        cx,
    );
    app.protocol_panel
        .live
        .desk
        .lookup(id)
        .unwrap()
        .queries
        .factory
        .pending = true;
    cx.notify();
    cx.spawn(async move |this, cx| {
        let approved = matches!(prompt.await, Ok(1));
        let _ = this.update(cx, |app, cx| {
            let valid = selected(app, id, &lease);
            let Some(tab) = app
                .protocol_panel
                .live
                .desk
                .lookup(id)
                .filter(|t| t.lease == lease)
            else {
                return;
            };
            let d = &mut tab.queries.factory;
            if !d.pending {
                return;
            }
            d.pending = false;
            if valid
                && !app
                    .service
                    .protocol_csv_status(lease.binding)
                    .is_some_and(|s| !s.finished)
                && approved
                && d.threshold.is_none()
                && let Some(input) = &d.input
                && input.supports(sample)
            {
                let started = if let Some(item) = sample {
                    app.service.start_factory_rpc_sample(
                        lease.binding,
                        &input.bytes,
                        &input.tables,
                        item,
                    )
                } else {
                    match input.plan.chip {
                        Chip::Gh3220 => app.service.start_factory_mcu(lease.binding, &input.bytes),
                        Chip::Gh3036 => app.service.start_factory_rpc(
                            lease.binding,
                            &input.bytes,
                            &input.tables,
                        ),
                    }
                };
                match started {
                    Ok(owner) => {
                        d.closing = false;
                        d.owner = Some(owner);
                        d.error = None;
                        tab.queries.reset()
                    }
                    Err(_) => d.error = Some(Failure::Start),
                }
            }
            cx.notify()
        });
    })
    .detach();
}
fn count_text(n: usize, en: bool, registers: bool) -> String {
    let label = match (en, registers) {
        (true, true) if n == 1 => "register pair",
        (true, false) if n == 1 => "channel",
        (true, true) => "register pairs",
        (true, false) => "channels",
        (false, true) => "对寄存器",
        (false, false) => "通道",
    };
    format!("{n} {label}")
}
pub(super) fn render(app: &JanusApp, tab: &Tab, t: Tokens, cx: &mut Context<JanusApp>) -> Div {
    let id = tab.id;
    let lease = tab.lease.clone();
    let en = app.language == Language::English;
    let tr = |zh: &'static str, eng: &'static str| if en { eng } else { zh };
    let d = &tab.queries.factory;
    let busy = running(app, tab);
    let mut controls = row().flex_wrap().child(
        regular_button(Button::new(format!("factory-yaml-{id}")))
            .label(tr("导入产测配置", "Load factory configuration"))
            .disabled(d.pending || busy || d.threshold.is_some())
            .on_click(JanusApp::window_listener(cx, move |app, _, _, cx| {
                choose(app, id, lease.clone(), cx)
            })),
    );
    let mut body = stack().gap(px(space::SM));
    if busy && d.closing {
        body = body.child(hint(
            tr(
                "请先取消产测并等待清理完成",
                "Cancel the factory test and wait for cleanup before closing",
            ),
            t,
        ));
    }
    if let Some(error) = d.error {
        body = body.child(
            plain(match error {
                Failure::Export(ReportFormat::Csv) => tr(
                    "导出失败，请选择新的 CSV 文件",
                    "Export failed. Choose a new CSV file",
                ),
                Failure::Export(ReportFormat::Json) => tr(
                    "导出失败，请选择新的 JSON 文件",
                    "Export failed. Choose a new JSON file",
                ),
                Failure::Read => tr("无法读取文件", "Unable to read file"),
                Failure::Plan => tr("无效的产测输入", "Invalid factory input"),
                Failure::Registers => tr(
                    "寄存器配置缺失、重复或无效",
                    "Missing, duplicate or invalid register configuration",
                ),
                Failure::Start => tr("无法启动产测", "Cannot start factory test"),
            })
            .text_color(rgb(t.warn)),
        )
    }
    if let Some(input) = &d.input {
        let p = &input.plan;
        let run = d.owner.as_ref().and_then(|o| app.service.factory_task(o));
        let sample =
            matches!(run,Some(janus_services::FactoryTask::Rpc(r)) if r.sample_item().is_some());
        let mode = match p.pathway {
            Pathway::Mcu => "MCU",
            Pathway::App => "App",
            Pathway::Probe if sample => tr("GH3036 试采", "GH3036 trial capture"),
            Pathway::Probe => "MCU",
        };
        controls = controls.child(plain(format!("{} · {} · {mode}", p.project, p.version)));
        if busy && let Some(owner) = d.owner.clone() {
            if run.is_some_and(|r| r.phase() == Phase::Environment) {
                let target = owner.clone();
                controls = controls.child(
                    regular_button(Button::new(format!("factory-confirm-{id}")))
                        .label(tr("确认环境切换", "Confirm Environment Change"))
                        .primary()
                        .on_click(JanusApp::window_listener(cx, move |app, _, _, cx| {
                            app.service.confirm_factory_environment(&target);
                            cx.notify()
                        })),
                );
            }
            controls = controls.child(
                regular_button(Button::new(format!("factory-cancel-{id}")))
                    .label(tr("取消", "Cancel"))
                    .on_click(JanusApp::window_listener(cx, move |app, _, _, cx| {
                        app.service.cancel_factory(&owner);
                        cx.notify()
                    })),
            );
        } else if cfg!(feature = "factory-engineering") {
            let target = tab.lease.clone();
            let csv = app.service.protocol_csv_status(target.binding);
            if csv.as_ref().is_some_and(|s| s.active && !s.finished) {
                controls = controls.child(stop_csv_button("factory-csv-stop", app, tab, true, cx));
            }
            if input.supports_run() {
                controls = controls.child(
                    regular_button(Button::new(format!("factory-start-{id}")))
                        .label(if p.chip == Chip::Gh3036 {
                            tr("运行 MCU", "Run MCU")
                        } else {
                            tr("运行", "Run")
                        })
                        .primary()
                        .disabled(run_blocked(
                            d.pending || d.threshold.is_some(),
                            target.valid(app),
                            run.map(|r| r.recovery()),
                            csv.as_ref(),
                        ))
                        .on_click(JanusApp::window_listener(cx, move |app, _, win, cx| {
                            start(app, id, target.clone(), None, win, cx)
                        })),
                );
            }
        }
        for step in &p.steps {
            let mut line = row().flex_wrap().child(plain(name(step.item, en)));
            line = line.child(hint(count_text(step.thresholds.len(), en, false), t));
            if let Some(table) = input.tables.iter().find(|v| v.item == step.item) {
                line = line.child(hint(count_text(table.count, en, true), t));
            }
            if p.chip == Chip::Gh3036 && step.thresholds.len() > 20 {
                line = line.child(
                    plain(tr("超出 FG 返回上限", "Exceeds FG response limit"))
                        .text_color(rgb(t.warn)),
                );
            }
            if !busy {
                let item = step.item;
                if cfg!(feature = "factory-engineering") && input.supports(Some(item)) {
                    let target = tab.lease.clone();
                    line = line.child(
                        regular_button(Button::new(format!("factory-sample-{id}-{}", step.mode)))
                            .label(tr("App 单项", "App measurement"))
                            .disabled(run_blocked(
                                d.pending || d.threshold.is_some(),
                                target.valid(app),
                                run.map(|r| r.recovery()),
                                app.service.protocol_csv_status(target.binding).as_ref(),
                            ))
                            .on_click(JanusApp::window_listener(cx, move |app, _, win, cx| {
                                start(app, id, target.clone(), Some(item), win, cx)
                            })),
                    );
                }
                line = line.child(threshold::edit_button(app, tab, step.item, cx));
            }
            if let Some(r) = run.and_then(|run| run.rows().iter().find(|r| r.item == step.item)) {
                line = line.child(plain(if r.fault.is_some() { "FAIL" } else { "PASS" }));
                for c in &r.channels {
                    let value = format!(
                        "{} · {} {}",
                        c.index,
                        c.value.map_or_else(|| "—".into(), |v| v.to_string()),
                        step.unit
                    );
                    line = line.child(if c.passed {
                        hint(value, t)
                    } else {
                        plain(value).text_color(rgb(t.warn))
                    });
                }
            }
            body = body.child(line);
            if let Some(editor) = d.threshold.as_ref().filter(|e| e.item == step.item) {
                body = body.child(threshold::render(app, tab, editor, t, cx));
            }
        }
        if d.threshold_saved {
            body = body.child(hint(
                tr(
                    "已另存新配置。当前配置保持不变，请重新导入新 YAML 后使用。",
                    "Saved a new configuration. The loaded plan is unchanged; reimport the new YAML to use it.",
                ),
                t,
            ));
        }
        if let Some(r) = run {
            if r.phase() == Phase::Finished
                && let Some(owner) = d.owner.clone()
            {
                for (format, label) in [
                    (
                        ReportFormat::Json,
                        tr("导出产测记录", "Export factory record"),
                    ),
                    (ReportFormat::Csv, tr("导出产测 CSV", "Export factory CSV")),
                ] {
                    if sample && matches!(format, ReportFormat::Csv) {
                        continue;
                    }
                    let target = tab.lease.clone();
                    let owner = owner.clone();
                    controls = controls.child(
                        regular_button(Button::new(format!(
                            "factory-report-{id}-{}",
                            format.extension()
                        )))
                        .label(label)
                        .disabled(d.pending || d.threshold.is_some())
                        .on_click(JanusApp::window_listener(cx, move |app, _, _, cx| {
                            export(format, app, id, target.clone(), owner.clone(), cx)
                        })),
                    );
                }
            }
            controls = controls.child(plain(task_status(r, en)));
        }
    }
    stack().gap(px(space::SM)).child(controls).child(body)
}
impl Queries {
    #[cfg(feature = "factory-engineering")]
    pub(in super::super) fn dashboard_owner(&self, lease: &Lease) -> Option<&Owner> {
        let owner = self.factory.owner.as_ref()?;
        (owner.session == lease.session
            && owner.binding == lease.binding
            && owner.route == lease.route
            && self.factory.input.is_some())
        .then_some(owner)
    }

    pub(in super::super) fn dashboard_task<'a>(
        &'a self,
        service: &'a janus_services::AppService,
    ) -> Option<(&'a Plan, &'a janus_services::FactoryTask)> {
        if !cfg!(feature = "factory-engineering") {
            return None;
        }
        let draft = &self.factory;
        let task = service.factory_task(draft.owner.as_ref()?)?;
        Some((&draft.input.as_ref()?.plan, task))
    }
}

pub(in super::super) fn task_status(task: &janus_services::FactoryTask, en: bool) -> &'static str {
    phase_label(task.phase(), task.recovery(), task.fault(), en)
}

pub(in super::super) fn phase_label(
    phase: Phase,
    recovery: Recovery,
    fault: Option<janus_services::factory_mpt::Fault>,
    en: bool,
) -> &'static str {
    let tr = |zh: &'static str, eng: &'static str| if en { eng } else { zh };
    match phase {
        Phase::Environment => tr("等待环境确认", "Awaiting environment confirmation"),
        Phase::Exit | Phase::Stop | Phase::Settling => tr("结束", "Cleanup"),
        Phase::Finished if recovery == Recovery::Unknown => {
            tr("设备恢复未确认", "Device recovery unconfirmed")
        }
        Phase::Finished if fault == Some(janus_services::factory_mpt::Fault::Cancelled) => "CANCEL",
        Phase::Finished if fault.is_some() => "FAIL",
        Phase::Finished => tr("完成", "Done"),
        _ => tr("运行中", "Running"),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn factory_counts_follow_language_and_quantity() {
        assert_eq!(count_text(1, true, false), "1 channel");
        assert_eq!(count_text(1, true, true), "1 register pair");
        assert_eq!(count_text(2, true, true), "2 register pairs");
        assert_eq!(count_text(32, true, false), "32 channels");
        assert_eq!(count_text(1, false, false), "1 通道");
        assert_eq!(count_text(2, false, true), "2 对寄存器");
    }
    #[test]
    fn factory_run_waits_for_csv_final_sync() {
        let mut csv = janus_services::ProtocolCsvStatus {
            active: true,
            ..Default::default()
        };
        assert!(!run_blocked(false, true, None, None));
        assert!(run_blocked(false, true, None, Some(&csv)), "recording");
        csv.active = false;
        assert!(run_blocked(false, true, None, Some(&csv)), "draining");
        csv.finished = true;
        assert!(!run_blocked(false, true, None, Some(&csv)));
        assert!(run_blocked(
            false,
            true,
            Some(Recovery::Unknown),
            Some(&csv)
        ));
        assert!(run_blocked(true, true, None, Some(&csv)));
        assert!(run_blocked(false, false, None, Some(&csv)));
    }
    #[test]
    fn factory_report_never_overwrites_or_leaves_partials() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("测项.json");
        publish_json(&p, b"{}").unwrap();
        assert!(publish_json(&p, b"changed").is_err());
        assert!(publish_json(&p.with_extension("csv"), b"{}").is_err());
        let csv = p.with_extension("CSV");
        let ext = ReportFormat::Csv.extension();
        assert!(publish_local(&p.with_file_name("wrong.json"), b"one", ext).is_err());
        publish_local(&csv, b"one", ext).unwrap();
        assert!(publish_local(&csv, b"two", ext).is_err());
        assert_eq!(std::fs::read(&csv).unwrap(), b"one");
        assert!(publish_json(Path::new("relative.json"), b"{}").is_err());
        assert_eq!(std::fs::read(p).unwrap(), b"{}");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }
    const YAML: &str = "project: station\nversion: '1'\nchip: gh3220\ncompute_mode: mcu\nglobal: {default_operator: lt, fail_action: stop}\ntests:\n  chip_init: {enabled: true, mode: 1}\n  chip_uid: {enabled: true, mode: 2}\n  base_noise: {enabled: true, mode: 4, channels: 4, global_threshold: {value: 80}}\n";
    // The product uses tabs. Render both real panels in one offscreen host
    // to catch accidental reads from the selected tab in either panel.
    #[cfg(all(
        feature = "factory-engineering",
        feature = "fixture-driver",
        debug_assertions
    ))]
    #[gpui_kit::test]
    fn two_factory_panels_keep_their_own_tasks(cx: &mut gpui_kit::TestAppContext) {
        use crate::pages::protocols::board_fields::Projection;
        use gpui_kit::{InteractiveElement, IntoElement, Render, size};
        use janus_services::{AppService, ServiceMode};
        use std::net::TcpListener;
        struct Pair(Entity<JanusApp>);
        impl Render for Pair {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                self.0.update(cx, |app, cx| {
                    let tabs = &app.protocol_panel.live.desk.tabs;
                    stack().children(tabs.iter().map(|tab| {
                        let protocol = tab.lease.binding.protocol.id;
                        render(app, tab, Tokens::LIGHT, cx)
                            .debug_selector(move || format!("factory-panel-{protocol}"))
                    }))
                })
            }
        }
        cx.update(|cx| gpui_kit::init(cx));
        let (host, visual) = cx.add_window_view(|window, cx| {
            Pair(cx.new(|cx| {
                JanusApp::new(
                    window,
                    cx,
                    AppService::with_mode(ServiceMode::Mock),
                    crate::pages::settings::Preferences::fixture(),
                )
            }))
        });
        let owner = visual.update(|_, cx| host.read(cx).0.clone());
        let dir = tempfile::tempdir().unwrap();
        let mut peers = Vec::new();
        let mut jobs = Vec::new();
        visual.update(|_, cx| {
            owner.update(cx, |app, cx| {
                app.service = AppService::new();
                app.goto(Route::Protocols);
                for (chip, protocol) in [(Chip::Gh3220, "gh-uprotocol"), (Chip::Gh3036, "gh-rpc")] {
                    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
                    let device = app
                        .service
                        .connect_tcp(listener.local_addr().unwrap())
                        .unwrap();
                    peers.push(listener.accept().unwrap().0);
                    let binding = app
                        .service
                        .bind_protocol(
                            app.service.stream_binding(device).unwrap(),
                            protocol,
                            1,
                            None,
                        )
                        .unwrap();
                    let lease = Lease::read(app, binding).unwrap();
                    let path = dir.path().join(format!("{protocol}.yaml"));
                    let plan = YAML.split("  base_noise:").next().unwrap();
                    let bytes = if chip == Chip::Gh3220 {
                        plan.to_owned()
                    } else {
                        plan.replace("gh3220", "gh3036").replace("mcu", "probe")
                    };
                    std::fs::write(&path, bytes).unwrap();
                    let input = load(&path, chip).ok().unwrap();
                    let job = if chip == Chip::Gh3220 {
                        app.service.start_factory_mcu(binding, &input.bytes)
                    } else {
                        app.service
                            .start_factory_rpc(binding, &input.bytes, &input.tables)
                    }
                    .unwrap();
                    let desk = &mut app.protocol_panel.live.desk;
                    desk.open(lease, None);
                    let id = desk.current().unwrap().id;
                    let draft = &mut desk.lookup(id).unwrap().queries.factory;
                    draft.input = Some(input);
                    draft.owner = Some(job.clone());
                    jobs.push((id, job));
                }
                cx.notify();
            })
        });
        visual.simulate_resize(size(px(1200.), px(900.)));
        for cancelled in [false, true] {
            visual.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            });
            let top = visual.debug_bounds("factory-panel-gh-uprotocol").unwrap();
            let bottom = visual.debug_bounds("factory-panel-gh-rpc").unwrap();
            assert!(top.size.height > px(0.) && bottom.size.height > px(0.));
            assert!(top.bottom() <= bottom.top() && bottom.bottom() <= px(900.));
            visual.update(|_, cx| {
                owner.update(cx, |app, cx| {
                    for (index, (id, job)) in jobs.iter().enumerate() {
                        app.protocol_panel.select_protocol(Some(*id));
                        let tab = app.protocol_panel.live.desk.current().unwrap();
                        let (plan, task) = tab.queries.dashboard_task(&app.service).unwrap();
                        assert_eq!(plan.project, "station");
                        assert_eq!(
                            plan.chip,
                            if index == 0 {
                                Chip::Gh3220
                            } else {
                                Chip::Gh3036
                            }
                        );
                        assert!(std::ptr::eq(task, app.service.factory_task(job).unwrap()));
                        assert_eq!(running(app, tab), !(cancelled && index == 0));
                    }
                    if !cancelled {
                        // A board card can read the non-selected owner, but a
                        // different run (even on the same stream) retires it.
                        let (id, job) = &jobs[0];
                        assert!(Projection::available(app, job.binding, true));
                        let mut card = Projection::capture(app, job.binding, true).unwrap();
                        assert!(!card.refresh(app));
                        let set_owner = |app: &mut JanusApp, owner| {
                            app.protocol_panel
                                .live
                                .desk
                                .lookup(*id)
                                .unwrap()
                                .queries
                                .factory
                                .owner = Some(owner);
                        };
                        set_owner(app, jobs[1].1.clone());
                        assert!(!Projection::available(app, job.binding, true));
                        assert!(Projection::capture(app, job.binding, true).is_none());
                        let mut other = job.clone();
                        other.run_id += 1;
                        set_owner(app, other);
                        assert!(!Projection::available(app, job.binding, true));
                        assert!(card.refresh(app));
                        set_owner(app, job.clone());
                        assert!(!card.refresh(app));
                        assert!(Projection::capture(app, job.binding, true).is_some());
                        // The RPC tab is selected. Cancelling the MPT owner must
                        // leave RPC active even when the project name is identical.
                        assert!(app.service.cancel_factory(&jobs[0].1));
                        app.service.pump();
                        cx.notify();
                    } else {
                        assert_eq!(
                            task_status(app.service.factory_task(&jobs[0].1).unwrap(), true),
                            "CANCEL"
                        );
                        for (_, job) in &jobs {
                            app.service.disconnect(job.binding.device_id).unwrap();
                        }
                    }
                })
            });
        }
    }

    #[test]
    fn factory_picker_mcu_ignores_invalid_register_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("factory_config_GH3220.yaml");
        std::fs::write(&path, YAML).unwrap();
        std::fs::write(dir.path().join("base_noise.ini"), "broken").unwrap();
        let input = load(&path, Chip::Gh3220).ok().unwrap();
        assert!(input.tables.is_empty());
        assert!(input.supports_run());
        assert_eq!(input.plan.steps.len(), 3);
        assert_eq!(input.bytes, YAML.as_bytes());
        assert!(matches!(load(&path, Chip::Gh3036), Err(Failure::Plan)));
    }
    #[test]
    fn factory_picker_3036_uses_config_even_beside_ini() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("factory_config_GH3036.yaml");
        std::fs::write(
            &path,
            YAML.replace("gh3220", "gh3036").replace("mcu", "probe"),
        )
        .unwrap();
        std::fs::write(dir.path().join("base_noise.ini"), "[Register_List]\n{1,2}").unwrap();
        assert!(matches!(load(&path, Chip::Gh3036), Err(Failure::Registers)));
        std::fs::write(
            dir.path().join("base_noise.config"),
            "[Register_List]\n{1,3}",
        )
        .unwrap();
        let input = load(&path, Chip::Gh3036).ok().unwrap();
        assert_eq!(input.tables[0].batches().next().unwrap(), &[(1, 3)]);
        assert!(input.supports_run());
        assert!(input.supports(Some(Item::BaseNoise)));
        assert!(!input.supports(Some(Item::ChipUid)));
        assert!(!input.supports(Some(Item::ChipInit)));
        std::fs::write(
            &path,
            YAML.replace("gh3220", "gh3036")
                .replace("mcu", "probe")
                .replace("channels: 4", "channels: 32"),
        )
        .unwrap();
        assert!(!load(&path, Chip::Gh3036).ok().unwrap().supports_run());
        for item in [Item::ChipInit, Item::ChipUid, Item::BaseNoise] {
            assert_ne!(name(item, true), name(item, false));
        }
    }
}
