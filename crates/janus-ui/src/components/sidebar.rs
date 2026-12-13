//! Sidebar component with three-section layout.
//!
//! **Layout:**
//! ```
//! ┌─────────────────┐
//! │ [☰] (collapsed) │ ← 48px TopArea (only when collapsed)
//! ├─────────────────┤
//! │ ⚡ 连接          │
//! │ 📡 终端          │ ← flex_1 PageList
//! │ 📊 绘图          │
//! │ 🛠️ 工具箱        │
//! ├─────────────────┤
//! │ ⚙️ 设置          │ ← Fixed bottom
//! └─────────────────┘
//! ```

use gpui_kit::{
    AnyElement, IntoElement, InteractiveElement as _, ParentElement,
    StatefulInteractiveElement as _, Styled, div, px, rgb,
};
use gpui_kit::component::{Icon, IconName};

use crate::{ui::Tokens, Route};

/// Sidebar page definition
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SidebarPage {
    pub id: &'static str,
    pub route: Route,
    pub icon: fn() -> IconName,
    pub label_key: &'static str,
    pub is_settings: bool,
}

impl SidebarPage {
    pub const PAGES: &'static [SidebarPage] = &[
        SidebarPage {
            id: "connect",
            route: Route::Connect,
            icon: || IconName::Network,
            label_key: "connections",
            is_settings: false,
        },
        SidebarPage {
            id: "terminal",
            route: Route::Terminal,
            icon: || IconName::SquareTerminal,
            label_key: "terminal",
            is_settings: false,
        },
        SidebarPage {
            id: "plot",
            route: Route::Plot,
            icon: || IconName::ChartPie,
            label_key: "plot",
            is_settings: false,
        },
        SidebarPage {
            id: "tools",
            route: Route::Tools,
            icon: || IconName::Settings2,
            label_key: "tools",
            is_settings: false,
        },
        SidebarPage {
            id: "settings",
            route: Route::Settings,
            icon: || IconName::Settings,
            label_key: "settings",
            is_settings: true,
        },
    ];
}

/// Renders a sidebar page item
fn render_page_item(
    page: &SidebarPage,
    active_route: Route,
    collapsed: bool,
    tokens: &Tokens,
    label: &str,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
) -> AnyElement {
    let is_active = page.route == active_route;
    let bg = if is_active {
        rgb(tokens.accent_soft)
    } else {
        rgb(tokens.surface)
    };

    if collapsed {
        // Collapsed: icon only, centered
        div()
            .id(page.id)
            .h(px(48.0))
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(bg)
            .hover(|style| style.bg(rgb(tokens.surface_hover)))
            .on_click(on_click)
            .child(Icon::new((page.icon)()))
            .into_any_element()
    } else {
        // Expanded: icon + label
        div()
            .id(page.id)
            .h(px(48.0))
            .w_full()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .bg(bg)
            .hover(|style| style.bg(rgb(tokens.surface_hover)))
            .on_click(on_click)
            .child(Icon::new((page.icon)()))
            .child(label)
            .into_any_element()
    }
}

/// Renders the hamburger menu in the top area (collapsed sidebar only)
fn render_collapsed_hamburger(
    tokens: &Tokens,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
) -> AnyElement {
    div()
        .id("sidebar-hamburger")
        .h(px(48.0))
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .hover(|style| style.bg(rgb(tokens.surface_hover)))
        .on_click(on_click)
        .child(Icon::new(IconName::Menu))
        .into_any_element()
}

/// Renders the sidebar
pub fn render(
    tokens: &Tokens,
    width: f32,
    collapsed: bool,
    active_route: Route,
    page_labels: &[(&str, String)],
    on_hamburger_click: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static + Clone,
    on_page_click: impl Fn(Route) -> Box<dyn Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App)> + 'static,
) -> AnyElement {
    let regular_pages = SidebarPage::PAGES
        .iter()
        .filter(|p| !p.is_settings)
        .collect::<Vec<_>>();
    let settings_page = SidebarPage::PAGES
        .iter()
        .find(|p| p.is_settings)
        .expect("Settings page must exist");

    // Create a label map for quick lookup
    let label_map: std::collections::HashMap<&str, &str> = page_labels
        .iter()
        .map(|(key, label)| (*key, label.as_str()))
        .collect();

    let mut sidebar = div()
        .w(px(width))
        .h_full()
        .flex()
        .flex_col()
        .bg(rgb(tokens.surface))
        .border_r_1()
        .border_color(rgb(tokens.line));

    // Top area: hamburger menu when collapsed
    if collapsed {
        sidebar = sidebar.child(render_collapsed_hamburger(tokens, on_hamburger_click));
    } else {
        // When expanded, top area is empty (hamburger is in Row 1)
        sidebar = sidebar.child(div().h(px(48.0)));
    }

    // Middle: regular pages (flex_1, scrollable if needed)
    let page_list = div()
        .flex_1()
        .flex()
        .flex_col()
        .children(regular_pages.iter().map(|page| {
            let label = label_map.get(page.label_key).copied().unwrap_or("?");
            render_page_item(
                page,
                active_route,
                collapsed,
                tokens,
                label,
                on_page_click(page.route),
            )
        }));

    sidebar = sidebar.child(page_list);

    // Bottom: settings page (fixed)
    let settings_label = label_map.get(settings_page.label_key).copied().unwrap_or("?");
    sidebar = sidebar.child(render_page_item(
        settings_page,
        active_route,
        collapsed,
        tokens,
        settings_label,
        on_page_click(settings_page.route),
    ));

    sidebar.into_any_element()
}
