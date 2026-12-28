//! GH3220 synthetic fixture UI. No device, transport, or persistence handles.
use super::*;
use crate::ui::grid::{Columns, Grid};
use janus_services::{
    factory::{
        FailAction, Fault, Fixture, FixtureReading, Identity, Item, Measurement, Model,
        Observation, Outcome, Plan, Progress, Protocol, Rehearsal, Report, SCHEMA_VERSION, Step,
        StepResult, Threshold,
    },
    factory_files::{self, LoadError},
};
use std::{path::PathBuf, rc::Rc};
#[path = "factory_history.rs"]
mod history;
pub(super) use history::{available as history_available, view as history_view};

const STEP_LABEL_MIN: f32 = 136.;
const STEP_STATE_MIN: f32 = 200.;

#[derive(Clone, Copy)]
enum Input {
    Plan,
    Fixture,
}

impl Input {
    fn index(self) -> usize {
        match self {
            Self::Plan => 0,
            Self::Fixture => 1,
        }
    }

    fn label(self, en: bool) -> &'static str {
        match self {
            Self::Plan => word(en, "导入计划", "Plan JSON"),
            Self::Fixture => word(en, "导入夹具", "Fixture JSON"),
        }
    }
}

enum Loaded {
    Plan(Plan),
    Fixture(Fixture),
}

struct Active {
    clock: Instant,
    runner: Rehearsal,
}

#[derive(Default)]
pub(super) struct Workspace {
    generation: u64,
    pending: bool,
    plan: Option<Plan>,
    fixture: Option<Fixture>,
    names: [Option<String>; 2],
    errors: [Option<LoadError>; 2],
    active: Option<Active>,
    report: Option<Report>,
    history_picker: Option<Rc<()>>,
    history_archive: Option<history::State>,
}

impl Workspace {
    #[cfg(windows)]
    pub(super) fn busy_for_restart(&self) -> bool {
        self.pending || self.active.is_some() || self.history_picker.is_some()
    }
    pub(super) fn close(&mut self) {
        self.cancel();
        let generation = self.generation.wrapping_add(1);
        *self = Self {
            generation,
            ..Self::default()
        };
    }

    fn replace(&mut self, path: PathBuf, value: Loaded) {
        let name = path.file_name().map(|s| s.to_string_lossy().into_owned());
        match value {
            Loaded::Plan(value) => {
                self.plan = Some(value);
                self.names[0] = name;
                self.errors[0] = None;
            }
            Loaded::Fixture(value) => {
                self.fixture = Some(value);
                self.names[1] = name;
                self.errors[1] = None;
            }
        }
        self.report = None;
    }

    pub(super) fn use_bundled(&mut self) {
        if self.active.is_some() || self.pending {
            return;
        }
        let (plan, fixture) = bundled();
        self.plan = Some(plan);
        self.fixture = Some(fixture);
        self.names = std::array::from_fn(|_| None);
        self.report = None;
        self.errors = [None; 2];
    }

    fn paired(&self) -> bool {
        match (&self.plan, &self.fixture) {
            (Some(plan), Some(fixture)) => plan.expected == fixture.observed,
            _ => false,
        }
    }

    fn ready(&self) -> bool {
        !self.pending && self.active.is_none() && self.errors == [None; 2] && self.paired()
    }

    fn begin(&mut self) -> Option<u64> {
        if !self.ready() {
            return None;
        }
        let runner = Rehearsal::new(self.plan.clone()?, self.fixture.clone()?).ok()?;
        self.generation = self.generation.wrapping_add(1);
        self.report = None;
        self.active = Some(Active {
            runner,
            clock: Instant::now(),
        });
        Some(self.generation)
    }

    fn progress(&self) -> Option<Progress> {
        self.active.as_ref().map(|a| a.runner.progress())
    }

    fn finish(&mut self, next: Progress) {
        if matches!(next, Progress::Finished(_))
            && let Some(active) = self.active.take()
        {
            self.report = Some(active.runner.report().clone());
        }
    }

    fn tick(&mut self, generation: u64) -> bool {
        if generation != self.generation {
            return false;
        }
        let Some(active) = &mut self.active else {
            return false;
        };
        let next = active
            .runner
            .advance(active.clock.elapsed().as_millis() as u64);
        if let Ok(next) = next {
            self.finish(next);
        }
        self.active.is_some()
    }

    fn confirm(&mut self) {
        if let Some(active) = &mut self.active
            && let Ok(next) = active
                .runner
                .confirm_environment(active.clock.elapsed().as_millis() as u64)
        {
            self.finish(next);
        }
    }

    fn cancel(&mut self) {
        if let Some(active) = &mut self.active
            && let Ok(next) = active
                .runner
                .cancel(active.clock.elapsed().as_millis() as u64)
        {
            self.finish(next);
        }
    }

    fn report(&self) -> Option<&Report> {
        self.active
            .as_ref()
            .map(|a| a.runner.report())
            .or(self.report.as_ref())
    }

    pub(super) fn status(&self, en: bool) -> String {
        if let Some(outcome) = self.report().and_then(|r| r.outcome) {
            return outcome_label(outcome).into();
        }
        match self.progress() {
            Some(Progress::WaitingForEnvironment) => {
                word(en, "等待环境确认", "Awaiting environment confirmation").into()
            }
            Some(_) => word(en, "运行中", "Running").into(),
            None => word(en, "GH3220 离线产测", "GH3220 Offline Factory Test").into(),
        }
    }
}

#[cfg(all(windows, feature = "mcp-local-dev"))]
pub(super) fn mcp_synthetic_factory() -> Option<Rehearsal> {
    let (plan, fixture) = bundled();
    Rehearsal::new(plan, fixture).ok()
}

fn bundled() -> (Plan, Fixture) {
    let identity = Identity {
        model: Model::Gh3220,
        protocol: Protocol::GhUprotocol,
        firmware: "synthetic-1".into(),
    };
    use Item::*;
    let samples = [
        (ChipInit, vec![1], Threshold::Eq(1.)),
        (ChipUid, vec![371, 984], Threshold::Present),
        (BaseNoise, vec![8, 10], Threshold::Le(15.)),
        (PpgNoise, vec![14, 12], Threshold::Range([0., 20.])),
        (Lpctr, vec![63, 59], Threshold::Ge(50.)),
        (Lplctr, vec![62, 60], Threshold::Ge(50.)),
    ];
    let measurements = samples
        .iter()
        .map(|(item, raw, rule)| Measurement {
            item: *item,
            thresholds: vec![*rule; raw.len()],
            timeout_ms: 1000,
        })
        .collect();
    let readings = samples
        .into_iter()
        .map(|(item, raw, _)| FixtureReading {
            item,
            delay_ms: 120,
            observation: Observation::Values(raw),
        })
        .collect();
    (
        Plan {
            version: SCHEMA_VERSION,
            expected: identity.clone(),
            fail_action: FailAction::Stop,
            environment_timeout_ms: 120_000,
            measurements,
        },
        Fixture {
            version: SCHEMA_VERSION,
            synthetic: true,
            observed: identity,
            readings,
        },
    )
}

fn pick(app: &mut JanusApp, kind: Input, window: &Window, cx: &mut Context<JanusApp>) {
    if app.route != crate::Route::Tools || app.toolbox.active != Factory {
        return;
    }
    let page = &mut app.toolbox.factory;
    if page.active.is_some() || page.pending {
        return;
    }
    #[cfg(windows)]
    let picker = crate::pages::file_picker::pick(window, crate::pages::file_picker::Filter::Json);
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let picker = async {
        let path = rfd::AsyncFileDialog::new()
            .add_filter("JSON", &["json"])
            .pick_file()
            .await;
        Ok::<_, ()>(Ok::<_, ()>(path.map(|x| vec![x.path().to_path_buf()])))
    };
    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    let picker = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: None,
    });
    let origin = window.window_handle();
    // The chooser can outlive its window or tab. Commit only to the same page generation.
    page.pending = true;
    let generation = page.generation;
    cx.notify();
    cx.spawn(async move |this, cx| {
        let value = match picker.await {
            Ok(Ok(Some(paths))) => match paths.into_iter().next() {
                Some(path) => Some(
                    cx.background_spawn(async move {
                        let loaded = match kind {
                            Input::Plan => factory_files::plan(&path).map(Loaded::Plan),
                            Input::Fixture => factory_files::fixture(&path).map(Loaded::Fixture),
                        }?;
                        Ok((path, loaded))
                    })
                    .await,
                ),
                None => None,
            },
            Ok(Ok(None)) => None,
            _ => Some(Err(LoadError::ReadFailed)),
        };
        let _ = this.update(cx, |app, cx| {
            let page = &mut app.toolbox.factory;
            if !page.pending || page.generation != generation {
                return;
            }
            page.pending = false;
            match value {
                Some(Ok((path, data))) => page.replace(path, data),
                Some(Err(error)) => {
                    page.errors[kind.index()] = Some(error);
                    let en = app.language == janus_services::Language::English;
                    let detail = format!("{}: {}", kind.label(en), error_label(error, en));
                    super::operation_failure(
                        app,
                        origin,
                        ("产测导入失败", "Factory import failed"),
                        detail,
                        None,
                    );
                }
                None => {}
            }
            cx.notify();
        });
    })
    .detach();
}

fn start(app: &mut JanusApp, cx: &mut Context<JanusApp>) {
    if app.route != crate::Route::Tools || app.toolbox.active != Factory {
        return;
    }
    let Some(generation) = app.toolbox.factory.begin() else {
        return;
    };
    cx.notify();
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(80))
                .await;
            let keep = this.update(cx, |app, cx| {
                let page = &mut app.toolbox.factory;
                let prev = page.progress();
                let keep = page.tick(generation);
                if page.generation == generation && prev != page.progress() {
                    cx.notify();
                }
                keep
            });
            if !matches!(keep, Ok(true)) {
                break;
            }
        }
    })
    .detach();
}

fn word(en: bool, zh: &'static str, english: &'static str) -> &'static str {
    if en { english } else { zh }
}

fn step_label(step: Step, en: bool) -> &'static str {
    match step {
        Step::Prepare => word(en, "准备", "Prepare"),
        Step::Measure(Item::ChipInit) => word(en, "芯片初始化", "Chip Init"),
        Step::Measure(Item::ChipUid) => word(en, "芯片标识", "Chip UID"),
        Step::Measure(Item::BaseNoise) => word(en, "底噪", "Base Noise"),
        Step::Measure(Item::PpgNoise) => "PPG Noise",
        Step::Measure(Item::Lpctr) => "LPCTR",
        Step::Measure(Item::Lplctr) => "LPLCTR",
        Step::EnvironmentSwitch => word(en, "环境切换", "Environment Change"),
        Step::Cleanup => word(en, "结束", "Cleanup"),
    }
}

fn outcome_label(value: Outcome) -> &'static str {
    match value {
        Outcome::Pass => "PASS",
        Outcome::Fail => "FAIL",
        Outcome::Error => "ERROR",
        Outcome::Cancel => "CANCEL",
    }
}

fn result_label(value: &StepResult, en: bool) -> &'static str {
    match value {
        StepResult::Passed => "PASS",
        StepResult::Failed => "FAIL",
        StepResult::Cancelled => "CANCEL",
        StepResult::RehearsalCleanup => word(en, "完成", "Done"),
        StepResult::Error(Fault::Timeout) => word(en, "超时", "Timeout"),
        StepResult::Error(Fault::MissingReading) => word(en, "缺少读数", "Missing Reading"),
        StepResult::Error(Fault::WrongChannelCount) => {
            word(en, "通道数不匹配", "Channel Count Mismatch")
        }
        StepResult::Error(Fault::Disconnected) => word(en, "夹具断线", "Fixture Disconnected"),
    }
}

fn error_label(value: LoadError, en: bool) -> &'static str {
    match value {
        LoadError::UnsupportedFile => word(en, "请选择 JSON 文件", "Choose a JSON file"),
        LoadError::InvalidInput => word(en, "无效的产测输入", "Invalid factory input"),
        LoadError::TooLarge => word(en, "文件超过 128 KiB", "File exceeds 128 KiB"),
        LoadError::ReadFailed => word(en, "无法读取文件", "Unable to read file"),
    }
}

pub(super) fn view(
    page: &Workspace,
    area: f32,
    t: Tokens,
    en: bool,
    cx: &mut Context<JanusApp>,
) -> Div {
    let blocked = page.pending || page.active.is_some();
    let waiting = page.progress() == Some(Progress::WaitingForEnvironment);
    let choose = |key, label, which| {
        regular_button(Button::new(key))
            .label(label)
            .neutral_outline()
            .disabled(blocked)
            .on_click(JanusApp::window_listener(cx, move |app, _, window, cx| {
                pick(app, which, window, cx)
            }))
    };
    let actions = div()
        .flex()
        .w_full()
        .items_center()
        .flex_wrap()
        .gap(px(space::SM))
        .child(choose(
            "factory-plan",
            word(en, "导入计划", "Plan JSON"),
            Input::Plan,
        ))
        .child(choose(
            "factory-fixture",
            word(en, "导入夹具", "Fixture JSON"),
            Input::Fixture,
        ))
        .child(
            regular_button(Button::new("factory-bundled"))
                .label(word(en, "内置合成夹具", "Built-in Synthetic Fixture"))
                .neutral_outline()
                .disabled(blocked)
                .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                    if app.route == crate::Route::Tools && app.toolbox.active == Factory {
                        app.toolbox.factory.use_bundled();
                        cx.notify();
                    }
                })),
        )
        .child(div().flex_grow(1.))
        .when(waiting, |row| {
            row.child(
                regular_button(Button::new("factory-confirm"))
                    .label(word(en, "确认环境切换", "Confirm Environment Change"))
                    .primary()
                    .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                        if app.route == crate::Route::Tools && app.toolbox.active == Factory {
                            app.toolbox.factory.confirm();
                            cx.notify();
                        }
                    })),
            )
        })
        .child(if page.active.is_some() {
            regular_button(Button::new("factory-cancel"))
                .label(word(en, "取消", "Cancel"))
                .neutral_outline()
                .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                    if app.route == crate::Route::Tools && app.toolbox.active == Factory {
                        app.toolbox.factory.cancel();
                        cx.notify();
                    }
                }))
        } else {
            regular_button(Button::new("factory-run"))
                .label(word(en, "运行", "Run"))
                .primary()
                .disabled(!page.ready())
                .on_click(JanusApp::window_listener(cx, |app, _, _, cx| {
                    start(app, cx)
                }))
        });

    let notices = [Input::Plan, Input::Fixture]
        .into_iter()
        .filter_map(|kind| {
            page.errors[kind.index()]
                .map(|_| format!("{}: {}", kind.label(en), word(en, "无效", "Invalid")))
        });
    let mismatch = page.plan.is_some() && page.fixture.is_some() && !page.paired();
    let setup = div()
        .flex()
        .flex_col()
        .gap(px(space::SM))
        .child(actions)
        .children(
            page.names
                .iter()
                .flatten()
                .map(|name| div().truncate().child(name.clone())),
        )
        .children(notices.map(|text| div().text_color(rgb(t.danger)).child(text)))
        .when(mismatch, |panel| {
            panel.child(div().text_color(rgb(t.danger)).child(word(
                en,
                "计划与夹具不匹配",
                "Plan and fixture do not match",
            )))
        });
    let mut body = div().flex().flex_col().gap(px(space::MD)).child(card(
        &t,
        Some(word(en, "合成演练", "Synthetic Rehearsal").into()),
        setup.into_any_element(),
    ));

    if let Some(plan) = &page.plan {
        let grid = Grid::new(area - 2. * space::MD, Columns::Twelve);
        let step_width = grid.span(3);
        let status_width = grid.span(4);
        let wide = step_width >= STEP_LABEL_MIN && status_width >= STEP_STATE_MIN;
        let mut rows = div().flex().flex_col().gap(px(space::SM));
        for (index, step) in plan.preview_steps().into_iter().enumerate() {
            let completed = page
                .report()
                .and_then(|r| r.steps.iter().find(|r| r.step == step));
            let mut label = div().min_w_0().child(step_label(step, en));
            let mut result = div().min_w_0();
            let mut raw = div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_wrap()
                .gap(px(space::SM));
            if let Some(entry) = completed {
                let color = match entry.result {
                    StepResult::Passed => t.ok,
                    StepResult::Failed | StepResult::Error(_) => t.danger,
                    _ => t.ink,
                };
                result = result
                    .text_color(rgb(color))
                    .child(result_label(&entry.result, en));
                for (i, value) in entry.raw.iter().enumerate() {
                    let ink = match entry.channels_passed.get(i) {
                        Some(true) => t.ok,
                        Some(false) => t.danger,
                        None => t.ink,
                    };
                    raw = raw.child(
                        div()
                            .text_color(rgb(ink))
                            .child(format!("{}: {value}", i + 1)),
                    );
                }
            } else if page.progress().is_some_and(|progress| match progress {
                Progress::Running(active) => active == step,
                Progress::WaitingForReading(item) => step == Step::Measure(item),
                Progress::WaitingForEnvironment => step == Step::EnvironmentSwitch,
                Progress::Finished(_) => false,
            }) {
                result = result.text_color(rgb(t.accent)).child(if waiting {
                    word(en, "等待环境确认", "Awaiting environment confirmation")
                } else {
                    word(en, "运行中", "Running")
                });
            }
            if wide {
                label = label.w(px(step_width)).flex_shrink_0();
                result = result.w(px(status_width)).flex_shrink_0();
            }
            rows = rows.child(
                div()
                    .id(("factory-step", index))
                    .border_b_1()
                    .border_color(rgb(t.line))
                    .py(px(space::XS))
                    .min_h(px(control::FORM))
                    .flex()
                    .gap(px(space::SM))
                    .when(wide, |row| row.items_center())
                    .when(!wide, |row| row.flex_col())
                    .child(label)
                    .child(result)
                    .child(raw),
            );
        }
        body = body.child(card(&t, None, rows.into_any_element()));
    }
    body
}

#[cfg(test)]
mod tests {
    use super::{Workspace, bundled};
    use janus_services::factory::{Item, Outcome, Progress, Step, StepResult};

    #[test]
    fn synthetic_factory_preview_runs_each_step_and_requires_environment_confirmation() {
        let mut page = Workspace::default();
        assert!(page.begin().is_none());
        page.use_bundled();
        for reading in &mut page.fixture.as_mut().unwrap().readings {
            reading.delay_ms = 0;
        }
        let expected = page.plan.as_ref().unwrap().preview_steps();
        let generation = page.begin().unwrap();
        assert!(page.begin().is_none());
        assert!(!page.tick(generation.wrapping_sub(1)));
        for _ in 0..7 {
            assert!(page.tick(generation));
        }
        assert_eq!(page.progress(), Some(Progress::WaitingForEnvironment));
        assert!(page.tick(generation));
        assert_eq!(page.progress(), Some(Progress::WaitingForEnvironment));
        assert!(
            !page
                .report()
                .unwrap()
                .steps
                .iter()
                .any(|r| r.step == Step::Measure(Item::Lplctr))
        );
        page.confirm();
        assert!(!page.tick(generation));
        let report = page.report().unwrap();
        assert!(report.synthetic);
        assert_eq!(report.outcome, Some(Outcome::Pass));
        assert_eq!(
            report.steps.iter().map(|r| r.step).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(report.steps[2].raw, [371, 984]);
    }

    #[test]
    fn invalid_replacement_cannot_run_the_previous_valid_pair() {
        let mut page = Workspace::default();
        page.use_bundled();
        use super::{Input, Loaded};
        use janus_services::factory_files::LoadError;
        page.errors[Input::Fixture.index()] = Some(LoadError::InvalidInput);
        assert!(
            page.paired(),
            "preserve the previous valid values for repair"
        );
        assert!(!page.ready());
        assert!(page.begin().is_none());

        let (plan, fixture) = bundled();
        page.replace("repaired-plan.json".into(), Loaded::Plan(plan));
        assert!(
            page.begin().is_none(),
            "another file cannot clear the fixture issue"
        );
        page.replace("repaired-fixture.json".into(), Loaded::Fixture(fixture));
        assert!(page.ready());

        page.errors[Input::Plan.index()] = Some(LoadError::InvalidInput);
        assert!(page.begin().is_none());
        page.use_bundled();
        assert!(page.begin().is_some());
    }

    #[test]
    fn wrong_identity_cancel_and_closed_generation_cannot_start_or_restart_a_run() {
        let (plan, mut fixture) = bundled();
        fixture.observed.firmware = "wrong-fixture".into();
        let mut page = Workspace {
            plan: Some(plan),
            fixture: Some(fixture),
            ..Workspace::default()
        };
        assert!(!page.paired());
        assert!(page.begin().is_none());
        page.use_bundled();
        let old = page.begin().unwrap();
        page.cancel();
        assert!(!page.tick(old));
        assert_eq!(page.report().unwrap().outcome, Some(Outcome::Cancel));
        assert!(
            page.report()
                .unwrap()
                .steps
                .iter()
                .any(|r| r.result == StepResult::Cancelled)
        );
        page.close();
        assert!(!page.tick(old));
        assert!(page.report().is_none());
        assert!(page.begin().is_none());
    }
}
