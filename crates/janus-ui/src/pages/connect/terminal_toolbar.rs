//! Shared icon tracks for both terminal-toolbar rows.
use super::*;

const TRACKS: usize = 8;
const TRACK: f32 = control::TERMINAL;

pub(super) type Probe = std::rc::Rc<std::cell::RefCell<[Vec<NativeBox>; 2]>>;

fn tracked_row(index: usize, probe: Option<&Probe>) -> Div {
    let row = row();
    if let Some(probe) = probe.cloned() {
        row.on_children_prepainted(move |bounds, _, _| {
            probe.borrow_mut()[index] = bounds.to_vec();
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
    probe: Option<&Probe>,
    cx: &mut Cx<'_>,
) -> Div {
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
        b(Action::Clear, l("清屏", "Clear"), IconId::Clear, false, cx),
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
    let width = TRACK * TRACKS as f32 + space::SM * (TRACKS - 1) as f32;
    let mut toolbar = div().flex().flex_col().gap(px(space::XS)).max_w_full();
    toolbar = toolbar.child(tracked_row(0, probe).w(px(width)).children(actions));
    if s.extras {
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
                if s.display_hex {
                    IconId::Hash
                } else {
                    IconId::TextMode
                },
                false,
                cx,
            )
            .toggled(s.display_hex),
            b(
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
            .toggled(s.stamp),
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
            .toggled(s.scroll),
        ];
        toolbar = toolbar.child(
            line()
                .gap_x(px(space::SM))
                .gap_y(px(space::XS))
                .child(tracked_row(1, probe).w(px(width)).children(options))
                .children(
                    s.network
                        .as_ref()
                        .and_then(|link| link.rx_control(en, t, cx)),
                ),
        );
        if !s.hardware {
            toolbar = toolbar.child(
                line()
                    .w(px(width))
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
        let initial = app.read(cx).language;
        let mut prior: Option<f32> = None;
        for lang in [Language::SimplifiedChinese, Language::English] {
            app.update(cx, |model, cx| {
                model.set_language_choice(lang, cx);
                model.goto(crate::Route::Uart);
                let ui = &mut model.devices_ui;
                assert!(ui.smoke_open_session("uart", window, cx));
                let id = ui.active_tab("uart").unwrap();
                ui.mock.sessions.get_mut(&id).unwrap().extras = true;
                ui.toolbar_probe = Some(probe.clone());
                cx.notify();
            });
            window.refresh();
            window.draw(cx).clear(cx);
            let rows = probe.borrow();
            assert_eq!(rows[0].len(), TRACKS);
            assert_eq!(rows[1].len(), 6);
            for (action, option) in rows[0].iter().zip(&rows[1]) {
                assert!((f32::from(action.left()) - f32::from(option.left())).abs() <= 1.);
                assert!((f32::from(action.size.width) - TRACK).abs() <= 1.);
                assert!((f32::from(option.size.width) - TRACK).abs() <= 1.);
                assert!(option.top() > action.top());
            }
            let x = f32::from(rows[0][0].left());
            if let Some(prior) = prior {
                assert!(
                    (x - prior).abs() <= 1.,
                    "localized toolbar origin: {prior} vs {x}"
                );
            }
            prior = Some(x);
            eprintln!(
                "JANUS_TOOLBAR_GRID_OK {lang:?} tracks={TRACKS} options={}",
                rows[1].len()
            );
        }
        app.update(cx, |model, cx| {
            model.devices_ui.toolbar_probe = None;
            model.set_language_choice(initial, cx);
            cx.notify();
        });
    }
}
