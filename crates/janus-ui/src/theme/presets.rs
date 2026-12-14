use std::sync::Arc;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use super::{
    material::{Material, MaterialConfig},
    tokens::ThemeTokens,
};

/// Theme preset definition
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThemePreset {
    /// Theme name (internal ID)
    pub name: String,

    /// Display name (shown in UI)
    pub display_name: String,

    /// Is dark theme
    pub is_dark: bool,

    /// Accent color (hex)
    #[serde(default)]
    pub accent: String,

    /// Material type
    #[serde(default)]
    pub material: Material,

    /// Material configuration (optional, uses material default if not provided)
    #[serde(default)]
    pub material_config: Option<MaterialConfig>,

    /// Theme icon emoji
    #[serde(default)]
    pub icon: String,
}

impl ThemePreset {
    /// Get material config, using default if not specified
    pub fn get_material_config(&self) -> MaterialConfig {
        self.material_config
            .clone()
            .unwrap_or_else(|| self.material.default_config())
    }
}

/// Built-in theme presets
pub struct ThemePresets;

impl ThemePresets {
    /// Get all built-in theme presets
    pub fn all() -> Vec<ThemePreset> {
        vec![
            Self::light(),
            Self::dark(),
            Self::dark_gray(),
            Self::blue_acrylic(),
            Self::green_acrylic(),
            Self::purple_mica(),
            Self::amber_mica(),
        ]
    }

    /// Light theme (Solid)
    pub fn light() -> ThemePreset {
        ThemePreset {
            name: "light".to_string(),
            display_name: "Light".to_string(),
            is_dark: false,
            accent: format!("#{:06x}", crate::ui::Tokens::LIGHT.accent),
            material: Material::Solid,
            material_config: None,
            icon: "☀️".to_string(),
        }
    }

    /// Dark theme (Solid)
    pub fn dark() -> ThemePreset {
        ThemePreset {
            name: "dark".to_string(),
            display_name: "Dark".to_string(),
            is_dark: true,
            accent: format!("#{:06x}", crate::ui::Tokens::DARK.accent),
            material: Material::Solid,
            material_config: None,
            icon: "🌙".to_string(),
        }
    }

    /// Dark Gray theme (Solid)
    pub fn dark_gray() -> ThemePreset {
        ThemePreset {
            name: "dark_gray".to_string(),
            display_name: "Dark Gray".to_string(),
            is_dark: true,
            accent: "#4cc2ff".to_string(),
            material: Material::Solid,
            material_config: None,
            icon: "🌓".to_string(),
        }
    }

    /// Blue Acrylic theme
    pub fn blue_acrylic() -> ThemePreset {
        ThemePreset {
            name: "blue_acrylic".to_string(),
            display_name: "Blue".to_string(),
            is_dark: false,
            accent: "#0078d4".to_string(),
            material: Material::Acrylic,
            material_config: None,
            icon: "💙".to_string(),
        }
    }

    /// Green Acrylic theme
    pub fn green_acrylic() -> ThemePreset {
        ThemePreset {
            name: "green_acrylic".to_string(),
            display_name: "Green".to_string(),
            is_dark: false,
            accent: "#10893e".to_string(),
            material: Material::Acrylic,
            material_config: None,
            icon: "💚".to_string(),
        }
    }

    /// Purple Mica theme
    pub fn purple_mica() -> ThemePreset {
        ThemePreset {
            name: "purple_mica".to_string(),
            display_name: "Purple".to_string(),
            is_dark: false,
            accent: "#8b5cf6".to_string(),
            material: Material::Mica,
            material_config: None,
            icon: "💜".to_string(),
        }
    }

    /// Amber Mica theme
    pub fn amber_mica() -> ThemePreset {
        ThemePreset {
            name: "amber_mica".to_string(),
            display_name: "Amber".to_string(),
            is_dark: false,
            accent: "#f59e0b".to_string(),
            material: Material::Mica,
            material_config: None,
            icon: "🧡".to_string(),
        }
    }

    /// Find preset by name
    pub fn find(name: &str) -> Option<ThemePreset> {
        Self::all().into_iter().find(|p| p.name == name)
    }

    /// Get preset names for dropdown
    pub fn names() -> Vec<String> {
        Self::all().into_iter().map(|p| p.name).collect()
    }

    /// Get display names for dropdown
    pub fn display_names() -> Vec<String> {
        Self::all().into_iter().map(|p| p.display_name).collect()
    }
}

/// Theme manager for loading and switching themes
pub struct ThemeManager {
    current_theme: Arc<ThemeTokens>,
    presets: Vec<ThemePreset>,
}

impl ThemeManager {
    /// Create a new theme manager with default theme
    pub fn new() -> Self {
        Self {
            current_theme: Arc::new(ThemeTokens::light()),
            presets: ThemePresets::all(),
        }
    }

    /// Get current theme
    pub fn current(&self) -> &ThemeTokens {
        &self.current_theme
    }

    /// Get all presets
    pub fn presets(&self) -> &[ThemePreset] {
        &self.presets
    }

    /// Switch to a preset theme by name
    pub fn switch_to_preset(&mut self, name: &str) -> Result<()> {
        let preset = ThemePresets::find(name)
            .with_context(|| format!("Theme preset '{}' not found", name))?;

        self.switch_to_theme(preset)
    }

    /// Switch to a theme preset
    pub fn switch_to_theme(&mut self, preset: ThemePreset) -> Result<()> {
        // Create theme tokens from preset
        let mut tokens = if preset.is_dark {
            ThemeTokens::dark()
        } else {
            ThemeTokens::light()
        };

        // Apply preset customizations (clone strings to avoid move)
        tokens.name = preset.name.clone();
        tokens.display_name = preset.display_name.clone();
        tokens.accent_hex = preset.accent.clone();
        tokens.material = preset.material;
        tokens.material_config = preset.get_material_config();

        self.current_theme = Arc::new(tokens);
        Ok(())
    }

    /// Load theme from JSON string
    pub fn load_from_json(&mut self, json: &str) -> Result<()> {
        let preset: ThemePreset =
            serde_json::from_str(json).context("Failed to parse theme JSON")?;

        self.switch_to_theme(preset)
    }

    /// Save current theme as JSON
    pub fn save_as_json(&self) -> Result<String> {
        // Convert current theme tokens back to preset format
        let preset = ThemePreset {
            name: self.current_theme.name.clone(),
            display_name: self.current_theme.display_name.clone(),
            is_dark: self.current_theme.is_dark,
            accent: self.current_theme.accent_hex.clone(),
            material: self.current_theme.material,
            material_config: Some(self.current_theme.material_config.clone()),
            icon: String::new(), // Icon is not stored in tokens
        };

        serde_json::to_string_pretty(&preset).context("Failed to serialize theme to JSON")
    }
}

impl Default for ThemeManager {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_theme_presets_all() {
        let presets = ThemePresets::all();
        assert_eq!(presets.len(), 7); // 7 built-in presets
    }

    #[test]
    fn test_theme_preset_find() {
        let light = ThemePresets::find("light");
        assert!(light.is_some());
        assert_eq!(light.unwrap().display_name, "Light");

        let invalid = ThemePresets::find("invalid");
        assert!(invalid.is_none());
    }

    #[test]
    fn test_theme_manager_switch() {
        let mut manager = ThemeManager::new();
        assert_eq!(manager.current().name, "light");

        manager.switch_to_preset("dark").unwrap();
        assert_eq!(manager.current().name, "dark");
        assert!(manager.current().is_dark);
    }

    #[test]
    fn test_theme_manager_json_roundtrip() {
        let mut manager = ThemeManager::new();
        manager.switch_to_preset("blue_acrylic").unwrap();

        let json = manager.save_as_json().unwrap();
        assert!(json.contains("blue_acrylic"));
        assert!(json.contains("Acrylic"));

        let mut manager2 = ThemeManager::new();
        manager2.load_from_json(&json).unwrap();
        assert_eq!(manager2.current().name, "blue_acrylic");
        assert_eq!(manager2.current().material, Material::Acrylic);
    }

    #[test]
    fn test_material_config_default() {
        let preset = ThemePresets::blue_acrylic();
        let config = preset.get_material_config();
        assert_eq!(config.blur_radius, 30.0); // Acrylic default
    }
}
