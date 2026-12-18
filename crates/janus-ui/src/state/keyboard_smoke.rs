//! Hidden windows only. This sends GPUI events directly into this App's
//! window; it never synthesizes OS events or reads the Windows clipboard.
use crate::{JanusApp, Route};
use gpui_kit::{App, Entity, FocusHandle, Global, Keystroke, Window};

fn draw(window: &mut Window, cx: &mut App) {
    window.refresh();
    window.draw(cx).clear(cx);
}

fn press(window: &mut Window, cx: &mut App, key: &'static str) {
    window.dispatch_keystroke(Keystroke::parse(key).expect("valid smoke key"), cx);
    draw(window, cx);
}

pub(crate) fn initial_search(app: &Entity<JanusApp>, window: &mut Window, cx: &mut App) {
    draw(window, cx);
    press(window, cx, "ctrl-k");
    assert!(app.read(cx).searching, "Ctrl+K before any child gets focus");
    press(window, cx, "escape");
    assert!(!app.read(cx).searching);
    assert!(app.read(cx).input.shell.is_focused(window));
    window.blur(cx);
    draw(window, cx);
    press(window, cx, "ctrl-k");
    assert!(app.read(cx).searching, "Ctrl+K after losing child focus");
    assert!(
        app.read(cx)
            .input
            .search_dialog
            .contains_focused(window, cx)
    );
    press(window, cx, "escape");
    assert!(app.read(cx).input.shell.is_focused(window));
    eprintln!("JANUS_KEYBOARD startup_search=ok unfocused_search=ok");
}

pub(crate) fn search_header(app: &Entity<JanusApp>, window: &mut Window, cx: &mut App) {
    for compact in [false, true] {
        app.update(cx, |m, cx| {
            m.rail.compact = compact;
            cx.notify();
        });
        draw(window, cx);
        let m = app.read(cx);
        let probe = m.layout_probe.as_ref().expect("search layout probe");
        probe.check_search_trigger(window);
        probe.check_toggle(window, m.rail.width(), compact);
        press(window, cx, "ctrl-k");
        draw(window, cx);
        assert!(app.read(cx).searching);
        app.read(cx)
            .layout_probe
            .as_ref()
            .unwrap()
            .check_search_center(window);
        press(window, cx, "escape");
        assert!(!app.read(cx).searching);
        let point = app
            .read(cx)
            .layout_probe
            .as_ref()
            .unwrap()
            .search_input_center();
        window.dispatch_event(
            gpui_kit::PlatformInput::MouseDown(gpui_kit::MouseDownEvent {
                button: gpui_kit::MouseButton::Left,
                position: point,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        window.dispatch_event(
            gpui_kit::PlatformInput::MouseUp(gpui_kit::MouseUpEvent {
                button: gpui_kit::MouseButton::Left,
                position: point,
                modifiers: Default::default(),
                click_count: 1,
            }),
            cx,
        );
        draw(window, cx);
        assert!(
            app.read(cx).searching,
            "click reopens the same field after Escape"
        );
        press(window, cx, "escape");
        assert!(!app.read(cx).searching);
    }
    eprintln!("JANUS_SEARCH_HEADER_OK expanded/compact");
}

fn main_rail_drag(app: &Entity<JanusApp>, window: &mut Window, cx: &mut App) {
    use crate::state::navigation::COMPACT_WIDTH;
    use crate::ui::design::{shell, space};
    use gpui_kit::{
        MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, point, px,
    };

    let position = |x| point(px(x), px(120.));
    let down = |x| {
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position: position(x),
            modifiers: Default::default(),
            click_count: 1,
            first_mouse: false,
        })
    };
    let drag = |x, pressed_button| {
        PlatformInput::MouseMove(MouseMoveEvent {
            position: position(x),
            pressed_button,
            modifiers: Default::default(),
        })
    };
    let held = |x| drag(x, Some(MouseButton::Left));
    let up = |x| {
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position: position(x),
            modifiers: Default::default(),
            click_count: 1,
        })
    };
    let send = |event, window: &mut Window, cx: &mut App| {
        window.dispatch_event(event, cx);
        draw(window, cx);
    };
    let check = |width, compact, window: &Window, cx: &App| {
        let m = app.read(cx);
        assert_eq!((m.rail.width(), m.rail.compact), (width, compact));
        m.layout_probe
            .as_ref()
            .unwrap()
            .check_toggle(window, width, compact);
    };

    let snap = shell::RAIL_SNAP_THRESHOLD;
    let fitted = app.read(cx).rail.intrinsic_width();
    let startup = app.read(cx).preferences.applied().main_sidebar_expanded;
    let fit_edge = fitted - space::XXS;
    let collapse_at = fit_edge - snap;
    let compact_grip = COMPACT_WIDTH - space::XXS;
    let preferred = fitted + space::PAGE;
    app.update(cx, |m, cx| {
        m.rail.resize(preferred);
        cx.notify();
    });
    draw(window, cx);
    send(down(preferred - space::XXS), window, cx);
    send(held(fit_edge), window, cx);
    check(fitted, false, window, cx);
    send(held(collapse_at), window, cx);
    check(COMPACT_WIDTH, true, window, cx);
    assert!(app.read(cx).rail.resizing());
    send(held(fit_edge - space::HAIRLINE), window, cx);
    check(COMPACT_WIDTH, true, window, cx);
    send(held(fit_edge), window, cx);
    check(fitted, false, window, cx);
    send(held(fit_edge + space::MD), window, cx);
    check(fitted + space::MD, false, window, cx);
    send(up(-space::SM), window, cx);
    assert!(!app.read(cx).rail.resizing(), "release outside the window");
    send(held(fit_edge + space::XXL), window, cx);
    check(fitted + space::MD, false, window, cx);

    send(down(fit_edge + space::MD), window, cx);
    send(held(collapse_at), window, cx);
    check(COMPACT_WIDTH, true, window, cx);
    send(up(collapse_at), window, cx);
    send(down(compact_grip), window, cx);
    assert!(
        app.read(cx).rail.resizing(),
        "compact rail exposes a real hit target"
    );
    send(held(compact_grip + snap), window, cx);
    check(fitted, false, window, cx);
    press(window, cx, "escape");
    assert!(!app.read(cx).rail.resizing(), "Escape ends the held drag");
    send(held(compact_grip + snap + space::PAGE), window, cx);
    check(fitted, false, window, cx);

    send(down(fit_edge), window, cx);
    assert!(app.read(cx).rail.resizing());
    send(drag(fit_edge + space::PAGE, None), window, cx);
    assert!(
        !app.read(cx).rail.resizing(),
        "missing button-up recovers on motion"
    );
    check(fitted, false, window, cx);
    assert_eq!(
        app.read(cx).preferences.applied().main_sidebar_expanded,
        startup,
        "drag does not update the startup preference"
    );
    eprintln!(
        "JANUS_MAIN_RAIL_DRAG_OK collapse=true compact_grip=true rebase=true release=true escape=true"
    );
}

pub(crate) fn exercise(app: &Entity<JanusApp>, window: &mut Window, cx: &mut App) {
    assert!(app.read(cx).is_mock());

    // Exercise a single live window across the header's responsive breakpoint,
    // including collapse and restore after resizing to a non-default width.
    let fitted = app.read(cx).rail.intrinsic_width();
    for (width, expected) in [
        (Some(0.), fitted),
        (Some(fitted * 2.), fitted * 2.),
        (Some(999.), fitted * 2.),
        (Some(fitted + 32.), fitted + 32.),
        (None, 56.),
        (None, fitted + 32.),
    ] {
        if let Some(width) = width {
            app.update(cx, |m, cx| {
                m.rail.compact = false;
                m.rail.resize(width);
                m.goto(Route::Home);
                cx.notify();
            });
        } else if app.read(cx).rail.compact {
            app.read(cx).input.toggle.clone().focus(window, cx);
            draw(window, cx);
            let keystroke = Keystroke::parse("enter").unwrap();
            window.dispatch_keystroke(keystroke.clone(), cx);
            window.dispatch_event(
                gpui_kit::PlatformInput::KeyUp(gpui_kit::KeyUpEvent { keystroke }),
                cx,
            );
        } else {
            // Click outside the navigation column, 2px inside the hit target.
            use gpui_kit::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, point, px};
            let position = point(px(app.read(cx).rail.width() + 13.), px(24.));
            for event in [
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers: Default::default(),
                    click_count: 1,
                }),
            ] {
                window.dispatch_event(event, cx);
                draw(window, cx);
            }
        }
        draw(window, cx);
        let m = app.read(cx);
        m.layout_probe
            .as_ref()
            .unwrap()
            .check_toggle(window, expected, m.rail.compact);
    }
    {
        use gpui_kit::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, point, px};
        let position = point(px(app.read(cx).rail.width() - 2.), px(120.));
        for click_count in [1, 2] {
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers: Default::default(),
                    click_count,
                    first_mouse: false,
                }),
                cx,
            );
            assert_eq!(app.read(cx).rail.resizing(), click_count == 1);
            window.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position,
                    modifiers: Default::default(),
                    click_count,
                }),
                cx,
            );
            draw(window, cx);
        }
        assert_eq!(app.read(cx).rail.width(), fitted);
    }
    main_rail_drag(app, window, cx);
    for compact in [false, true] {
        app.update(cx, |m, cx| {
            m.rail.compact = compact;
            m.goto(Route::Home);
            cx.notify();
        });
        draw(window, cx);
        app.read(cx)
            .input
            .module(Route::Home)
            .clone()
            .focus(window, cx);
        draw(window, cx);
        press(window, cx, "down");
        assert!(
            app.read(cx).input.module(Route::Uart).is_focused(window),
            "rail down"
        );
        press(window, cx, "end");
        assert!(
            app.read(cx)
                .input
                .module(Route::Settings)
                .is_focused(window),
            "rail end"
        );
        press(window, cx, "home");
        assert!(
            app.read(cx).input.module(Route::Home).is_focused(window),
            "rail home"
        );
        press(window, cx, "ctrl-k");
        assert!(
            app.read(cx).searching,
            "search must open in the local window"
        );
        app.read(cx)
            .layout_probe
            .as_ref()
            .unwrap()
            .check_search_center(window);
        press(window, cx, "escape");
        assert!(!app.read(cx).searching, "Esc closes search");
        assert!(
            app.read(cx).input.module(Route::Home).is_focused(window),
            "restore focus after search"
        );
        press(window, cx, "ctrl-k");
        press(window, cx, "down");
        assert_eq!(app.read(cx).input.search_cursor, 1);
        press(window, cx, "tab");
        assert!(
            app.read(cx)
                .input
                .search_dialog
                .contains_focused(window, cx)
        );
        press(window, cx, "shift-tab");
        assert!(
            app.read(cx)
                .input
                .search_dialog
                .contains_focused(window, cx)
        );
        press(window, cx, "up");
        assert_eq!(app.read(cx).input.search_cursor, 0);
        press(window, cx, "down");
        assert_eq!(app.read(cx).input.search_cursor, 1);
        press(window, cx, "enter");
        assert_eq!(app.read(cx).route, Route::Uart);
        assert!(!app.read(cx).searching);
        // A prior hidden route render can have an open device recorder.
        app.update(cx, |m, cx| {
            m.goto(Route::Home);
            cx.notify();
        });
        draw(window, cx);
        press(window, cx, "ctrl-k");
        assert!(app.read(cx).searching);
        let query = app.read(cx).search.clone();
        query.update(cx, |editor, cx| {
            editor.set_value("not-a-module", window, cx)
        });
        draw(window, cx);
        press(window, cx, "enter");
        assert!(app.read(cx).searching, "empty results must not navigate");
        assert_eq!(app.read(cx).route, Route::Home);
        query.update(cx, |editor, cx| editor.set_value("mqtt", window, cx));
        draw(window, cx);
        press(window, cx, "enter");
        assert_eq!(app.read(cx).route, Route::Mqtt);
        assert!(!app.read(cx).searching);
        eprintln!("JANUS_SEARCH modal_keys=ok no_match=ok submit=ok compact={compact}");
        eprintln!("JANUS_KEYBOARD rail=ok search=ok return_focus=ok compact={compact}");
        for route in Route::ALL {
            app.update(cx, |m, cx| {
                m.goto(route);
                if route.is_device() {
                    assert!(m.devices_ui.smoke_open_session(route.key(), window, cx));
                }
                m.select_tab(None);
                cx.notify();
            });
            draw(window, cx);
            if route == Route::Settings {
                app.update(cx, |m, cx| {
                    assert!(m.preferences.smoke_select_category(0));
                    cx.notify();
                });
                draw(window, cx);
                app.read(cx)
                    .preferences
                    .smoke_category_focus(0)
                    .focus(window, cx);
                draw(window, cx);
                let last = crate::pages::settings::Preferences::CATEGORY_COUNT - 1;
                for (key, expected) in [
                    ("up", 0),
                    ("down", 1),
                    ("end", last),
                    ("down", last),
                    ("up", last - 1),
                    ("home", 0),
                ] {
                    press(window, cx, key);
                    let m = app.read(cx);
                    assert_eq!(m.route, route);
                    assert!(
                        m.preferences
                            .smoke_category_focus(expected)
                            .is_focused(window)
                    );
                }
                eprintln!("JANUS_SETTINGS_KEYS focus=ok bounds=ok outer_compact={compact}");
            }
            app.read(cx).input.tab.clone().focus(window, cx);
            draw(window, cx);
            let tabs = app.read(cx).tabs();
            assert!(tabs.selected.is_none());
            // The fixed entry is already selected. A click on it must
            // still dismiss search, without changing this route or its tabs.
            press(window, cx, "ctrl-k");
            assert!(app.read(cx).searching);
            app.update(cx, |m, cx| {
                m.focus_tab(None, window, cx);
                cx.notify();
            });
            draw(window, cx);
            assert!(!app.read(cx).searching && app.read(cx).input.previous_focus.is_none());
            assert_eq!(app.read(cx).route, route);
            assert_eq!(app.read(cx).tabs().items, tabs.items);
            if let Some(id) = tabs.step(false) {
                press(window, cx, "ctrl-k");
                press(window, cx, "ctrl-tab");
                assert!(!app.read(cx).searching);
                assert_eq!(app.read(cx).tabs().selected, Some(id));
                press(window, cx, "ctrl-k");
                press(window, cx, "ctrl-f4");
                assert!(app.read(cx).searching, "prevent close under modal");
                app.update(cx, |m, cx| {
                    m.focus_tab(Some(id), window, cx);
                    cx.notify();
                });
                draw(window, cx);
                assert!(!app.read(cx).searching);
                assert_eq!(app.read(cx).tabs().selected, Some(id));
                press(window, cx, "ctrl-shift-tab");
            }
            press(window, cx, "ctrl-f4");
            assert_eq!(
                app.read(cx).tabs().items,
                tabs.items,
                "fixed tab must not close"
            );
            press(window, cx, "ctrl-tab");
            assert_eq!(
                app.read(cx).tabs().selected,
                tabs.step(false),
                "forward: {route:?}"
            );
            press(window, cx, "ctrl-shift-tab");
            assert_eq!(app.read(cx).tabs().selected, None, "reverse: {route:?}");
            press(window, cx, "end");
            assert_eq!(
                app.read(cx).tabs().selected,
                tabs.items.last().map(|(k, _)| *k),
                "last: {route:?}"
            );
            press(window, cx, "home");
            assert_eq!(app.read(cx).tabs().selected, None, "home: {route:?}");
            assert_eq!(app.read(cx).route, route);
            assert!(app.read(cx).input.tab.is_focused(window));
            if route.is_device() {
                press(window, cx, "right");
                let active = app.read(cx).tabs().selected.expect("session");
                app.update(cx, |m, cx| {
                    m.devices_ui.open_record_panel(route.key());
                    cx.notify();
                });
                draw(window, cx);
                assert!(app.read(cx).shell_locked());
                press(window, cx, "ctrl-k");
                assert!(!app.read(cx).searching, "search blocked by device modal");
                press(window, cx, "ctrl-tab");
                press(window, cx, "ctrl-f4");
                assert_eq!(app.read(cx).tabs().selected, Some(active));
                assert!(app.read(cx).shell_locked());
                press(window, cx, "escape");
                assert!(!app.read(cx).shell_locked(), "modal escape");
            }
            eprintln!(
                "JANUS_KEYBOARD route={route:?} compact={compact} pinned=ok cycle=ok home=ok instances={}",
                tabs.items.len()
            );
        }
    }
    crate::pages::connect::DeviceWorkspace::smoke_live_log(app, window, cx);
    crate::pages::connect::DeviceWorkspace::smoke_composer(app, window, cx);
    crate::pages::connect::DeviceWorkspace::smoke_toolbar(app, window, cx);
    {
        use gpui_kit::{MouseButton, MouseDownEvent, MouseUpEvent, PlatformInput, point, px};
        app.update(cx, |m, cx| {
            m.goto(Route::Uart);
            assert!(m.devices_ui.smoke_open_session("uart", window, cx));
            m.devices_ui.open_record_panel("uart");
            cx.notify();
        });
        draw(window, cx);
        assert!(app.read(cx).devices_ui.is_modal("uart"));
        let model = app.read(cx);
        // Stay in the actual client surface even when the hidden wide
        // fixture's virtual lower edge extends beyond the physical viewport.
        let position = point(px(model.rail.width() + 40.), px(160.));
        window.dispatch_event(
            PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            }),
            cx,
        );
        window.dispatch_event(
            PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                position,
                modifiers: Default::default(),
                click_count: 1,
            }),
            cx,
        );
        draw(window, cx);
        assert!(!app.read(cx).devices_ui.is_modal("uart"));
        assert_eq!(app.read(cx).route, Route::Uart);
        eprintln!("JANUS_RECORDER_BACKDROP_OK");
    }
}

// Record the toolkit’s actual trigger focus handles only during this hidden smoke.
// All activation, selection and dismissal still go through kit controls.
pub(crate) const CHOICE_KEYS: [&str; 8] = [
    "enter", "down", "escape", "enter", "down", "down", "enter", "tab",
];
struct Triggers(FocusHandle, FocusHandle, bool);
impl Global for Triggers {}

pub(crate) fn select_trigger<T: gpui_kit::Focusable + 'static>(
    id: &str,
    state: &Entity<T>,
    cx: &mut App,
) {
    if !cx.try_global::<Triggers>().is_some_and(|t| t.2) {
        return;
    }
    let focus = state.read(cx).focus_handle(cx);
    let handles = cx.global_mut::<Triggers>();
    match id {
        "slash" | "protocol-target" => handles.0 = focus,
        "twelve" | "protocol-field" => handles.1 = focus,
        _ => {}
    }
}

pub(crate) fn choices(
    app: &Entity<JanusApp>,
    window: &mut Window,
    cx: &mut App,
    route: Route,
    step: usize,
) {
    if step == 0 {
        cx.set_global(Triggers(cx.focus_handle(), cx.focus_handle(), true));
        app.update(cx, |m, cx| {
            m.goto(route);
            if route == Route::Settings {
                assert!(m.preferences.stage_scene("settings-language"));
            } else {
                assert!(m.protocol_panel.select_target("mqtt", "lab/a/data"));
            }
            cx.notify();
        });
        draw(window, cx);
        // SelectState returns the popup focus while open; retain the closed trigger handles.
        cx.global_mut::<Triggers>().2 = false;
        cx.global::<Triggers>().0.clone().focus(window, cx);
    }
    draw(window, cx);
    let Triggers(first, next, _) = cx.global::<Triggers>();
    let value = if route == Route::Settings {
        usize::from(app.read(cx).preferences.smoke_date())
    } else {
        app.read(cx).protocol_panel.smoke_target()
    };
    assert_eq!(app.read(cx).route, route);
    let initial = if route == Route::Settings { 0 } else { 3 };
    assert_eq!(
        value,
        if step < 7 { initial } else { 1 },
        "{route:?} draft at step {step}"
    );
    match step {
        0 | 3 | 7 => assert!(first.is_focused(window), "{route:?} trigger at step {step}"),
        8 => assert!(next.is_focused(window), "{route:?} Tab order"),
        _ => assert!(
            window.focused(cx).is_some() && !first.is_focused(window) && !next.is_focused(window),
            "{route:?} popup at step {step}"
        ),
    }
    if let Some(key) = CHOICE_KEYS.get(step) {
        // Unlike the old popup menu, Select opens on the *committed* item.
        match (route, step) {
            (Route::Protocols, 4 | 5) => press(window, cx, "up"),
            (Route::Settings, 5) => draw(window, cx),
            _ => press(window, cx, key),
        }
    } else {
        cx.remove_global::<Triggers>();
        eprintln!("JANUS_CHOICE route={route:?} escape=restored enter={initial}->{value} tab=next");
    }
}
