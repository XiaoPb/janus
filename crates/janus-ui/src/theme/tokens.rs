use gpui_kit::Hsla;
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
            accent_hex: "#0078d4".to_string(),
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
            accent_hex: "#4cc2ff".to_string(),
            material: Material::Solid,
            material_config: Material::Solid.default_config(),
            colors: ColorTokens::dark(),
            chart_colors: ChartColors::default_dark(),
        }
    }
}

impl ColorTokens {
    /// Light theme colors
    pub fn light() -> Self {
        Self {
            background: hex_to_hsla("#f3f3f3"),
            foreground: hex_to_hsla("#1b1b1b"),

            surface: hex_to_hsla("#fbfbfb"),
            surface_elevated: hex_to_hsla("#ffffff"),
            surface_hover: hex_to_hsla("#f5f5f5"),

            ink: hex_to_hsla("#1b1b1b"),
            ink_muted: hex_to_hsla("#626262"),
            ink_subtle: hex_to_hsla("#9e9e9e"),

            line: hex_to_hsla("#dedede"),
            line_subtle: hex_to_hsla("#ebebeb"),

            accent: hex_to_hsla("#0078d4"),
            accent_hover: hex_to_hsla("#106ebe"),
            accent_pressed: hex_to_hsla("#005a9e"),
            accent_soft: hex_to_hsla("#e5f1fb"),

            success: hex_to_hsla("#10893e"),
            success_soft: hex_to_hsla("#dff6dd"),
            warning: hex_to_hsla("#b8860b"),
            warning_soft: hex_to_hsla("#fff4ce"),
            danger: hex_to_hsla("#c4314b"),
            danger_soft: hex_to_hsla("#fde7ea"),
            info: hex_to_hsla("#0078d4"),
            info_soft: hex_to_hsla("#e5f1fb"),

            disabled: hex_to_hsla("#f5f5f5"),
            disabled_foreground: hex_to_hsla("#c8c8c8"),

            input_background: hex_to_hsla("#ffffff"),
            input_foreground: hex_to_hsla("#1b1b1b"),
            input_border: hex_to_hsla("#dedede"),
            input_border_focus: hex_to_hsla("#0078d4"),

            selection: hex_to_hsla("#b3d7ff"),

            shadow: hsla(0.0, 0.0, 0.0, 0.08),

            code_background: hex_to_hsla("#f5f5f5"),
            code_foreground: hex_to_hsla("#1b1b1b"),

            hover_overlay: hsla(0.0, 0.0, 0.0, 0.05),
            pressed_overlay: hsla(0.0, 0.0, 0.0, 0.10),
            focus_ring: hex_to_hsla("#0078d4"),
        }
    }

    /// Dark theme colors
    pub fn dark() -> Self {
        Self {
            background: hex_to_hsla("#1b1b1b"),
            foreground: hex_to_hsla("#ffffff"),

            surface: hex_to_hsla("#2b2b2b"),
            surface_elevated: hex_to_hsla("#3b3b3b"),
            surface_hover: hex_to_hsla("#353535"),

            ink: hex_to_hsla("#ffffff"),
            ink_muted: hex_to_hsla("#c8c8c8"),
            ink_subtle: hex_to_hsla("#9e9e9e"),

            line: hex_to_hsla("#3f3f3f"),
            line_subtle: hex_to_hsla("#2f2f2f"),

            accent: hex_to_hsla("#4cc2ff"),
            accent_hover: hex_to_hsla("#6dd3ff"),
            accent_pressed: hex_to_hsla("#2bb0ed"),
            accent_soft: hex_to_hsla("#1a3a4a"),

            success: hex_to_hsla("#3fb950"),
            success_soft: hex_to_hsla("#1a2e1a"),
            warning: hex_to_hsla("#d99c00"),
            warning_soft: hex_to_hsla("#3a2f1a"),
            danger: hex_to_hsla("#f85149"),
            danger_soft: hex_to_hsla("#3a1a1a"),
            info: hex_to_hsla("#4cc2ff"),
            info_soft: hex_to_hsla("#1a3a4a"),

            disabled: hex_to_hsla("#2b2b2b"),
            disabled_foreground: hex_to_hsla("#626262"),

            input_background: hex_to_hsla("#2b2b2b"),
            input_foreground: hex_to_hsla("#ffffff"),
            input_border: hex_to_hsla("#3f3f3f"),
            input_border_focus: hex_to_hsla("#4cc2ff"),

            selection: hex_to_hsla("#264f78"),

            shadow: hsla(0.0, 0.0, 0.0, 0.3),

            code_background: hex_to_hsla("#1e1e1e"),
            code_foreground: hex_to_hsla("#d4d4d4"),

            hover_overlay: hsla(0.0, 0.0, 1.0, 0.08),
            pressed_overlay: hsla(0.0, 0.0, 1.0, 0.16),
            focus_ring: hex_to_hsla("#4cc2ff"),
        }
    }
}

impl ChartColors {
    /// Default light theme chart colors
    pub fn default_light() -> Self {
        Self {
            channel_1: hex_to_hsla("#0078d4"), // Blue
            channel_2: hex_to_hsla("#10893e"), // Green
            channel_3: hex_to_hsla("#d98b00"), // Orange
            channel_4: hex_to_hsla("#b45cd6"), // Purple
            channel_5: hex_to_hsla("#ff6b6b"), // Red
            channel_6: hex_to_hsla("#2bb3a3"), // Teal
            channel_7: hex_to_hsla("#f59e0b"), // Amber
            channel_8: hex_to_hsla("#8b5cf6"), // Violet
        }
    }

    /// Default dark theme chart colors
    pub fn default_dark() -> Self {
        Self {
            channel_1: hex_to_hsla("#4cc2ff"), // Blue
            channel_2: hex_to_hsla("#3fb950"), // Green
            channel_3: hex_to_hsla("#f9a825"), // Orange
            channel_4: hex_to_hsla("#c77dff"), // Purple
            channel_5: hex_to_hsla("#ff8787"), // Red
            channel_6: hex_to_hsla("#4ecdc4"), // Teal
            channel_7: hex_to_hsla("#fbbf24"), // Amber
            channel_8: hex_to_hsla("#a78bfa"), // Violet
        }
    }
}

/// Helper function to convert hex color to Hsla
fn hex_to_hsla(hex: &str) -> Hsla {
    let hex = hex.trim_start_matches('#');
    let r = u8::from_str_radix(&hex[0..2], 16).unwrap_or(0) as f32 / 255.0;
    let g = u8::from_str_radix(&hex[2..4], 16).unwrap_or(0) as f32 / 255.0;
    let b = u8::from_str_radix(&hex[4..6], 16).unwrap_or(0) as f32 / 255.0;

    rgb_to_hsla(r, g, b, 1.0)
}

/// Helper function to create Hsla directly
fn hsla(h: f32, s: f32, l: f32, a: f32) -> Hsla {
    Hsla { h, s, l, a }
}

/// Convert RGB to HSLA
fn rgb_to_hsla(r: f32, g: f32, b: f32, a: f32) -> Hsla {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;

    let l = (max + min) / 2.0;

    let s = if delta == 0.0 {
        0.0
    } else {
        delta / (1.0 - (2.0 * l - 1.0).abs())
    };

    let h = if delta == 0.0 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / delta) % 6.0)
    } else if max == g {
        60.0 * (((b - r) / delta) + 2.0)
    } else {
        60.0 * (((r - g) / delta) + 4.0)
    };

    Hsla {
        h: h / 360.0,
        s,
        l,
        a,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_hex_to_hsla() {
        let blue = hex_to_hsla("#0078d4");
        assert!(blue.h >= 0.0 && blue.h <= 1.0);
        assert!(blue.s >= 0.0 && blue.s <= 1.0);
        assert!(blue.l >= 0.0 && blue.l <= 1.0);
        assert_eq!(blue.a, 1.0);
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
