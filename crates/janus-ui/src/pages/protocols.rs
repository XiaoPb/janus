//! UI-10: offline protocol registry, staged bindings and safe codec previews.
//! This view never sends bytes or binds live hardware. A later L2 adapter owns
//! real binding revisions, device scopes and write confirmation.

use gpui_kit::{
    AppContext as _, Context, Div, Entity, IntoElement, ParentElement, Styled, Window,
    base::{Disableable, input::InputState},
    component::{
        button::{Button, ButtonVariants},
        input::Input,
    },
    div, px, rgb,
};
use janus_services::{AppFacade, DecodeEvent, Language, MockFacade, ThemeMode, decode_hex};

use crate::{
    JanusApp,
    components::app_icon::{Icon, IconId},
    ui::{Tokens, card, page_header},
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
    editing: bool,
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
            field: Field::default(),
            staged: None,
            scope: Scope::default(),
            receive,
            command,
            hex: false,
            allow_command: false,
            events: Vec::new(),
            command_bytes: None,
            feedback: None,
            editing: false,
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
        self.editing = true;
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

/// Five planned templates are visible, but only the actual offline decoder can
/// open a binding. Product/UI state does not imply a driver is installed.
fn library(panel: &ProtocolPanel, t: Tokens, lang: Language, cx: &mut Context<JanusApp>) -> Div {
    let w = |zh, en| wf(lang, zh, en);
    let templates = [
        (
            w("JSON 遥测", "JSON telemetry"),
            w("行 / 消息", "Row / message"),
            w("字段与时基", "Fields and timebase"),
            false,
        ),
        (
            w("单键数值", "Single numeric key"),
            "LF / CRLF",
            w("键值采样", "Key/value samples"),
            true,
        ),
        (
            "GH3036",
            w("设备二进制帧", "Device binary frame"),
            w("设备指令", "Device commands"),
            false,
        ),
        (
            "GH3220",
            w("设备二进制帧", "Device binary frame"),
            w("独立通道", "Independent channels"),
            false,
        ),
        (
            w("Lua 扩展", "Lua extension"),
            w("脚本定义", "Script-defined"),
            w("可选扩展", "Optional extension"),
            false,
        ),
    ];
    let columns = |name: &'static str, frame: &'static str, feature: &'static str| {
        div()
            .flex()
            .items_center()
            .gap_2()
            .flex_1()
            .min_w_0()
            .child(plain(name).flex_1().truncate())
            .child(plain(frame).flex_1().truncate())
            .child(plain(feature).flex_1().truncate())
    };
    let mut rows = div().flex().flex_col().child(
        div()
            .flex()
            .gap_2()
            .items_center()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(rgb(t.surface_hover))
            .child(columns(
                w("协议模板", "Template"),
                w("输入边界", "Framing"),
                w("能力", "Capabilities"),
            ))
            .child(plain(w("运行状态", "Availability")).w(px(122.))),
    );
    for (i, (name, frame, feature, available)) in templates.into_iter().enumerate() {
        let status = if available {
            Button::new(("proto-catalog-enable", i))
                .label(w("离线试解", "Offline preview"))
                .outline()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.protocol_panel.editing = true;
                    cx.notify();
                }))
                .into_any_element()
        } else {
            plain(w("暂未接入", "Not available"))
                .text_color(rgb(t.ink_muted))
                .into_any_element()
        };
        rows = rows.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(rgb(t.line))
                .child(columns(name, frame, feature))
                .child(div().w(px(122.)).child(status)),
        );
    }
    let mut devices = div().flex().flex_wrap().gap_3();
    for (i, target) in TARGETS.iter().enumerate() {
        let dropdown = Button::new(("proto-catalog-target", i))
            .label(target.label)
            .outline()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.protocol_panel.select(i);
                this.protocol_panel.editing = true;
                cx.notify();
            }));
        let active = panel
            .scope
            .plot_sources()
            .into_iter()
            .find(|source| source.endpoint == target.id && source.route == target.rx);
        devices = devices.child(
            div()
                .w(px(194.))
                .p_3()
                .rounded_md()
                .bg(rgb(t.surface))
                .border_1()
                .border_color(rgb(t.line))
                .flex()
                .flex_col()
                .gap_2()
                .child(dropdown)
                .child(plain(target.rx).truncate().text_color(rgb(t.ink_muted)))
                .child(plain(active.map_or_else(
                    || w("未绑定", "Unbound").into(),
                    |active| format!("{} · r{}", active.channel, active.revision),
                ))),
        );
    }
    div().flex().flex_col().gap_4().w_full()
        .child(div().flex().gap_3().items_start().justify_between()
            .child(page_header(w("协议库", "Protocol library"),
                Some(w("为指定设备端点配置协议，更新模板不会覆盖已绑定版本。", "Bind a protocol to a specific endpoint without overwriting active revisions.").into()), &t))
            .child(Button::new("proto-catalog-manage").label(w("配置设备绑定", "Configure bindings")).primary()
                .on_click(cx.listener(|this, _, _, cx| { this.protocol_panel.editing = true; cx.notify(); }))))
        .child(card(&t, None, rows.into_any_element()))
        .child(div().flex().flex_col().gap_2()
            .child(div().flex().gap_2().items_center()
                .child(Icon::new(IconId::Protocols).text_color(rgb(t.accent)))
                .child(div().text_base().font_weight(gpui_kit::FontWeight::SEMIBOLD).child(w("设备配置", "Endpoint profiles"))))
            .child(devices))
}

pub fn render(
    panel: &ProtocolPanel,
    theme: ThemeMode,
    language: Language,
    cx: &mut Context<JanusApp>,
) -> Div {
    let tokens = Tokens::for_theme(theme);
    let w = |zh, en| wf(language, zh, en);
    if !panel.editing {
        return library(panel, tokens, language, cx);
    }
    let selected = panel.scope.index();
    let target = TARGETS[selected];
    let mut target_buttons = div().flex().flex_wrap().gap_2();
    for (i, t) in TARGETS.iter().enumerate() {
        let prefix = if i == selected { "●  " } else { "" };
        target_buttons = target_buttons.child(
            Button::new(format!("protocol-target-{i}"))
                .label(format!("{prefix}{}", t.label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.protocol_panel.select(i);
                    cx.notify();
                })),
        );
    }
    let expect = panel.scope.version();
    let mut fields = div().flex().flex_wrap().gap_2();
    for field in Field::ALL {
        let prefix = if field == panel.field { "● " } else { "" };
        fields = fields.child(
            Button::new(format!("protocol-field-{}", field.key()))
                .label(format!("{prefix}{} · {}", field.key(), field.unit()))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.protocol_panel.field = field;
                    app.protocol_panel.reset_command();
                    app.protocol_panel.feedback = None;
                    cx.notify();
                })),
        );
    }
    let active = panel
        .scope
        .current()
        .map(|b| {
            format!(
                "r{} · {} ({}) · {}",
                b.revision,
                b.field.key(),
                b.field.unit(),
                if b.request_reply { "RX + TX" } else { "RX" }
            )
        })
        .unwrap_or_else(|| w("未绑定", "Unbound").into());
    let old = panel
        .scope
        .previous()
        .map(|b| format!("r{} / {}", b.revision, b.field.key()))
        .unwrap_or_else(|| "—".into());
    let waiting = matches!(panel.scope.state(), CommandState::Waiting { .. });
    let mut binding = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(target_buttons)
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
    let mut actions = div().flex().flex_wrap().gap_2().child(
        Button::new("protocol-rxtx")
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
            w("应用模拟绑定", "Apply mock binding"),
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
        actions = actions.child(
            Button::new(id)
                .label(title)
                .disabled(disabled || waiting)
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.protocol_panel
                        .change_binding(selected, expect, edit, language);
                    cx.notify();
                })),
        );
    }
    binding = binding.child(actions);
    if let Some(summary) = &panel.feedback {
        binding = binding.child(plain(summary.clone()));
    }

    let mut decode = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(plain(w(
            "输入文本（使用 \\n 表示换行）或 HEX；试解不修改绑定或连接。",
            "Enter text (use \\n for line break) or HEX. Preview changes no binding or connection.",
        )))
        .child(Input::new(&panel.receive).aria_label(w("试解输入", "Decode input")))
        .child(
            div()
                .flex()
                .gap_2()
                .child(
                    Button::new("protocol-form")
                        .label(if panel.hex { "HEX" } else { "UTF-8" })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.protocol_panel.hex = !this.protocol_panel.hex;
                            this.protocol_panel.events.clear();
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("protocol-decode")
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
        .gap_2()
        .child(plain(w(
            "STATUS? → status=OK   ·   RATE=1…1000（整数 Hz）→ rate=OK",
            "STATUS? → status=OK   ·   RATE=1…1000 (integer Hz) → rate=OK",
        )))
        .child(Input::new(&panel.command).aria_label(w("命令示例", "Command sample")))
        .child(
            Button::new("protocol-preview-command")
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
                Button::new("protocol-confirm")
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
        let mut controls = div().flex().flex_wrap().gap_2();
        for (id, label, elapsed, reply) in [
            ("protocol-ack", w("模拟成功应答", "Simulate reply"), 1, true),
            (
                "protocol-timeout",
                w("推进 100 ms · 模拟超时", "Advance 100 ms · timeout"),
                100,
                false,
            ),
        ] {
            controls = controls.child(Button::new(id).label(label).on_click(cx.listener(
                move |app, _, _, cx| {
                    app.protocol_panel
                        .scope
                        .resolve(ticket, revision, elapsed, reply);
                    cx.notify();
                },
            )));
        }
        command = command.child(controls);
    }
    div()
        .flex()
        .flex_col()
        .gap_4()
        .w_full()
        .child(page_header(
            w("设备协议", "Device protocols"),
            Some(
                w(
                    "离线模拟 · 不连接或写入设备",
                    "Offline Mock · no device I/O",
                )
                .into(),
            ),
            &tokens,
        ))
        .child(
            Button::new("proto-back-library")
                .label(w("返回协议库", "Back to protocol library"))
                .outline()
                .on_click(cx.listener(|app, _, _, cx| {
                    app.protocol_panel.editing = false;
                    cx.notify();
                })),
        )
        .child(card(
            &tokens,
            Some(w("端点与路由", "Endpoints and routes").into()),
            binding.into_any_element(),
        ))
        .child(card(
            &tokens,
            Some(w("字段试解", "Decode preview").into()),
            decode.into_any_element(),
        ))
        .child(card(
            &tokens,
            Some(w("命令映射与模拟应答", "Command map and mock replies").into()),
            command.into_any_element(),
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
