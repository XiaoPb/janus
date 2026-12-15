//! One fixed-track terminal toolbar. Very narrow viewports can pan horizontally.
use super::*;

const TRACKS: usize = 7;
const TRACK: f32 = control::TERMINAL;
const OPTIONS: usize = 8;

fn width(count: usize) -> f32 {
    TRACK * count as f32 + space::SM * count.saturating_sub(1) as f32
}

fn visible_width(workspace: f32) -> f32 {
    (workspace - 2. * (space::MD + space::HAIRLINE)).clamp(TRACK, width(TRACKS + OPTIONS))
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
    bounds: Vec<NativeBox>,
    timestamp: Option<FocusHandle>,
}
pub(super) type Probe = std::rc::Rc<std::cell::RefCell<ToolbarMeasurement>>;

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

fn toolbar_icon_button(s: &Session, action: Action, label: &str, glyph: Icon) -> Button {
    Button::new(action_id(s.id, action))
        .small()
        .ghost()
        .p_0()
        .size(px(TRACK))
        .flex_shrink_0()
        .accessibility_label(label.to_owned())
        .tooltip(label.to_owned())
        .child(glyph.size(px(control::INLINE_ICON)))
}

fn icon(
    s: &Session,
    action: Action,
    label: &str,
    glyph: IconId,
    disabled: bool,
    cx: &mut Cx<'_>,
) -> Button {
    let b = toolbar_icon_button(s, action, label, Icon::new(glyph));
    attach_terminal_action(b, s, action, disabled, cx)
}

pub(super) fn encoding_menu(s: &Session, en: bool, cx: &mut Cx<'_>) -> AnyElement {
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
    Button::new(("terminal-encoding", id))
        .small()
        .ghost()
        .p_0()
        .size(px(TRACK))
        .flex_shrink_0()
        .accessibility_label(label)
        .tooltip(format!("{label} · {}", current.label()))
        .child(Icon::new(IconId::Language).size(px(control::INLINE_ICON)))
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
                                    s.encoding = encoding;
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
    cx: &mut Cx<'_>,
) -> Controls {
    let probe = ui.toolbar_probe.as_ref();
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
    let ansi_ink = if s.display_hex {
        t.ink_muted
    } else if s.ansi {
        t.accent
    } else {
        t.ink
    };
    let ansi = toolbar_icon_button(
        s,
        Action::Ansi,
        l("ANSI 颜色", "ANSI colors"),
        Icon::new(IconId::Palette).text_color(rgb(ansi_ink)),
    )
    .toggled(s.ansi && !s.display_hex);
    let ansi = attach_terminal_action(ansi, s, Action::Ansi, s.display_hex, cx);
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
        encoding: encoding_menu(s, en, cx),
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
    } = controls(s, f, t, en, ui, cx);
    let probe = ui.toolbar_probe.as_ref();
    let mut encoding = Some(encoding);
    let mut toolbar = div()
        .flex()
        .flex_col()
        .gap(px(space::XS))
        .min_w_0()
        .max_w_full();
    let viewport = visible_width(ui.workspace_width);
    toolbar = toolbar.child(
        div()
            .id(("terminal-actions", s.id))
            .w(px(viewport))
            .max_w_full()
            .h(px(TRACK))
            .overflow_x_scroll()
            .child(
                tracked_row(probe)
                    .w(px(width(TRACKS + OPTIONS)))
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
                    .children(actions),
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
    cx: &mut Cx<'_>,
) -> SidebarGroups {
    let Controls {
        options,
        actions: [record, pause, clear, find, export, config, connection],
        encoding,
    } = controls(s, f, t, en, ui, cx);
    let [latest, display, ansi, stamp, scope, wrap, follow] = options;
    let receive = col()
        .min_w_0()
        .child(
            row()
                .flex_wrap()
                .child(display)
                .child(ansi)
                .child(encoding)
                .child(stamp)
                .child(scope)
                .child(wrap)
                .child(follow)
                .child(latest)
                .child(record)
                .child(pause)
                .child(clear)
                .child(find)
                .child(export),
        )
        .children(
            s.network
                .as_ref()
                .and_then(|link| link.rx_control(en, t, cx)),
        );
    SidebarGroups {
        connection: row().flex_wrap().child(config).child(connection),
        receive,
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
