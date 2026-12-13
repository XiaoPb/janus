//! The rail, the expanded Home slot and the fixed entry share one route action.
use crate::{
    JanusApp, Route, components::app_icon::Icon, state::navigation::TAB_HEIGHT, ui::Tokens,
};
use gpui_kit::{component::tooltip::Tooltip, *};
use janus_services::Language;

pub fn item(
    route: Route,
    current: Route,
    language: Language,
    compact: bool,
    t: Tokens,
    cx: &Context<JanusApp>,
) -> AnyElement {
    let name = route.title(language);
    let active = route == current;
    let mut el = div()
        .id(route.key())
        .w_full()
        .h(px(if route == Route::Home && !compact {
            TAB_HEIGHT
        } else {
            42.
        }))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap_3()
        .rounded_md()
        .text_sm()
        .bg(rgb(if active { t.accent_soft } else { t.surface }))
        .text_color(rgb(if active { t.accent } else { t.ink }))
        .aria_label(name.clone())
        .tab_index(0)
        .hover(move |s| s.bg(rgb(t.surface_hover)))
        .focus(move |s| s.border_2().border_color(rgb(t.accent)))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.goto(route);
            cx.notify()
        }))
        .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
            if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                this.goto(route);
                cx.notify();
                cx.stop_propagation()
            }
        }))
        .child(Icon::new(route.icon()).size(px(18.)));
    if compact {
        el = el
            .justify_center()
            .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx));
    } else {
        el = el.px_3().child(name);
    }
    el.into_any_element()
}

pub fn render(app: &JanusApp, t: Tokens, cx: &Context<JanusApp>) -> AnyElement {
    let compact = app.rail.compact;
    let nav = |r| item(r, app.route, app.language, compact, t, cx);
    let mut pane = div()
        .w(px(app.rail.width()))
        .h_full()
        .flex_shrink_0()
        .flex()
        .bg(rgb(t.surface))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .p_1()
                .gap_1()
                .child(
                    div()
                        .id("modules")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .children(
                            Route::ALL
                                .into_iter()
                                .filter(|r| *r != Route::Settings && (compact || *r != Route::Home))
                                .map(nav),
                        ),
                )
                .child(nav(Route::Settings)),
        );
    if !compact {
        pane = pane.child(
            div()
                .id("rail-resize")
                .w(px(4.))
                .h_full()
                .cursor_col_resize()
                .hover(move |s| s.bg(rgb(t.accent)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, _| this.rail.resizing = true),
                ),
        );
    }
    pane.into_any_element()
}
