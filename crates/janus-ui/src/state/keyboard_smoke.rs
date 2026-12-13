//! Hidden windows only. This sends GPUI events directly into this App's
//! window; it never synthesizes OS events or reads the Windows clipboard.
use crate::{JanusApp, Route};
use gpui_kit::{App, Entity, Keystroke, Window};

fn draw(window: &mut Window, cx: &mut App) {
    window.refresh();
    window.draw(cx).clear(cx);
}

fn press(window: &mut Window, cx: &mut App, key: &'static str) {
    window.dispatch_keystroke(Keystroke::parse(key).expect("valid smoke key"), cx);
    draw(window, cx);
}

pub(crate) fn exercise(app: &Entity<JanusApp>, window: &mut Window, cx: &mut App) {
    assert!(app.read(cx).is_mock());
    // Exercise a single live window across the header's responsive breakpoint,
    // including collapse and restore after resizing to a non-default width.
    for (width, expected) in [
        (Some(180.), 180.),
        (Some(220.), 220.),
        (Some(320.), 320.),
        (Some(267.), 267.),
        (None, 56.),
        (None, 267.),
        (Some(220.), 220.),
    ] {
        app.update(cx, |m, cx| {
            if let Some(width) = width {
                m.rail.compact = false;
                m.rail.resize(width);
            } else {
                m.toggle_sidebar(cx);
            }
            m.goto(Route::Home);
            cx.notify();
        });
        draw(window, cx);
        let m = app.read(cx);
        m.layout_probe
            .as_ref()
            .unwrap()
            .check_toggle(window, expected, m.rail.compact);
    }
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
}
