//! UI-10: offline protocol registry, staged bindings and safe codec previews.
//! This view never sends bytes or binds live hardware. A later L2 adapter owns
//! real binding revisions, device scopes and write confirmation.

use gpui_kit::{
    AppContext as _, Context, Div, Entity, IntoElement, ParentElement, Styled, Window,
    base::{Disableable, input::InputState},
    component::{button::Button, input::Input, label::Label},
    div, rgb,
};
use janus_services::{AppFacade, DecodeEvent, Language, MockFacade, ThemeMode, decode_hex};

use crate::{
    JanusApp,
    ui::{Tokens, card, page_header, section_label},
};

const MAX_PREVIEW_TEXT: usize = 4096;
const MAX_EVENTS: usize = 16;
const TARGETS: [Target; 4] = [
    Target {
        id: "uart",
        label: "UART · COM3",
        rx: "serial/rx",
        tx: Some("serial/tx"),
    },
    Target {
        id: "ble",
        label: "BLE · Sensor A",
        rx: "gatt/notify/fff1",
        tx: Some("gatt/write/fff2"),
    },
    Target {
        id: "tcp",
        label: "TCP · Bench TCP",
        rx: "peer/demo/rx",
        tx: Some("peer/demo/tx"),
    },
    Target {
        id: "mqtt",
        label: "MQTT · Bench MQTT",
        rx: "lab/sensor/data",
        tx: None,
    },
];

#[derive(Clone, Copy)]
struct Target {
    id: &'static str,
    label: &'static str,
    rx: &'static str,
    tx: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Binding {
    revision: u64,
    request_reply: bool,
}

#[derive(Debug, Default)]
struct Scope {
    selected: usize,
    edit_base: Option<u64>,
    applied: [Option<Binding>; 4],
    revision: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActionError {
    StaleBinding,
    ReadOnlyRoute,
    RevisionExhausted,
}

impl Scope {
    fn select(&mut self, ix: usize) {
        self.selected = ix;
        self.edit_base = self.applied[ix].map(|b| b.revision);
    }

    fn apply(&mut self, expected: Option<u64>, request_reply: bool) -> Result<u64, ActionError> {
        if self.applied[self.selected].map(|b| b.revision) != expected {
            return Err(ActionError::StaleBinding);
        }
        if request_reply && TARGETS[self.selected].tx.is_none() {
            return Err(ActionError::ReadOnlyRoute);
        }
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or(ActionError::RevisionExhausted)?;
        self.applied[self.selected] = Some(Binding {
            revision: self.revision,
            request_reply,
        });
        self.edit_base = Some(self.revision);
        Ok(self.revision)
    }

    fn clear(&mut self, expected: Option<u64>) -> Result<(), ActionError> {
        if self.applied[self.selected].map(|b| b.revision) != expected {
            return Err(ActionError::StaleBinding);
        }
        self.applied[self.selected] = None;
        self.edit_base = None;
        Ok(())
    }
}

/// A window-local draft. Only offline previews delegate to the mock façade.
/// The model deliberately has no reference to a transport or a real session.
pub struct ProtocolPanel {
    scope: Scope,
    receive: Entity<InputState>,
    command: Entity<InputState>,
    hex: bool,
    allow_command: bool,
    events: Vec<String>,
    command_bytes: Option<String>,
    feedback: Option<String>,
}

impl ProtocolPanel {
    pub fn new(window: &mut Window, cx: &mut Context<JanusApp>) -> Self {
        Self {
            scope: Scope::default(),
            receive: cx
                .new(|cx| InputState::new(window, cx).placeholder(r"TEMP=23.5\n or 54 3D 31 0A")),
            command: cx.new(|cx| InputState::new(window, cx).placeholder("STATUS?")),
            hex: false,
            allow_command: false,
            events: Vec::new(),
            command_bytes: None,
            feedback: None,
        }
    }

    fn select(&mut self, ix: usize) {
        self.scope.select(ix);
        self.allow_command = self.scope.applied[ix].is_some_and(|b| b.request_reply);
        self.feedback = None;
        self.events.clear();
        self.command_bytes = None;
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
                let omitted = report.len().saturating_sub(MAX_EVENTS);
                for event in report.into_iter().take(MAX_EVENTS) {
                    let label = match event {
                        DecodeEvent::Sample { channel, value } => format!("{channel} = {value}"),
                        DecodeEvent::Text(line) => format!("Text / 文本: {line}"),
                        DecodeEvent::Diagnostic(e) => format!("Diagnostic / 诊断: {e}"),
                    };
                    self.events.push(label);
                }
                if omitted > 0 {
                    self.events.push(format!("{omitted} more / 条未显示"));
                }
            }
            Err(err) => self.events.push(err),
        }
    }

    fn preview_command(&mut self, input: &str) {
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

fn action_message(result: Result<u64, ActionError>, lang: Language) -> String {
    match result {
        Ok(rev) => format!(
            "{} · r{rev}",
            wf(lang, "已绑定 Mock 路由", "Mock route bound")
        ),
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

pub fn render(
    panel: &ProtocolPanel,
    theme: ThemeMode,
    language: Language,
    cx: &mut Context<JanusApp>,
) -> Div {
    let tokens = Tokens::for_theme(theme);
    let w = |zh, en| wf(language, zh, en);
    let facade = MockFacade::default();
    let mut catalog = div().flex().flex_col().gap_2();
    for info in facade.protocols() {
        catalog = catalog.child(section_label(
            &tokens,
            format!(
                "{} · {} / v{} · max {} B",
                info.name, info.id, info.version, info.max_frame_bytes
            ),
        ));
    }

    let selected = panel.scope.selected;
    let target = TARGETS[selected];
    let mut target_buttons = div().flex().flex_wrap().gap_2();
    for (i, t) in TARGETS.iter().enumerate() {
        let prefix = if i == selected { "●  " } else { "" };
        target_buttons = target_buttons.child(
            Button::new(format!("protocol-target-{}", t.id))
                .label(format!("{prefix}{}", t.label))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.protocol_panel.select(i);
                    cx.notify();
                })),
        );
    }
    let expect = panel.scope.edit_base;
    let binding_description = panel.scope.applied[selected]
        .map(|b| {
            format!(
                "r{} · {}",
                b.revision,
                if b.request_reply { "RX + TX" } else { "RX" }
            )
        })
        .unwrap_or_else(|| w("未绑定", "Not bound").into());
    let mut binding = div()
        .flex()
        .flex_col()
        .gap_3()
        .child(target_buttons)
        .child(Label::new(format!(
            "RX: {}   ·   TX: {}   ·   {}",
            target.rx,
            target.tx.unwrap_or(w("只读", "read-only")),
            binding_description
        )))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(
                    Button::new("protocol-rxtx")
                        .disabled(target.tx.is_none())
                        .label(if panel.allow_command {
                            "RX + TX"
                        } else {
                            "RX only"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            let model = &mut this.protocol_panel;
                            model.allow_command = !model.allow_command;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("protocol-bind")
                        .label(w("应用模拟绑定", "Apply mock binding"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let model = &mut this.protocol_panel;
                            let result = if model.scope.selected == selected {
                                model.scope.apply(expect, model.allow_command)
                            } else {
                                Err(ActionError::StaleBinding)
                            };
                            model.feedback = Some(action_message(result, language));
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("protocol-unbind")
                        .disabled(expect.is_none())
                        .label(w("解除模拟绑定", "Remove mock binding"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let model = &mut this.protocol_panel;
                            let result = if model.scope.selected == selected {
                                model.scope.clear(expect)
                            } else {
                                Err(ActionError::StaleBinding)
                            };
                            model.feedback = Some(match result {
                                Ok(()) => {
                                    wf(language, "已解除模拟绑定", "Mock binding removed").into()
                                }
                                Err(e) => action_message(Err(e), language),
                            });
                            cx.notify();
                        })),
                ),
        );
    if let Some(summary) = &panel.feedback {
        binding = binding.child(Label::new(summary.clone()));
    }

    let mut decode = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(Label::new(w(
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
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.protocol_panel.hex = !this.protocol_panel.hex;
                            cx.notify();
                        })),
                )
                .child(
                    Button::new("protocol-decode")
                        .label(w("试解", "Preview decode"))
                        .on_click(cx.listener(|this, _, _, cx| {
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
                .child(Label::new(msg.clone())),
        );
    }
    let mut command = div()
        .flex()
        .flex_col()
        .gap_2()
        .child(Label::new(w(
            "仅查看编码后字节。不执行命令，不向设备发送。",
            "Inspect encoded bytes only. No command is executed or sent.",
        )))
        .child(Input::new(&panel.command).aria_label(w("命令示例", "Command sample")))
        .child(
            Button::new("protocol-preview-command")
                .label(w("预览编码", "Preview encoding"))
                .on_click(cx.listener(|this, _, _, cx| {
                    let value = this.protocol_panel.command.read(cx).value().to_string();
                    this.protocol_panel.preview_command(&value);
                    cx.notify();
                })),
        );
    if let Some(bytes) = &panel.command_bytes {
        command = command.child(Label::new(bytes.clone()));
    }
    div()
        .flex()
        .flex_col()
        .gap_4()
        .w_full()
        .child(page_header(
            w("设备协议", "Device protocols"),
            Some(w("离线 Mock · 仅试解与预览", "Offline Mock · previews only").into()),
            &tokens,
        ))
        .child(card(
            &tokens,
            Some(w("协议库", "Catalog").into()),
            catalog.into_any_element(),
        ))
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
            Some(w("命令预览", "Command preview").into()),
            command.into_any_element(),
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binding_revisions_do_not_overwrite_stale_or_other_target() {
        let mut scope = Scope::default();
        assert_eq!(scope.apply(None, true), Ok(1));
        assert_eq!(scope.apply(None, false), Err(ActionError::StaleBinding));
        scope.select(1);
        assert_eq!(scope.apply(None, false), Ok(2));
        assert_eq!(scope.applied[0].unwrap().revision, 1);
        scope.select(0);
        assert_eq!(scope.clear(Some(1)), Ok(()));
        assert_eq!(scope.applied[1].unwrap().revision, 2);
    }

    #[test]
    fn read_only_route_never_gets_a_tx_binding() {
        let mut scope = Scope::default();
        scope.select(3);
        assert_eq!(scope.apply(None, true), Err(ActionError::ReadOnlyRoute));
        assert_eq!(scope.apply(None, false), Ok(1));
        assert!(!scope.applied[3].unwrap().request_reply);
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
