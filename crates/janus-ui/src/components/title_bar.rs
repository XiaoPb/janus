//! The entire first row is a native caption except for its controls.
use crate::state::layout::{Part, observe_header, observed};
use crate::{
    JanusApp, Route,
    components::{
        app_icon::{Icon, IconId},
        sidebar,
    },
    state::navigation::*,
    ui::{
        Tokens,
        design::{control as metrics, shell, space},
    },
};
use gpui_kit::{
    base::Disableable,
    component::{
        button::{Button, ButtonVariants},
        menu::{DropdownMenu, PopupMenuItem},
        tooltip::Tooltip,
    },
    prelude::FluentBuilder,
    *,
};
use janus_services::{Language, ThemeMode};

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
    let mut e = div()
        .id(id)
        .h(px(TAB_HEIGHT))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .px(crate::ui::design::text_space::SM)
        .gap(crate::ui::design::text_space::SM)
        .rounded(crate::ui::design::corner::MD)
        .text_sm()
        .tab_index(0)
        .role(Role::Button)
        .aria_label(name.clone())
        .cursor_pointer()
        .text_color(rgb(if selected { t.accent } else { t.ink }))
        .bg(t.shell_item_fill(selected))
        .hover(move |s| s.bg(rgb(t.surface_hover)))
        .focus(move |s| s.border_2().border_color(rgb(t.accent)))
        .on_click(click)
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
    let compact = app.rail.compact;
    let rail_width = app.rail.width();
    let caption_width = caption_width(rail_width, compact);
    let en = app.language == Language::English;
    let word = move |cn: &'static str, eng: &'static str| if en { eng } else { cn };
    let locked = app.shell_locked();
    let width = app
        .layout_probe
        .as_ref()
        .map_or_else(|| f32::from(window.viewport_size().width), |p| p.1.0);
    let (detailed, search_width, search_left) = search_geometry(width, caption_width, compact);
    let menu_width = if detailed {
        shell::CAPTION_MENU_WIDE
    } else {
        shell::CAPTION_MENU_TIGHT
    };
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
        .when(!compact, |button| {
            button
                .absolute()
                .right(px(RAIL_TOGGLE_GUTTER))
                .top(px((TITLE_ROW - TAB_HEIGHT) / 2.))
        })
        .into_any_element()
    };
    let controls = |id: &'static str, name: &'static str, glyph, area| {
        div()
            .id(id)
            .aria_label(name)
            .occlude()
            .window_control_area(area)
            .w(px(shell::CAPTION_BUTTON_WIDTH))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .hover(move |s| {
                if id == "window-close" {
                    s.bg(rgb(t.danger)).text_color(rgb(t.on_danger()))
                } else {
                    s.bg(rgb(t.surface_hover))
                }
            })
            .child(Icon::new(glyph).size(px(metrics::INLINE_ICON)))
    };
    let maximized = window.is_maximized();
    // Own the whole toggle in row one, including its half beyond the seam.
    // Row two still follows the actual rail width.
    let mut brand = div()
        .relative()
        .flex_shrink_0()
        .w(px(caption_width))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(BRAND_GAP))
        .when(!compact, |column| {
            column.pl(px(BRAND_LEFT)).pr(px(BRAND_RIGHT))
        })
        .child({
            static LOGO: std::sync::LazyLock<std::sync::Arc<Image>> =
                std::sync::LazyLock::new(|| {
                    std::sync::Arc::new(Image::from_bytes(
                        ImageFormat::Png,
                        include_bytes!("../../../../assets/icons/app_icon_64.png").to_vec(),
                    ))
                });
            img(LOGO.clone()).size(px(BRAND_LOGO)).flex_shrink_0()
        });
    if !compact {
        brand = observed(app.layout_probe.as_ref(), brand, 2, Part::Toggle)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(app.rail.brand_size()))
                    .child("Janus"),
            )
            .child(toggle());
    }
    let menu_button = |id: &'static str, label: String, glyph| {
        Button::new(id)
            .ghost()
            .w(px(menu_width))
            .accessibility_label(label.clone())
            .tooltip(label.clone())
            .disabled(locked)
            .child(Icon::new(glyph).size(px(shell::CAPTION_ICON)))
            .children(detailed.then(|| div().min_w_0().truncate().child(label)))
            .children(detailed.then(|| Icon::new(IconId::Expand).size(px(shell::CAPTION_CARET))))
    };
    let lang_view = cx.entity().downgrade();
    let lang_menu = menu_button(
        "header-language",
        word("简体中文", "English").into(),
        IconId::Language,
    )
    .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
        for (label, chosen) in [
            ("简体中文", Language::SimplifiedChinese),
            ("English", Language::English),
        ] {
            let view = lang_view.clone();
            menu = menu.item(
                PopupMenuItem::new(label)
                    .checked((chosen == Language::English) == en)
                    .on_click(move |_, _, cx| {
                        let _ = view.update(cx, |app, cx| app.set_language_choice(chosen, cx));
                    }),
            );
        }
        menu
    });
    let theme_view = cx.entity().downgrade();
    let requested = app.preferences.appearance_for(app.route).theme_mode();
    let theme_menu = menu_button(
        "header-appearance",
        if requested == ThemeMode::System {
            word("跟随系统", "System").into()
        } else {
            crate::theme_name(app.theme, crate::locale_id(app.language))
        },
        IconId::Theme,
    )
    .dropdown_menu_with_anchor(Anchor::TopRight, move |mut menu, _, _| {
        for (label, chosen) in [
            (word("跟随系统", "System"), ThemeMode::System),
            (word("浅色", "Light"), ThemeMode::Light),
            (word("深色", "Dark"), ThemeMode::Dark),
        ] {
            let view = theme_view.clone();
            menu = menu.item(
                PopupMenuItem::new(label)
                    .checked(chosen == requested)
                    .on_click(move |_, _, cx| {
                        let _ = view.update(cx, |app, cx| app.set_theme_mode(chosen, cx));
                    }),
            );
        }
        menu
    });
    // GPUI picks the first registered control in the mouse hit chain. Occlude
    // the caption under each button (including menu triggers), not under the
    // brand or spacers. A closing modal must not expose a drag target either.
    let row = observe_header(app.layout_probe.as_ref())
        .relative()
        .w_full()
        .h(px(TITLE_ROW))
        .flex()
        .items_center()
        .when(!locked, |row| {
            row.window_control_area(WindowControlArea::Drag)
        })
        .child(brand)
        .child(
            control(
                "search",
                word("搜索页面", "Find module").into(),
                IconId::Search,
                search_width == shell::SEARCH_WIDE_WIDTH,
                app.searching,
                t,
                cx.listener(|this, _, window, cx| this.toggle_search(window, cx)),
            )
            .tab_stop(!locked)
            .occlude()
            .bg(rgb(t.background))
            .text_color(rgb(t.ink_muted))
            .absolute()
            .left(px(search_left))
            .top(px((TITLE_ROW - TAB_HEIGHT) / 2.))
            .w(px(search_width))
            .aria_keyshortcuts("Control+K"),
        )
        .child(
            div()
                .ml_auto()
                .flex()
                .items_center()
                .h_full()
                .child(div().occlude().w(px(menu_width)).child(lang_menu))
                .child(div().occlude().w(px(menu_width)).child(theme_menu))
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
            .rounded(px(shell::GROUP_CAP_RADIUS))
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
            .when_some(id.filter(|_| !locked), |label, id| {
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
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                this.focus_tab(id, window, cx);
                cx.notify()
            }))
            .child(Icon::new(glyph).size(px(metrics::INLINE_ICON)))
            .child(div().min_w_0().flex_1().truncate().child(title.clone()))
            .tooltip(move |w, cx| Tooltip::new(title.clone()).build(w, cx));
        sidebar::navigation_tile(group.clone(), selected, t)
            .group(group.clone())
            .flex_shrink_0()
            .w(px(tab_width))
            .flex()
            .items_center()
            .h(px(TAB_HEIGHT))
            .rounded(px(shell::TAB_RADIUS))
            // Preserve the former outline inset without painting a frame.
            .p(px(space::HAIRLINE))
            .text_color(rgb(if selected { t.ink } else { t.ink_muted }))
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
                        .rounded(px(shell::TAB_DISMISS_RADIUS))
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
                            this.close_tab(id);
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
    let mut body = div()
        .w_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .child(row)
        .child(
            observed(app.layout_probe.as_ref(), div(), 1, Part::Pinned)
                .id("module-tabs")
                .role(Role::TabList)
                .aria_label(route.title(app.language))
                .w_full()
                .h(px(TITLE_ROW))
                .flex()
                .items_center()
                .gap(px(space::XS))
                .relative()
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

// Anchor the search to the whole client area. Reserve only enough room for
// the independent caption groups; shrink to icon form before clamping.
fn search_geometry(width: f32, brand: f32, compact: bool) -> (bool, f32, f32) {
    let right = |menu| 2. * menu + 3. * shell::CAPTION_BUTTON_WIDTH + space::SM;
    let left = brand + space::SM;
    let detailed = !compact
        && (width - shell::SEARCH_WIDE_WIDTH) / 2. >= left.max(right(shell::CAPTION_MENU_WIDE));
    let reserved = right(if detailed {
        shell::CAPTION_MENU_WIDE
    } else {
        shell::CAPTION_MENU_TIGHT
    });
    let size = if !compact && (width - shell::SEARCH_WIDE_WIDTH) / 2. >= left.max(reserved) {
        shell::SEARCH_WIDE_WIDTH
    } else {
        shell::SEARCH_TIGHT_WIDTH
    };
    let safe_right = (width - reserved - size).max(0.);
    let x = if compact {
        safe_right
    } else {
        ((width - size) / 2.)
            .max(left.min(safe_right))
            .min(safe_right)
    };
    (detailed, size, x)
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
