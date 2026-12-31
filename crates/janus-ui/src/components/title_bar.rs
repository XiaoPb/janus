//! The entire first row is a native caption except for its controls.
use crate::state::layout::{Part, observe_header, observe_pair, observed};
use crate::{
    JanusApp, Route,
    components::{
        app_icon::{Icon, IconId},
        brand_mark::BrandMark,
        sidebar,
    },
    state::navigation::*,
    ui::{
        Tokens,
        design::{control as metrics, shell, space},
    },
};
use crate::{theme::glass, ui::design::glass as optics};
use gpui_kit::{
    base::Disableable,
    component::{
        button::{Button, ButtonVariants},
        tooltip::Tooltip,
    },
    prelude::FluentBuilder,
    *,
};
use janus_services::{Language, ThemeMode};

const WORDMARK: &[u8] = include_bytes!("../../../../assets/icons/janus-wordmark.svg");

pub(crate) fn wordmark(ink: u32) -> Stateful<Div> {
    div()
        .id("janus-wordmark")
        .role(Role::Image)
        .aria_label("Janus")
        .w(px(shell::BRAND_WORDMARK_WIDTH))
        .h(px(shell::BRAND_WORDMARK_HEIGHT))
        .flex_none()
        .child(svg().data(WORDMARK).size_full().text_color(rgb(ink)))
}

const CHILD_MIN_TITLE: f32 = space::XL * 3.;

pub(crate) fn child_window_options(title: SharedString) -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(title),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        app_owns_titlebar_drag: !cfg!(target_os = "windows"),
        window_decorations: cfg!(target_os = "linux").then_some(WindowDecorations::Client),
        ..Default::default()
    }
}

pub(crate) fn configure_child_window(_window: &Window) {
    #[cfg(target_os = "macos")]
    _window.set_native_titlebar_visibility(false);
}

fn child_caption_metrics(width: Pixels, show_window_buttons: bool) -> (Pixels, Pixels) {
    let window_controls = if show_window_buttons {
        3. * shell::CAPTION_BUTTON_WIDTH
    } else {
        0.
    };
    let full_reserve = 2. * shell::CAPTION_QUICK_WIDTH + window_controls + space::SM;
    let compact = width < px(2. * full_reserve + CHILD_MIN_TITLE);
    let quick = if compact {
        metrics::TERMINAL
    } else {
        shell::CAPTION_QUICK_WIDTH
    };
    let brand = 2. * space::MD + BRAND_LOGO + BRAND_GAP + shell::BRAND_WORDMARK_WIDTH;
    (
        px(quick),
        px(brand.max(2. * quick + window_controls + space::SM)),
    )
}

fn quick_action(id: &'static str, label: &'static str, glyph: IconId) -> Button {
    Button::new(id)
        .ghost()
        .w(px(metrics::FORM))
        .h(px(metrics::FORM))
        .p_0()
        .rounded(optics::ICON_RADIUS)
        .accessibility_label(label)
        .tooltip(label)
        .child(Icon::new(glyph).size(px(shell::CAPTION_ICON)))
}

// Keep the caption slot independent of the circular surface. Kit puts button
// children inside a padded label, so paint the lens outside that label.
fn quick_slot(width: Pixels, button: Button, t: Tokens, locked: bool) -> Div {
    div()
        .occlude()
        .w(width)
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .relative()
                .size(px(metrics::FORM))
                .when(!locked, |slot| {
                    slot.children(glass::control::lens(t, optics::ICON_RADIUS))
                })
                .child(button),
        )
}

// The platform owns the entire rectangular hit target, including the top
// screen edge when maximized. Only the visual surface is inscribed in a disc.
fn caption_button(
    id: &'static str,
    label: &'static str,
    glyph: IconId,
    area: WindowControlArea,
    t: Tokens,
) -> Stateful<Div> {
    let icon = Icon::new(glyph).size(px(metrics::INLINE_ICON));
    let slot = div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .occlude()
        .w(px(shell::CAPTION_BUTTON_WIDTH))
        .h_full()
        .flex_none()
        .flex()
        .items_center()
        .justify_center();
    let close = area == WindowControlArea::Close;
    if !glass::active() {
        return slot
            .hover(move |s| {
                if close {
                    s.bg(rgb(t.danger)).text_color(rgb(t.on_danger()))
                } else {
                    s.bg(rgb(t.surface_hover))
                }
            })
            .child(icon);
    }
    let hover = glass::hover_fill(t);
    slot.group(id).child(
        div()
            .relative()
            .size(px(metrics::FORM))
            .rounded(optics::ICON_RADIUS)
            .flex()
            .items_center()
            .justify_center()
            .bg(t.shell_item_fill(false))
            .group_hover(id, move |s| {
                if close {
                    s.bg(rgb(t.danger)).text_color(rgb(t.on_danger()))
                } else {
                    s.bg(hover).text_color(rgb(t.accent))
                }
            })
            .children(glass::control::lens(t, optics::ICON_RADIUS))
            .child(icon),
    )
}

pub(crate) fn render_child(
    app: &JanusApp,
    title: SharedString,
    t: Tokens,
    material: &glass::Glass,
    window: &Window,
    cx: &mut Context<JanusApp>,
) -> AnyElement {
    crate::theme::glass::motion::set_reduced(
        window.window_handle().window_id(),
        app.preferences.applied().reduce,
    );
    let en = app.language == Language::English;
    let word = move |zh: &'static str, eng: &'static str| if en { eng } else { zh };
    let accessible_title = title.clone();
    let show_window_buttons =
        !cfg!(target_os = "linux") || !matches!(window.window_decorations(), Decorations::Server);
    let width = window.viewport_size().width;
    let (quick_width, reserve) = child_caption_metrics(width, show_window_buttons);
    // A plot placed beside a very small parent can legitimately be narrower
    // than the 480px ordinary child-window minimum. Protect its right controls.
    let control_width = quick_width * 2.
        + px(if show_window_buttons {
            3. * shell::CAPTION_BUTTON_WIDTH
        } else {
            0.
        });
    let brand_space = width - control_width - px(2. * space::MD);
    let show_logo = brand_space >= px(BRAND_LOGO);
    let show_wordmark = brand_space >= px(BRAND_LOGO + BRAND_GAP + shell::BRAND_WORDMARK_WIDTH);
    let language = next_language(app.language);
    let language_button = quick_action(
        "child-header-language",
        word("切换到英语", "Switch to Simplified Chinese"),
        IconId::Language,
    )
    .on_click(cx.listener(move |app, _, _, cx| app.set_language_choice(language, cx)));
    let (mode, glyph) = theme_toggle(app.theme);
    let theme_button = quick_action(
        "child-header-appearance",
        if mode == ThemeMode::Dark {
            word("切换为深色", "Switch to dark mode")
        } else {
            word("切换为浅色", "Switch to light mode")
        },
        glyph,
    )
    .on_click(cx.listener(move |app, _, _, cx| app.set_theme_mode(mode, cx)));
    let window_button = |id: &'static str, label: &'static str, glyph, area: WindowControlArea| {
        material
            .scope(t, 0, || caption_button(id, label, glyph, area, t))
            .when(cfg!(target_os = "windows"), |button| {
                button.window_control_area(area)
            })
            .when(!cfg!(target_os = "windows"), |button| {
                button.tab_index(0).on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    match area {
                        WindowControlArea::Min => window.minimize_window(),
                        WindowControlArea::Max => window.zoom_window(),
                        WindowControlArea::Close => window.remove_window(),
                        _ => {}
                    }
                })
            })
    };
    let maximized = window.is_maximized();
    observe_child_caption(div())
        .id("janus-child-caption")
        .relative()
        .w_full()
        .h(px(TITLE_ROW))
        .flex_shrink_0()
        .bg(if material.has_wallpaper() {
            rgba(0)
        } else {
            rgb(t.status_surface())
        })
        .text_color(rgb(t.ink))
        .when(cfg!(target_os = "windows"), |row| {
            row.window_control_area(WindowControlArea::Drag)
        })
        .children((!cfg!(target_os = "windows")).then(|| {
            // A separate lower hit target is covered by the occluding control
            // band, so quick actions never bubble into a drag gesture.
            div()
                .absolute()
                .inset_0()
                .on_mouse_down(MouseButton::Left, |event, window, _| {
                    if window.default_prevented() {
                        return;
                    }
                    if event.click_count == 2 {
                        if cfg!(target_os = "macos") {
                            window.titlebar_double_click();
                        } else {
                            window.zoom_window();
                        }
                    } else {
                        window.start_window_move();
                    }
                })
        }))
        .child(
            div()
                .absolute()
                .left(px(space::MD))
                .top_0()
                .h_full()
                .flex()
                .items_center()
                .gap(px(BRAND_GAP))
                .children(show_logo.then(|| BrandMark::Caption.render(px(BRAND_LOGO), t)))
                .children(show_wordmark.then(|| wordmark(t.brand_wordmark))),
        )
        .child(
            div()
                .absolute()
                .left(reserve)
                .right(reserve)
                .top_0()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .child(
                    div()
                        .id("child-caption-title")
                        .aria_label(title.clone())
                        .max_w_full()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .tooltip(move |w, cx| Tooltip::new(accessible_title.clone()).build(w, cx))
                        .child(title),
                ),
        )
        .child(
            div()
                .absolute()
                .right_0()
                .top_0()
                .h_full()
                .flex()
                .items_center()
                .child(material.scope(t, 0, || quick_slot(quick_width, language_button, t, false)))
                .child(material.scope(t, 0, || quick_slot(quick_width, theme_button, t, false)))
                .when(show_window_buttons, |controls| {
                    controls
                        .child(window_button(
                            "child-window-min",
                            word("最小化", "Minimize"),
                            IconId::WindowMinimize,
                            WindowControlArea::Min,
                        ))
                        .child(window_button(
                            "child-window-max",
                            if maximized {
                                word("还原", "Restore")
                            } else {
                                word("最大化", "Maximize")
                            },
                            if maximized {
                                IconId::WindowRestore
                            } else {
                                IconId::WindowMaximize
                            },
                            WindowControlArea::Max,
                        ))
                        .child(window_button(
                            "child-window-close",
                            word("关闭", "Close"),
                            IconId::Close,
                            WindowControlArea::Close,
                        ))
                }),
        )
        .into_any_element()
}

type ChildCaptionBounds = [Bounds<Pixels>; 3];
thread_local! {
    static CHILD_CAPTION_PROBE: std::cell::Cell<Option<Option<ChildCaptionBounds>>> = const { std::cell::Cell::new(None) };
}

fn observe_child_caption(row: Div) -> Div {
    if CHILD_CAPTION_PROBE.get().is_none() {
        return row;
    }
    row.on_children_prepainted(|bounds, _, _| {
        let measured = bounds.last_chunk::<3>().copied();
        CHILD_CAPTION_PROBE.set(Some(measured));
    })
}

fn smoke_child_capture(window: &mut Window, cx: &mut App) -> ChildCaptionBounds {
    CHILD_CAPTION_PROBE.set(Some(None));
    window.refresh();
    window.draw(cx).clear(cx);
    CHILD_CAPTION_PROBE
        .take()
        .flatten()
        .expect("native child caption present")
}

pub(crate) fn smoke_child_caption(window: &mut Window, cx: &mut App) {
    let [brand, title, controls] = smoke_child_capture(window, cx);
    let left = brand.left() - px(space::MD);
    let right = controls.right();
    assert!(title.size.width > px(0.));
    assert!((f32::from(title.center().x - (left + right) / 2.)).abs() <= 1.);
    assert!(brand.right() <= title.left() && title.right() <= controls.left());
}

pub(crate) fn smoke_child_quick_click(window: &mut Window, cx: &mut App, language: bool) {
    let [_, _, controls] = smoke_child_capture(window, cx);
    let show_window_buttons =
        !cfg!(target_os = "linux") || !matches!(window.window_decorations(), Decorations::Server);
    let (quick, _) = child_caption_metrics(window.viewport_size().width, show_window_buttons);
    let position = point(
        controls.left() + quick * if language { 0.5 } else { 1.5 },
        controls.center().y,
    );
    for event in [
        PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button: None,
            modifiers: Default::default(),
        }),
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
    }
}

#[cfg(test)]
mod child_caption_tests {
    use super::{child_caption_metrics, metrics, shell};
    use gpui_kit::px;
    #[test]
    fn child_caption_reserves_space_even_at_minimum_window_width() {
        let (narrow, reserve) = child_caption_metrics(px(480.), true);
        assert_eq!(narrow, px(metrics::TERMINAL));
        assert!(reserve > 2. * narrow + px(3. * shell::CAPTION_BUTTON_WIDTH));
        assert!(px(480.) - 2. * reserve >= px(48.));
        let (wide, reserve) = child_caption_metrics(px(900.), true);
        assert_eq!(wide, px(shell::CAPTION_QUICK_WIDTH));
        assert!(px(900.) - 2. * reserve >= px(400.));
    }
}

pub fn action(
    id: impl Into<ElementId>,
    name: String,
    glyph: IconId,
    show_text: bool,
    selected: bool,
    t: Tokens,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    control(id, name, glyph, show_text, selected, t, click).into_any_element()
}

fn control(
    id: impl Into<ElementId>,
    name: String,
    glyph: IconId,
    show_text: bool,
    selected: bool,
    t: Tokens,
    click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let hover = glass::hover_fill(t);
    let mut e = div()
        .id(id)
        .h(px(TAB_HEIGHT))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .px(crate::ui::design::text_space::SM)
        .gap(crate::ui::design::text_space::SM)
        .rounded(glass::radius(
            crate::ui::design::corner::MD,
            optics::ICON_RADIUS,
        ))
        .text_sm()
        .tab_index(0)
        .role(Role::Button)
        .aria_label(name.clone())
        .cursor_pointer()
        .text_color(rgb(if selected { t.accent } else { t.ink }))
        .bg(t.shell_item_fill(selected))
        .hover(move |s| s.bg(hover))
        .focus(move |s| s.border_2().border_color(rgb(t.accent)))
        .on_click(click)
        .children(glass::control::lens(t, optics::ICON_RADIUS))
        .child(Icon::new(glyph).size(px(shell::CAPTION_ICON)));
    if show_text {
        e = e
            .child(div().truncate().child(name.clone()))
            .tooltip(move |w, cx| Tooltip::new(name.clone()).build(w, cx))
    } else {
        e = e.tooltip(move |w, cx| Tooltip::new(name.clone()).build(w, cx))
    }
    e
}

pub fn render(app: &JanusApp, t: Tokens, window: &Window, cx: &Context<JanusApp>) -> AnyElement {
    crate::theme::glass::motion::set_reduced(
        window.window_handle().window_id(),
        app.preferences.appearance_for(app.route).reduce,
    );
    let compact = app.rail.compact;
    let rail_width = app.rail.width();
    let caption_width = caption_width(rail_width, compact);
    let en = app.language == Language::English;
    let word = move |cn: &'static str, eng: &'static str| if en { eng } else { cn };
    let locked = app.shell_locked();
    let toggle = || {
        control(
            "rail-toggle",
            if compact {
                word("展开侧栏", "Expand sidebar")
            } else {
                word("收起侧栏", "Collapse sidebar")
            }
            .into(),
            if compact {
                IconId::ExpandSidebar
            } else {
                IconId::ToggleSidebar
            },
            false,
            false,
            t,
            cx.listener(|this, _, _, cx| this.toggle_sidebar(cx)),
        )
        .occlude()
        .track_focus(&app.input.toggle)
        .tab_stop(!locked)
        .aria_expanded(!compact)
        .w(px(TAB_HEIGHT))
        .rounded(px(TAB_HEIGHT / 2.))
        .when(!compact, |button| {
            button
                .absolute()
                .right(px(RAIL_TOGGLE_GUTTER))
                .top(px((TITLE_ROW - TAB_HEIGHT) / 2.))
        })
        .into_any_element()
    };
    let controls = |id: &'static str, name: &'static str, glyph, area| {
        caption_button(id, name, glyph, area, t).window_control_area(area)
    };
    let maximized = window.is_maximized();
    // Own the whole toggle in row one, including its half beyond the seam.
    // Row two still follows the actual rail width.
    let brand = div()
        .relative()
        .flex_shrink_0()
        .w(px(caption_width))
        .h_full()
        .flex()
        .items_center()
        .pl(px(brand_left(compact)))
        .when(!compact, |column| column.pr(px(BRAND_RIGHT)))
        .child(
            observe_pair(app.layout_probe.as_ref(), Part::BrandLogo, Part::Brand)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(BRAND_GAP))
                .child(BrandMark::Caption.render(px(BRAND_LOGO), t))
                .child(wordmark(t.brand_wordmark)),
        )
        .when(!compact, |brand| {
            observed(app.layout_probe.as_ref(), brand, 1, Part::Toggle).child(toggle())
        });
    let quick_button = |id, label, glyph| quick_action(id, label, glyph).disabled(locked);
    let language = next_language(app.language);
    let language_button = quick_button(
        "header-language",
        word("切换到英语", "Switch to Simplified Chinese"),
        IconId::Language,
    )
    .on_click(cx.listener(move |app, _, _, cx| app.set_language_choice(language, cx)));
    let (mode, icon) = theme_toggle(app.theme);
    let theme_button = quick_button(
        "header-appearance",
        if mode == ThemeMode::Dark {
            word("切换到深色", "Switch to dark mode")
        } else {
            word("切换到浅色", "Switch to light mode")
        },
        icon,
    )
    .on_click(cx.listener(move |app, _, _, cx| app.set_theme_mode(mode, cx)));
    let help_button = quick_button("header-help", word("打开帮助", "Open help"), IconId::Info)
        .on_click(cx.listener(|app, _, window, cx| app.open_help("home", window, cx)));
    let quick_actions: [Button; shell::MAIN_CAPTION_QUICK_COUNT] =
        [help_button, language_button, theme_button];
    // GPUI picks the first registered control in the mouse hit chain. Occlude
    // the caption under each button (including quick switches), not under the
    // brand or spacers. A closing modal must not expose a drag target either.
    let row =
        observe_header(app.layout_probe.as_ref())
            .relative()
            .w_full()
            .h(px(TITLE_ROW))
            .flex()
            .items_center()
            .when(!locked, |row| {
                row.window_control_area(WindowControlArea::Drag)
            })
            .child(brand)
            .child(app.search_title_input(window, cx))
            .child(
                div()
                    .ml_auto()
                    .flex()
                    .items_center()
                    .h_full()
                    .flex_shrink_0()
                    .children(quick_actions.into_iter().map(|button| {
                        quick_slot(px(shell::CAPTION_QUICK_WIDTH), button, t, locked)
                    }))
                    .child(controls(
                        "window-min",
                        word("最小化", "Minimize"),
                        IconId::WindowMinimize,
                        WindowControlArea::Min,
                    ))
                    .child(controls(
                        "window-max",
                        if maximized {
                            word("还原", "Restore")
                        } else {
                            word("最大化", "Maximize")
                        },
                        if maximized {
                            IconId::WindowRestore
                        } else {
                            IconId::WindowMaximize
                        },
                        WindowControlArea::Max,
                    ))
                    .child(controls(
                        "window-close",
                        word("关闭", "Close"),
                        IconId::Close,
                        WindowControlArea::Close,
                    )),
            );

    let tabs = app.tabs();
    let route = app.route;
    let home = if compact {
        toggle()
    } else {
        sidebar::item(Route::Home, app, false, t, cx)
    };
    // Keep tab and close as sibling hit targets inside one painted tile.
    // Reserving the close slot avoids relayout when another tab is hovered.
    let tab_width = module_tab_width(en);
    let tile = |id, title: String, glyph| {
        let selected = tabs.selected == id;
        let key = id.map_or_else(|| "pinned".to_owned(), |id| format!("tab-{id}"));
        let group = SharedString::from(format!("tile-{key}"));
        let close_label = format!("{} {}", word("关闭", "Close"), title);
        let label = div()
            .id(key)
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .pl(px(space::INSET))
            .pr(px(space::XS))
            .gap(px(space::SM))
            .rounded(glass::radius(
                px(shell::GROUP_CAP_RADIUS),
                optics::TAB_RADIUS,
            ))
            .border_2()
            .border_color(rgba(0))
            .text_sm()
            .tab_index(0)
            .role(Role::Tab)
            .aria_label(title.clone())
            .aria_selected(selected)
            .when(selected, |s| {
                s.track_focus(&app.input.tab)
                    .font_weight(FontWeight::MEDIUM)
            })
            .tab_stop(!locked && selected)
            .cursor_pointer()
            .focus_visible(move |s| s.border_color(rgb(t.focus_ring())))
            .when_some(
                id.filter(|_| !locked && route != Route::Dashboard),
                |label, id| {
                    label
                        .on_mouse_down(
                            gpui_kit::MouseButton::Left,
                            cx.listener(move |app, e: &gpui_kit::MouseDownEvent, _, _| {
                                if route == Route::Plot {
                                    app.begin_plot_tab_drag(id as usize, e.position);
                                } else {
                                    app.begin_session_tab_drag(route, id, e.position);
                                }
                            }),
                        )
                        .on_mouse_up(
                            gpui_kit::MouseButton::Left,
                            cx.listener(move |app, e: &gpui_kit::MouseUpEvent, window, cx| {
                                if route == Route::Plot {
                                    app.drop_plot_tab(id as usize, e.position, false, window, cx);
                                } else {
                                    app.drop_session_tab(route, id, e.position, false, window, cx);
                                }
                            }),
                        )
                        .on_mouse_up_out(
                            gpui_kit::MouseButton::Left,
                            cx.listener(move |app, e: &gpui_kit::MouseUpEvent, window, cx| {
                                if route == Route::Plot {
                                    app.drop_plot_tab(id as usize, e.position, true, window, cx);
                                } else {
                                    app.drop_session_tab(route, id, e.position, true, window, cx);
                                }
                            }),
                        )
                },
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus_tab(id, window, cx);
                cx.notify()
            }))
            .child(Icon::new(glyph).size(px(metrics::INLINE_ICON)))
            .child(div().min_w_0().flex_1().truncate().child(title.clone()))
            .tooltip(move |w, cx| Tooltip::new(title.clone()).build(w, cx));
        sidebar::navigation_tile(group.clone(), selected, t, false)
            .group(group.clone())
            .flex_shrink_0()
            .w(px(tab_width))
            .flex()
            .items_center()
            .h(px(TAB_HEIGHT))
            .rounded(glass::radius(px(shell::TAB_RADIUS), optics::TAB_RADIUS))
            // Preserve the former outline inset without painting a frame.
            .p(px(space::HAIRLINE))
            .text_color(rgb(if selected && crate::theme::glass::active() {
                t.accent
            } else if selected {
                t.ink
            } else {
                t.ink_muted
            }))
            .child(label)
            .when_some(id, |s, id| {
                s.child(
                    div()
                        .id(format!("close-{id}"))
                        .size(px(metrics::ICON_COMPACT))
                        .mr(px(space::XS))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(glass::radius(
                            px(shell::TAB_DISMISS_RADIUS),
                            optics::CONTROL_RADIUS,
                        ))
                        .border_2()
                        .border_color(rgba(0))
                        .tab_index(0)
                        .tab_stop(!locked)
                        .role(Role::Button)
                        .aria_label(close_label.clone())
                        .cursor_pointer()
                        .when(!selected, |s| {
                            s.opacity(0.).group_hover(group, |s| s.opacity(1.))
                        })
                        .hover(move |s| s.bg(t.shell_item_hover()).text_color(rgb(t.ink)))
                        .focus_visible(move |s| s.opacity(1.).border_color(rgb(t.focus_ring())))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.request_tab_close(id, window, cx);
                            this.input.tab.focus(window, cx);
                            cx.notify()
                        }))
                        .child(Icon::new(IconId::Close).size(px(shell::TAB_DISMISS_ICON)))
                        .tooltip(move |w, cx| Tooltip::new(close_label.clone()).build(w, cx)),
                )
            })
    };
    let entry = tile(
        None,
        route.pinned(app.language),
        if route == Route::Plot {
            IconId::OpenFolder
        } else {
            route.icon()
        },
    )
    .ml(px(FRAME_INSET));
    let list = div()
        .when(app.layout_probe.is_some(), |s| {
            s.on_children_prepainted(move |children, window, _| {
                for bounds in children {
                    let delta = f32::from(bounds.size.width) - tab_width;
                    assert!(
                        delta.abs() * window.scale_factor() <= 1.01,
                        "instance tab must retain pinned width, including on overflow"
                    );
                }
            })
        })
        .id("instance-strip")
        .track_scroll(&app.input.instance_list)
        .flex_1()
        .min_w_0()
        .h(px(TAB_HEIGHT))
        .flex()
        .gap(px(space::XS))
        .overflow_x_scroll()
        .children(tabs.items.iter().map(|(id, title)| {
            let glyph = if route == Route::Tools {
                app.toolbox.tab_icon(*id)
            } else {
                route.icon()
            };
            tile(Some(*id), tabs.label(*id, title), glyph)
        }));
    let selection = sidebar::selection_layer(t, false);
    // Expanded Home lives in this row. Paint the rail lens before both Home
    // and the list below it so that no reflection obscures the Home glyph.
    let rail_selection = (!compact)
        .then(|| sidebar::selection_layer(t, true))
        .flatten();
    let pinned_index = 1 + usize::from(selection.is_some()) + usize::from(rail_selection.is_some());
    let mut body = div()
        .w_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .child(row)
        .child(
            observed(app.layout_probe.as_ref(), div(), pinned_index, Part::Pinned)
                .id("module-tabs")
                .role(Role::TabList)
                .aria_label(route.title(app.language))
                .w_full()
                .h(px(TITLE_ROW))
                .flex()
                .items_center()
                .gap(px(space::XS))
                .relative()
                .children(rail_selection)
                .children(selection)
                .child(
                    observed(app.layout_probe.as_ref(), div(), 0, Part::Slot)
                        .flex_shrink_0()
                        .w(px(rail_width))
                        .px(px(if compact { space::XS } else { RAIL_GUTTER }))
                        .flex()
                        .justify_center()
                        .child(home),
                )
                .children((route != Route::Plot || !app.is_plot_tab_detached(0)).then_some(entry))
                .child(list)
                .child(
                    div()
                        .absolute()
                        .left(px(RAIL_GUTTER))
                        .bottom_0()
                        .h(px(space::HAIRLINE))
                        .w(px(rail_width - 2. * RAIL_GUTTER))
                        .bg(rgb(t.line)),
                ),
        );
    if locked {
        body = body
            .relative()
            .opacity(shell::INACTIVE_SHELL_OPACITY)
            .child(div().absolute().inset_0().occlude());
    }
    body.into_any_element()
}

fn module_tab_width(english: bool) -> f32 {
    if english {
        shell::TAB_WIDTH_EN
    } else {
        shell::TAB_WIDTH_ZH
    }
}

#[cfg(test)]
mod tab_width_tests {
    use super::module_tab_width;

    #[test]
    fn module_tab_width_keeps_the_original_pinned_sizes() {
        assert_eq!(module_tab_width(false), 132.);
        assert_eq!(module_tab_width(true), 160.);
    }
}

fn next_language(current: Language) -> Language {
    match current {
        Language::English => Language::SimplifiedChinese,
        Language::SimplifiedChinese => Language::English,
    }
}

fn theme_toggle(effective: ThemeMode) -> (ThemeMode, IconId) {
    if effective == ThemeMode::Dark {
        (ThemeMode::Light, IconId::Moon)
    } else {
        (ThemeMode::Dark, IconId::Sun)
    }
}

#[cfg(test)]
mod quick_switch_tests {
    use super::{IconId, Language, ThemeMode, next_language, theme_toggle};

    #[test]
    fn switches_between_supported_languages() {
        assert_eq!(
            next_language(Language::English),
            Language::SimplifiedChinese
        );
        assert_eq!(
            next_language(Language::SimplifiedChinese),
            Language::English
        );
    }

    #[test]
    fn wordmark_renders_a_wide_nonempty_svg_mask() {
        use super::{WORDMARK, shell};
        use gpui_kit::{DevicePixels, SvgRenderer, SvgSize, size};
        let renderer = SvgRenderer::new(std::sync::Arc::new(()));
        let tree = renderer.parse_svg(WORDMARK).unwrap();
        let dimensions = size(
            DevicePixels(shell::BRAND_WORDMARK_WIDTH.round() as i32),
            DevicePixels(shell::BRAND_WORDMARK_HEIGHT.round() as i32),
        );
        let raster = renderer
            .render_parsed(&tree, SvgSize::ExactSize(dimensions))
            .unwrap();
        assert_eq!(raster.size(0), dimensions);
        let stride = dimensions.width.0 as usize;
        let rgba = raster.as_bytes(0).unwrap();
        // Ink spans the first, middle, and last thirds instead of collapsing
        // the outline into a square icon or returning an empty mask.
        for third in 0..3 {
            let count = rgba
                .as_chunks::<4>()
                .0
                .iter()
                .enumerate()
                .filter(|(i, pixel)| ((i % stride) * 3 / stride) == third && pixel[3] > 0)
                .count();
            assert!(count > stride, "wordmark missing ink in third {third}");
        }
    }
    #[test]
    fn icon_shows_effective_theme_and_click_selects_its_opposite() {
        for system in [ThemeMode::Light, ThemeMode::Dark] {
            let effective = crate::resolve_theme(ThemeMode::System, system);
            let (mode, icon) = theme_toggle(effective);
            if system == ThemeMode::Dark {
                assert_eq!((mode, icon), (ThemeMode::Light, IconId::Moon));
            } else {
                assert_eq!((mode, icon), (ThemeMode::Dark, IconId::Sun));
            }
            assert_eq!(theme_toggle(mode).0, effective);
        }
    }
}
