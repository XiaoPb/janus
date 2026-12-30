//! One fixed-track terminal toolbar. Very narrow viewports can pan horizontally.
use super::*;

const TRACKS: usize = 7;
const TRACK: f32 = control::TERMINAL;
const OPTIONS: usize = 8;

fn width(count: usize) -> f32 {
    TRACK * count as f32 + space::SM * count.saturating_sub(1) as f32
}

fn visible_width(workspace: f32, count: usize) -> f32 {
    (workspace - 2. * (space::MD + space::HAIRLINE)).clamp(TRACK, width(count))
}

fn format_icon(hex: bool) -> IconId {
    if hex { IconId::Hash } else { IconId::TextMode }
}

pub(super) fn send_mode(
    s: &Session,
    t: &Tokens,
    height: f32,
    en: bool,
    named: bool,
    cx: &mut Cx<'_>,
) -> Button {
    let tooltip = match (s.send_hex, en) {
        (true, true) => "Send HEX, switch to text",
        (false, true) => "Send text, switch to HEX",
        (true, false) => "发送 HEX，切换为文本",
        (false, false) => "发送文本，切换为 HEX",
    };
    let action = Action::Format(!s.send_hex);
    let caption = if s.send_hex {
        "HEX"
    } else if en {
        "Text"
    } else {
        "文本"
    };
    let b = toolbar_icon_button(s, action, tooltip);
    let glyph =
        Icon::new(format_icon(s.send_hex)).text_color(rgb(toggle_ink(t, s.send_hex, false)));
    let b = if named {
        named_contents(b, glyph, caption)
    } else {
        compact_contents(b, glyph)
    };
    attach_terminal_action(b, s, action, false, cx)
        .h(px(height))
        .accessibility_label(if en { "Send as HEX" } else { "以 HEX 发送" })
        .toggled(s.send_hex)
}

#[derive(Default)]
pub(super) struct ToolbarMeasurement {
    bounds: Vec<NativeBox>,
    timestamp: Option<FocusHandle>,
    title_switch: Option<NativeBox>,
    terminal_viewport: Option<NativeBox>,
    terminal_frame: Option<NativeBox>,
    terminal_parent: Option<NativeBox>,
    terminal_cursor: Option<NativeBox>,
}
pub(super) type Probe = std::rc::Rc<std::cell::RefCell<ToolbarMeasurement>>;

pub(super) fn probe_terminal_viewport(probe: Option<&Probe>, viewport: NativeBox) {
    if let Some(probe) = probe {
        probe.borrow_mut().terminal_viewport = Some(viewport);
    }
}

pub(super) fn probe_terminal_frame(probe: Option<&Probe>, frame: NativeBox) {
    if let Some(probe) = probe {
        probe.borrow_mut().terminal_frame = Some(frame);
    }
}
pub(super) fn probe_terminal_parent(probe: Option<&Probe>, parent: NativeBox) {
    if let Some(probe) = probe {
        probe.borrow_mut().terminal_parent = Some(parent);
    }
}
pub(super) fn probe_terminal_cursor(probe: Option<&Probe>, cursor: Option<NativeBox>) {
    if let Some(probe) = probe {
        probe.borrow_mut().terminal_cursor = cursor;
    }
}

fn tracked_row(probe: Option<&Probe>) -> Div {
    let row = row();
    if let Some(probe) = probe.cloned() {
        row.on_children_prepainted(move |bounds, _, _| {
            probe.borrow_mut().bounds = bounds.to_vec();
        })
    } else {
        row
    }
}

fn row() -> Div {
    div()
        .flex()
        .items_center()
        .gap_x(px(space::SM))
        .flex_shrink_0()
}

fn ansi_label(en: bool) -> &'static str {
    if en {
        "ANSI/VT100 Escape Sequence Support"
    } else {
        "ANSI/VT100 转义序列支持"
    }
}

fn ansi_help(en: bool) -> &'static str {
    if en {
        "ANSI/VT100 Escape Sequence Support (SGR colors only)"
    } else {
        "ANSI/VT100 转义序列支持（仅 SGR 颜色）"
    }
}

fn title_switch_icon(session: &Session) -> IconId {
    if session.screen_route().is_some() && !session.screen_visible() {
        IconId::Code
    } else {
        IconId::Terminal
    }
}

#[test]
fn title_icon_shows_actual_uart_mode_without_changing_other_transports() {
    let mut uart = Session::new(1, "uart", 0);
    assert_eq!(title_switch_icon(&uart), IconId::Code);
    uart.screen = Some(Box::new(terminal_screen::TerminalScreen::new(
        uart.epoch,
        uart.effective_encoding(),
    )));
    assert_eq!(title_switch_icon(&uart), IconId::Terminal);
    uart.display_hex = true;
    assert_eq!(title_switch_icon(&uart), IconId::Code);
    assert_eq!(title_switch_icon(&Session::new(2, "rtt", 0)), IconId::Code);
    for kind in ["ble", "tcp", "mqtt"] {
        assert_eq!(
            title_switch_icon(&Session::new(2, kind, 0)),
            IconId::Terminal
        );
    }
}

pub(super) fn title_switch(
    s: &Session,
    t: &Tokens,
    en: bool,
    ui: &DeviceWorkspace,
    cx: &mut Cx<'_>,
) -> AnyElement {
    let glyph = Icon::new(title_switch_icon(s))
        .size(px(control::INLINE_ICON))
        .text_color(rgb(if s.screen_route().is_some() && s.display_hex {
            t.ink_muted
        } else {
            t.accent
        }));
    if s.screen_route().is_none() {
        return glyph.into_any_element();
    }
    let action = Action::TerminalScreen;
    let label = terminal_screen::screen_label(en);
    let active = s.screen_visible();
    let tooltip = if active {
        if en {
            "Receive and transmit log"
        } else {
            "收发记录"
        }
    } else {
        label
    };

    let button = toolbar_icon_button(s, action, tooltip).accessibility_label(label);
    let button = attach_terminal_action(
        compact_contents(button, glyph).toggled(active),
        s,
        action,
        s.display_hex,
        cx,
    );
    let mut title = div().flex_shrink_0().child(button);
    if let Some(probe) = ui.toolbar_probe.clone() {
        title = title.on_children_prepainted(move |bounds, _, _| {
            probe.borrow_mut().title_switch = bounds.first().copied();
        });
    }
    title.into_any_element()
}

fn toggle_ink(t: &Tokens, active: bool, disabled: bool) -> u32 {
    match (active, disabled) {
        (_, true) => t.ink_muted,
        (true, false) => t.accent,
        (false, false) => t.ink,
    }
}

fn toolbar_icon_button(s: &Session, action: Action, label: &str) -> Button {
    Button::new(action_id(s.id, action))
        .small()
        .ghost()
        .p_0()
        .h(px(TRACK))
        .accessibility_label(label.to_owned())
        .tooltip(label.to_owned())
}

fn compact_contents(button: Button, glyph: Icon) -> Button {
    button
        .size(px(TRACK))
        .flex_shrink_0()
        .child(glyph.size(px(control::INLINE_ICON)))
}

pub(super) fn rtt_reset_button(
    s: &Session,
    t: &Tokens,
    en: bool,
    cx: &mut Cx<'_>,
) -> Option<Button> {
    let link = s.network.as_ref().filter(|_| s.kind == "rtt")?;
    let enabled = s.online
        && !s.disconnect_after_flush
        && link.rtt_reset_capable
        && link.rtt_reset_ticket.is_none();
    let label = match (en, link.rtt_reset_ticket.is_some(), link.rtt_reset_capable) {
        (true, true, _) => "Reset / reconnect in progress",
        (false, true, _) => "正在复位并重连",
        (true, false, false) => "Reset unavailable for this connection",
        (false, false, false) => "当前连接不支持复位",
        (true, false, true) => "Reset and reconnect",
        (false, false, true) => "复位并重连",
    };
    let (id, epoch) = (s.id, s.epoch);
    Some(
        compact_contents(
            Button::new(format!("terminal-{id}-RttResetReconnect"))
                .small()
                .ghost()
                .p_0()
                .accessibility_label(label)
                .tooltip(label),
            Icon::new(IconId::Retry).text_color(rgb(toggle_ink(t, false, !enabled))),
        )
        .disabled(!enabled)
        .on_click(crate::JanusApp::window_listener(
            cx,
            move |app, _, w, cx| {
                app.request_rtt_reset(id, epoch, w, cx);
            },
        )),
    )
}

pub(super) fn named_contents(button: Button, glyph: Icon, label: &str) -> Button {
    button
        .w_full()
        .h(px(TRACK))
        .min_w_0()
        .px(px(space::SM))
        .child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(space::XS))
                .child(glyph.size(px(control::INLINE_ICON)).flex_shrink_0())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .child(label.to_owned()),
                ),
        )
}

fn icon(
    s: &Session,
    action: Action,
    label: &str,
    glyph: Icon,
    disabled: bool,
    cx: &mut Cx<'_>,
) -> Button {
    let b = toolbar_icon_button(s, action, label);
    attach_terminal_action(compact_contents(b, glyph), s, action, disabled, cx)
}

pub(super) fn sidebar_action(
    s: &Session,
    action: Action,
    label: &str,
    caption: &str,
    glyph: IconId,
    disabled: bool,
    cx: &mut Cx<'_>,
) -> Button {
    let b = toolbar_icon_button(s, action, label);
    attach_terminal_action(
        named_contents(b, Icon::new(glyph), caption),
        s,
        action,
        disabled,
        cx,
    )
}

pub(super) fn encoding_menu(s: &Session, en: bool, cx: &mut Cx<'_>) -> AnyElement {
    encoding_control(s, en, false, cx)
}

fn encoding_control(s: &Session, en: bool, named: bool, cx: &mut Cx<'_>) -> AnyElement {
    use gpui_kit::{
        Anchor,
        component::menu::{DropdownMenu, PopupMenuItem},
    };
    let id = s.id;
    let epoch = s.epoch;
    let current = s.effective_encoding();
    let app = cx.weak_entity();
    let label = if en {
        "Character encoding"
    } else {
        "字符编码"
    };
    let button = Button::new(("terminal-encoding", id))
        .small()
        .ghost()
        .p_0()
        .accessibility_label(label)
        .tooltip(format!("{label} · {}", current.label()));
    let glyph = Icon::new(IconId::Language);
    let button = if named {
        let caption = if en { "Encoding" } else { "字符编码" };
        named_contents(button, glyph, caption)
    } else {
        compact_contents(button, glyph)
    };
    button
        .disabled(s.kind == "mqtt" && s.network.as_ref().is_some_and(|link| link.json_payload()))
        .dropdown_menu_with_anchor(Anchor::BottomRight, move |mut menu, _, _| {
            for encoding in TerminalEncoding::ALL {
                let app = app.clone();
                menu = menu.item(
                    PopupMenuItem::new(encoding.label())
                        .checked(current == encoding)
                        .on_click(move |_, _, cx| {
                            let _ = app.update(cx, |app, cx| {
                                if let Some(s) = app
                                    .devices_ui
                                    .mock
                                    .sessions
                                    .get_mut(&id)
                                    .filter(|s| s.epoch == epoch)
                                {
                                    if s.encoding != encoding {
                                        s.encoding = encoding;
                                        s.reset_screen();
                                    }
                                    s.error = "";
                                    cx.notify();
                                }
                            });
                        }),
                );
            }
            menu
        })
        .into_any_element()
}

struct Controls {
    options: [Button; TRACKS],
    actions: [Button; OPTIONS - 1],
    encoding: AnyElement,
}

fn controls(
    s: &Session,
    f: &Fields,
    t: &Tokens,
    en: bool,
    ui: &DeviceWorkspace,
    named: bool,
    cx: &mut Cx<'_>,
) -> Controls {
    let probe = ui.toolbar_probe.as_ref();
    let l = |zh, english| if en { english } else { zh };
    let b = |action, label, glyph, disabled: bool, cx: &mut Cx<'_>| {
        let disabled = disabled
            || (s.screen_visible()
                && matches!(
                    action,
                    Action::Pause
                        | Action::Find
                        | Action::Latest
                        | Action::Scope
                        | Action::Wrap
                        | Action::Follow
                        | Action::Stamp
                ));
        let active = match action {
            Action::Pause => s.paused.is_some(),
            Action::Find => f.log_filter.open(s.epoch) || f.log_filter.applied(s.epoch).is_some(),
            Action::Display(_) => s.display_hex,
            Action::Stamp => s.stamp,
            Action::Scope => s.rx_only,
            Action::Wrap => s.wrap,
            Action::Follow => s.scroll,
            _ => false,
        };
        let glyph = Icon::new(glyph);
        // Recording and disconnect have their own success/danger styles.
        let glyph = if !disabled && matches!(action, Action::Recorder | Action::Connection) {
            glyph
        } else {
            glyph.text_color(rgb(toggle_ink(t, active, disabled)))
        };
        if !named {
            return icon(s, action, label, glyph, disabled, cx);
        }
        let caption = match action {
            Action::Latest => l("跳到最新", "Latest"),
            Action::Display(_) if s.display_hex => "HEX",
            Action::Display(_) => l("文本", "Text"),
            Action::Stamp => l("时间戳", "Timestamps"),
            Action::Scope => l("仅接收", "RX only"),
            Action::Wrap => l("换行", "Wrap"),
            Action::Follow => l("自动跟随", "Follow"),
            Action::Recorder
                if s.recording.phase == Phase::Live
                    || f.capture
                        .as_ref()
                        .is_some_and(|c| c.toolbar_variant() == ButtonVariant::Success) =>
            {
                l("记录中", "Recording")
            }
            Action::Recorder => l("记录", "Record"),
            _ => label,
        };
        let b = named_contents(toolbar_icon_button(s, action, label), glyph, caption);
        attach_terminal_action(b, s, action, disabled, cx)
    };
    let paused = s.paused.is_some();
    let searching = f.log_filter.open(s.epoch) || f.log_filter.applied(s.epoch).is_some();
    let recording = f
        .capture
        .as_ref()
        .map_or(s.recording.phase == Phase::Live, |rec| {
            rec.toolbar_variant() == ButtonVariant::Success
        });
    let record_label = f.capture.as_ref().map_or_else(
        || tr(en, if recording { "记录中" } else { "记录" }),
        |rec| rec.label(en),
    );
    let record = b(Action::Recorder, record_label, IconId::Record, false, cx);
    let record = if recording { record.success() } else { record };
    let connection_disabled = s.disconnect_after_flush || (s.network.is_some() && !s.online);
    let connection_label = if s.network.is_some() && !s.online {
        l("已断开", "Disconnected")
    } else {
        tr(en, connection_action(s))
    };
    let mut connection = if named {
        let button = crate::ui::regular_button(Button::new(action_id(s.id, Action::Connection)))
            .w_full()
            .label(connection_label);
        attach_terminal_action(button, s, Action::Connection, connection_disabled, cx)
    } else {
        b(
            Action::Connection,
            connection_label,
            match (s.online, s.listener()) {
                (true, false) => IconId::Disconnect,
                (true, true) => IconId::Pause,
                (false, _) => IconId::Retry,
            },
            connection_disabled,
            cx,
        )
    };
    if named && s.online && !s.listener() {
        connection = connection.danger().outline();
    } else if s.online && !s.listener() && !connection_disabled {
        connection = connection.custom(
            ButtonCustomVariant::new(cx)
                .foreground(rgb(t.danger).into())
                .hover(rgb(t.surface_hover).into())
                .active(rgb(t.surface_hover).into()),
        );
    }
    let actions = [
        record,
        b(
            Action::Pause,
            if paused {
                l("继续", "Resume")
            } else {
                l("暂停", "Pause")
            },
            if paused {
                IconId::Resume
            } else {
                IconId::Pause
            },
            false,
            cx,
        )
        .toggled(paused),
        b(
            Action::Clear,
            l("清屏", "Clear"),
            IconId::ClearScreen,
            false,
            cx,
        ),
        b(Action::Find, l("查找", "Find"), IconId::Search, false, cx).toggled(searching),
        b(
            Action::Preview,
            l("导出", "Export"),
            IconId::Export,
            s.hardware
                && (f.tools.export == export::State::Saving
                    || f.log.editor.read(cx).value().is_empty()),
            cx,
        ),
        b(
            Action::Config,
            l("参数", "Parameters"),
            IconId::Settings,
            false,
            cx,
        ),
        connection,
    ];
    let timestamp = b(
        Action::Stamp,
        tr(
            en,
            if s.stamp {
                "显示时间：开"
            } else {
                "显示时间：关"
            },
        ),
        if s.stamp {
            IconId::Time
        } else {
            IconId::TimeOff
        },
        false,
        cx,
    )
    .accessibility_label(l("显示时间", "Show timestamps"))
    .toggled(s.stamp);
    let timestamp = if let Some(focus) = probe.and_then(|p| p.borrow().timestamp.clone()) {
        timestamp.track_focus(&focus)
    } else {
        timestamp
    };
    let ansi_disabled = s.display_hex || s.screen_visible();
    let ansi_ink = toggle_ink(t, s.ansi, ansi_disabled);
    // The renderer handles SGR color sequences, not full terminal emulation.
    let ansi_label = ansi_label(en);
    let ansi = toolbar_icon_button(s, Action::Ansi, ansi_help(en));
    let glyph = Icon::new(IconId::Palette).text_color(rgb(ansi_ink));
    let ansi = if named {
        named_contents(ansi, glyph, ansi_label)
    } else {
        compact_contents(ansi, glyph)
    };
    let ansi = attach_terminal_action(
        ansi.toggled(s.ansi && !ansi_disabled),
        s,
        Action::Ansi,
        ansi_disabled,
        cx,
    );
    let options = [
        b(
            Action::Latest,
            l("跳到最新", "Jump to latest"),
            IconId::Latest,
            false,
            cx,
        ),
        b(
            Action::Display(!s.display_hex),
            if s.display_hex {
                l("HEX，切换为文本", "HEX, switch to text")
            } else {
                l("文本，切换为 HEX", "Text, switch to HEX")
            },
            format_icon(s.display_hex),
            false,
            cx,
        )
        .accessibility_label(l("以 HEX 显示", "Display as HEX"))
        .toggled(s.display_hex),
        ansi,
        timestamp,
        b(
            Action::Scope,
            tr(
                en,
                if s.rx_only {
                    "仅接收：开"
                } else {
                    "仅接收：关"
                },
            ),
            if s.rx_only {
                IconId::Receive
            } else {
                IconId::BothDirections
            },
            false,
            cx,
        )
        .accessibility_label(l("仅接收", "RX only"))
        .toggled(s.rx_only),
        b(
            Action::Wrap,
            tr(
                en,
                if s.wrap {
                    "换行：开"
                } else {
                    "换行：关"
                },
            ),
            if s.wrap {
                IconId::WrapText
            } else {
                IconId::WrapOff
            },
            false,
            cx,
        )
        .accessibility_label(l("换行", "Wrap"))
        .toggled(s.wrap),
        b(
            Action::Follow,
            tr(
                en,
                if s.scroll {
                    "跟随：开"
                } else {
                    "跟随：关"
                },
            ),
            if s.scroll {
                IconId::FollowTail
            } else {
                IconId::FollowOff
            },
            false,
            cx,
        )
        .accessibility_label(l("跟随", "Follow"))
        .toggled(s.scroll),
    ];
    Controls {
        options,
        actions,
        encoding: encoding_control(s, en, named, cx),
    }
}

#[derive(IntoElement)]
struct WaveformAction {
    app: gpui_kit::WeakEntity<JanusApp>,
    id: u64,
    epoch: u64,
    trigger: Button,
    tokens: Tokens,
}

fn waveform_session(s: &Session, epoch: u64) -> bool {
    s.epoch == epoch
        && s.hardware
        && s.online
        && !s.listener()
        && !s.disconnect_after_flush
        && session_sidebar::supported(s.kind)
}

#[test]
fn waveform_requires_current_live_device() {
    for kind in ["uart", "ble", "tcp"] {
        let mut s = Session::new(42, kind, 0);
        assert!(!waveform_session(&s, s.epoch));
        s.hardware = true;
        assert!(waveform_session(&s, s.epoch));
        assert!(!waveform_session(&s, s.epoch + 1));
        s.disconnect_after_flush = true;
        assert!(!waveform_session(&s, s.epoch));
        s.disconnect_after_flush = false;
        s.online = false;
        assert!(!waveform_session(&s, s.epoch));
    }
    for (kind, target) in [("mqtt", 0), ("tcp", 1)] {
        let mut s = Session::new(42, kind, target);
        s.hardware = true;
        assert!(!waveform_session(&s, s.epoch));
    }
}

impl JanusApp {
    pub(crate) fn waveform_session_current(&self, id: u64, epoch: u64) -> bool {
        self.devices_ui
            .mock
            .sessions
            .get(&id)
            .is_some_and(|s| waveform_session(s, epoch))
    }
}

// Like choice::Field, defer construction until the host has finished rendering.
impl gpui_kit::RenderOnce for WaveformAction {
    fn render(self, _: &mut Window, cx: &mut gpui_kit::App) -> impl IntoElement {
        self.app
            .update(cx, |app, cx| {
                crate::pages::protocols::waveform_action(
                    app,
                    self.id,
                    self.epoch,
                    self.trigger,
                    self.tokens,
                    cx,
                )
            })
            .unwrap_or_else(|_| div().into_any_element())
    }
}

pub(super) fn render(
    s: &Session,
    f: &Fields,
    t: &Tokens,
    en: bool,
    ui: &DeviceWorkspace,
    cx: &mut Cx<'_>,
) -> Div {
    let Controls {
        options,
        actions,
        encoding,
    } = controls(s, f, t, en, ui, false, cx);
    let probe = ui.toolbar_probe.as_ref();
    let reset = rtt_reset_button(s, t, en, cx);
    if s.screen_visible() {
        let [record, _, clear, _, _, _, connection] = actions;
        return tracked_row(probe)
            .child(encoding)
            .child(clear)
            .child(record)
            .child(connection)
            .children(reset);
    }
    let mut encoding = Some(encoding);
    let mut toolbar = div()
        .flex()
        .flex_col()
        .gap(px(space::XS))
        .min_w_0()
        .max_w_full();
    // A collapsed hardware UART still needs access to the line controls.
    // Preserve its Waveform action; the expanded layout has inline parameters.
    let uses_device_sidebar = session_sidebar::supported(s.kind);
    let uart_parameters = s.hardware && s.online && s.kind == "uart";
    let board = waveform_session(s, s.epoch).then(|| {
        let label = if en {
            "Open dashboard"
        } else {
            "打开仪表盘"
        };
        let trigger = Button::new(("terminal-board", s.id))
            .small()
            .ghost()
            .p_0()
            .accessibility_label(label)
            .tooltip(label);
        compact_contents(trigger, Icon::new(IconId::Dashboard)).on_click(JanusApp::window_listener(
            cx,
            |app, _, _, cx| {
                app.goto(crate::Route::Dashboard);
                cx.notify()
            },
        ))
    });
    let count = TRACKS
        + OPTIONS
        + usize::from(uart_parameters)
        + usize::from(reset.is_some())
        + usize::from(board.is_some());
    let waveform = || {
        let label = if en { "Waveform" } else { "波形" };
        let trigger = Button::new(("terminal-waveform", s.id))
            .small()
            .ghost()
            .p_0()
            .accessibility_label(label)
            .tooltip(label);
        WaveformAction {
            app: cx.weak_entity(),
            id: s.id,
            epoch: s.epoch,
            trigger: compact_contents(trigger, Icon::new(IconId::Plot)),
            tokens: *t,
        }
        .into_any_element()
    };
    let viewport = visible_width(ui.workspace_width, count);
    toolbar = toolbar.child(
        div()
            .id(("terminal-actions", s.id))
            .w(px(viewport))
            .max_w_full()
            .h(px(TRACK))
            .overflow_x_scroll()
            .child(
                tracked_row(probe)
                    .w(px(width(count)))
                    .children(
                        options
                            .into_iter()
                            .map(IntoElement::into_any_element)
                            .enumerate()
                            .flat_map(|(i, item)| {
                                [if i == 3 { encoding.take() } else { None }, Some(item)]
                                    .into_iter()
                                    .flatten()
                            }),
                    )
                    .children(actions.into_iter().enumerate().flat_map(|(index, button)| {
                        if uses_device_sidebar && index == 5 {
                            [
                                uart_parameters.then(|| button.into_any_element()),
                                Some(waveform()),
                            ]
                        } else {
                            [Some(button.into_any_element()), None]
                        }
                        .into_iter()
                        .flatten()
                    }))
                    .children(board)
                    .children(reset),
            ),
    );
    if let Some(rx) = s
        .network
        .as_ref()
        .and_then(|link| link.rx_control(en, t, cx))
    {
        toolbar = toolbar.child(rx);
    }
    if !s.hardware {
        toolbar = toolbar.child(
            line()
                .w(px(viewport))
                .child(
                    action(
                        s,
                        Action::Timeout,
                        tr(
                            en,
                            if s.simulate_timeout {
                                "取消模拟超时"
                            } else {
                                "模拟发送超时"
                            },
                        ),
                        !s.online,
                        cx,
                    )
                    .ghost(),
                )
                .child(action(s, Action::Lost, tr(en, "模拟掉线"), !s.online, cx).ghost()),
        );
    }
    toolbar
}

pub(super) struct SidebarGroups {
    pub(super) connection: Div,
    pub(super) receive: Div,
}

pub(super) fn sidebar_groups(
    s: &Session,
    f: &Fields,
    t: &Tokens,
    en: bool,
    ui: &DeviceWorkspace,
    grid: session_sidebar::ActionGrid,
    cx: &mut Cx<'_>,
) -> SidebarGroups {
    let Controls {
        options,
        actions: [record, pause, clear, find, export, _config, connection],
        encoding,
    } = controls(s, f, t, en, ui, true, cx);
    let reset = rtt_reset_button(s, t, en, cx);
    let connection = div()
        .flex()
        .items_center()
        .gap(px(space::XS))
        .w_full()
        .child(div().flex_1().min_w_0().child(connection))
        .children(reset);
    if s.screen_visible() {
        let receive = grid.render([
            encoding,
            clear.into_any_element(),
            record.into_any_element(),
        ]);
        return SidebarGroups {
            connection: col().w_full().child(connection),
            receive,
        };
    }
    let [latest, display, ansi, stamp, scope, wrap, follow] = options;
    let actions = [display, ansi]
        .into_iter()
        .map(IntoElement::into_any_element)
        .chain(std::iter::once(encoding))
        .chain(
            [
                stamp, scope, wrap, follow, latest, record, pause, clear, find, export,
            ]
            .into_iter()
            .map(IntoElement::into_any_element),
        );
    let receive = col().min_w_0().child(grid.render(actions)).children(
        s.network
            .as_ref()
            .and_then(|link| link.sidebar_rx_control(en, t, cx)),
    );
    SidebarGroups {
        connection: col().w_full().child(connection),
        receive,
    }
}

#[cfg(all(test, feature = "fixture-driver"))]
#[gpui_kit::test]
fn rtt_reset_uses_actual_kit_toolbar_and_sidebar(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::{Render, base::Root, test::TestWindowExt as _};
    use janus_services::{AppService, ServiceMode, SessionKey};
    struct Probe {
        owner: Entity<JanusApp>,
        expanded: bool,
    }
    impl Render for Probe {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let expanded = self.expanded;
            self.owner.update(cx, |app, cx| {
                let ui = &app.devices_ui;
                let s = &ui.mock.sessions[&4242];
                let fields = &ui.fields[&4242];
                let t = Tokens::for_theme(ThemeMode::Light);
                if expanded {
                    sidebar_groups(
                        s,
                        fields,
                        &t,
                        true,
                        ui,
                        session_sidebar::ActionGrid::new(320., true),
                        cx,
                    )
                    .connection
                } else {
                    render(s, fields, &t, true, ui, cx)
                }
            })
        }
    }
    cx.update(|cx| gpui_kit::init(cx));
    let mut probe_handle = None;
    let handle = cx.open_window(
        gpui_kit::size(px(1000.), px(600.)),
        |w, cx: &mut Context<Root>| {
            let owner = cx.new(|cx| {
                JanusApp::new(
                    w,
                    cx,
                    AppService::with_mode(ServiceMode::Mock),
                    crate::pages::settings::Preferences::fixture(),
                )
            });
            owner.update(cx, |app, cx| {
                let mut s = Session::new(4242, "rtt", 0);
                s.hardware = true;
                s.epoch = 1;
                s.online = true;
                let mut link = super::network::Link::new(
                    SessionKey {
                        session_id: 4242,
                        epoch: 1,
                    },
                    "RTT software UI fixture".into(),
                );
                link.rtt_reset_capable = true;
                s.network = Some(link);
                app.devices_ui.workspace_width = 950.;
                app.devices_ui.create_fields(&s, w, cx);
                app.devices_ui.mock.sessions.insert(4242, s);
            });
            let probe = cx.new(|_| Probe {
                owner,
                expanded: false,
            });
            probe_handle = Some(probe.clone());
            Root::new(probe, w, cx)
        },
    );
    let probe = probe_handle.unwrap();
    cx.run_until_parked();
    for expanded in [false, true] {
        probe.update(cx, |p, cx| {
            p.expanded = expanded;
            cx.notify();
        });
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, w, _| {
            assert!(w.find("terminal-4242-Connection").visible());
            assert!(w.find("terminal-4242-RttResetReconnect").visible());
        })
        .unwrap();
    }
}

#[cfg(test)]
#[test]
fn terminal_glyphs_resolve_semantic_theme_states() {
    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        let t = Tokens::for_theme(mode);
        assert_eq!(toggle_ink(&t, false, false), t.ink);
        assert_eq!(toggle_ink(&t, true, false), t.accent);
        assert_eq!(toggle_ink(&t, false, true), t.ink_muted);
        assert_eq!(toggle_ink(&t, true, true), t.ink_muted);
    }
}

#[cfg(test)]
#[test]
fn ansi_label_is_exact_and_whitelisted() {
    assert_eq!(ansi_label(false), "ANSI/VT100 转义序列支持");
    assert_eq!(ansi_label(true), "ANSI/VT100 Escape Sequence Support");
    for label in [
        ansi_label(false),
        ansi_label(true),
        ansi_help(false),
        ansi_help(true),
    ] {
        assert!(include_str!("../../../../../docs/specs/ui-copy-whitelist.md").contains(label));
    }
}

impl DeviceWorkspace {
    pub(crate) fn smoke_hex_input(
        app: &Entity<JanusApp>,
        window: &mut Window,
        cx: &mut gpui_kit::App,
        verify: bool,
    ) {
        assert!(app.read(cx).is_mock());
        app.update(cx, |model, cx| {
            let ui = &mut model.devices_ui;
            let id = ui.active_tab("uart").unwrap();
            let epoch = ui.mock.sessions[&id].epoch;
            if verify {
                assert!(
                    ui.fields[&id]
                        .draft
                        .read(cx)
                        .value()
                        .eq_ignore_ascii_case("ABC")
                );
                ui.action(id, epoch, Action::Send, window, cx);
                let tx = ui.mock.sessions[&id]
                    .lines
                    .iter()
                    .rfind(|line| line.tx)
                    .unwrap();
                assert_eq!(tx.data, [0x0A, 0xBC]);
                assert!(ui.fields[&id].draft.read(cx).value().is_empty());
                ui.action(id, epoch, Action::Format(false), window, cx);
            } else {
                ui.action(id, epoch, Action::Format(true), window, cx);
                ui.fields[&id].draft.update(cx, |input, cx| {
                    input.replace_all("A zB_中文c", window, cx);
                });
            }
        });
        if verify {
            eprintln!("JANUS_HEX_DRAFT_OK filtered=true wire=0ABC");
        }
    }

    pub(crate) fn smoke_terminal_resize(
        app: &Entity<JanusApp>,
        window: &mut Window,
        cx: &mut gpui_kit::App,
        verify_tx: Option<u64>,
    ) -> u64 {
        if let Some(tx) = verify_tx {
            return app.update(cx, |model, cx| {
                let ui = &mut model.devices_ui;
                let id = ui.active_tab("uart").unwrap();
                let s = &ui.mock.sessions[&id];
                let screen = s.screen.as_ref().expect("VT100 remains active");
                let grid = screen.grid_size();
                assert!(grid.columns > 80 && grid.rows > 12,
                    "native viewport measured {}x{}", grid.columns, grid.rows);
                assert!(screen.observation.get() == Some((window.window_handle(), grid)));
                assert!(screen.smoke_starts_with("RESIZE-OK"), "sized grid keeps existing output");
                assert_eq!(s.tx, tx, "resize must not send any bytes");
                let epoch = s.epoch;
                ui.action(id, epoch, Action::TerminalScreen, window, cx);
                cx.notify();
                eprintln!("JANUS_VT100_VIEWPORT_OK cols={} rows={} deferred=true preserved=true no_tx=true", grid.columns, grid.rows);
                tx
            });
        }
        let before = app.update(cx, |model, cx| {
            model.goto(crate::Route::Uart);
            let ui = &mut model.devices_ui;
            assert!(ui.smoke_open_session("uart", window, cx));
            let id = ui.active_tab("uart").unwrap();
            let epoch = ui.mock.sessions[&id].epoch;
            assert!(!ui.mock.sessions[&id].screen_visible());
            ui.action(id, epoch, Action::Display(false), window, cx);
            ui.action(id, epoch, Action::TerminalScreen, window, cx);
            let s = ui.mock.sessions.get_mut(&id).unwrap();
            assert!(s.screen_visible());
            s.receive_chunk(epoch, b"RESIZE-OK", 0);
            cx.notify();
            s.tx
        });
        window.refresh();
        window.draw(cx).clear(cx);
        before
    }

    pub(crate) fn smoke_toolbar(
        app: &Entity<JanusApp>,
        window: &mut Window,
        cx: &mut gpui_kit::App,
    ) {
        let probe: Probe = Default::default();
        let focus = cx.focus_handle();
        probe.borrow_mut().timestamp = Some(focus.clone());
        let initial_language = app.read(cx).language;
        let original = app.read(cx).layout_probe.clone().unwrap();
        for lang in [Language::SimplifiedChinese, Language::English] {
            for wide in [true, false] {
                probe.borrow_mut().bounds.clear();
                let id = app.update(cx, |model, cx| {
                    model.set_language_choice(lang, cx);
                    model.goto(crate::Route::Uart);
                    // The hidden Windows fixture can render inside a narrower region
                    // than its OS window. Exercise the horizontal-scroll viewport.
                    model.layout_probe.as_mut().unwrap().1.0 =
                        if wide { original.1.0 } else { 500. };
                    let ui = &mut model.devices_ui;
                    assert!(ui.smoke_open_session("uart", window, cx));
                    let id = ui.active_tab("uart").unwrap();
                    ui.toolbar_probe = Some(probe.clone());
                    cx.notify();
                    id
                });
                window.refresh();
                window.draw(cx).clear(cx);
                {
                    let m = probe.borrow();
                    let bounds = &m.bounds;
                    assert_eq!(bounds.len(), TRACKS + OPTIONS);
                    let title = m
                        .title_switch
                        .expect("existing title icon is the sole VT100 switch");
                    assert!(!bounds.contains(&title));
                    for b in bounds {
                        assert!((f32::from(b.size.width) - TRACK).abs() <= 1.);
                        assert!(b.top() == bounds[0].top());
                    }
                    assert!(
                        bounds
                            .windows(2)
                            .all(|pair| pair[0].right() <= pair[1].left())
                    );
                }
                let before = app.read(cx).devices_ui.mock.sessions[&id].stamp;
                focus.focus(window, cx);
                window.refresh();
                window.draw(cx).clear(cx);
                assert!(focus.is_focused(window));
                let keystroke = gpui_kit::Keystroke::parse("space").unwrap();
                window.dispatch_keystroke(keystroke.clone(), cx);
                window.dispatch_event(
                    gpui_kit::PlatformInput::KeyUp(gpui_kit::KeyUpEvent { keystroke }),
                    cx,
                );
                window.refresh();
                window.draw(cx).clear(cx);
                assert_ne!(app.read(cx).devices_ui.mock.sessions[&id].stamp, before);
                for enabled in [true, false] {
                    app.update(cx, |model, cx| {
                        let ui = &mut model.devices_ui;
                        let session = ui.mock.sessions.get_mut(&id).unwrap();
                        let epoch = session.epoch;
                        if enabled {
                            session.ingest(
                                epoch,
                                false,
                                b"\x1b[31mANSI-RED\x1b[0m".to_vec(),
                                0,
                                String::new(),
                            );
                        }
                        ui.action(id, epoch, Action::Ansi, window, cx);
                        ui.sync_log("uart", &model.preferences, window, cx);
                        cx.notify();
                    });
                    window.refresh();
                    window.draw(cx).clear(cx);
                    let state = app.read(cx).devices_ui.fields[&id].log.editor.read(cx);
                    let text = state.value();
                    if enabled {
                        assert!(
                            state
                                .decorations()
                                .iter()
                                .any(|span| &text[span.range.clone()] == "ANSI-RED"
                                    && span.style.color.is_some())
                        );
                    } else {
                        assert!(state.decorations().is_empty());
                        assert!(text.contains("\x1b[31mANSI-RED\x1b[0m"));
                    }
                }
                if wide {
                    use gpui_kit::{
                        MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
                    };
                    let target = probe
                        .borrow()
                        .title_switch
                        .expect("UART VT100 title control")
                        .center();
                    let click = |target, window: &mut Window, cx: &mut gpui_kit::App| {
                        for e in [
                            PlatformInput::MouseMove(MouseMoveEvent {
                                position: target,
                                pressed_button: None,
                                modifiers: Default::default(),
                            }),
                            PlatformInput::MouseDown(MouseDownEvent {
                                button: MouseButton::Left,
                                position: target,
                                modifiers: Default::default(),
                                click_count: 1,
                                first_mouse: false,
                            }),
                            PlatformInput::MouseUp(MouseUpEvent {
                                button: MouseButton::Left,
                                position: target,
                                modifiers: Default::default(),
                                click_count: 1,
                            }),
                        ] {
                            window.dispatch_event(e, cx);
                        }
                        window.refresh();
                        window.draw(cx).clear(cx);
                    };
                    let display = |hex, window: &mut Window, cx: &mut gpui_kit::App| {
                        app.update(cx, |m, cx| {
                            let epoch = m.devices_ui.mock.sessions[&id].epoch;
                            m.devices_ui
                                .action(id, epoch, Action::Display(hex), window, cx);
                            cx.notify();
                        });
                        window.refresh();
                        window.draw(cx).clear(cx);
                    };
                    display(true, window, cx);
                    click(target, window, cx);
                    assert!(
                        !app.read(cx).devices_ui.mock.sessions[&id].screen_visible(),
                        "HEX mode must not activate the VT100 title switch"
                    );
                    display(false, window, cx);
                    let draft = app.read(cx).devices_ui.fields[&id].draft.clone();
                    let preserved = draft.read(cx).value().to_string();
                    draft.update(cx, |d, cx| d.set_value("VT100 draft", window, cx));
                    let composer: ComposerProbe = Default::default();
                    app.update(cx, |m, cx| {
                        m.devices_ui.composer_probe = Some(composer.clone());
                        cx.notify();
                    });
                    window.refresh();
                    window.draw(cx).clear(cx);
                    assert!(composer.get().is_some());
                    composer.set(None);
                    click(target, window, cx);
                    assert!(composer.get().is_none(), "hidden draft must not render");
                    assert_eq!(
                        probe.borrow().bounds.len(),
                        4,
                        "raw-log controls and duplicate VT100 toggle must not render in VT100"
                    );
                    let push = |name: &str,
                                text: Option<&str>,
                                window: &mut Window,
                                cx: &mut gpui_kit::App| {
                        window.dispatch_event(
                            PlatformInput::KeyDown(gpui_kit::KeyDownEvent {
                                keystroke: gpui_kit::Keystroke {
                                    key: name.into(),
                                    key_char: text.map(str::to_owned),
                                    modifiers: Default::default(),
                                },
                                is_held: false,
                                prefer_character_input: false,
                            }),
                            cx,
                        );
                    };
                    // Entering the screen focuses it automatically; move
                    // focus away first to prove the empty canvas is clickable.
                    let screen_focus = app.read(cx).devices_ui.fields[&id].screen_focus.clone();
                    focus.focus(window, cx);
                    assert!(!screen_focus.is_focused(window));
                    window.refresh();
                    window.draw(cx).clear(cx);
                    assert!(probe.borrow().terminal_cursor.is_none());
                    let viewport = probe
                        .borrow()
                        .terminal_viewport
                        .expect("painted VT100 viewport");
                    {
                        let m = probe.borrow();
                        let parent = m.terminal_parent.expect("terminal parent header extent");
                        let frame = m.terminal_frame.expect("terminal frame extent");
                        assert!(
                            (f32::from(frame.left() - parent.left()) - space::SM).abs() <= 1.,
                            "VT100 left inset"
                        );
                        assert!(
                            (f32::from(parent.right() - frame.right()) - space::SM).abs() <= 1.,
                            "VT100 right inset"
                        );
                    }
                    let before = app.read(cx).devices_ui.mock.sessions[&id].tx;
                    click(
                        gpui_kit::point(
                            viewport.right() - px(space::SM),
                            viewport.bottom() - px(space::SM),
                        ),
                        window,
                        cx,
                    );
                    assert!(screen_focus.is_focused(window));
                    assert_eq!(
                        probe.borrow().terminal_cursor.is_some(),
                        window.is_window_active(),
                        "inactive OS windows must not paint an input caret",
                    );
                    assert_eq!(app.read(cx).devices_ui.mock.sessions[&id].tx, before);
                    app.update(cx, |app, cx| {
                        let epoch = app.devices_ui.mock.sessions[&id].epoch;
                        app.console_action(id, epoch, Action::Send, window, cx);
                        app.console_action(id, epoch, Action::StartRepeat, window, cx);
                        app.screen_key(
                            id,
                            epoch.wrapping_add(1),
                            &gpui_kit::Keystroke {
                                key: "s".into(),
                                key_char: Some("s".into()),
                                modifiers: Default::default(),
                            },
                            window,
                            cx,
                        );
                        assert!(app.devices_ui.fields[&id].repeat.is_none());
                        assert_eq!(app.devices_ui.mock.sessions[&id].tx, before);
                    });
                    assert!(window.dispatch_keystroke(
                        gpui_kit::Keystroke {
                            key: "a".into(),
                            key_char: Some("A".into()),
                            modifiers: Default::default()
                        },
                        cx,
                    ));
                    push("enter", None, window, cx);
                    let s = &app.read(cx).devices_ui.mock.sessions[&id];
                    assert_eq!(s.tx, before + 2);
                    let mut sent = s.lines.iter().rev().filter(|line| line.tx);
                    assert_eq!(sent.next().unwrap().data, b"\r");
                    assert_eq!(sent.next().unwrap().data, b"A");

                    // Replay native editor callbacks against the actual app
                    // handler. This is not a physical IME keyboard test.
                    use gpui_kit::InputHandler;
                    let (ime, hooks, encoding) = app.update(cx, |app, cx| {
                        assert!(app.is_mock());
                        #[cfg(windows)]
                        {
                            let typography = TerminalType::applied(&app.preferences, cx);
                            let system = cx.text_system();
                            let font =
                                system.resolve_font(&gpui_kit::font(typography.family.clone()));
                            let measure =
                                |ch| system.advance(font, px(typography.size), ch).unwrap().width;
                            let m = measure('M');
                            assert!(m > px(0.));
                            assert!((f32::from(m - measure('i'))).abs() < 0.5);
                            assert!((f32::from(m - measure('W'))).abs() < 0.5);
                            eprintln!("JANUS_VT100_MONO_OK {} width={m:?}", typography.family);
                        }
                        let s = &app.devices_ui.mock.sessions[&id];
                        let screen = s.screen.as_ref().unwrap();
                        (
                            screen.ime.clone(),
                            super::screen_ime_hooks(s, screen, cx),
                            s.effective_encoding(),
                        )
                    });
                    let mut handler =
                        ime.handler(&screen_focus, viewport, &hooks, window.window_handle());
                    let before_ime = app.read(cx).devices_ui.mock.sessions[&id].tx;
                    handler.replace_and_mark_text_in_range(None, "ni", Some(2..2), window, cx);
                    assert_eq!(handler.marked_text_range(window, cx), Some(0..2));
                    assert_eq!(handler.bounds_for_range(2..2, window, cx), Some(viewport));
                    for key in ["enter", "left", "backspace", "tab"] {
                        push(key, None, window, cx);
                        assert!(
                            screen_focus.is_focused(window),
                            "candidate key {key} moved focus"
                        );
                        assert_eq!(
                            handler.marked_text_range(window, cx),
                            Some(0..2),
                            "candidate key {key} detached native handler"
                        );
                    }
                    assert_eq!(app.read(cx).devices_ui.mock.sessions[&id].tx, before_ime);
                    handler.unmark_text(window, cx);
                    handler.replace_and_mark_text_in_range(None, "ni", None, window, cx);
                    handler.replace_text_in_range(None, "", window, cx);
                    assert_eq!(handler.marked_text_range(window, cx), None);
                    handler.paste(
                        gpui_kit::ClipboardItem::new_string("ignored".into()),
                        window,
                        cx,
                    );
                    assert_eq!(app.read(cx).devices_ui.mock.sessions[&id].tx, before_ime);
                    let expected = encoding.encode("中").unwrap();
                    for _ in 0..2 {
                        handler.replace_and_mark_text_in_range(None, "zhong", None, window, cx);
                        handler.replace_text_in_range(None, "中", window, cx);
                    }
                    let s = &app.read(cx).devices_ui.mock.sessions[&id];
                    assert_eq!(s.tx, before_ime + (2 * expected.len()) as u64);
                    assert!(
                        s.lines
                            .iter()
                            .rev()
                            .filter(|line| line.tx)
                            .take(2)
                            .all(|line| line.data == expected)
                    );
                    handler.replace_and_mark_text_in_range(None, "stale", None, window, cx);
                    focus.focus(window, cx);
                    window.refresh();
                    window.draw(cx).clear(cx);
                    screen_focus.focus(window, cx);
                    window.refresh();
                    window.draw(cx).clear(cx);
                    handler.replace_text_in_range(None, "stale", window, cx);
                    assert_eq!(
                        app.read(cx).devices_ui.mock.sessions[&id].tx,
                        before_ime + (2 * expected.len()) as u64
                    );
                    let mut handler =
                        ime.handler(&screen_focus, viewport, &hooks, window.window_handle());
                    handler.replace_and_mark_text_in_range(None, "pending", None, window, cx);
                    assert_eq!(handler.marked_text_range(window, cx), Some(0..7));
                    app.update(cx, |app, cx| {
                        // Leave and return in one event-loop update, without
                        // giving the old terminal node a farewell repaint.
                        app.goto(crate::Route::Home);
                        app.goto(crate::Route::Uart);
                        cx.notify();
                    });
                    assert!(!ime.is_marked(window.window_handle()));
                    handler.replace_text_in_range(None, "late route", window, cx);
                    assert_eq!(
                        app.read(cx).devices_ui.mock.sessions[&id].tx,
                        before_ime + (2 * expected.len()) as u64
                    );
                    eprintln!(
                        "JANUS_VT100_IME_OK {lang:?} preedit_only=true commit_once=true cancel=true stale_focus=true stale_route=true"
                    );
                    app.update(cx, |model, cx| {
                        let s = model.devices_ui.mock.sessions.get_mut(&id).unwrap();
                        assert!(s.screen_visible());
                        let before = s.tx;
                        s.receive_chunk(
                            s.epoch,
                            b"before\r\x1b[2K\x1b[31mVT100-SENTINEL\x1b[0m\x1b[6n",
                            0,
                        );
                        assert_eq!(s.tx, before);
                        assert!(
                            s.screen
                                .as_ref()
                                .unwrap()
                                .smoke_starts_with("VT100-SENTINEL")
                        );
                        cx.notify();
                    });
                    window.refresh();
                    window.draw(cx).clear(cx);
                    let point =
                        viewport.origin + gpui_kit::point(px(space::HAIRLINE), px(space::HAIRLINE));
                    let before_select = app.read(cx).devices_ui.mock.sessions[&id].tx;
                    window.dispatch_event(
                        PlatformInput::MouseDown(MouseDownEvent {
                            button: MouseButton::Left,
                            position: point,
                            modifiers: Default::default(),
                            click_count: 2,
                            first_mouse: false,
                        }),
                        cx,
                    );
                    window.dispatch_event(
                        PlatformInput::MouseUp(MouseUpEvent {
                            button: MouseButton::Left,
                            position: point,
                            modifiers: Default::default(),
                            click_count: 2,
                        }),
                        cx,
                    );
                    let s = &app.read(cx).devices_ui.mock.sessions[&id];
                    assert_eq!(s.tx, before_select);
                    assert_eq!(
                        s.screen.as_ref().unwrap().copy_selection().as_deref(),
                        Some("VT100")
                    );
                    eprintln!(
                        "JANUS_VT100_SELECTION_OK {lang:?} double_click=true no_tx=true caret_gate=true"
                    );
                    let leave = probe
                        .borrow()
                        .title_switch
                        .expect("VT100 title control remains available")
                        .center();
                    click(leave, window, cx);
                    assert!(
                        composer.get().is_some(),
                        "draft composer should render after leaving VT100"
                    );
                    app.update(cx, |m, _| m.devices_ui.composer_probe = None);
                    assert!(!app.read(cx).devices_ui.mock.sessions[&id].screen_visible());
                    let before = app.read(cx).devices_ui.mock.sessions[&id].tx;
                    push("b", Some("B"), window, cx);
                    assert_eq!(app.read(cx).devices_ui.mock.sessions[&id].tx, before);
                    assert_eq!(draft.read(cx).value(), "VT100 draft");
                    draft.update(cx, |d, cx| d.set_value(preserved, window, cx));
                    eprintln!(
                        "JANUS_VT100_SCREEN_OK {lang:?} no_reply=true keyboard=true draft=true blank_focus=true"
                    );
                }
                eprintln!("JANUS_TOOLBAR_GRID_OK {lang:?} wide={wide} single=true keyboard=ok");
            }
        }
        app.update(cx, |model, cx| {
            model.layout_probe = Some(original);
            model.devices_ui.toolbar_probe = None;
            model.set_language_choice(initial_language, cx);
            cx.notify();
        });
    }
}
