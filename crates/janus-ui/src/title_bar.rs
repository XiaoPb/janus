//! Self-drawn title bar with Material Design support.
//!
//! The window is created with a transparent client-side decoration, so this bar
//! owns the caption area: it drags the window, zooms on double click, and hosts
//! the minimize / maximize / close buttons through GPUI's caption hit test
//! (`WindowControlArea`), which keeps the native behaviour of those buttons.
//!
//! Features:
//! - App icon (24x24) on the left
//! - App title and optional subtitle
//! - Material effects (Solid, Acrylic, Mica, MicaAlt)
//! - Native window controls (minimize, maximize, close)

use gpui_kit::{
    AnyElement, InteractiveElement as _, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement as _, Styled, Window, WindowControlArea, div, px, rgb,
};
use janus_services::Language;

use crate::{
    theme::{Material, MaterialConfig},
    ui::{
        Tokens,
        design::{control, shell, space},
    },
};

/// Height of the drawn caption; close enough to the Windows caption metrics
/// that resizing and dragging feel native.
pub const TITLE_BAR_HEIGHT: f32 = shell::LEGACY_WINDOW_HEADER_HEIGHT;

/// Width of one window control button, matching the native caption buttons.
const CONTROL_WIDTH: f32 = shell::CAPTION_BUTTON_WIDTH;

/// App icon size in the title bar
const ICON_SIZE: f32 = control::ICON_COMPACT;

/// Controls the bar offers for the current window state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowControlState {
    pub maximized: bool,
}

impl WindowControlState {
    pub fn from_window(window: &Window) -> Self {
        Self {
            maximized: window.is_maximized(),
        }
    }

    /// Glyph drawn inside the maximize button.
    pub fn maximize_glyph(self) -> &'static str {
        if self.maximized { "❐" } else { "□" }
    }

    /// Accessible label for the maximize button.
    pub fn maximize_label(self, locale: &str) -> SharedString {
        if self.maximized {
            SharedString::from(rust_i18n::t!("title_bar_restore", locale = locale).to_string())
        } else {
            SharedString::from(rust_i18n::t!("title_bar_maximize", locale = locale).to_string())
        }
    }
}

/// Renders the app icon (left side of title bar)
fn app_icon(tokens: &Tokens) -> AnyElement {
    div()
        .w(px(ICON_SIZE))
        .h(px(ICON_SIZE))
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .rounded(px(space::XS))
        .bg(rgb(tokens.accent))
        .text_color(rgb(tokens.accent_ink))
        .font_weight(gpui_kit::FontWeight::BOLD)
        .text_sm()
        .child("J")
        .into_any_element()
}

/// One caption button. The hit test is delegated to the platform so the button
/// behaves exactly like a native one (including snap layouts on Windows 11).
fn window_control(
    id: &'static str,
    area: WindowControlArea,
    label: SharedString,
    glyph: &'static str,
    tokens: &Tokens,
    hover_is_close: bool,
) -> AnyElement {
    let hover_bg = if hover_is_close {
        tokens.danger
    } else {
        tokens.surface_hover
    };
    let hover_fg = if hover_is_close {
        tokens.on_danger()
    } else {
        tokens.ink
    };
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
        .child(glyph)
        .into_any_element()
}

/// Applies material effect to the title bar background
fn apply_material_effect(
    base: gpui_kit::Div,
    material: Material,
    config: &MaterialConfig,
    tokens: &Tokens,
) -> gpui_kit::Div {
    match material {
        Material::Solid | Material::Glass | Material::Transparent => {
            // Solid: opaque background, no transparency
            base.bg(rgb(tokens.surface))
        }
        Material::Acrylic => {
            // Acrylic: semi-transparent with blur effect
            let opacity = config.opacity.clamp(0.2, 1.0);
            let color = tokens.surface;
            let r = ((color >> 16) & 0xFF) as f32 / 255.0;
            let g = ((color >> 8) & 0xFF) as f32 / 255.0;
            let b = (color & 0xFF) as f32 / 255.0;

            base.bg(gpui_kit::Rgba {
                r,
                g,
                b,
                a: opacity,
            })
            // Note: backdrop-filter blur not directly supported in GPUI yet
            // This will need custom rendering or compositor effects
        }
        Material::Mica | Material::MicaAlt => {
            // Mica: desktop wallpaper bleed-through (simulated with high opacity)
            let opacity = if material == Material::Mica {
                config.opacity.clamp(0.7, 1.0)
            } else {
                config.opacity.clamp(0.6, 0.95)
            };
            let color = tokens.surface;
            let r = ((color >> 16) & 0xFF) as f32 / 255.0;
            let g = ((color >> 8) & 0xFF) as f32 / 255.0;
            let b = (color & 0xFF) as f32 / 255.0;

            base.bg(gpui_kit::Rgba {
                r,
                g,
                b,
                a: opacity,
            })
        }
    }
}

/// Draws the caption row: app icon, app identity, product subtitle, material effects, then window controls.
pub fn render(
    tokens: &Tokens,
    title: SharedString,
    subtitle: Option<SharedString>,
    language: Language,
    state: WindowControlState,
) -> AnyElement {
    render_with_material(
        tokens,
        title,
        subtitle,
        language,
        state,
        Material::Solid,
        &MaterialConfig::default(),
    )
}

/// Draws the caption row with material effect support
pub fn render_with_material(
    tokens: &Tokens,
    title: SharedString,
    subtitle: Option<SharedString>,
    language: Language,
    state: WindowControlState,
    material: Material,
    material_config: &MaterialConfig,
) -> AnyElement {
    let locale = crate::locale_id(language);

    // App icon
    let icon = app_icon(tokens);

    let mut identity = div().flex().flex_col().justify_center().child(
        div()
            .text_sm()
            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
            .child(title),
    );

    if let Some(subtitle) = subtitle {
        identity = identity.child(
            div()
                .text_xs()
                .text_color(rgb(tokens.ink_muted))
                .child(subtitle),
        );
    }

    let drag = div()
        .id("title-bar-drag")
        .flex_1()
        .h_full()
        .flex()
        .items_center()
        .gap(crate::ui::design::text_space::MD)
        .px(crate::ui::design::text_space::LG)
        .window_control_area(WindowControlArea::Drag)
        .on_click(|_, window, _| window.zoom_window())
        .child(icon)
        .child(identity);

    let minimize = window_control(
        "title-bar-minimize",
        WindowControlArea::Min,
        SharedString::from(rust_i18n::t!("title_bar_minimize", locale = locale).to_string()),
        "—",
        tokens,
        false,
    );
    let maximize = window_control(
        "title-bar-maximize",
        WindowControlArea::Max,
        state.maximize_label(locale),
        state.maximize_glyph(),
        tokens,
        false,
    );
    let close = window_control(
        "title-bar-close",
        WindowControlArea::Close,
        SharedString::from(rust_i18n::t!("title_bar_close", locale = locale).to_string()),
        "✕",
        tokens,
        true,
    );

    // Apply material effect to base container
    let base = div()
        .h(px(TITLE_BAR_HEIGHT))
        .w_full()
        .flex()
        .items_center()
        .border_b_1()
        .border_color(rgb(tokens.line));

    let with_material = apply_material_effect(base, material, material_config, tokens);

    with_material
        .child(drag)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maximize_glyph_follows_window_state() {
        let restored = WindowControlState { maximized: false };
        let maximized = WindowControlState { maximized: true };

        assert_eq!(restored.maximize_glyph(), "□");
        assert_eq!(maximized.maximize_glyph(), "❐");
        assert_ne!(restored.maximize_glyph(), maximized.maximize_glyph());
    }

    #[test]
    fn maximize_label_is_localized_per_state() {
        let restored = WindowControlState { maximized: false };
        let maximized = WindowControlState { maximized: true };

        assert_ne!(
            restored.maximize_label("en").to_string(),
            maximized.maximize_label("en").to_string()
        );
        assert!(!restored.maximize_label("zh-CN").is_empty());
    }

    #[test]
    fn title_bar_metrics_are_native_like() {
        assert_eq!(TITLE_BAR_HEIGHT, 40.0);
        assert_eq!(CONTROL_WIDTH, 46.0);
    }
}
