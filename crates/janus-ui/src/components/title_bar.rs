//! Only blank caption space has the native drag hit test.
use crate::state::layout::{Part, observed};
use crate::{
    JanusApp, Route,
    components::{
        app_icon::{Icon, IconId},
        sidebar,
    },
    state::navigation::*,
    ui::Tokens,
};
use gpui_kit::{component::tooltip::Tooltip, *};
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
    let mut e = div()
        .id(id)
        .h(px(TAB_HEIGHT))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .px_2()
        .gap_2()
        .rounded_md()
        .text_sm()
        .tab_index(0)
        .aria_label(name.clone())
        .cursor_pointer()
        .text_color(rgb(if selected { t.accent } else { t.ink }))
        .bg(rgb(if selected { t.accent_soft } else { t.surface }))
        .hover(move |s| s.bg(rgb(t.surface_hover)))
        .focus(move |s| s.border_2().border_color(rgb(t.accent)))
        .on_click(click)
        .child(Icon::new(glyph).size(px(17.)));
    if show_text {
        e = e.child(name)
    } else {
        e = e.tooltip(move |w, cx| Tooltip::new(name.clone()).build(w, cx))
    }
    e.into_any_element()
}

pub fn render(app: &JanusApp, t: Tokens, window: &Window, cx: &Context<JanusApp>) -> AnyElement {
    let compact = app.rail.compact;
    let en = app.language == Language::English;
    let word = |cn: &'static str, eng: &'static str| if en { eng } else { cn };
    let toggle = || {
        action(
            "rail-toggle",
            if compact {
                word("展开侧栏", "Expand sidebar")
            } else {
                word("收起侧栏", "Collapse sidebar")
            }
            .into(),
            IconId::ToggleSidebar,
            false,
            false,
            t,
            cx.listener(|this, _, _, cx| this.toggle_sidebar(cx)),
        )
    };
    let controls = |id: &'static str, name: &'static str, glyph, area| {
        div()
            .id(id)
            .aria_label(name)
            .window_control_area(area)
            .w(px(46.))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .hover(move |s| {
                if id == "window-close" {
                    s.bg(rgb(t.danger)).text_color(rgb(0xffffff))
                } else {
                    s.bg(rgb(t.surface_hover))
                }
            })
            .child(Icon::new(glyph).size(px(16.)))
    };
    let maximized = window.is_maximized();
    let mut brand = div()
        .w(px(app.rail.width()))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .gap_2()
        .px_3()
        .child(
            div()
                .size(px(24.))
                .rounded_md()
                .flex()
                .justify_center()
                .items_center()
                .bg(rgb(t.accent))
                .text_color(rgb(t.accent_ink))
                .child("J"),
        );
    if !compact {
        brand = brand
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Janus"),
            )
            .child(toggle());
    }
    let drag = || {
        div()
            .flex_1()
            .h_full()
            .window_control_area(WindowControlArea::Drag)
    };
    let row = div()
        .w_full()
        .h(px(TITLE_ROW))
        .flex()
        .items_center()
        .child(brand)
        .child(drag())
        .child(action(
            "search",
            word("搜索模块", "Find module").into(),
            IconId::Search,
            !compact,
            app.searching,
            t,
            cx.listener(|this, _, window, cx| this.toggle_search(window, cx)),
        ))
        .child(drag())
        .child(action(
            "language",
            word("简体中文", "English").into(),
            IconId::Tcp,
            !compact,
            false,
            t,
            cx.listener(move |this, _, _, cx| {
                this.set_language_choice(
                    if en {
                        Language::SimplifiedChinese
                    } else {
                        Language::English
                    },
                    cx,
                )
            }),
        ))
        .child(action(
            "appearance",
            crate::theme_name(app.theme, crate::locale_id(app.language)),
            IconId::Settings,
            !compact,
            false,
            t,
            cx.listener(|this, _, _, cx| {
                this.set_theme_mode(
                    if this.theme == ThemeMode::Dark {
                        ThemeMode::Light
                    } else {
                        ThemeMode::Dark
                    },
                    cx,
                )
            }),
        ))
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
        ));

    let tabs = app.tabs();
    let route = app.route;
    let home = if compact {
        toggle()
    } else {
        sidebar::item(Route::Home, app.route, app.language, false, t, cx)
    };
    let entry = action(
        "pinned",
        route.pinned(app.language),
        route.icon(),
        true,
        tabs.selected.is_none(),
        t,
        cx.listener(|this, _, _, cx| {
            this.select_tab(None);
            cx.notify()
        }),
    );
    let list = div()
        .id("instance-strip")
        .flex_1()
        .min_w_0()
        .flex()
        .gap_1()
        .overflow_x_scroll()
        .children(tabs.items.iter().map(|(id, title)| {
            let id = *id;
            div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .child(action(
                    format!("tab-{id}"),
                    tabs.label(id, title),
                    route.icon(),
                    true,
                    tabs.selected == Some(id),
                    t,
                    cx.listener(move |this, _, _, cx| {
                        this.select_tab(Some(id));
                        cx.notify()
                    }),
                ))
                .child(action(
                    format!("close-{id}"),
                    format!("{} {}", word("关闭", "Close"), title),
                    IconId::Close,
                    false,
                    false,
                    t,
                    cx.listener(move |this, _, _, cx| {
                        this.close_tab(id);
                        cx.notify()
                    }),
                ))
        }));
    div()
        .w_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .bg(rgb(t.surface))
        .child(row)
        .child(
            observed(app.layout_probe.as_ref(), div(), 1, Part::Pinned)
                .w_full()
                .h(px(TITLE_ROW))
                .flex()
                .items_center()
                .gap_1()
                .border_b_1()
                .border_color(rgb(t.line))
                .child(
                    observed(app.layout_probe.as_ref(), div(), 0, Part::Slot)
                        .flex_shrink_0()
                        .w(px(app.rail.width()))
                        .px_1()
                        .flex()
                        .justify_center()
                        .child(home),
                )
                .child(entry)
                .child(list),
        )
        .into_any_element()
}
