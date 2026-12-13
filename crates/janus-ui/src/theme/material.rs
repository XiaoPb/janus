use serde::{Deserialize, Serialize};

/// Material types for window surfaces
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum Material {
    /// Solid color, best performance
    Solid,
    /// Semi-transparent with blur, modern look
    Acrylic,
    /// Desktop background transparency with blur, immersive
    Mica,
    /// Mica variant, less transparent
    MicaAlt,
}

impl Material {
    /// Get the default material configuration
    pub fn default_config(&self) -> MaterialConfig {
        match self {
            Material::Solid => MaterialConfig {
                title_bar_opacity: 1.0,
                sidebar_opacity: 1.0,
                status_bar_opacity: 1.0,
                blur_radius: 0.0,
                opacity: 1.0,
            },
            Material::Acrylic => MaterialConfig {
                title_bar_opacity: 0.8,
                sidebar_opacity: 0.85,
                status_bar_opacity: 0.8,
                blur_radius: 30.0,
                opacity: 0.8,
            },
            Material::Mica => MaterialConfig {
                title_bar_opacity: 0.9,
                sidebar_opacity: 0.95,
                status_bar_opacity: 0.9,
                blur_radius: 50.0,
                opacity: 0.9,
            },
            Material::MicaAlt => MaterialConfig {
                title_bar_opacity: 0.95,
                sidebar_opacity: 0.95,
                status_bar_opacity: 0.95,
                blur_radius: 40.0,
                opacity: 0.95,
            },
        }
    }

    /// Get display name for UI
    pub fn display_name(&self) -> &'static str {
        match self {
            Material::Solid => "Solid",
            Material::Acrylic => "Acrylic",
            Material::Mica => "Mica",
            Material::MicaAlt => "Mica Alt",
        }
    }

    /// Get description for UI
    pub fn description(&self) -> &'static str {
        match self {
            Material::Solid => "No transparency, best performance",
            Material::Acrylic => "Semi-transparent with blur",
            Material::Mica => "Desktop background transparency",
            Material::MicaAlt => "Less transparent variant",
        }
    }

    /// Get performance impact description
    pub fn performance_impact(&self) -> &'static str {
        match self {
            Material::Solid => "Lowest",
            Material::Acrylic => "Medium",
            Material::Mica => "Higher",
            Material::MicaAlt => "Higher",
        }
    }

    /// Get recommended use case
    pub fn recommended_for(&self) -> &'static str {
        match self {
            Material::Solid => "Low-end devices, performance priority",
            Material::Acrylic => "Modern devices, Windows 11 style",
            Material::Mica => "High-end devices, immersive experience",
            Material::MicaAlt => "Sidebars, menus",
        }
    }

    /// All available materials
    pub fn all() -> &'static [Material] {
        &[
            Material::Solid,
            Material::Acrylic,
            Material::Mica,
            Material::MicaAlt,
        ]
    }
}

impl Default for Material {
    fn default() -> Self {
        Material::Solid
    }
}

/// Material configuration parameters
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MaterialConfig {
    /// TitleBar opacity (0.0 - 1.0)
    #[serde(default = "default_opacity")]
    pub title_bar_opacity: f32,

    /// Sidebar opacity (0.0 - 1.0)
    #[serde(default = "default_opacity")]
    pub sidebar_opacity: f32,

    /// StatusBar opacity (0.0 - 1.0)
    #[serde(default = "default_opacity")]
    pub status_bar_opacity: f32,

    /// Blur radius in pixels (0.0 - 60.0)
    #[serde(default)]
    pub blur_radius: f32,

    /// General opacity for quick access (defaults to title_bar_opacity)
    #[serde(skip)]
    pub opacity: f32,
}

fn default_opacity() -> f32 {
    1.0
}

impl Default for MaterialConfig {
    fn default() -> Self {
        Self {
            title_bar_opacity: 1.0,
            sidebar_opacity: 1.0,
            status_bar_opacity: 1.0,
            blur_radius: 0.0,
            opacity: 1.0,
        }
    }
}

impl MaterialConfig {
    /// Create a new MaterialConfig with general opacity
    pub fn with_opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }

    /// Set opacity from title_bar_opacity
    pub fn sync_opacity(&mut self) {
        self.opacity = self.title_bar_opacity;
    }
}

impl MaterialConfig {
    /// Clamp all values to valid ranges
    pub fn clamp(&mut self) {
        self.title_bar_opacity = self.title_bar_opacity.clamp(0.0, 1.0);
        self.sidebar_opacity = self.sidebar_opacity.clamp(0.0, 1.0);
        self.status_bar_opacity = self.status_bar_opacity.clamp(0.0, 1.0);
        self.blur_radius = self.blur_radius.clamp(0.0, 60.0);
    }

    /// Get clamped version without modifying self
    pub fn clamped(&self) -> Self {
        let mut config = self.clone();
        config.clamp();
        config
    }
}

/// Material application area
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterialArea {
    TitleBar,
    Sidebar,
    StatusBar,
    Workspace,
}

impl MaterialArea {
    /// Get opacity for this area from config
    pub fn opacity(&self, config: &MaterialConfig) -> f32 {
        match self {
            MaterialArea::TitleBar => config.title_bar_opacity,
            MaterialArea::Sidebar => config.sidebar_opacity,
            MaterialArea::StatusBar => config.status_bar_opacity,
            MaterialArea::Workspace => 1.0, // Workspace is always solid
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_material_default_configs() {
        let solid = Material::Solid.default_config();
        assert_eq!(solid.title_bar_opacity, 1.0);
        assert_eq!(solid.blur_radius, 0.0);

        let acrylic = Material::Acrylic.default_config();
        assert_eq!(acrylic.title_bar_opacity, 0.8);
        assert_eq!(acrylic.blur_radius, 30.0);
    }

    #[test]
    fn test_material_config_clamp() {
        let mut config = MaterialConfig {
            opacity: 1.0,
            title_bar_opacity: 1.5,
            sidebar_opacity: -0.5,
            status_bar_opacity: 0.5,
            blur_radius: 100.0,
        };
        config.clamp();
        assert_eq!(config.title_bar_opacity, 1.0);
        assert_eq!(config.sidebar_opacity, 0.0);
        assert_eq!(config.status_bar_opacity, 0.5);
        assert_eq!(config.blur_radius, 60.0);
    }

    #[test]
    fn test_material_area_opacity() {
        let config = MaterialConfig {
            opacity: 1.0,
            title_bar_opacity: 0.8,
            sidebar_opacity: 0.85,
            status_bar_opacity: 0.9,
            blur_radius: 30.0,
        };
        assert_eq!(MaterialArea::TitleBar.opacity(&config), 0.8);
        assert_eq!(MaterialArea::Sidebar.opacity(&config), 0.85);
        assert_eq!(MaterialArea::StatusBar.opacity(&config), 0.9);
        assert_eq!(MaterialArea::Workspace.opacity(&config), 1.0);
    }
}
