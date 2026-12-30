use crate::ui::design::{control, glass as optics, space};
use crate::ui::grid::{Columns, Grid};
const SHORTCUT_MIN_EN: f32 = 158.;
const SHORTCUT_MIN_ZH: f32 = 142.;
const SHORTCUT_FONT_GROWTH: f32 = 5.;
const WIDE_AREA: f32 = 760.;
const ROOMY_AREA: f32 = 910.;
const COMPACT_HEIGHT: f32 = 650.;
const WELCOME_PAD: f32 = space::LG;
const WELCOME_PAD_ROOMY: f32 = 28.;
const SHORTCUT_HEIGHT: f32 = 64.;
const SHORTCUT_HEIGHT_ROOMY: f32 = 74.;
const SHORTCUT_TIGHT_PAD: f32 = space::XS;
const SHORTCUT_TIGHT_GAP: f32 = space::XS;
const RECENT_ROW: f32 = 53.;
const RECENT_ROW_ROOMY: f32 = 62.;
const ROUTE_ICON: f32 = 19.;
const CHEVRON: f32 = 14.;
const CHEVRON_TIGHT: f32 = 12.;
const SIDE_MIN: f32 = 244.;

use crate::{
    JanusApp, Route,
    components::app_icon::{Icon, IconId},
};
use gpui_kit::{prelude::FluentBuilder, *};
use janus_services::Language;

fn shortcut_columns(inner: f32, en: bool, font: u8, count: usize) -> usize {
    let min_width = (if en { SHORTCUT_MIN_EN } else { SHORTCUT_MIN_ZH })
        + f32::from(font.saturating_sub(14)) * SHORTCUT_FONT_GROWTH;
    let grid = Grid::new(inner, Columns::Twelve);
    if count >= 3 && grid.span(4) >= min_width {
        3
    } else if count >= 2 && grid.span(6) >= min_width {
        2
    } else {
        1
    }
}

pub fn render(app: &JanusApp, window: &Window, cx: &mut Context<JanusApp>) -> AnyElement {
    let en = app.language == Language::English;
    let t = app.ui_tokens();
    let glass = app.preferences.glass_style(Route::Home, t);
    use crate::theme::glass::{self, Layer};
    let hover = glass::hover_fill(t);
    let focus = glass::fill(t, t.accent_soft, Layer::Dialog);
    let tile_radius = glass::radius(crate::ui::design::corner::LG, optics::TILE_RADIUS);
    let area = super::workspace_width(app, window);
    let wide = area >= WIDE_AREA;
    let roomy = area >= ROOMY_AREA;
    let welcome_pad = if roomy {
        WELCOME_PAD_ROOMY
    } else {
        WELCOME_PAD
    };
    let word = |zh: &'static str, eg: &'static str| if en { eg } else { zh };
    let paths = if app.is_mock() {
        app.plot_workspace.recent_paths()
    } else {
        app.input.recent_files.clone()
    };
    let no_recents = paths.is_empty() && app.input.recent.is_empty();
    let heading = "Janus";
    let section = |title: &'static str| {
        div()
            .min_w_0()
            .rounded(crate::ui::design::corner::LG)
            .border_1()
            .border_color(rgb(t.line))
            .bg(rgb(t.surface))
            .when(glass.translucent(), |el| {
                glass.decorate(el, t, Layer::Panel, optics::PANEL_RADIUS)
            })
            .p(px(space::LG))
            .flex()
            .flex_col()
            .gap(px(space::SM))
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .pb(px(space::MD))
                    .border_b_1()
                    .border_color(rgb(t.line))
                    .child(title),
            )
    };
    let mut pane = div()
        .id("welcome")
        .size_full()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .p(px(space::MD))
        .gap(px(space::LG));
    // Keep the example above wrapped shortcut rows on short or narrow windows.
    let compact_example = !wide || window.viewport_size().height < px(COMPACT_HEIGHT);
    let mut example_link = (app.is_mock() && no_recents).then(|| {
        let open_example = |this: &mut JanusApp, cx: &mut Context<JanusApp>| {
            this.goto(Route::Plot);
            this.plot_workspace.open_example();
            cx.notify();
        };
        let example = word("示例记录", "Example waveform");
        div()
            .id("welcome-example")
            .role(Role::Button)
            .tab_index(0)
            .aria_label(example)
            .cursor_pointer()
            .rounded(crate::ui::design::corner::MD)
            .px(px(space::SM))
            .py(px(space::XS))
            .text_sm()
            .text_color(rgb(t.accent))
            .hover(move |s| s.bg(hover))
            .focus(move |s| s.bg(focus).text_color(rgb(t.ink)))
            .child(example)
            .on_click(cx.listener(move |this, _, _, cx| open_example(this, cx)))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                if matches!(e.keystroke.key.as_str(), "space" | "enter") && !e.is_held {
                    open_example(this, cx);
                    cx.stop_propagation();
                }
            }))
    });
    let mut title = div()
        .text_2xl()
        .font_weight(FontWeight::SEMIBOLD)
        .child(heading);
    if compact_example && let Some(link) = example_link.take() {
        title = div()
            .flex()
            .flex_wrap()
            .gap(px(space::SM))
            .items_center()
            .justify_between()
            .child(title)
            .child(link);
    }
    let welcome = div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .gap(px(space::SM))
        .rounded(crate::ui::design::corner::LG)
        .border_1()
        .border_color(rgb(t.line))
        .bg(rgb(t.surface))
        .when(glass.translucent(), |el| {
            glass.decorate(el, t, Layer::Panel, optics::PANEL_RADIUS)
        })
        .p(px(welcome_pad))
        .child(title);
    let mut shortcuts = div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .gap(px(space::SM))
        .mt(px(space::LG));
    let routes = [
        Route::Uart,
        Route::Ble,
        Route::Tcp,
        Route::Rtt,
        Route::Mqtt,
        Route::Plot,
    ];
    let count = routes.len();
    let shortcut_grid = Grid::new(
        area - 2. * (space::MD + welcome_pad + space::HAIRLINE),
        Columns::Twelve,
    );
    let columns = shortcut_columns(
        area - 2. * (space::MD + welcome_pad + space::HAIRLINE),
        en,
        app.service.settings().font_size(),
        count,
    );
    for group in routes[..count].chunks(columns) {
        let span = 12 / columns;
        let mut row = div().flex().flex_shrink_0().gap(px(shortcut_grid.gutter()));
        for &route in group {
            let label = match route {
                Route::Uart if wide || columns < count => word("串口 UART", "UART"),
                Route::Uart => "UART",
                Route::Ble if wide || columns < count => word("蓝牙 BLE", "BLE"),
                Route::Ble => "BLE",
                Route::Tcp => "TCP / UDP",
                Route::Rtt => "RTT",
                Route::Mqtt => "MQTT",
                Route::Plot if !app.is_mock() => word("绘图分析", "Plot analysis"),
                _ if wide || columns < count => word("导入 CSV", "Import CSV"),
                _ => "CSV",
            };
            let accessible = if route == Route::Plot && app.is_mock() {
                word("导入 CSV", "Import CSV").to_owned()
            } else {
                route.pinned(app.language)
            };
            let glyph = match route {
                Route::Plot if app.is_mock() => IconId::Csv,
                _ => route.icon(),
            };
            let open =
                move |this: &mut JanusApp, window: &mut Window, cx: &mut Context<JanusApp>| {
                    this.goto(route);
                    this.select_tab(None);
                    if route == Route::Plot && this.is_mock() {
                        this.plot_workspace.choose_csv(en, window, cx);
                    }
                    cx.notify();
                };
            row = row.child(
                div()
                    .id(("welcome", route as usize))
                    .children(glass::control::lens(t, tile_radius))
                    .role(Role::Button)
                    .min_w_0()
                    .flex_shrink_0()
                    .w(px(shortcut_grid.span(span)))
                    .h(px(if roomy {
                        SHORTCUT_HEIGHT_ROOMY
                    } else {
                        SHORTCUT_HEIGHT
                    }))
                    .rounded(tile_radius)
                    .bg(crate::theme::glass::fill(
                        t,
                        t.background,
                        crate::theme::glass::Layer::Preview,
                    ))
                    .px(px(if roomy {
                        space::FORM_GAP
                    } else if wide {
                        space::SM
                    } else {
                        SHORTCUT_TIGHT_PAD
                    }))
                    .gap(px(if wide { space::SM } else { SHORTCUT_TIGHT_GAP }))
                    .flex()
                    .items_center()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .focus(move |s| s.border_1().border_color(rgb(t.accent)))
                    .cursor_pointer()
                    .aria_label(accessible)
                    .tab_index(0)
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(move |this, _, window, cx| open(this, window, cx)))
                    .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                        if matches!(e.keystroke.key.as_str(), "enter" | "space") {
                            open(this, window, cx);
                            cx.stop_propagation()
                        }
                    }))
                    .child(
                        Icon::new(glyph)
                            .size(px(if wide {
                                ROUTE_ICON
                            } else {
                                control::INLINE_ICON
                            }))
                            .flex_shrink_0()
                            .text_color(rgb(t.accent)),
                    )
                    .child(div().flex_1().truncate().child(label))
                    .child(
                        Icon::new(IconId::Right)
                            .size(px(if wide { CHEVRON } else { CHEVRON_TIGHT }))
                            .flex_shrink_0()
                            .text_color(rgb(t.ink_muted)),
                    ),
            );
        }
        shortcuts = shortcuts.child(row);
    }
    pane = pane.child(welcome.child(shortcuts));
    let mut sessions = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(space::SM))
        .pt(px(space::SM))
        .child(
            div()
                .text_xs()
                .text_color(rgb(t.ink_muted))
                .child(word("继续会话", "Resume")),
        )
        .when(app.preferences.has_artwork(Route::Home), |el| {
            glass
                .style(el.bg(rgb(t.surface)), t, Layer::Panel)
                .rounded(glass::radius(
                    crate::ui::design::corner::LG,
                    optics::GROUP_RADIUS,
                ))
                .p(px(space::SM))
        })
        .flex_shrink_0();
    let mut count = 0;
    for route in Route::ALL.into_iter().filter(|r| r.is_device()) {
        let tabs = app.tabs_for_route(route, app.language).items;
        for (id, label) in tabs {
            sessions = sessions.child(crate::components::title_bar::action(
                format!("resume-{}-{id}", route.key()),
                format!("{} · {label}", route.title(app.language)),
                route.icon(),
                true,
                false,
                t,
                cx.listener(move |this, _, _, cx| {
                    this.focus_search_tab(route, id, None, cx);
                }),
            ));
            count += 1;
        }
    }
    // Reuse one keyboard-accessible list row for MRU and common actions.
    let row = |id: String, glyph: IconId, name: String, detail: String| {
        crate::ui::full_bleed_row(div().id(id), space::LG)
            .relative()
            .role(Role::Button)
            .tab_index(0)
            .aria_label(if detail.is_empty() {
                name.clone()
            } else {
                format!("{name} · {detail}")
            })
            .cursor_pointer()
            .flex_shrink_0()
            .flex()
            .items_center()
            .gap(px(space::MD))
            .px(px(space::LG + space::XS))
            .h(px(if roomy { RECENT_ROW_ROOMY } else { RECENT_ROW }))
            .border_b_1()
            // Keep the original inset divider while only the row highlight
            // extends to the card border. The transparent border preserves
            // the original content height and vertical alignment.
            .border_color(gpui_kit::transparent_black())
            .child(
                div()
                    .absolute()
                    .left(px(space::LG))
                    .right(px(space::LG))
                    .bottom(px(-space::HAIRLINE))
                    .h(px(space::HAIRLINE))
                    .bg(rgb(t.line)),
            )
            .hover(move |s| s.bg(hover))
            .focus(move |s| s.bg(focus).text_color(rgb(t.ink)))
            .child(
                Icon::new(glyph)
                    .size(px(ROUTE_ICON))
                    .text_color(rgb(t.accent)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(space::XS))
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .when(!detail.is_empty(), |el| {
                        el.child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(rgb(t.ink_muted))
                                .child(detail),
                        )
                    }),
            )
            .child(
                Icon::new(IconId::Right)
                    .size(px(CHEVRON))
                    .text_color(rgb(t.ink_muted)),
            )
    };
    let grid = Grid::new(area - 2. * space::MD, Columns::Twelve);
    let split = grid.fits(&[(7, 330.), (5, SIDE_MIN)]);
    let mut recent = section(word("最近使用", "Recently used"))
        .overflow_hidden()
        .w(px(grid.span(if split { 7 } else { 12 })));
    if no_recents && (app.is_mock() || count == 0) {
        recent = recent.child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .when(!compact_example, |body| body.justify_center())
                .gap(px(space::SM))
                .children(example_link),
        );
    }
    for (i, path) in paths.into_iter().take(4).enumerate() {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let dir = path
            .parent()
            .and_then(|p| p.file_name())
            .unwrap_or_default()
            .to_string_lossy();
        let detail = if dir.is_empty() {
            word("CSV 分析", "CSV analysis").to_owned()
        } else {
            format!("{} · {dir}", word("CSV 分析", "CSV analysis"))
        };
        let name = name.into_owned();
        let open = move |this: &mut JanusApp, window: &mut Window, cx: &mut Context<JanusApp>| {
            this.goto(Route::Plot);
            this.plot_workspace.reopen(path.clone(), window, cx);
            cx.notify();
        };
        let key_open = open.clone();
        recent = recent.child(
            row(format!("recent-csv-{i}"), IconId::Csv, name, detail)
                .on_click(cx.listener(move |this, _, window, cx| open(this, window, cx)))
                .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                    if matches!(e.keystroke.key.as_str(), "space" | "enter") && !e.is_held {
                        key_open(this, window, cx);
                        cx.stop_propagation()
                    }
                })),
        );
    }
    for (i, (route, target)) in app.input.recent.iter().cloned().enumerate() {
        let detail = route.title(app.language).to_owned();
        let item = row(
            format!("recent-session-{i}"),
            route.icon(),
            target.clone(),
            detail,
        );
        let prefill = move |this: &mut JanusApp, cx: &mut Context<JanusApp>| {
            this.open_recent_session(route, &target, cx);
        };
        let key_prefill = prefill.clone();
        recent = recent.child(
            item.on_click(cx.listener(move |this, _, _, cx| prefill(this, cx)))
                .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                    if matches!(e.keystroke.key.as_str(), "space" | "enter") && !e.is_held {
                        key_prefill(this, cx);
                        cx.stop_propagation()
                    }
                })),
        );
    }
    if count > 0 {
        recent = recent.child(div().flex_1()).child(sessions);
    }
    let mut shortcuts = section(word("常用功能", "Quick access"))
        .overflow_hidden()
        .w(px(grid.span(if split { 5 } else { 12 })))
        .flex_shrink_0();
    for (route, glyph, name) in [
        (
            Route::Protocols,
            IconId::Protocols,
            word("协议管理", "Protocols"),
        ),
        (
            Route::Dashboard,
            IconId::Dashboard,
            word("仪表盘", "Dashboard"),
        ),
        (Route::Plot, IconId::Plot, word("绘图分析", "Plot analysis")),
        (Route::Tools, IconId::Tools, word("工具箱", "Toolbox")),
        (Route::Settings, IconId::Settings, word("设置", "Settings")),
    ] {
        shortcuts = shortcuts.child(
            row(
                format!("quick-{}", route.key()),
                glyph,
                name.to_owned(),
                String::new(),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.goto(route);
                cx.notify()
            }))
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                if matches!(e.keystroke.key.as_str(), "space" | "enter") && !e.is_held {
                    this.goto(route);
                    cx.notify();
                    cx.stop_propagation()
                }
            })),
        );
    }
    pane = pane.child(
        div()
            .flex()
            .flex_shrink_0()
            .when(!split, |row| row.flex_col())
            .gap(px(grid.gutter()))
            .child(recent)
            .child(shortcuts),
    );
    pane.into_any_element()
}

#[cfg(test)]
mod layout_tests {
    use super::shortcut_columns;
    #[test]
    fn shortcuts_wrap_by_available_card_width() {
        assert_eq!(shortcut_columns(580., false, 14, 5), 3);
        assert_eq!(shortcut_columns(480., true, 14, 5), 2);
        assert_eq!(shortcut_columns(744., false, 14, 5), 3);
        assert_eq!(shortcut_columns(744., true, 14, 5), 3);
        assert_eq!(shortcut_columns(744., false, 20, 5), 3);
        assert_eq!(shortcut_columns(960., true, 14, 5), 3);
        assert_eq!(shortcut_columns(580., true, 14, 4), 3);
        assert_eq!(shortcut_columns(280., true, 20, 5), 1);
    }
}
