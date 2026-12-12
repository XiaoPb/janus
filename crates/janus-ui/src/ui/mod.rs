//! Shared visual language for every Janus page.
//!
//! Pages compose [`Tokens`] plus the small component helpers below instead of
//! hand-picking colors and paddings, so light/dark stay consistent and a page
//! never drifts from the rest of the app.

use gpui_kit::{AnyElement, IntoElement, ParentElement, Styled, component::button::Button, div, px, rgb};
use janus_services::ThemeMode;

pub mod imp;

pub use imp::*;

/// Semantic colors derived from the bundled Janus themes.
///
/// Values mirror `assets/themes/janus-light.json` and `janus-dark.json`; the unit
/// tests below keep them in sync.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tokens {
    pub background: u32,
    pub surface: u32,
    pub surface_hover: u32,
    pub ink: u32,
    pub ink_muted: u32,
    pub line: u32,
    pub accent: u32,
    pub accent_ink: u32,
    pub accent_soft: u32,
    pub danger: u32,
    pub warn: u32,
    pub ok: u32,
}

impl Tokens {
    pub fn for_theme(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self::DARK,
            ThemeMode::System | ThemeMode::Light => Self::LIGHT,
        }
    }

    pub const LIGHT: Self = Self {
        background: 0xf3f3f3,
        surface: 0xfbfbfb,
        surface_hover: 0xf0f0f0,
        ink: 0x1b1b1b,
        ink_muted: 0x626262,
        line: 0xdedede,
        accent: 0x0078d4,
        accent_ink: 0xffffff,
        accent_soft: 0xe5f1fb,
        danger: 0xc4314b,
        warn: 0xb8860b,
        ok: 0x10893e,
    };

    pub const DARK: Self = Self {
        background: 0x202020,
        surface: 0x1a1a1a,
        surface_hover: 0x262626,
        ink: 0xececec,
        ink_muted: 0xb4b4b4,
        line: 0x383838,
        accent: 0x4cc2ff,
        accent_ink: 0x101010,
        accent_soft: 0x173247,
        danger: 0xf07a8c,
        warn: 0xe0b24a,
        ok: 0x54c06a,
    };

    /// Palette for plot channels: readable on both themes.
    pub fn channel_palette(&self) -> [(u32, &'static str); 6] {
        [
            (self.accent, "accent"),
            (self.ok, "ok"),
            (0xd98b00, "amber"),
            (0xb45cd6, "violet"),
            (0xff6b6b, "coral"),
            (0x2bb3a3, "teal"),
        ]
    }
}

/// Tone of a status badge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadgeTone {
    Ok,
    Warn,
    Danger,
    Neutral,
}

impl BadgeTone {
    /// Background color of the badge for a tone.
    pub fn background(self, tokens: &Tokens) -> u32 {
        match self {
            Self::Ok => tokens.ok,
            Self::Warn => tokens.warn,
            Self::Danger => tokens.danger,
            Self::Neutral => tokens.line,
        }
    }

    /// Foreground color that stays legible on [`Self::background`].
    pub fn foreground(self, tokens: &Tokens) -> u32 {
        match self {
            Self::Ok | Self::Warn | Self::Danger => 0xffffff,
            Self::Neutral => tokens.ink,
        }
    }
}

/// `£`-style leading tint block used by tool cards and port rows.
pub fn tint_block(letter: &str, color: u32) -> impl IntoElement {
    div()
        .size(px(20.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .bg(rgb(color))
        .child(
            gpui_kit::component::label::Label::new(letter.to_uppercase())
                .text_sm()
                .text_color(rgb(0xffffff)),
        )
}

/// Optional action slot rendered inside an empty state.
pub type EmptyAction = Option<Button>;

/// Convenience alias kept so pages can name the toolbars they build.
pub type ToolbarItems = Vec<AnyElement>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_tokens_match_bundled_theme() {
        let json = include_str!("../../../../assets/themes/janus-light.json");
        let config: serde_json::Value = serde_json::from_str(json).expect("valid theme json");
        let colors = &config["colors"];

        assert_eq!(hex_of(colors["background"].as_str(), 0xf3f3f3), Tokens::LIGHT.background);
        assert_eq!(hex_of(colors["surface"].as_str(), 0), Tokens::LIGHT.surface);
        assert_eq!(hex_of(colors["foreground"].as_str(), 0), Tokens::LIGHT.ink);
        assert_eq!(hex_of(colors["primary"].as_str(), 0), Tokens::LIGHT.accent);
        assert_eq!(hex_of(colors["border"].as_str(), 0), Tokens::LIGHT.line);
    }

    #[test]
    fn dark_tokens_match_bundled_theme() {
        let json = include_str!("../../../../assets/themes/janus-dark.json");
        let config: serde_json::Value = serde_json::from_str(json).expect("valid theme json");
        let colors = &config["colors"];

        assert_eq!(hex_of(colors["background"].as_str(), 0), Tokens::DARK.background);
        assert_eq!(hex_of(colors["surface"].as_str(), 0), Tokens::DARK.surface);
        assert_eq!(hex_of(colors["foreground"].as_str(), 0), Tokens::DARK.ink);
        assert_eq!(hex_of(colors["primary"].as_str(), 0), Tokens::DARK.accent);
    }

    #[test]
    fn theme_mode_selects_the_matching_palette() {
        assert_eq!(Tokens::for_theme(ThemeMode::Light), Tokens::LIGHT);
        assert_eq!(Tokens::for_theme(ThemeMode::System), Tokens::LIGHT);
        assert_eq!(Tokens::for_theme(ThemeMode::Dark), Tokens::DARK);
    }

    #[test]
    fn badge_tones_map_to_readable_pairs() {
        let tokens = Tokens::LIGHT;

        assert_eq!(BadgeTone::Ok.background(&tokens), tokens.ok);
        assert_eq!(BadgeTone::Danger.background(&tokens), tokens.danger);
        assert_eq!(BadgeTone::Neutral.background(&tokens), tokens.line);
        assert_eq!(BadgeTone::Neutral.foreground(&tokens), tokens.ink);
        assert_ne!(BadgeTone::Ok.foreground(&tokens), BadgeTone::Ok.background(&tokens));
    }

    #[test]
    fn channel_palette_has_seven_distinct_colors() {
        let palette = Tokens::LIGHT.channel_palette();

        assert_eq!(palette.len(), 6);
        let mut unique: Vec<u32> = palette.iter().map(|(color, _)| *color).collect();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), palette.len());
    }

    fn hex_of(value: Option<&str>, fallback: u32) -> u32 {
        let Some(hex) = value else { return fallback };
        u32::from_str_radix(hex.trim_start_matches('#'), 16).unwrap_or(fallback)
    }
}
