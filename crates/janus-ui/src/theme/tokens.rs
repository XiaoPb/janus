use crate::ui::Tokens;
use gpui_kit::{Hsla, hsla, rgb};
use serde::{Deserialize, Serialize};

use super::material::{Material, MaterialConfig};

/// Enhanced color tokens with semantic naming and state variants
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ColorTokens {
    // Base colors
    pub background: Hsla,
    pub foreground: Hsla,

    // Surface colors
    pub surface: Hsla,
    pub surface_elevated: Hsla,
    pub surface_hover: Hsla,

    // Ink (text) colors
    pub ink: Hsla,
    pub ink_muted: Hsla,
    pub ink_subtle: Hsla,

    // Border colors
    pub line: Hsla,
    pub line_subtle: Hsla,

    // Accent (primary) colors
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_pressed: Hsla,
    pub accent_soft: Hsla,

    // State colors
    pub success: Hsla,
    pub success_soft: Hsla,
    pub warning: Hsla,
    pub warning_soft: Hsla,
    pub danger: Hsla,
    pub danger_soft: Hsla,
    pub info: Hsla,
    pub info_soft: Hsla,

    // Disabled state
    pub disabled: Hsla,
    pub disabled_foreground: Hsla,

    // Input colors
    pub input_background: Hsla,
    pub input_foreground: Hsla,
    pub input_border: Hsla,
    pub input_border_focus: Hsla,

    // Selection
    pub selection: Hsla,

    // Shadow
    pub shadow: Hsla,

    // Code/terminal specific
    pub code_background: Hsla,
    pub code_foreground: Hsla,

    // Overlay colors for interactions
    pub hover_overlay: Hsla,
    pub pressed_overlay: Hsla,
    pub focus_ring: Hsla,
}

/// Chart color palette (8 distinct colors for data visualization)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChartColors {
    pub channel_1: Hsla,
    pub channel_2: Hsla,
    pub channel_3: Hsla,
    pub channel_4: Hsla,
    pub channel_5: Hsla,
    pub channel_6: Hsla,
    pub channel_7: Hsla,
    pub channel_8: Hsla,
}

impl ChartColors {
    /// Get color by channel index (0-7)
    pub fn get(&self, index: usize) -> Hsla {
        match index % 8 {
            0 => self.channel_1,
            1 => self.channel_2,
            2 => self.channel_3,
            3 => self.channel_4,
            4 => self.channel_5,
            5 => self.channel_6,
            6 => self.channel_7,
            7 => self.channel_8,
            _ => unreachable!(),
        }
    }

    /// Get all colors as a slice
    pub fn all(&self) -> [Hsla; 8] {
        [
            self.channel_1,
            self.channel_2,
            self.channel_3,
            self.channel_4,
            self.channel_5,
            self.channel_6,
            self.channel_7,
            self.channel_8,
        ]
    }
}

/// Complete theme tokens including colors, material, and metadata
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThemeTokens {
    /// Theme name (internal ID)
    pub name: String,

    /// Display name (shown in UI)
    pub display_name: String,

    /// Is dark theme
    pub is_dark: bool,

    /// Accent color (hex string for JSON compatibility)
    #[serde(default)]
    pub accent_hex: String,

    /// Material type
    #[serde(default)]
    pub material: Material,

    /// Material configuration
    #[serde(default)]
    pub material_config: MaterialConfig,

    /// Color tokens
    pub colors: ColorTokens,

    /// Chart colors
    pub chart_colors: ChartColors,
}

impl ThemeTokens {
    /// Create light theme tokens
    pub fn light() -> Self {
        Self {
            name: "light".to_string(),
            display_name: "Light".to_string(),
            is_dark: false,
            accent_hex: format!("#{:06x}", Tokens::LIGHT.accent),
            material: Material::Solid,
            material_config: Material::Solid.default_config(),
            colors: ColorTokens::light(),
            chart_colors: ChartColors::default_light(),
        }
    }

    /// Create dark theme tokens
    pub fn dark() -> Self {
        Self {
            name: "dark".to_string(),
            display_name: "Dark".to_string(),
            is_dark: true,
            accent_hex: format!("#{:06x}", Tokens::DARK.accent),
            material: Material::Solid,
            material_config: Material::Solid.default_config(),
            colors: ColorTokens::dark(),
            chart_colors: ChartColors::default_dark(),
        }
    }
}

impl ColorTokens {
    pub fn light() -> Self {
        Self::from_base(Tokens::LIGHT, false)
    }

    pub fn dark() -> Self {
        Self::from_base(Tokens::DARK, true)
    }

    /// The preset editor and live UI share base colors. Only the extra
    /// translucent overlays and state washes are specific to this adapter.
    fn from_base(t: Tokens, dark: bool) -> Self {
        let color = |v| Hsla::from(rgb(v));
        let variant = |light, dark_value| color(if dark { dark_value } else { light });
        Self {
            background: color(t.background),
            foreground: color(t.ink),
            surface: color(t.surface),
            surface_elevated: color(t.overlay()),
            surface_hover: color(t.surface_hover),
            ink: color(t.ink),
            ink_muted: color(t.ink_muted),
            ink_subtle: color(t.ink_muted),
            line: color(t.line),
            line_subtle: color(t.surface_hover),
            accent: color(t.accent),
            accent_hover: variant(0x104993, 0xa7ceff),
            accent_pressed: variant(0x0b3b7e, 0x70adf8),
            accent_soft: color(t.accent_soft),
            success: color(t.ok),
            success_soft: variant(0xe1f5eb, 0x17372e),
            warning: color(t.warn),
            warning_soft: variant(0xfff2d7, 0x372d20),
            danger: color(t.danger),
            danger_soft: variant(0xfde7ec, 0x3d222e),
            info: color(t.accent),
            info_soft: color(t.accent_soft),
            disabled: color(t.surface_hover),
            disabled_foreground: color(t.ink_muted),
            input_background: color(t.surface),
            input_foreground: color(t.ink),
            input_border: color(t.control_border()),
            input_border_focus: color(t.focus_ring()),
            selection: color(t.accent_soft),
            shadow: hsla(0., 0., 0., if dark { 0.3 } else { 0.08 }),
            code_background: color(t.background),
            code_foreground: color(t.ink),
            hover_overlay: if dark {
                hsla(0., 0., 1., 0.08)
            } else {
                hsla(0., 0., 0., 0.05)
            },
            pressed_overlay: if dark {
                hsla(0., 0., 1., 0.16)
            } else {
                hsla(0., 0., 0., 0.10)
            },
            focus_ring: color(t.focus_ring()),
        }
    }
}

impl ChartColors {
    pub fn default_light() -> Self {
        Self::from_base(Tokens::LIGHT)
    }
    pub fn default_dark() -> Self {
        Self::from_base(Tokens::DARK)
    }

    fn from_base(t: Tokens) -> Self {
        let [
            channel_1,
            channel_2,
            channel_3,
            channel_4,
            channel_5,
            channel_6,
            channel_7,
            channel_8,
        ] = t.chart_colors().map(|c| Hsla::from(rgb(c)));
        Self {
            channel_1,
            channel_2,
            channel_3,
            channel_4,
            channel_5,
            channel_6,
            channel_7,
            channel_8,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_and_live_tokens_use_the_same_palette() {
        for (t, theme, preset) in [
            (
                Tokens::LIGHT,
                ThemeTokens::light(),
                crate::theme::ThemePresets::light(),
            ),
            (
                Tokens::DARK,
                ThemeTokens::dark(),
                crate::theme::ThemePresets::dark(),
            ),
        ] {
            assert_eq!(theme.accent_hex, preset.accent);
            assert_eq!(theme.colors.accent, Hsla::from(rgb(t.accent)));
            assert_eq!(theme.colors.surface, Hsla::from(rgb(t.surface)));
            assert_eq!(
                theme.colors.input_border,
                Hsla::from(rgb(t.control_border()))
            );
            for (index, expected) in t.chart_colors().into_iter().enumerate() {
                let actual = theme.chart_colors.get(index);
                assert_eq!(actual, Hsla::from(rgb(expected)));
                assert!((0.0..=1.0).contains(&actual.h));
                assert_eq!(actual.a, 1.0);
            }
        }
    }

    #[test]
    fn test_chart_colors_get() {
        let colors = ChartColors::default_light();
        assert_eq!(colors.get(0), colors.channel_1);
        assert_eq!(colors.get(7), colors.channel_8);
        assert_eq!(colors.get(8), colors.channel_1); // Wraps around
    }

    #[test]
    fn test_theme_tokens_creation() {
        let light = ThemeTokens::light();
        assert_eq!(light.name, "light");
        assert!(!light.is_dark);

        let dark = ThemeTokens::dark();
        assert_eq!(dark.name, "dark");
        assert!(dark.is_dark);
    }
}
