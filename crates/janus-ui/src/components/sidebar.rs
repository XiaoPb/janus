//! The rail, the expanded Home slot and the fixed entry share one route action.
use crate::state::layout::{Part, observed};
use crate::state::shell_input::module_target;
use crate::ui::design::{shell, space};
use crate::{JanusApp, Route, components::app_icon::Icon, state::navigation::*, ui::Tokens};
use gpui_kit::{prelude::FluentBuilder, *};

pub(super) fn selection_layer(t: Tokens, vertical: bool) -> Option<Div> {
    crate::theme::glass::motion::selection_layer(t, vertical)
}

/// Share one borderless selection paint across rail and tab strip.
/// Keyboard focus belongs to the focusable target, not to its selection.
pub(super) fn navigation_tile(
    id: impl Into<SharedString>,
    selected: bool,
    t: Tokens,
    vertical: bool,
) -> Stateful<Div> {
    let id = id.into();
    let glass = crate::theme::glass::active();
    let strength = crate::theme::glass::strength();
    let moving = selected && strength > 0.;
    let tile = div().id(id.clone()).bg(if moving {
        rgba(0)
    } else if glass && selected {
        rgba((t.accent_soft << 8) | 124)
    } else {
        t.shell_item_fill(selected)
    });
    let tile = if moving {
        tile.relative()
            .child(crate::theme::glass::motion::selection_target(
                vertical,
                id.to_string(),
            ))
    } else if glass && selected {
        tile.hover(move |s| s.bg(rgba((t.accent_soft << 8) | 170)))
    } else {
        tile
    };
    let radius = if vertical {
        crate::ui::design::glass::NAV_RADIUS
    } else {
        crate::ui::design::glass::TAB_RADIUS
    };
    let tile = tile.children(crate::theme::glass::control_light(t, radius));
    if selected {
        tile
    } else {
        tile.hover(move |s| {
            s.bg(if glass {
                rgba((t.accent << 8) | 27)
            } else {
                t.shell_item_hover()
            })
            .text_color(rgb(t.ink))
        })
    }
}

#[::core::prelude::v1::test]
fn navigation_selection_has_no_resting_outline() {
    for selected in [false, true] {
        let mut tile = navigation_tile("navigation", selected, Tokens::LIGHT, true);
        let style = tile.style();
        assert!(style.border_color.is_none());
        let widths = &style.border_widths;
        assert!(widths.left.is_none() && widths.right.is_none());
        assert!(widths.top.is_none() && widths.bottom.is_none());
    }
}

fn update_dot_position(compact: bool) -> (f32, f32) {
    let top = if compact {
        space::XS
    } else {
        (shell::RAIL_ITEM_HEIGHT - space::SM) / 2.
    };
    (top, space::SM)
}

fn update_dot(compact: bool, t: Tokens) -> Div {
    let (top, right) = update_dot_position(compact);
    div()
        .absolute()
        .top(px(top))
        .right(px(right))
        .size(px(space::SM))
        .rounded(crate::ui::design::corner::FULL)
        .bg(rgb(t.danger))
}

#[::core::prelude::v1::test]
fn update_dot_has_top_right_compact_and_center_right_expanded_positions() {
    assert_eq!(update_dot_position(true), (space::XS, space::SM));
    assert_eq!(
        update_dot_position(false),
        ((shell::RAIL_ITEM_HEIGHT - space::SM) / 2., space::SM)
    );
}

pub fn item(
    route: Route,
    app: &JanusApp,
    compact: bool,
    t: Tokens,
    cx: &Context<JanusApp>,
) -> AnyElement {
    let name = route.title(app.language);
    let active = route == app.route;
    let update_ready =
        route == Route::Settings && crate::pages::settings::restart_update_available(app);
    let accessible_name = if update_ready {
        format!(
            "{name}, {}",
            if app.language == janus_services::Language::English {
                "Update ready"
            } else {
                "更新已就绪"
            }
        )
    } else {
        name.clone()
    };
    let tint = match route {
        Route::Uart => t.ok,
        Route::Tcp | Route::Settings => t.ink_muted,
        Route::Mqtt | Route::Protocols | Route::Tools => t.rail_violet,
        _ => t.accent,
    };
    let glyph = Icon::new(route.icon())
        .size(px(RAIL_ICON))
        .text_color(rgb(if active { t.accent } else { tint }));
    let glyph = if route == Route::Uart && app.layout_probe.is_some() {
        observed(app.layout_probe.as_ref(), div(), 0, Part::RailGlyph)
            .flex()
            .flex_none()
            .child(glyph)
            .into_any_element()
    } else {
        glyph.into_any_element()
    };
    let mut el = navigation_tile(route.key(), active, t, true)
        .w_full()
        .relative()
        .h(px(if route == Route::Home && !compact {
            TAB_HEIGHT
        } else {
            shell::RAIL_ITEM_HEIGHT
        }))
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap(px(RAIL_PAD))
        .rounded(if crate::theme::glass::active() {
            crate::ui::design::glass::NAV_RADIUS
        } else {
            crate::ui::design::corner::MD
        })
        .text_size(px(app.rail.label_size()))
        .font_weight(FontWeight::NORMAL)
        .whitespace_nowrap()
        .text_color(rgb(t.ink))
        .role(Role::Tab)
        .aria_selected(active)
        .aria_label(accessible_name.clone())
        .track_focus(app.input.module(route))
        .tab_index(0)
        .tab_stop(!app.shell_locked())
        .focus_visible(move |s| s.border_2().border_color(rgb(t.focus_ring())))
        .on_click(cx.listener(move |this, _, _, cx| {
            if !this.shell_locked() {
                if route == Route::Settings
                    && crate::pages::settings::restart_update_available(this)
                {
                    crate::pages::settings::open_update(this, cx);
                } else {
                    this.goto(route);
                    cx.notify()
                }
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
                if route == Route::Settings
                    && crate::pages::settings::restart_update_available(this)
                {
                    crate::pages::settings::open_update(this, cx);
                } else {
                    this.goto(route);
                    cx.notify();
                }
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
        .child(glyph);
    if active {
        el = el.font_weight(FontWeight::SEMIBOLD);
    }
    if active && !crate::theme::glass::active() {
        el = el.child(
            div()
                .absolute()
                .left_0()
                .top(px(shell::RAIL_INDICATOR_INSET))
                .bottom(px(shell::RAIL_INDICATOR_INSET))
                .w(px(space::XXS))
                .rounded(crate::ui::design::corner::MD)
                .bg(rgb(t.accent)),
        );
    }
    if compact {
        el = el.justify_center();
        if !app.shell_locked() {
            el = el.tooltip(move |window, cx| {
                gpui_kit::component::tooltip::Tooltip::new(accessible_name.clone())
                    .build(window, cx)
            });
        }
    } else {
        el = el.px(px(RAIL_PAD)).child(name);
    }
    if update_ready {
        el = el.child(update_dot(compact, t));
    }
    el.into_any_element()
}

#[cfg(all(test, feature = "fixture-driver"))]
mod hover_tests {
    use super::{COMPACT_WIDTH, JanusApp, Route, item, shell};
    use gpui_kit::{
        AppContext as _, Background, Context, Entity, IntoElement, ParentElement, Render, Styled,
        VisualTestContext, Window, div, point, px,
    };
    #[gpui_kit::test]
    fn glass_selection_paints_once_and_keeps_the_original_click_targets(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use crate::{theme::glass::Glass, ui::Tokens};
        use gpui_kit::StatefulInteractiveElement;
        struct Pair {
            selected: usize,
            clicks: usize,
        }
        impl Render for Pair {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let t = Tokens::LIGHT;
                Glass {
                    enabled: true,
                    rim: 75,
                    ..Default::default()
                }
                .scope(t, 1, || {
                    div()
                        .relative()
                        .flex()
                        .flex_col()
                        .w(px(COMPACT_WIDTH))
                        .children(super::selection_layer(t, true))
                        .children(["one", "two", "three", "four"].into_iter().enumerate().map(
                            |(i, id)| {
                                super::navigation_tile(id, self.selected == i, t, true)
                                    .h(px(shell::RAIL_ITEM_HEIGHT))
                                    .w_full()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.selected = i;
                                        this.clicks += 1;
                                        cx.notify();
                                    }))
                            },
                        ))
                })
            }
        }
        cx.update(|cx| gpui_kit::init(cx));
        let (pair, cx) = cx.add_window_view(|_, _| Pair {
            selected: 0,
            clicks: 0,
        });
        let center = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                let tint = crate::theme::glass::fusion::reflection(Tokens::LIGHT);
                let quads = window.painted_quads();
                let mut lenses = quads.iter().filter(|q| {
                    q.background == tint && q.content_mask.bounds.contains(&q.bounds.center())
                });
                let lens = lenses.next().expect("selection reflection");
                assert!(lenses.next().is_none());
                lens.bounds.center().y.0 / window.scale_factor() / shell::RAIL_ITEM_HEIGHT
            })
        };
        assert!((center(cx) - 0.5).abs() < 0.05);
        for (i, target) in [3, 0].into_iter().enumerate() {
            // The return trip also covers Windows with system animations off.
            cx.update(|_, cx| cx.set_reduce_motion(i == 1));
            let y = target as f32 + 0.5;
            let at = point(px(COMPACT_WIDTH / 2.), px(shell::RAIL_ITEM_HEIGHT * y));
            cx.simulate_mouse_move(at, None, Default::default());
            cx.simulate_click(at, Default::default());
            let start = center(cx);
            cx.update(|_, cx| {
                assert_eq!(pair.read(cx).selected, target);
                assert_eq!(pair.read(cx).clicks, i + 1);
            });
            assert!((start - y).abs() > 2.);
            cx.executor()
                .advance_clock(crate::ui::design::glass::TRAVEL / 2);
            let mid = center(cx);
            assert!((1.0..3.0).contains(&mid), "midpoint {mid}");
            cx.executor()
                .advance_clock(crate::ui::design::glass::TRAVEL);
            assert!((center(cx) - y).abs() < 0.05);
        }
        cx.update(|w, cx| {
            cx.set_reduce_motion(false);
            crate::theme::glass::motion::set_reduced(w.window_handle().window_id(), true);
        });
        cx.simulate_click(
            point(px(COMPACT_WIDTH / 2.), px(shell::RAIL_ITEM_HEIGHT * 2.5)),
            Default::default(),
        );
        assert!((center(cx) - 2.5).abs() < 0.05);
        cx.update(|w, _| crate::theme::glass::close_window(w.window_handle().window_id()));
    }

    #[gpui_kit::test]
    fn collapsed_navigation_shows_a_real_hover_popup(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::component::theme::ActiveTheme;
        use janus_services::{AppService, Language, ServiceMode, ThemeMode};
        use std::time::Duration;

        struct Probe {
            app: Entity<JanusApp>,
            route: Route,
        }
        impl Render for Probe {
            fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let tile = self.app.update(cx, |app, cx| {
                    item(self.route, app, app.rail.compact, app.ui_tokens(), cx)
                });
                let width = self.app.read(cx).rail.width();
                div().size_full().child(div().w(px(width)).child(tile))
            }
        }
        fn popovers(cx: &mut VisualTestContext) -> usize {
            cx.update(|window, cx| {
                window.draw(cx).clear(cx);
                let marker: Background = cx.theme().tokens.popover.into();
                window
                    .painted_quads()
                    .iter()
                    .filter(|quad| quad.background == marker)
                    .count()
            })
        }
        fn wait(cx: &mut VisualTestContext) {
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
        }
        cx.update(|cx| gpui_kit::init(cx));
        let (probe, cx) = cx.add_window_view(|window, cx| Probe {
            app: cx.new(|cx| {
                JanusApp::new(
                    window,
                    cx,
                    AppService::with_mode(ServiceMode::Mock),
                    crate::pages::settings::Preferences::fixture(),
                )
            }),
            route: Route::Home,
        });
        for language in [Language::SimplifiedChinese, Language::English] {
            for theme in [ThemeMode::Light, ThemeMode::Dark] {
                for route in Route::ALL {
                    for compact in [true, false] {
                        probe.update(cx, |probe, cx| {
                            probe.route = route;
                            probe.app.update(cx, |app, cx| {
                                app.rail.compact = compact;
                                app.set_language_choice(language, cx);
                                app.set_theme_mode(theme, cx);
                            });
                            cx.notify();
                        });
                        popovers(cx);
                        let pointer =
                            point(px(COMPACT_WIDTH / 2.), px(shell::RAIL_ITEM_HEIGHT / 2.));
                        let outside = point(px(400.), px(120.));
                        cx.simulate_mouse_move(pointer, None, Default::default());
                        let before = popovers(cx);
                        wait(cx);
                        let hovered = popovers(cx);
                        assert_eq!(
                            hovered > before,
                            compact,
                            "{route:?} {language:?} {theme:?}"
                        );
                        cx.simulate_mouse_move(outside, None, Default::default());
                        let _ = popovers(cx);
                        wait(cx);
                        assert!(popovers(cx) <= before, "popup did not dismiss: {route:?}");
                        if compact {
                            cx.simulate_mouse_move(pointer, None, Default::default());
                            let before_expanding = popovers(cx);
                            wait(cx);
                            assert!(
                                popovers(cx) > before_expanding,
                                "popup did not return: {route:?}"
                            );
                            // Expansion removes the tooltip builder even if the pointer
                            // remains on the same navigation target.
                            probe.update(cx, |probe, cx| {
                                probe.app.update(cx, |app, _| app.rail.compact = false);
                                cx.notify();
                            });
                            let _ = popovers(cx);
                            wait(cx);
                            assert!(popovers(cx) <= before, "expanded popup remained: {route:?}");
                        }
                        cx.simulate_mouse_move(outside, None, Default::default());
                        let _ = popovers(cx);
                        wait(cx);
                        assert!(popovers(cx) <= before, "popup did not dismiss: {route:?}");
                    }
                }
            }
        }
    }
}

pub fn render(app: &JanusApp, t: Tokens, cx: &Context<JanusApp>) -> AnyElement {
    let compact = app.rail.compact;
    let nav = |r| item(r, app, compact, t, cx);
    let divider = || {
        div()
            .w_full()
            .h(px(space::HAIRLINE))
            .flex_shrink_0()
            .bg(rgb(t.line))
    };
    let mut pane = div()
        .relative()
        .id("module-navigation")
        .role(Role::Navigation)
        .w(px(app.rail.width()))
        .h_full()
        .flex_shrink_0()
        .flex()
        .when(compact, |s| s.children(selection_layer(t, true)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .py(crate::ui::design::text_space::XS)
                .px(px(if compact { space::XS } else { RAIL_GUTTER }))
                .gap(crate::ui::design::text_space::XS)
                .child(
                    div()
                        .id("modules")
                        .track_scroll(&app.input.rail_list)
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(crate::ui::design::text_space::XS)
                        .children(
                            Route::ALL
                                .into_iter()
                                .filter(|r| *r != Route::Settings && (compact || *r != Route::Home))
                                .flat_map(|r| {
                                    let rule = if r == Route::Protocols {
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
    let hint = match (compact, app.language) {
        (true, janus_services::Language::English) => "Drag to expand the sidebar.",
        (true, _) => "拖动展开导航栏。",
        (false, janus_services::Language::English) => {
            "Drag to resize or collapse the sidebar. Double-click to fit labels."
        }
        (false, _) => "拖动调整宽度或收起导航栏；双击恢复自动宽度。",
    };
    pane = pane.child(
        div()
            .id("rail-resize")
            .aria_label(hint)
            .w(px(RAIL_HANDLE))
            .h_full()
            .flex_shrink_0()
            // The compact rail already includes a side inset of this size;
            // share that strip so the centered navigation glyphs do not move.
            .when(compact, |handle| handle.absolute().top_0().right_0())
            .cursor_col_resize()
            .hover(move |s| s.bg(rgb(t.accent)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    if !this.shell_locked() && !this.searching {
                        this.rail
                            .start_resize(e.position.x.into(), e.click_count == 2);
                        cx.notify();
                    }
                }),
            ),
    );
    if app.shell_locked() {
        pane = pane
            .opacity(0.85)
            .child(div().absolute().inset_0().occlude());
    }
    pane.into_any_element()
}
