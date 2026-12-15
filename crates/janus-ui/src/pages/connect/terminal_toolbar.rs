//! Shared icon tracks for both terminal-toolbar rows.
use super::*;

const TRACKS: usize = 8;
const TRACK: f32 = control::TERMINAL;
const OPTIONS: usize = 6;

fn width(count: usize) -> f32 {
    TRACK * count as f32 + space::SM * count.saturating_sub(1) as f32
}

fn one_row(workspace: f32) -> bool {
    workspace >= width(TRACKS + OPTIONS) + 2. * (space::MD + space::HAIRLINE)
}

fn format_icon(hex: bool) -> IconId {
    if hex { IconId::Hash } else { IconId::TextMode }
}

pub(super) fn send_mode(s: &Session, height: f32, en: bool, cx: &mut Cx<'_>) -> Button {
    let tooltip = match (s.send_hex, en) {
        (true, true) => "Send HEX, switch to text",
        (false, true) => "Send text, switch to HEX",
        (true, false) => "发送 HEX，切换为文本",
        (false, false) => "发送文本，切换为 HEX",
    };
    icon(
        s,
        Action::Format(!s.send_hex),
        tooltip,
        format_icon(s.send_hex),
        false,
        cx,
    )
    .h(px(height))
    .accessibility_label(if en { "Send as HEX" } else { "以 HEX 发送" })
    .toggled(s.send_hex)
}

#[derive(Default)]
pub(super) struct ToolbarMeasurement {
    rows: [Vec<NativeBox>; 2],
    timestamp: Option<FocusHandle>,
}
pub(super) type Probe = std::rc::Rc<std::cell::RefCell<ToolbarMeasurement>>;

fn tracked_row(index: usize, probe: Option<&Probe>) -> Div {
    let row = row();
    if let Some(probe) = probe.cloned() {
        row.on_children_prepainted(move |bounds, _, _| {
            probe.borrow_mut().rows[index] = bounds.to_vec();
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

fn icon(
    s: &Session,
    action: Action,
    label: &str,
    glyph: IconId,
    disabled: bool,
    cx: &mut Cx<'_>,
) -> Button {
    let b = Button::new(action_id(s.id, action))
        .small()
        .ghost()
        .p_0()
        .size(px(TRACK))
        .flex_shrink_0()
        .accessibility_label(label.to_owned())
        .tooltip(label.to_owned())
        .child(Icon::new(glyph).size(px(control::INLINE_ICON)));
    attach_terminal_action(b, s, action, disabled, cx)
}

pub(super) fn render(
    s: &Session,
    f: &Fields,
    t: &Tokens,
    en: bool,
    ui: &DeviceWorkspace,
    cx: &mut Cx<'_>,
) -> Div {
    let probe = ui.toolbar_probe.as_ref();
    let single = one_row(ui.workspace_width);
    let l = |zh, english| if en { english } else { zh };
    let b = |action, label, glyph, disabled, cx: &mut Cx<'_>| {
        icon(s, action, label, glyph, disabled, cx)
    };
    let paused = s.paused.is_some();
    let searching = f.tools.finding;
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
    let mut connection = b(
        Action::Connection,
        if s.network.is_some() && !s.online {
            l("已断开", "Disconnected")
        } else {
            tr(en, connection_action(s))
        },
        match (s.online, s.listener()) {
            (true, false) => IconId::Disconnect,
            (true, true) => IconId::Pause,
            (false, _) => IconId::Retry,
        },
        connection_disabled,
        cx,
    );
    if s.online && !s.listener() && !connection_disabled {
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
        b(
            Action::Find,
            if searching {
                l("收起查找", "Close find")
            } else {
                l("查找", "Find")
            },
            if searching {
                IconId::SearchOff
            } else {
                IconId::Search
            },
            false,
            cx,
        )
        .toggled(searching),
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
            Action::Extra,
            if s.extras {
                l("收起选项", "Hide options")
            } else {
                l("显示选项", "Show options")
            },
            if s.extras {
                IconId::OptionsUp
            } else {
                IconId::Expand
            },
            false,
            cx,
        )
        .toggled(s.extras),
        b(
            Action::Config,
            l("参数", "Parameters"),
            IconId::Settings,
            false,
            cx,
        ),
        connection,
    ];
    let action_width = width(TRACKS);
    let mut toolbar = div().flex().flex_col().gap(px(space::XS)).max_w_full();
    if s.extras {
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
        if single {
            toolbar = toolbar.child(
                tracked_row(0, probe)
                    .w(px(width(TRACKS + OPTIONS)))
                    .children(actions)
                    .children(options),
            );
        } else {
            toolbar = toolbar
                .child(tracked_row(0, probe).w(px(action_width)).children(actions))
                .child(tracked_row(1, probe).w(px(action_width)).children(options));
        }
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
                    .w(px(action_width))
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
    } else {
        toolbar = toolbar.child(
            tracked_row(0, probe)
                .w(px(if single {
                    width(TRACKS + OPTIONS)
                } else {
                    action_width
                }))
                .children(actions),
        );
    }
    toolbar
}

impl DeviceWorkspace {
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
            for single in [true, false] {
                probe.borrow_mut().rows = Default::default();
                let id = app.update(cx, |model, cx| {
                    model.set_language_choice(lang, cx);
                    model.goto(crate::Route::Uart);
                    // The hidden Windows fixture can render inside a narrower region
                    // than its OS window. Exercise the breakpoint in both languages.
                    model.layout_probe.as_mut().unwrap().1.0 =
                        if single { original.1.0 } else { 500. };
                    let ui = &mut model.devices_ui;
                    assert!(ui.smoke_open_session("uart", window, cx));
                    let id = ui.active_tab("uart").unwrap();
                    ui.mock.sessions.get_mut(&id).unwrap().extras = true;
                    ui.toolbar_probe = Some(probe.clone());
                    cx.notify();
                    id
                });
                window.refresh();
                window.draw(cx).clear(cx);
                {
                    let m = probe.borrow();
                    let [primary, options] = &m.rows;
                    assert_eq!(
                        primary.len(),
                        if single { TRACKS + OPTIONS } else { TRACKS }
                    );
                    assert_eq!(options.len(), if single { 0 } else { OPTIONS });
                    for b in primary.iter().chain(options) {
                        assert!((f32::from(b.size.width) - TRACK).abs() <= 1.);
                    }
                    for (a, o) in primary.iter().zip(options) {
                        assert!((f32::from(a.left()) - f32::from(o.left())).abs() <= 1.);
                        assert!(o.top() > a.top());
                    }
                    if single {
                        assert!(primary.iter().all(|b| b.top() == primary[0].top()));
                    }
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
                eprintln!("JANUS_TOOLBAR_GRID_OK {lang:?} single={single} keyboard=ok");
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
