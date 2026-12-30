//! Dashboard-only projections. Neither view can submit a command or publish a result.
use super::*;
use janus_services::dashboard::reference::{self as live, Limits, Pair, Snapshot, Status, Value};
use janus_services::factory::{Item, profile::Channel};
use janus_services::factory_mpt::{Fault, Phase, Recovery};
use std::{cell::RefCell, rc::Weak};

#[derive(Default)]
pub(super) struct State {
    token: Rc<()>,
    editor: Option<Editor>,
    // The protocol tab owns the only comparison cursor. Views freeze their own
    // snapshots and never keep the cursor alive after an explicit unbind.
    pair: Option<Rc<RefCell<Pair>>>,
    snapshot: Option<Snapshot>,
    invalid: Cell<bool>,
}

#[derive(Clone, PartialEq, Eq)]
struct Selection {
    source: live::Source,
    caption: Option<TargetCaption>,
    lease: Lease,
}

impl Selection {
    fn label(&self, language: Language) -> String {
        let title = self.caption.as_ref().map_or_else(
            || protocol_display_name(self.lease.binding.protocol, language).to_owned(),
            |caption| caption.render(language),
        );
        format!("{title} · {}", self.source.label())
    }
}

struct Editor {
    dut: Option<Selection>,
    reference: Option<Selection>,
    dut_unit: Entity<InputState>,
    reference_unit: Entity<InputState>,
    interval: Entity<InputState>,
    age: Entity<InputState>,
    limits: Option<Limits>,
}

impl Editor {
    fn new(window: &mut Window, cx: &mut Context<JanusApp>) -> Self {
        Self {
            dut: None,
            reference: None,
            dut_unit: cx.new(|cx| InputState::new(window, cx)),
            reference_unit: cx.new(|cx| InputState::new(window, cx)),
            interval: cx.new(|cx| InputState::new(window, cx)),
            age: cx.new(|cx| InputState::new(window, cx)),
            limits: None,
        }
    }

    fn start(&mut self, app: &janus_services::AppService, cx: &Context<JanusApp>) -> Option<Pair> {
        let limits = Limits {
            max_pair_ms: self.interval.read(cx).value().trim().parse().ok()?,
            max_age_ms: self.age.read(cx).value().trim().parse().ok()?,
            reference_capacity: 256,
        };
        let pair = Pair::start(
            app,
            self.dut.as_ref()?.source.clone(),
            self.reference.as_ref()?.source.clone(),
            &self.dut_unit.read(cx).value(),
            &self.reference_unit.read(cx).value(),
            limits,
        )
        .ok()?;
        self.limits = Some(limits);
        Some(pair)
    }
}

impl State {
    fn read_pair(&self, app: &janus_services::AppService) -> Option<Snapshot> {
        let next = self.pair.as_ref()?.borrow_mut().refresh(app).ok();
        self.invalid.set(next.is_none());
        next
    }

    pub(super) fn refresh(&mut self, app: &janus_services::AppService) -> bool {
        if self.pair.is_none() {
            return false;
        }
        let next = self.read_pair(app);
        if next.is_none() {
            self.pair = None;
            self.token = Rc::new(());
        }
        let changed = self.snapshot != next || self.invalid.get();
        self.snapshot = next;
        changed
    }
}

#[derive(Clone)]
enum Action {
    Open,
    Close,
    Bind,
    Clear,
}

fn button(tab: &Tab, label: &'static str, action: Action, cx: &Context<JanusApp>) -> Button {
    let id = tab.id;
    let lease = tab.lease.clone();
    let token = tab.board.reference.token.clone();
    regular_button(Button::new(format!("reference-{id}-{label}")))
        .label(label)
        .disabled(tab.board.paused || tab.board.pending.is_some())
        .on_click(JanusApp::window_listener(cx, move |app, _, window, cx| {
            if !lease.valid(app) {
                return;
            }
            let desk = &mut app.protocol_panel.live.desk;
            if desk.active != Some(id) {
                return;
            }
            let Some(tab) = desk.lookup(id).filter(|tab| tab.lease == lease) else {
                return;
            };
            let board = &mut tab.board;
            let state = &mut board.reference;
            if board.paused
                || board.pending.is_some()
                || board.feed.is_none()
                || !Rc::ptr_eq(&state.token, &token)
            {
                return;
            }
            state.token = Rc::new(());
            match action {
                Action::Open => state.editor = Some(Editor::new(window, cx)),
                Action::Close => *state = State::default(),
                Action::Bind => {
                    state.pair = state
                        .editor
                        .as_mut()
                        .and_then(|e| e.start(&app.service, cx))
                        .map(|pair| Rc::new(RefCell::new(pair)));
                    state.invalid.set(state.pair.is_none());
                    state.refresh(&app.service);
                }
                Action::Clear => {
                    if let Some(pair) = state.pair.as_mut() {
                        let _ = pair.borrow_mut().clear(&app.service);
                        state.refresh(&app.service);
                    }
                }
            }
            cx.notify()
        }))
}

fn selector(
    app: &JanusApp,
    tab: &Tab,
    label: &'static str,
    dut: bool,
    selected: Option<Selection>,
    cx: &mut Context<JanusApp>,
) -> Div {
    let id = tab.id;
    let lease = tab.lease.clone();
    let token = tab.board.reference.token.clone();
    let mut options = Vec::new();
    for other in &app.protocol_panel.live.desk.tabs {
        if (other.id == id) != dut
            || !other.lease.valid(app)
            || other.lease.session == lease.session && !dut
        {
            continue;
        }
        for source in live::sources(&app.service, other.lease.binding) {
            let selection = Selection {
                source,
                caption: other.caption.clone(),
                lease: other.lease.clone(),
            };
            let label = selection.label(app.language);
            options.push((selection, label));
        }
    }
    crate::pages::choice::select(
        format!("reference-source-{id}-{dut}"),
        label,
        label,
        selected,
        options,
        move |app, source, _, cx| {
            let desk = &mut app.protocol_panel.live.desk;
            if desk.active != Some(id) {
                return;
            }
            let Some(tab) = desk.lookup(id).filter(|t| t.lease == lease) else {
                return;
            };
            let state = &mut tab.board.reference;
            if !Rc::ptr_eq(&state.token, &token) || state.pair.is_some() {
                return;
            }
            if let Some(editor) = state.editor.as_mut() {
                if dut {
                    editor.dut = Some(source);
                } else {
                    editor.reference = Some(source);
                }
                state.invalid.set(false);
                cx.notify()
            }
        },
        cx,
    )
}

fn reading(value: Option<janus_services::factory::reference::Reading>) -> String {
    if let Some(reading) = value
        && let Value::Finite(value) = reading.value
    {
        return format!("{value} · {} ms", reading.at_ms);
    }
    "—".to_owned()
}

fn comparison(
    snapshot: &Snapshot,
    dut: &Selection,
    reference: &Selection,
    limits: Limits,
    language: Language,
    t: Tokens,
) -> Div {
    let tr = |zh, en| wf(language, zh, en);
    let info = format!(
        "{} · {} {} ms · {} {} ms · {}",
        tr("主机单调时间", "Monotonic host time"),
        tr("最大配对间隔", "Maximum pairing interval"),
        limits.max_pair_ms,
        tr("有效期", "Maximum age"),
        limits.max_age_ms,
        snapshot.unit
    );
    let values = row()
        .flex_wrap()
        .child(plain(format!(
            "{} · {} · {}",
            tr("设备值", "Device value"),
            dut.label(language),
            reading(snapshot.dut)
        )))
        .child(plain(format!(
            "{} · {} · {}",
            tr("参考值", "Reference value"),
            reference.label(language),
            reading(snapshot.reference)
        )))
        .child(match snapshot.delta {
            Some(delta) if snapshot.status == Status::Paired => {
                plain(format!("{} · {delta}", tr("差值", "Difference")))
            }
            _ => plain(tr("未匹配", "Unmatched")).text_color(rgb(t.warn)),
        });
    stack()
        .gap(px(space::SM))
        .child(hint(info, t))
        .child(values)
}

pub(super) fn render(app: &JanusApp, tab: &Tab, t: Tokens, cx: &mut Context<JanusApp>) -> Div {
    let state = &tab.board.reference;
    let tr = |zh, en| wf(app.language, zh, en);
    let heading = tr("参考对比", "Reference comparison");
    let Some(editor) = &state.editor else {
        return row().child(button(tab, heading, Action::Open, cx));
    };
    let mut controls = row().flex_wrap().child(plain(heading));
    let mut body = stack().gap(px(space::SM));
    let interval = tr("最大配对间隔", "Maximum pairing interval");
    let age = tr("有效期", "Maximum age");
    if let (Some(snapshot), Some(dut), Some(reference), Some(limits)) = (
        &state.snapshot,
        &editor.dut,
        &editor.reference,
        editor.limits,
    ) {
        controls = controls.child(button(tab, tr("清空", "Clear"), Action::Clear, cx));
        body = comparison(snapshot, dut, reference, limits, app.language, t);
    } else if editor.limits.is_none() {
        let mut fields = row().flex_wrap();
        for (label, dut, selected) in [
            (tr("设备字段", "Device field"), true, editor.dut.clone()),
            (
                tr("参考字段", "Reference field"),
                false,
                editor.reference.clone(),
            ),
        ] {
            fields = fields.child(
                div()
                    .w(px(FIELD_MAX_WIDTH))
                    .child(selector(app, tab, label, dut, selected, cx)),
            );
        }
        for (label, input) in [
            (tr("设备单位", "Device unit").to_owned(), &editor.dut_unit),
            (
                tr("参考单位", "Reference unit").to_owned(),
                &editor.reference_unit,
            ),
            (format!("{interval} · ms"), &editor.interval),
            (format!("{age} · ms"), &editor.age),
        ] {
            fields = fields.child(
                stack()
                    .w(px(FIELD_MIN_WIDTH))
                    .child(hint(label.clone(), t))
                    .child(regular_input(input).aria_label(label)),
            );
        }
        body = body.child(fields);
        controls = controls.child(button(tab, tr("绑定", "Bind"), Action::Bind, cx).disabled(
            tab.board.pending.is_some()
                || tab.board.paused
                || editor.dut.is_none()
                || editor.reference.is_none(),
        ));
    }
    if state.invalid.get() {
        let message = if editor.limits.is_none() {
            tr("配对参数无效", "Invalid pairing settings")
        } else {
            tr("来源失效", "Source unavailable")
        };
        body = body.child(plain(message).text_color(rgb(t.warn)));
    }
    controls = controls.child(button(tab, tr("取消绑定", "Unbind"), Action::Close, cx));
    panel(t).child(controls).child(body)
}

fn fault_label(fault: janus_services::factory_mpt::Fault, language: Language) -> &'static str {
    use janus_services::factory_mpt::Fault;
    let tr = |zh, en| wf(language, zh, en);
    match fault {
        Fault::Cancelled => "CANCEL",
        Fault::Disconnected => tr("已断开", "Disconnected"),
        Fault::Rejected => tr("设备拒绝", "Device rejected"),
        Fault::Transport => tr("通信异常", "Communication error"),
        Fault::InvalidReply => tr("响应无效", "Invalid response"),
        Fault::IdleTimeout | Fault::EnvironmentTimeout => tr("等待超时", "Timeout"),
        Fault::Unpublished => tr("结果未发布", "Result unavailable"),
        Fault::Initialization => tr("初始化失败", "Initialization failed"),
        Fault::EmptyUid => tr("标识为空", "Empty UID"),
        Fault::Threshold => tr("阈值", "Threshold"),
    }
}

pub(super) fn task(app: &JanusApp, tab: &Tab, t: Tokens) -> Option<Div> {
    let (_, task) = tab.queries.dashboard_task(&app.service)?;
    Some(TaskView::capture(task).render(panel(t), app.language, t))
}

#[derive(PartialEq)]
struct Progress {
    phase: Phase,
    recovery: Recovery,
    fault: Option<Fault>,
    completed: usize,
}

impl Progress {
    fn read(task: &janus_services::FactoryTask) -> Self {
        Self {
            phase: task.phase(),
            recovery: task.recovery(),
            fault: task.fault(),
            completed: task.rows().len(),
        }
    }
}

struct ResultRow {
    channels: Vec<Channel>,
    fault: Option<Fault>,
    elapsed_ms: u64,
}

struct TaskStep {
    item: Item,
    unit: String,
    result: Option<ResultRow>,
}

struct TaskView {
    progress: Progress,
    steps: Vec<TaskStep>,
}

impl TaskView {
    fn capture(task: &janus_services::FactoryTask) -> Self {
        let planned = match task {
            janus_services::FactoryTask::Rpc(run) => run.planned_steps(),
            janus_services::FactoryTask::Mpt(run) => &run.profile().steps,
        };
        let steps = planned
            .iter()
            .map(|step| TaskStep {
                item: step.item,
                unit: step.unit.clone(),
                result: task
                    .rows()
                    .iter()
                    .find(|r| r.item == step.item)
                    .map(|r| ResultRow {
                        channels: r.channels.clone(),
                        fault: r.fault,
                        elapsed_ms: r.elapsed_ms,
                    }),
            })
            .collect();
        Self {
            progress: Progress::read(task),
            steps,
        }
    }

    fn render(&self, root: Div, language: Language, t: Tokens) -> Div {
        use commands::factory_job::{name, phase_label, threshold_text};
        let tr = |zh, en| wf(language, zh, en);
        let en = language == Language::English;
        let p = &self.progress;
        let mut steps = row()
            .flex_wrap()
            .child(plain(tr("产测步骤", "Factory steps")))
            .child(plain(format!("{}/{}", p.completed, self.steps.len())))
            .child(plain(phase_label(p.phase, p.recovery, p.fault, en)));
        let mut matrix = stack().gap(px(space::SM));
        let mut events = row().flex_wrap().child(plain(tr("事件", "Events")));
        let mut has_events = false;
        let mut has_results = false;
        for step in &self.steps {
            let label = name(step.item, en);
            let Some(result) = &step.result else {
                steps = steps.child(hint(label, t));
                continue;
            };
            let status = if result.fault.is_some() {
                "FAIL"
            } else {
                "PASS"
            };
            steps = steps.child(plain(format!(
                "{label} · {status} · {} ms",
                result.elapsed_ms
            )));
            if let Some(fault) = result.fault {
                has_events = true;
                events = events.child(
                    plain(format!("{label} · {}", fault_label(fault, language)))
                        .text_color(rgb(t.warn)),
                );
            }
            if result.channels.is_empty() {
                continue;
            }
            has_results = true;
            let mut values = row().flex_wrap().child(plain(label));
            for channel in &result.channels {
                let value = channel
                    .value
                    .map_or_else(|| "—".to_owned(), |v| v.to_string());
                let text = format!(
                    "{} · {value} {} · {} · {}",
                    channel.index,
                    step.unit,
                    threshold_text(channel.threshold, en),
                    if channel.passed { "PASS" } else { "FAIL" }
                );
                values = values.child(if channel.passed {
                    hint(text, t)
                } else {
                    plain(text).text_color(rgb(t.warn))
                });
            }
            matrix = matrix.child(values);
        }
        if let Some(fault) = p.fault
            && !self
                .steps
                .iter()
                .any(|s| s.result.as_ref().is_some_and(|r| r.fault == Some(fault)))
        {
            has_events = true;
            events = events.child(plain(fault_label(fault, language)).text_color(rgb(t.warn)));
        }
        let mut body = root.child(steps);
        if has_events {
            body = body.child(events);
        }
        if has_results {
            body = body
                .child(plain(tr("结果矩阵", "Result matrix")))
                .child(matrix);
        }
        body
    }
}

// A projection pins the selected tab *and* the exact comparison or run.
// Removing a source retires the projection permanently, including its snapshot.
pub(crate) struct Projection {
    id: u64,
    lease: Lease,
    source: Option<Projected>,
}

struct ComparisonView {
    pair: Weak<RefCell<Pair>>,
    dut: Selection,
    reference: Selection,
    limits: Limits,
    snapshot: Snapshot,
}

enum Projected {
    Reference(Box<ComparisonView>),
    #[cfg(feature = "factory-engineering")]
    Task(janus_services::factory_mpt::Owner, TaskView),
}

impl Projection {
    /// A toolbar probe never advances cursors or copies a result matrix.
    pub(crate) fn available(app: &JanusApp, b: StreamBinding, task: bool) -> bool {
        Self::candidate(app, b, task).is_some()
    }

    fn candidate(app: &JanusApp, b: StreamBinding, task: bool) -> Option<&Tab> {
        if app.is_mock() || task && !cfg!(feature = "factory-engineering") {
            return None;
        }
        let lease = Lease::read(app, b)?;
        let mut tabs = app
            .protocol_panel
            .live
            .desk
            .tabs
            .iter()
            .filter(|t| t.lease == lease);
        let tab = tabs.next()?;
        if tabs.next().is_some() {
            return None;
        }
        if task {
            #[cfg(feature = "factory-engineering")]
            app.service
                .factory_task(tab.queries.dashboard_owner(&lease)?)?;
        } else {
            let state = &tab.board.reference;
            let editor = state.editor.as_ref()?;
            if state.invalid.get()
                || state.pair.is_none()
                || editor.limits.is_none()
                || editor.dut.as_ref()?.lease != lease
                || !editor.reference.as_ref()?.lease.valid(app)
            {
                return None;
            }
        }
        Some(tab)
    }

    pub(crate) fn capture(app: &JanusApp, b: StreamBinding, task: bool) -> Option<Self> {
        let tab = Self::candidate(app, b, task)?;
        let lease = tab.lease.clone();
        let source = if task {
            #[cfg(not(feature = "factory-engineering"))]
            return None;
            #[cfg(feature = "factory-engineering")]
            {
                let owner = tab.queries.dashboard_owner(&lease)?;
                let task = app.service.factory_task(owner)?;
                Projected::Task(owner.clone(), TaskView::capture(task))
            }
        } else {
            let state = &tab.board.reference;
            let editor = state.editor.as_ref()?;
            let pair = state.pair.as_ref()?;
            // Validate both live sources and age at capture, even if the
            // protocol page has not been visible for several seconds.
            let snapshot = state.read_pair(&app.service)?;
            Projected::Reference(Box::new(ComparisonView {
                pair: Rc::downgrade(pair),
                dut: editor.dut.clone()?,
                reference: editor.reference.clone()?,
                limits: editor.limits?,
                snapshot,
            }))
        };
        Some(Self {
            id: tab.id,
            lease,
            source: Some(source),
        })
    }

    pub(crate) fn refresh(&mut self, app: &mut JanusApp) -> bool {
        if self.source.is_none() {
            return false;
        }
        match self.refresh_live(app) {
            Some(changed) => changed,
            None => {
                self.source = None;
                true
            }
        }
    }

    fn refresh_live(&mut self, app: &JanusApp) -> Option<bool> {
        if app.is_mock() || !self.lease.valid(app) {
            return None;
        }
        let tab = app
            .protocol_panel
            .live
            .desk
            .tabs
            .iter()
            .find(|t| t.id == self.id && t.lease == self.lease)?;
        match self.source.as_mut()? {
            Projected::Reference(view) => {
                let pair = tab.board.reference.pair.as_ref()?;
                if !view.pair.ptr_eq(&Rc::downgrade(pair)) {
                    return None;
                }
                let next = tab.board.reference.read_pair(&app.service)?;
                let changed = view.snapshot != next;
                view.snapshot = next;
                Some(changed)
            }
            #[cfg(feature = "factory-engineering")]
            Projected::Task(owner, view) => {
                if tab.queries.dashboard_owner(&self.lease)? != owner {
                    return None;
                }
                let task = app.service.factory_task(owner)?;
                // Rows for one immutable run are append-only. Do not clone the
                // result matrix on every display tick.
                if view.progress == Progress::read(task) {
                    return Some(false);
                }
                *view = TaskView::capture(task);
                Some(true)
            }
        }
    }

    pub(crate) fn render(&self, lang: Language, t: Tokens) -> Div {
        match self.source.as_ref() {
            Some(Projected::Reference(view)) => comparison(
                &view.snapshot,
                &view.dut,
                &view.reference,
                view.limits,
                lang,
                t,
            ),
            #[cfg(feature = "factory-engineering")]
            Some(Projected::Task(_, view)) => view.render(stack().gap(px(space::SM)), lang, t),
            None => stack()
                .child(plain(wf(lang, "来源失效", "Source unavailable")).text_color(rgb(t.warn))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use janus_services::factory::reference::Reading;

    #[cfg(all(feature = "fixture-driver", debug_assertions))]
    #[gpui_kit::test]
    fn dashboard_reference_freezes_then_retires_without_following_a_new_pair(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use janus_services::{AppService, ServiceMode};
        use std::{
            io::Write,
            net::{TcpListener, TcpStream},
            time::{Duration, Instant},
        };

        fn send(
            service: &mut AppService,
            binding: StreamBinding,
            peer: &mut TcpStream,
            value: u32,
        ) {
            let before = service.protocol_summary(binding).unwrap().records;
            writeln!(peer, "x={value}").unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            while service.protocol_summary(binding).unwrap().records == before {
                service.pump();
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(2));
            }
        }

        struct Probe(Entity<JanusApp>);
        impl Render for Probe {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div()
            }
        }
        cx.update(|cx| gpui_kit::init(cx));
        let (probe, visual) = cx.add_window_view(|win, cx| {
            Probe(cx.new(|cx| {
                JanusApp::new(
                    win,
                    cx,
                    AppService::with_mode(ServiceMode::Mock),
                    crate::pages::settings::Preferences::fixture(),
                )
            }))
        });
        let owner = visual.update(|_, cx| probe.read(cx).0.clone());
        visual.update(|win, cx| {
            owner.update(cx, |app, cx| {
                app.service = AppService::new();
                let mut source = || {
                    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
                    let id = app
                        .service
                        .connect_tcp(listener.local_addr().unwrap())
                        .unwrap();
                    let (mut peer, _) = listener.accept().unwrap();
                    let binding = app
                        .service
                        .bind_protocol(
                            app.service.stream_binding(id).unwrap(),
                            "wave-text",
                            1,
                            None,
                        )
                        .unwrap();
                    send(&mut app.service, binding, &mut peer, 1);
                    let lease = Lease::read(app, binding).unwrap();
                    app.protocol_panel.live.desk.open(lease.clone(), None);
                    let selection = Selection {
                        source: live::sources(&app.service, binding).pop().unwrap(),
                        caption: None,
                        lease,
                    };
                    (selection, peer)
                };
                let (dut, mut left) = source();
                let (reference, mut right) = source();
                let a = dut.lease.binding;
                let b = reference.lease.binding;
                assert!(!Projection::available(app, a, false));
                assert!(!Projection::available(app, a, true));
                assert!(Projection::capture(app, a, false).is_none());
                assert!(Projection::capture(app, a, true).is_none());

                let mut editor = Editor::new(win, cx);
                editor.dut = Some(dut);
                editor.reference = Some(reference);
                for (input, value) in [
                    (&editor.dut_unit, "V"),
                    (&editor.reference_unit, "V"),
                    (&editor.interval, "10000"),
                    (&editor.age, "10000"),
                ] {
                    input.update(cx, |input, cx| input.set_value(value, win, cx));
                }
                let pair = editor.start(&app.service, cx).unwrap();
                let state = &mut app.protocol_panel.live.desk.tabs[0].board.reference;
                state.editor = Some(editor);
                state.pair = Some(Rc::new(RefCell::new(pair)));
                assert!(Projection::available(app, a, false));
                assert!(!Projection::available(app, b, false));
                let mut view = Projection::capture(app, a, false).unwrap();
                assert!(Projection::capture(app, b, false).is_none());
                std::thread::sleep(Duration::from_millis(3));
                send(&mut app.service, a, &mut left, 0);
                send(&mut app.service, b, &mut right, 2);
                assert!(view.refresh(app));
                let delta = |v: &Projection| match v.source.as_ref() {
                    Some(Projected::Reference(view)) => view.snapshot.delta,
                    _ => panic!("expected reference"),
                };
                assert_eq!(delta(&view), Some(-2.));
                send(&mut app.service, a, &mut left, 9);
                app.protocol_panel.live.desk.tabs[0]
                    .board
                    .reference
                    .refresh(&app.service);
                for lang in [
                    Language::SimplifiedChinese,
                    Language::English,
                    Language::SimplifiedChinese,
                ] {
                    let _ = view.render(lang, Tokens::LIGHT);
                    assert_eq!(delta(&view), Some(-2.));
                }
                assert!(view.refresh(app));
                assert_eq!(delta(&view), Some(7.));
                let state = &mut app.protocol_panel.live.desk.tabs[0].board.reference;
                let new = state
                    .editor
                    .as_mut()
                    .unwrap()
                    .start(&app.service, cx)
                    .unwrap();
                state.pair = Some(Rc::new(RefCell::new(new)));
                assert!(view.refresh(app));
                assert!(view.source.is_none());
                assert!(!view.refresh(app));
                let mut replacement = Projection::capture(app, a, false).unwrap();
                app.service.disconnect(b.device_id).unwrap();
                assert!(!Projection::available(app, a, false));
                assert!(replacement.refresh(app));
                assert!(replacement.source.is_none());
                assert!(Projection::capture(app, a, false).is_none());
                app.service.disconnect(a.device_id).unwrap();
            })
        });
    }

    #[test]
    fn reference_display_preserves_zero_and_missing_and_localizes_errors() {
        let mut reading_value = Reading {
            ordinal: 2,
            at_ms: 5,
            value: Value::Finite(0.),
        };
        assert_eq!(reading(Some(reading_value)), "0 · 5 ms");
        reading_value.value = Value::Missing;
        assert_eq!(reading(Some(reading_value)), "—");
        reading_value.value = Value::NonFinite;
        assert_eq!(reading(Some(reading_value)), "—");
        assert_eq!(
            fault_label(Fault::Rejected, Language::English),
            "Device rejected"
        );
        assert_eq!(
            fault_label(Fault::Rejected, Language::SimplifiedChinese),
            "设备拒绝"
        );
    }
}
