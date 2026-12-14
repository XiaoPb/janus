//! Janus TitleBar - Custom two-row layout with material effects.
//!
//! **Layout Structure:**
//! ```
//! Row 1 (48px): [Icon] [Name] [☰] [...flex...] [Search] [Lang▾] [Theme▾] [−][□][×]
//! Row 2 (48px): [Sidebar items...] | [Tab1] [Tab2] [+] [...workspace...]
//!               └─ when collapsed: [☰] on top left
//! ```
//!
//! **Hamburger Menu Logic:**
//! - Expanded sidebar (220px): hamburger in Row 1, right after app name
//! - Collapsed sidebar (56px): hamburger in Row 2, top-left of sidebar column
//!
//! **Material Effects:**
//! - Solid, Acrylic, Mica, MicaAlt (Windows 11 style)

use gpui_kit::{
    AnyElement, InteractiveElement as _, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement as _, Styled, Window, WindowControlArea, div, px, rgb,
};
use gpui_kit::component::{Icon, IconName};
use janus_services::Language;

use crate::ui::Tokens;

/// Height of each title bar row
pub const TITLE_ROW_HEIGHT: f32 = 48.0;

/// Width of one window control button
const CONTROL_WIDTH: f32 = 46.0;

/// App icon size
const ICON_SIZE: f32 = 24.0;

/// Sidebar width when expanded
pub const SIDEBAR_WIDTH_EXPANDED: f32 = 220.0;

/// Sidebar width when collapsed
pub const SIDEBAR_WIDTH_COLLAPSED: f32 = 56.0;

/// Hamburger menu button size
const HAMBURGER_SIZE: f32 = 28.0;

/// TitleBar state
#[derive(Clone, Debug)]
pub struct TitleBarState {
    pub sidebar_collapsed: bool,
    pub maximized: bool,
}

impl TitleBarState {
    pub fn from_window(window: &Window, sidebar_collapsed: bool) -> Self {
        Self {
            sidebar_collapsed,
            maximized: window.is_maximized(),
        }
    }

    pub fn sidebar_width(&self) -> f32 {
        if self.sidebar_collapsed {
            SIDEBAR_WIDTH_COLLAPSED
        } else {
            SIDEBAR_WIDTH_EXPANDED
        }
    }

    pub fn maximize_glyph(&self) -> &'static str {
        if self.maximized { "❐" } else { "□" }
    }

    pub fn maximize_label(&self, locale_strings: &LocaleStrings) -> SharedString {
        if self.maximized {
            SharedString::from(locale_strings.title_bar_restore.clone())
        } else {
            SharedString::from(locale_strings.title_bar_maximize.clone())
        }
    }
}

/// Locale strings for TitleBar
#[derive(Clone, Debug)]
pub struct LocaleStrings {
    pub title_bar_minimize: String,
    pub title_bar_maximize: String,
    pub title_bar_restore: String,
    pub title_bar_close: String,
}

/// Renders the app icon
fn app_icon(tokens: &Tokens) -> AnyElement {
    div()
        .w(px(ICON_SIZE))
        .h(px(ICON_SIZE))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .rounded(px(4.0))
        .bg(rgb(tokens.accent))
        .text_color(rgb(tokens.accent_ink))
        .font_weight(gpui_kit::FontWeight::BOLD)
        .text_sm()
        .child("J")
        .into_any_element()
}

/// Renders the hamburger menu button
fn hamburger_button(
    tokens: &Tokens,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
) -> AnyElement {
    div()
        .id("hamburger-menu")
        .w(px(HAMBURGER_SIZE))
        .h(px(HAMBURGER_SIZE))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .rounded(px(4.0))
        .text_color(rgb(tokens.ink))
        .hover(|style| style.bg(rgb(tokens.surface_hover)))
        .on_click(on_click)
        .child(Icon::new(IconName::Menu))
        .into_any_element()
}

/// Renders a window control button
fn window_control(
    id: &'static str,
    area: WindowControlArea,
    label: SharedString,
    icon_name: IconName,
    tokens: &Tokens,
    hover_is_close: bool,
) -> AnyElement {
    let hover_bg = if hover_is_close {
        tokens.danger
    } else {
        tokens.surface_hover
    };
    let hover_fg = if hover_is_close { 0xffffff } else { tokens.ink };
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .w(px(CONTROL_WIDTH))
        .h_full()
        .flex_shrink_0()
        .text_sm()
        .text_color(rgb(tokens.ink_muted))
        .aria_label(label)
        .window_control_area(area)
        .hover(move |style| style.bg(rgb(hover_bg)).text_color(rgb(hover_fg)))
        .child(Icon::new(icon_name))
        .into_any_element()
}

/// Renders the first title bar row
pub fn render_row_1(
    tokens: &Tokens,
    state: &TitleBarState,
    _language: Language,
    locale_strings: &LocaleStrings,
    on_hamburger_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
) -> AnyElement {
    let icon = app_icon(tokens);

    // Drag area: app icon + app name + (hamburger when expanded)
    let mut drag = div()
        .id("title-bar-drag")
        .flex()
        .items_center()
        .gap_2()
        .px_4()
        .h_full()
        .window_control_area(WindowControlArea::Drag)
        .on_click(|_, window, _| window.zoom_window())
        .child(icon)
        .child(
            div()
                .text_sm()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .child("Janus")
        );

    // Hamburger menu: only show in Row 1 when sidebar is expanded
    if !state.sidebar_collapsed {
        drag = drag.child(hamburger_button(tokens, on_hamburger_click));
    }

    // Global search placeholder
    let search = div()
        .flex_1()
        .mx_4()
        .h(px(32.0))
        .px_3()
        .rounded(px(6.0))
        .bg(rgb(tokens.surface))
        .border_1()
        .border_color(rgb(tokens.line))
        .flex()
        .items_center()
        .gap_2()
        .text_sm()
        .text_color(rgb(tokens.ink_muted))
        .child(Icon::new(IconName::Search))
        .child("Search...");

    // Language and theme switches (placeholders)
    let lang_switch = div()
        .px_2()
        .h(px(32.0))
        .flex()
        .items_center()
        .gap_1()
        .text_sm()
        .child(Icon::new(IconName::Globe))
        .child(Icon::new(IconName::ChevronDown));

    let theme_switch = div()
        .px_2()
        .h(px(32.0))
        .flex()
        .items_center()
        .gap_1()
        .text_sm()
        .child(Icon::new(IconName::Sun))
        .child(Icon::new(IconName::ChevronDown));

    // Window controls
    let minimize = window_control(
        "title-bar-minimize",
        WindowControlArea::Min,
        SharedString::from(locale_strings.title_bar_minimize.clone()),
        IconName::Minus,
        tokens,
        false,
    );
    let maximize = window_control(
        "title-bar-maximize",
        WindowControlArea::Max,
        state.maximize_label(locale_strings),
        if state.maximized { IconName::Minimize } else { IconName::Square },
        tokens,
        false,
    );
    let close = window_control(
        "title-bar-close",
        WindowControlArea::Close,
        SharedString::from(locale_strings.title_bar_close.clone()),
        IconName::CircleX,
        tokens,
        true,
    );

    div()
        .h(px(TITLE_ROW_HEIGHT))
        .w_full()
        .flex()
        .items_center()
        .bg(rgb(tokens.surface))
        .border_b_1()
        .border_color(rgb(tokens.line))
        .child(drag)
        .child(search)
        .child(lang_switch)
        .child(theme_switch)
        .child(
            div()
                .flex()
                .h_full()
                .items_center()
                .child(minimize)
                .child(maximize)
                .child(close),
        )
        .into_any_element()
}

/// Renders the two-row title bar
pub fn render(
    tokens: &Tokens,
    state: &TitleBarState,
    language: Language,
    locale_strings: &LocaleStrings,
    on_hamburger_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .child(render_row_1(tokens, state, language, locale_strings, on_hamburger_click))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidebar_width_follows_collapsed_state() {
        let expanded = TitleBarState { sidebar_collapsed: false, maximized: false };
        let collapsed = TitleBarState { sidebar_collapsed: true, maximized: false };

        assert_eq!(expanded.sidebar_width(), SIDEBAR_WIDTH_EXPANDED);
        assert_eq!(collapsed.sidebar_width(), SIDEBAR_WIDTH_COLLAPSED);
    }

    #[test]
    fn maximize_glyph_follows_window_state() {
        let restored = TitleBarState { sidebar_collapsed: false, maximized: false };
        let maximized = TitleBarState { sidebar_collapsed: false, maximized: true };

        assert_eq!(restored.maximize_glyph(), "□");
        assert_eq!(maximized.maximize_glyph(), "❐");
    }
}
