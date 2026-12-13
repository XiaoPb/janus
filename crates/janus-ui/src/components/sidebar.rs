//! The rail, the expanded Home slot and the fixed entry share one route action.
use crate::state::shell_input::module_target;
use crate::{
    JanusApp, Route, components::app_icon::Icon, state::navigation::TAB_HEIGHT, ui::Tokens,
};
use gpui_kit::*;

pub fn item(
    route: Route,
    app: &JanusApp,
    compact: bool,
    t: Tokens,
    cx: &Context<JanusApp>,
) -> AnyElement {
    let name = route.title(app.language);
    let active = route == app.route;
    let tint = match route {
        Route::Uart => t.ok,
        Route::Tcp | Route::Settings => t.ink_muted,
        Route::Mqtt | Route::Protocols | Route::Tools => {
            if app.theme == janus_services::ThemeMode::Dark {
                0xc7afff
            } else {
                0x7852ab
            }
        }
        _ => t.accent,
    };
    let mut el = div()
        .id(route.key())
        .w_full()
        .relative()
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
        .bg(rgb(if active { t.accent_soft } else { t.chrome() }))
        .text_color(rgb(if active { t.accent } else { t.ink }))
        .role(Role::Tab)
        .aria_selected(active)
        .aria_label(name.clone())
        .track_focus(app.input.module(route))
        .tab_index(0)
        .tab_stop(!app.shell_locked())
        .hover(move |s| s.bg(rgb(t.surface_hover)))
        .focus(move |s| s.border_2().border_color(rgb(t.accent)))
        .on_click(cx.listener(move |this, _, _, cx| {
            if !this.shell_locked() {
                this.goto(route);
                cx.notify()
            }
        }))
        .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
            if this.shell_locked() || e.keystroke.modifiers != Modifiers::default() {
                return;
            }
            if let Some(target) = module_target(route, &e.keystroke.key) {
                this.input
                    .focus_module(target, this.rail.compact, window, cx);
                this.input.hint = Some(target);
                cx.notify();
                cx.stop_propagation();
            } else if matches!(e.keystroke.key.as_str(), "enter" | "space") && !e.is_held {
                this.goto(route);
                cx.notify();
                cx.stop_propagation();
            }
        }))
        .on_hover(cx.listener(move |this, hover: &bool, _, cx| {
            if !this.rail.compact || this.shell_locked() {
                return;
            }
            if *hover {
                this.input.hint = Some(route);
            } else if this.input.hint == Some(route) {
                this.input.hint = None;
            }
            cx.notify();
        }))
        .child(
            Icon::new(route.icon())
                .size(px(18.))
                .text_color(rgb(if active { t.accent } else { tint })),
        );
    if active {
        el = el.font_weight(FontWeight::SEMIBOLD).child(
            div()
                .absolute()
                .left_0()
                .top(px(9.))
                .bottom(px(9.))
                .w(px(2.))
                .rounded_md()
                .bg(rgb(t.accent)),
        );
    }
    if compact {
        el = el.justify_center();
    } else {
        el = el.px_3().child(name);
    }
    el.into_any_element()
}

pub fn render(app: &JanusApp, t: Tokens, cx: &Context<JanusApp>) -> AnyElement {
    let compact = app.rail.compact;
    let nav = |r| item(r, app, compact, t, cx);
    let divider = || div().w_full().h(px(1.)).flex_shrink_0().bg(rgb(t.line));
    let mut pane = div()
        .id("module-navigation")
        .role(Role::Navigation)
        .w(px(app.rail.width()))
        .h_full()
        .flex_shrink_0()
        .flex()
        .bg(rgb(t.chrome()))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .py_1()
                .px(px(if compact { 4. } else { 10. }))
                .gap_1()
                .child(
                    div()
                        .id("modules")
                        .track_scroll(&app.input.rail_list)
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
                                .flat_map(|r| {
                                    let rule =
                                        if r == Route::Protocols || (r == Route::Uart && compact) {
                                            Some(divider().into_any_element())
                                        } else {
                                            None
                                        };
                                    rule.into_iter().chain(std::iter::once(nav(r)))
                                }),
                        ),
                )
                .child(divider())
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
    if app.shell_locked() {
        pane = pane
            .relative()
            .child(div().absolute().inset_0().occlude().bg(rgba(0x59627322)));
    }
    pane.into_any_element()
}
