//! Explicitly isolated fixture editor and live protocol workspace.
use crate::ui::NeutralOutline as _;
use crate::ui::{
    design::{control, space},
    regular_button, regular_input,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AppContext as _, Context, Div, Entity, ParentElement, Styled, Window,
    base::{Disableable, input::InputState},
    component::button::{Button, ButtonVariants},
    div, px, rgb,
};
use janus_services::{AppFacade, DecodeEvent, Language, MockFacade, decode_hex};

use crate::{
    JanusApp,
    components::app_icon::{Icon, IconId},
    ui::{Tokens, page_header},
};

mod csv_preference;
mod parity;
use parity::View;
mod live;
pub(crate) use live::publish_local;
pub(crate) use live::{board_fields, local_path};
pub(crate) mod modbus;
pub(crate) use live::{
    TargetCaption, applied_protocol_name, live_library, protocol_display_name, protocol_sidebar,
    target_captions, waveform_action,
};

const MAX_PREVIEW_TEXT: usize = 4096;
const MAX_EVENTS: usize = 16;
use gpui_kit::base::input::InputEvent;
use janus_services::{
    LiveSource,
    protocol_mock::{ActionError, CommandState, Field, Preview, Scope, TARGETS},
};

/// A window-local draft. Only offline previews delegate to the mock façade.
/// The model deliberately has no reference to a transport or a real session.
pub struct ProtocolPanel {
    csv_preference: csv_preference::Preference,
    live: live::Editor,
    modbus: modbus::Editor,
    scope: Scope,
    receive: Entity<InputState>,
    command: Entity<InputState>,
    hex: bool,
    allow_command: bool,
    events: Vec<String>,
    field: Field,
    staged: Option<Preview>,
    command_bytes: Option<String>,
    feedback: Option<String>,
    view: View,
    pub(crate) from_plot: bool,
}

impl ProtocolPanel {
    pub fn new(window: &mut Window, cx: &mut Context<JanusApp>) -> Self {
        let receive = cx.new(|cx| InputState::new(window, cx).default_value(r"temp=23.5\n"));
        let command = cx.new(|cx| InputState::new(window, cx).default_value("STATUS?"));
        cx.subscribe_in(&receive, window, |app, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                app.protocol_panel.events.clear();
                cx.notify();
            }
        })
        .detach();
        cx.subscribe_in(&command, window, |app, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                app.protocol_panel.reset_command();
                cx.notify();
            }
        })
        .detach();
        Self {
            csv_preference: Default::default(),
            field: Field::default(),
            staged: None,
            live: live::Editor::new(window, cx),
            modbus: modbus::Editor::new(window, cx),
            scope: Scope::default(),
            receive,
            command,
            hex: false,
            allow_command: false,
            events: Vec::new(),
            command_bytes: None,
            feedback: None,
            view: View::Library,
            from_plot: false,
        }
    }

    fn select(&mut self, ix: usize) {
        self.scope.select(ix);
        self.allow_command = self.scope.current().is_some_and(|b| b.request_reply);
        self.field = self.scope.current().map(|b| b.field).unwrap_or_default();
        self.staged = None;
        self.feedback = None;
        self.events.clear();
        self.command_bytes = None;
    }

    pub(crate) fn plot_sources(&self) -> Vec<LiveSource> {
        self.scope.plot_sources()
    }
    pub(crate) fn select_target(&mut self, endpoint: &str, route: &str) -> bool {
        let Some(ix) = TARGETS
            .iter()
            .position(|t| t.id == endpoint && t.rx == route)
        else {
            return false;
        };
        self.select(ix);
        self.view = View::Binding;
        true
    }
    pub(crate) fn inspect_from_plot(&mut self, target: usize) -> bool {
        if target >= TARGETS.len() {
            return false;
        }
        if self.scope.index() != target {
            self.select(target);
        }
        self.view = View::Binding;
        self.from_plot = true;
        true
    }
    fn reset_command(&mut self) {
        self.staged = None;
        self.command_bytes = None;
    }
    fn change_binding(&mut self, ix: usize, expected: u64, operation: Edit, lang: Language) {
        let result = if self.scope.index() != ix {
            Err(ActionError::StaleBinding)
        } else {
            match operation {
                Edit::Apply => self.scope.apply(expected, self.allow_command, self.field),
                Edit::Rollback => self.scope.rollback(expected),
                Edit::Clear => self.scope.clear(expected),
            }
        };
        if result.is_ok() {
            self.select(ix);
        }
        self.feedback = Some(match (operation, result) {
            (Edit::Clear, Ok(v)) => format!(
                "{} · r{v}",
                wf(lang, "已解绑，旧图冻结", "Unbound; previous plot frozen")
            ),
            (Edit::Rollback, Ok(v)) => format!(
                "{} · r{v}",
                wf(lang, "已回退为新修订", "Rolled back as a new revision")
            ),
            (_, r) => action_message(r, lang),
        });
    }
    pub(crate) fn smoke_target(&self) -> usize {
        self.scope.index()
    }
    pub(crate) fn smoke_protocol(&mut self) -> bool {
        // A hidden smoke window exercises the same state transitions as button callbacks.
        if !self.select_target("mqtt", "lab/a/data") {
            return false;
        }
        self.field = Field::Temperature;
        self.change_binding(3, self.scope.version(), Edit::Apply, Language::English);
        let first = self.plot_sources();
        self.field = Field::Voltage;
        self.change_binding(3, self.scope.version(), Edit::Apply, Language::English);
        self.change_binding(3, self.scope.version(), Edit::Rollback, Language::English);
        self.hex = false;
        self.preview("temp=bad\\ntemp=21\\n");
        self.events.len() >= 2
            && first != self.plot_sources()
            && self
                .plot_sources()
                .iter()
                .any(|s| s.route == "lab/a/data" && s.channel == "temp")
    }
    fn preview(&mut self, input: &str) {
        self.events.clear();
        if input.len() > MAX_PREVIEW_TEXT {
            self.events
                .push(format!("Limit / 上限: {MAX_PREVIEW_TEXT} bytes"));
            return;
        }
        let parsed = if self.hex {
            decode_hex(input).map_err(|err| err.to_string())
        } else {
            Ok(expand_input(input))
        };
        match parsed {
            Ok(bytes) => {
                if bytes.is_empty() {
                    self.events.push("No input / 未输入数据".into());
                    return;
                }
                let report = MockFacade::default().preview_text(&bytes);
                let bad = report
                    .iter()
                    .filter(|e| matches!(e, DecodeEvent::Diagnostic(_)))
                    .count();
                self.events.push(format!(
                    "{} B   ·   {} events   ·   {} errors",
                    bytes.len(),
                    report.len(),
                    bad
                ));
                if bad > 0 {
                    let evidence = bytes
                        .iter()
                        .take(32)
                        .map(|v| format!("{v:02X}"))
                        .collect::<Vec<_>>()
                        .join(" ");
                    self.events
                        .push(format!("RX [0..{}]   {evidence}", bytes.len().min(32)));
                }
                let omitted = report.len().saturating_sub(MAX_EVENTS);
                for event in report.into_iter().take(MAX_EVENTS) {
                    let label = match event {
                        DecodeEvent::Sample { channel, value } => format!("{channel} = {value}"),
                        DecodeEvent::Text(line) => format!("Text / 文本: {line}"),
                        DecodeEvent::Diagnostic(e) => format!("Diagnostic / 诊断: {e}"),
                    };
                    self.events.push(if label.chars().count() > 100 {
                        format!("{}…", label.chars().take(100).collect::<String>())
                    } else {
                        label
                    });
                }
                if omitted > 0 {
                    self.events.push(format!("{omitted} more / 条未显示"));
                }
            }
            Err(err) => self.events.push(err),
        }
    }

    fn preview_command(&mut self, input: &str) {
        self.staged = self.scope.preview(input).ok();
        self.command_bytes = Some(match input.len() {
            n if n > MAX_PREVIEW_TEXT => format!("Limit / 上限: {MAX_PREVIEW_TEXT} bytes"),
            _ => match MockFacade::default().preview_command(input) {
                Ok(bytes) => {
                    let shown: Vec<_> = bytes.iter().take(96).map(|b| format!("{b:02X}")).collect();
                    if bytes.len() <= 96 {
                        shown.join(" ")
                    } else {
                        format!("{} … ({} bytes)", shown.join(" "), bytes.len())
                    }
                }
                Err(err) => err.to_string(),
            },
        });
    }
}

/// Expand the visible text-entry escapes without deleting literal backslashes.
fn expand_input(input: &str) -> Vec<u8> {
    let mut result = Vec::with_capacity(input.len());
    let mut items = input.bytes().peekable();
    while let Some(byte) = items.next() {
        if byte == b'\\' {
            match items.peek() {
                Some(b'n') => {
                    items.next();
                    result.push(b'\n');
                }
                Some(b'r') => {
                    items.next();
                    result.push(b'\r');
                }
                Some(b'\\') => {
                    items.next();
                    result.push(b'\\');
                }
                _ => result.push(byte),
            }
        } else {
            result.push(byte);
        }
    }
    result
}

fn wf(language: Language, zh: &'static str, en: &'static str) -> &'static str {
    if language == Language::English {
        en
    } else {
        zh
    }
}

#[derive(Clone, Copy)]
enum Edit {
    Apply,
    Rollback,
    Clear,
}

fn action_message(result: Result<u64, ActionError>, lang: Language) -> String {
    match result {
        Ok(rev) => format!(
            "{} · r{rev}",
            wf(lang, "已绑定 Mock 路由", "Mock route bound")
        ),
        Err(ActionError::Busy) => wf(
            lang,
            "本路由已有命令待答，请先完成或模拟超时。",
            "Resolve the pending command first.",
        )
        .into(),
        Err(ActionError::UnknownResult) => wf(
            lang,
            "上次结果未知，请重新应用绑定后再试。",
            "Reapply binding after an unknown result.",
        )
        .into(),
        Err(ActionError::NoHistory) => {
            wf(lang, "没有可回退的版本。", "No previous revision.").into()
        }
        Err(ActionError::Unbound) => {
            wf(lang, "请先绑定接收和发送路由。", "Bind RX and TX first.").into()
        }
        Err(ActionError::InvalidCommand) => wf(
            lang,
            "命令须为 STATUS? 或 RATE=1 至 RATE=1000。",
            "Use STATUS? or RATE=1..1000.",
        )
        .into(),
        Err(ActionError::StaleBinding) => wf(
            lang,
            "配置已变化，请重选端点后重试。",
            "Binding changed; reselect the endpoint.",
        )
        .into(),
        Err(ActionError::ReadOnlyRoute) => wf(
            lang,
            "该路由只读，不能配置发送。",
            "This route is read-only.",
        )
        .into(),
        Err(ActionError::RevisionExhausted) => {
            wf(lang, "修订号已耗尽。", "Revision limit reached.").into()
        }
    }
}

fn plain(value: impl Into<gpui_kit::SharedString>) -> Div {
    let value: gpui_kit::SharedString = value.into();
    div().text_sm().child(value)
}

pub fn render(
    panel: &ProtocolPanel,
    tokens: Tokens,
    language: Language,
    cx: &mut Context<JanusApp>,
) -> Div {
    let w = |zh, en| wf(language, zh, en);
    match panel.view {
        View::Library => return parity::library(panel, tokens, language, cx),
        View::Binding => {}
        other => return parity::example(panel, other, tokens, language, cx),
    }
    let selected = panel.scope.index();
    let target = TARGETS[selected];
    let expect = panel.scope.version();
    let target_choice = super::choice::choice(
        "protocol-target",
        w("目标设备", "Target"),
        Some(selected),
        TARGETS
            .iter()
            .enumerate()
            .map(|(i, t)| (i, t.label.to_owned()))
            .collect(),
        |app, i| app.protocol_panel.select(i),
        cx,
    );
    let fields = super::choice::choice(
        "protocol-field",
        w("绘图字段", "Plot field"),
        Some(panel.field),
        Field::ALL
            .into_iter()
            .map(|f| (f, format!("{} · {}", f.label(), f.unit())))
            .collect(),
        move |app, field| {
            let p = &mut app.protocol_panel;
            if p.scope.index() == selected && p.scope.version() == expect {
                p.field = field;
                p.reset_command();
                p.feedback = None;
            }
        },
        cx,
    );
    let active = panel
        .scope
        .current()
        .map(|b| {
            format!(
                "r{} · {} ({}) · {}",
                b.revision,
                b.field.label(),
                b.field.unit(),
                if b.request_reply { "RX + TX" } else { "RX" }
            )
        })
        .unwrap_or_else(|| w("未绑定", "Unbound").into());
    let old = panel
        .scope
        .previous()
        .map(|b| format!("r{} / {}", b.revision, b.field.label()))
        .unwrap_or_else(|| "—".into());
    let waiting = matches!(panel.scope.state(), CommandState::Waiting { .. });
    let mut binding = div()
        .flex()
        .flex_col()
        .gap(px(space::SM))
        .child(target_choice)
        .child(plain(format!(
            "RX  {}   ·   TX  {}",
            target.rx,
            target.tx.unwrap_or(w("只读", "Read-only"))
        )))
        .child(plain(format!(
            "{}  {active}     {}  {old}",
            w("生效", "Active"),
            w("上一版", "Previous")
        )))
        .child(plain(w(
            "选择绘图字段 · 未发布的修改不影响现有图源",
            "Select a field for plotting · drafts do not affect active sources",
        )))
        .child(fields);
    let mut actions = div().flex().flex_wrap().gap(px(space::SM)).child(
        regular_button(Button::new("protocol-rxtx"))
            .disabled(target.tx.is_none())
            .label(if panel.allow_command {
                "RX + TX"
            } else {
                "RX only"
            })
            .on_click(cx.listener(|app, _, _, cx| {
                let p = &mut app.protocol_panel;
                p.allow_command = !p.allow_command;
                p.reset_command();
                p.feedback = None;
                cx.notify();
            })),
    );
    for (id, title, edit, disabled) in [
        (
            "protocol-bind",
            w("发布模拟绑定", "Apply mock binding"),
            Edit::Apply,
            false,
        ),
        (
            "protocol-rollback",
            w("回退上一版", "Roll back"),
            Edit::Rollback,
            panel.scope.previous().is_none(),
        ),
        (
            "protocol-unbind",
            w("解除绑定", "Unbind"),
            Edit::Clear,
            panel.scope.current().is_none(),
        ),
    ] {
        let button = regular_button(Button::new(id)).label(title);
        let button = match edit {
            Edit::Apply => button.primary(),
            Edit::Rollback => button.neutral_outline(),
            Edit::Clear => button.ghost(),
        };
        actions = actions.child(button.disabled(disabled || waiting).on_click(cx.listener(
            move |app, _, _, cx| {
                app.protocol_panel
                    .change_binding(selected, expect, edit, language);
                cx.notify();
            },
        )));
    }
    binding = binding.child(actions);
    if let Some(summary) = &panel.feedback {
        binding = binding.child(plain(summary.clone()));
    }

    let mut decode = div()
        .flex()
        .flex_col()
        .gap(px(space::SM))
        .child(plain(w(
            "输入文本（使用 \\n 表示换行）或 HEX；试解不修改绑定或连接。",
            "Enter text (use \\n for line break) or HEX. Preview changes no binding or connection.",
        )))
        .child(regular_input(&panel.receive).aria_label(w("试解输入", "Decode input")))
        .child(
            div()
                .flex()
                .gap(px(space::SM))
                .child(
                    regular_button(Button::new("protocol-form"))
                        .label(if panel.hex { "HEX" } else { "UTF-8" })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.protocol_panel.hex = !this.protocol_panel.hex;
                            this.protocol_panel.events.clear();
                            cx.notify();
                        })),
                )
                .child(
                    regular_button(Button::new("protocol-decode"))
                        .label(w("试解", "Preview decode"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let raw = this.protocol_panel.receive.read(cx).value().to_string();
                            this.protocol_panel.preview(&raw);
                            cx.notify();
                        })),
                ),
        );
    for msg in &panel.events {
        decode = decode.child(
            div()
                .text_sm()
                .text_color(rgb(tokens.ink_muted))
                .child(plain(msg.clone())),
        );
    }
    let state = panel.scope.state();
    let mut command = div()
        .flex()
        .flex_col()
        .gap(px(space::SM))
        .child(plain(w(
            "STATUS? → status=OK   ·   RATE=1…1000（整数 Hz）→ rate=OK",
            "STATUS? → status=OK   ·   RATE=1…1000 (integer Hz) → rate=OK",
        )))
        .child(regular_input(&panel.command).aria_label(w("命令示例", "Command sample")))
        .child(
            regular_button(Button::new("protocol-preview-command"))
                .label(w("预览编码", "Preview encoding"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let value = this.protocol_panel.command.read(cx).value().to_string();
                    let p = &mut this.protocol_panel;
                    p.preview_command(&value);
                    if let Err(e) = p.scope.preview(&value) {
                        p.command_bytes = Some(format!(
                            "{}   {}",
                            p.command_bytes.take().unwrap_or_default(),
                            action_message(Err(e), language)
                        ));
                    }
                    cx.notify();
                })),
        );
    if let Some(bytes) = &panel.command_bytes {
        command = command.child(plain(bytes.clone()));
    }
    if let Some(preview) = &panel.staged {
        command = command
            .child(plain(format!(
                "{}  /  {}   ·   r{}   →   {}",
                preview.target.label,
                preview.target.tx.unwrap_or("—"),
                preview.revision,
                preview.expects
            )))
            .child(
                regular_button(Button::new("protocol-confirm"))
                    .label(w(
                        "确认模拟执行 · 不写设备",
                        "Confirm simulation · no device I/O",
                    ))
                    .disabled(waiting || matches!(state, CommandState::TimedOut { .. }))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        let p = &mut app.protocol_panel;
                        let Some(preview) = p.staged.take() else {
                            return;
                        };
                        let text = p.command.read(cx).value().to_string();
                        if let Err(e) = p.scope.confirm(&preview, &text) {
                            p.command_bytes = Some(action_message(Err(e), language));
                        }
                        cx.notify();
                    })),
            );
    }
    let state_label = match state {
        CommandState::Idle => w(
            "空闲 · 必须先预览，再确认。仅限模拟。",
            "Idle · preview before confirming. Simulation only.",
        )
        .into(),
        CommandState::Waiting { ticket, .. } => format!(
            "#{ticket}   {}",
            w(
                "等待应答 · 无关联号，同一路由仅一条在途",
                "Waiting · one outstanding command per route"
            )
        ),
        CommandState::Replied { ticket } => {
            format!("#{ticket}   {}", w("收到模拟应答", "Mock reply received"))
        }
        CommandState::TimedOut { ticket } => format!(
            "#{ticket}   {}",
            w(
                "100 ms 超时 · 结果未知，未重发。请重新应用绑定。",
                "Timed out at 100 ms · unknown result, no retry. Reapply binding."
            )
        ),
    };
    command = command.child(plain(state_label));
    if let CommandState::Waiting { ticket, revision } = state {
        let mut controls = div().flex().flex_wrap().gap(px(space::SM));
        for (id, label, elapsed, reply) in [
            ("protocol-ack", w("模拟成功应答", "Simulate reply"), 1, true),
            (
                "protocol-timeout",
                w("推进 100 ms · 模拟超时", "Advance 100 ms · timeout"),
                100,
                false,
            ),
        ] {
            controls = controls.child(regular_button(Button::new(id)).label(label).on_click(
                cx.listener(move |app, _, _, cx| {
                    app.protocol_panel
                        .scope
                        .resolve(ticket, revision, elapsed, reply);
                    cx.notify();
                }),
            ));
        }
        command = command.child(controls);
    }
    let group = |title: &'static str, body: Div| {
        div()
            .flex()
            .flex_col()
            .gap(px(space::SM))
            .min_w_0()
            .p(px(space::MD))
            .rounded(crate::ui::design::corner::LG)
            .border_1()
            .border_color(rgb(tokens.line))
            .bg(rgb(tokens.surface))
            .when(true, |el| {
                crate::theme::glass::surface(el, tokens, crate::theme::glass::Layer::Panel)
            })
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(body)
    };
    div()
        .flex()
        .flex_col()
        .gap(px(space::SM))
        .w_full()
        .child(parity::route_details(panel, tokens, language, cx))
        .child(group(w("端点与路由", "Endpoints and routes"), binding))
        .child(group(w("字段试解", "Decode preview"), decode))
        .child(group(
            w("命令映射与模拟应答", "Command map and mock replies"),
            command,
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_revision_and_route() {
        let mut scope = Scope::default();
        scope.apply(0, true, Field::Temperature).unwrap();
        scope.select(3);
        assert_eq!(
            scope.apply(0, true, Field::HeartRate),
            Err(ActionError::ReadOnlyRoute)
        );
        scope.apply(0, false, Field::Temperature).unwrap();
        let sources = scope.plot_sources();
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[1].route, "lab/a/data");
        scope.select(0);
        assert_eq!(
            scope.apply(0, false, Field::Voltage),
            Err(ActionError::StaleBinding)
        );
        assert_eq!(scope.plot_sources(), sources);
    }
    #[test]
    fn escapes_preserve_literal_bytes_and_utf8() {
        assert_eq!(
            expand_input(r"温度=24\r\nfoo\\bar\q"),
            "温度=24\r\nfoo\\bar\\q".as_bytes()
        );
        assert_eq!(expand_input("x=1\\"), b"x=1\\");
    }
}
