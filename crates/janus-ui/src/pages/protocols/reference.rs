//! Dashboard-only projections. Neither view can submit a command or publish a result.
use super::*;
use janus_services::dashboard::reference::{self as live, Limits, Pair, Snapshot, Status, Value};

#[derive(Default)]
pub(super) struct State {
    token: Rc<()>,
    editor: Option<Editor>,
    pair: Option<Box<Pair>>,
    snapshot: Option<Snapshot>,
    invalid: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct Selection {
    source: live::Source,
    caption: Option<TargetCaption>,
    binding: StreamBinding,
}

impl Selection {
    fn label(&self, language: Language) -> String {
        let title = self.caption.as_ref().map_or_else(
            || protocol_display_name(self.binding.protocol, language).to_owned(),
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
    pub(super) fn refresh(&mut self, app: &janus_services::AppService) -> bool {
        let Some(pair) = self.pair.as_mut() else {
            return false;
        };
        let next = pair.refresh(app).ok();
        if next.is_none() {
            self.pair = None;
            self.invalid = true;
            self.token = Rc::new(());
        }
        let changed = self.snapshot != next || self.invalid;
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
                        .map(Box::new);
                    state.invalid = state.pair.is_none();
                    state.refresh(&app.service);
                }
                Action::Clear => {
                    if let Some(pair) = state.pair.as_mut() {
                        let _ = pair.clear(&app.service);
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
                binding: other.lease.binding,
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
                state.invalid = false;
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
    if let Some(snapshot) = state.snapshot.as_ref() {
        controls = controls.child(button(tab, tr("清空", "Clear"), Action::Clear, cx));
        let limits = editor.limits.unwrap();
        let source = |key: &Option<Selection>| {
            key.as_ref()
                .map_or(String::new(), |s| s.label(app.language))
        };
        body = body.child(hint(
            format!(
                "{} · {interval} {} ms · {age} {} ms · {}",
                tr("主机单调时间", "Monotonic host time"),
                limits.max_pair_ms,
                limits.max_age_ms,
                snapshot.unit
            ),
            t,
        ));
        let mut values = row()
            .flex_wrap()
            .child(plain(format!(
                "{} · {} · {}",
                tr("设备值", "Device value"),
                source(&editor.dut),
                reading(snapshot.dut)
            )))
            .child(plain(format!(
                "{} · {} · {}",
                tr("参考值", "Reference value"),
                source(&editor.reference),
                reading(snapshot.reference)
            )));
        values = values.child(match snapshot.delta {
            Some(delta) if snapshot.status == Status::Paired => {
                plain(format!("{} · {delta}", tr("差值", "Difference")))
            }
            _ => plain(tr("未匹配", "Unmatched")).text_color(rgb(t.warn)),
        });
        body = body.child(values);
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
    if state.invalid {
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
    use commands::factory_job::{name, task_status, threshold_text};
    let (plan, task) = tab.queries.dashboard_task(&app.service)?;
    let planned = match task {
        janus_services::FactoryTask::Rpc(run) => run.planned_steps(),
        janus_services::FactoryTask::Mpt(_) => &plan.steps,
    };
    let tr = |zh, en| wf(app.language, zh, en);
    let en = app.language == Language::English;
    let mut steps = row()
        .flex_wrap()
        .child(plain(tr("产测步骤", "Factory steps")))
        .child(plain(format!("{}/{}", task.rows().len(), planned.len())))
        .child(plain(task_status(task, en)));
    let mut matrix = stack().gap(px(space::SM));
    let mut events = row().flex_wrap().child(plain(tr("事件", "Events")));
    let mut has_events = false;
    for step in planned {
        let label = name(step.item, en);
        let result = task.rows().iter().find(|r| r.item == step.item);
        let Some(result) = result else {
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
                plain(format!("{label} · {}", fault_label(fault, app.language)))
                    .text_color(rgb(t.warn)),
            );
        }
        if result.channels.is_empty() {
            continue;
        }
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
    if let Some(fault) = task.fault()
        && !task.rows().iter().any(|r| r.fault == Some(fault))
    {
        has_events = true;
        events = events.child(plain(fault_label(fault, app.language)).text_color(rgb(t.warn)));
    }
    let mut body = panel(t).child(steps);
    if has_events {
        body = body.child(events);
    }
    if task.rows().iter().any(|r| !r.channels.is_empty()) {
        body = body
            .child(plain(tr("结果矩阵", "Result matrix")))
            .child(matrix);
    }
    Some(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use janus_services::factory::reference::Reading;
    use janus_services::factory_mpt::Fault;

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
