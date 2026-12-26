use serde::{Deserialize, Serialize};

/// Material types for window surfaces
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum Material {
    /// Solid color, best performance
    #[default]
    Solid,
    /// Semi-transparent with blur, modern look
    Acrylic,
    /// Desktop background transparency with blur, immersive
    Mica,
    /// Mica variant, less transparent
    MicaAlt,
    /// An opaque, app-rendered refraction tint, not OS blur.
    Glass,
    /// Unblurred Windows DirectComposition, explicit selection only.
    Transparent,
}

impl Material {
    /// Get the default material configuration
    pub fn default_config(&self) -> MaterialConfig {
        match self {
            Material::Solid | Material::Glass | Material::Transparent => MaterialConfig {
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
            Material::Glass => "Glass",
            Material::Transparent => "Transparent",
        }
    }

    /// Get description for UI
    pub fn description(&self) -> &'static str {
        match self {
            Material::Solid => "No transparency, best performance",
            Material::Acrylic => "Semi-transparent with blur",
            Material::Mica => "Desktop background transparency",
            Material::MicaAlt => "Less transparent variant",
            Material::Transparent => "Unblurred transparent frame",
            Material::Glass => "In-app gradient and rim lighting",
        }
    }

    /// Get performance impact description
    pub fn performance_impact(&self) -> &'static str {
        match self {
            Material::Solid => "Lowest",
            Material::Acrylic => "Medium",
            Material::Mica => "Higher",
            Material::MicaAlt => "Higher",
            Material::Glass | Material::Transparent => "Low",
        }
    }

    /// Get recommended use case
    pub fn recommended_for(&self) -> &'static str {
        match self {
            Material::Solid => "Low-end devices, performance priority",
            Material::Acrylic => "Modern devices, Windows 11 style",
            Material::Mica => "High-end devices, immersive experience",
            Material::MicaAlt => "Sidebars, menus",
            Material::Transparent => "Windows frame only",
            Material::Glass => "Opaque in-app glass",
        }
    }

    /// All available materials
    pub fn all() -> &'static [Material] {
        &PICKER
    }
}

// Stable on-disk indices; do not derive these from the enum declaration.
pub(crate) const PICKER: [Material; 6] = [
    Material::Solid,
    Material::Mica,
    Material::Acrylic,
    Material::MicaAlt,
    Material::Glass,
    Material::Transparent,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Provider {
    Opaque,
    AppGlass,
    #[cfg(windows)]
    SystemRequested(u8),
    #[cfg(windows)]
    DirectAlpha(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fallback {
    HighContrast,
    CompositionUnverified,
    #[cfg(windows)]
    Attribute,
    #[cfg(windows)]
    Readability,
    #[cfg(windows)]
    Renderer,
    #[cfg(windows)]
    Effects,
    #[cfg(windows)]
    Remote,
    #[cfg(windows)]
    ConfirmAcrylic,
    #[cfg(windows)]
    ConfirmTransparent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Resolution {
    requested: Material,
    effective: Material,
    provider: Provider,
    fallback: Option<Fallback>,
}

/// gpui-pre-d3d11 0.3.16 can use either a premultiplied DirectComposition
/// swapchain or an alpha-ignoring HWND surface. The active path isn't exposed
/// to Janus, and gpui-pre-windows drops DWM errors. Don't use OS version,
/// titlebar transparency or a successful attribute write as proof of composition.
pub(crate) fn resolve(index: usize, high_contrast: bool) -> Resolution {
    use Material::*;
    let requested = PICKER.get(index).copied().unwrap_or(Solid);
    let fallback = match requested {
        Solid => None,
        _ if high_contrast => Some(Fallback::HighContrast),
        Glass => None,
        Mica | MicaAlt | Acrylic | Transparent => Some(Fallback::CompositionUnverified),
    };
    let effective = if fallback.is_some() { Solid } else { requested };
    let provider = if effective == Glass {
        Provider::AppGlass
    } else {
        Provider::Opaque
    };
    Resolution {
        requested,
        effective,
        provider,
        fallback,
    }
}

// The default Windows build opts into Mica Alt. Never turn a normal process into a fixture:
// probe mode deliberately bypasses both loading and saving preferences.
pub(crate) const DEFAULT_INDEX: usize = if cfg!(all(windows, feature = "windows-mica-alt")) {
    3
} else {
    0
};

pub(crate) fn native_enabled() -> bool {
    cfg!(all(windows, feature = "windows-mica-alt")) || probe_enabled()
}

pub(crate) fn probe_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        cfg!(windows)
            && std::env::args().any(|arg| arg == "--probe-native-backdrop")
            && std::env::var("JANUS_NATIVE_BACKDROP_PROBE").as_deref() == Ok("1")
    })
}

#[cfg(windows)]
mod native;

#[derive(Default)]
pub(crate) struct Backdrop {
    #[cfg(windows)]
    native: native::State,
    resolved: Option<Resolution>,
}
impl Backdrop {
    pub(crate) fn polling(&self) -> bool {
        self.resolved.is_some()
    }
    pub(crate) fn current(&self, index: usize, high: bool) -> Resolution {
        let base = resolve(index, high);
        self.resolved
            .filter(|s| !high && s.requested == base.requested)
            .unwrap_or(base)
    }
}

impl Resolution {
    /// A selected tint gets up to 78% app coverage. Never weaken the
    /// contrast floor computed for the actual shell in the native provider.
    pub(crate) fn with_tint(self, active: bool, opacity: u8) -> Self {
        #[cfg(windows)]
        if active
            && let Provider::SystemRequested(alpha) | Provider::DirectAlpha(alpha) = self.provider
        {
            let coat = 179 + opacity.min(100) / 5;
            return Self {
                provider: if self.effective == Material::Transparent {
                    Provider::DirectAlpha(alpha.max(coat))
                } else {
                    Provider::SystemRequested(alpha.max(coat))
                },
                ..self
            };
        }
        #[cfg(not(windows))]
        let _ = (active, opacity);
        self
    }

    pub(crate) fn description(self, en: bool) -> &'static str {
        match (self.fallback, self.provider, en) {
            (Some(Fallback::HighContrast), _, false) => "高对比度下使用纯色，保留材质选择。",
            (Some(Fallback::HighContrast), _, true) => "High contrast uses Solid. Choice retained.",
            #[cfg(windows)]
            (Some(Fallback::ConfirmTransparent), _, false) => "重新选择透明以显示后方内容",
            #[cfg(windows)]
            (Some(Fallback::ConfirmTransparent), _, true) => {
                "Reselect Transparent to reveal windows behind."
            }
            #[cfg(windows)]
            (None, Provider::DirectAlpha(_), false) => "窗口框架透出后方内容，不模糊。",
            #[cfg(windows)]
            (None, Provider::DirectAlpha(_), true) => "Transparent frame, no desktop blur.",
            #[cfg(windows)]
            (Some(Fallback::ConfirmAcrylic), _, false) => "请重新选择亚克力以启用桌面模糊",
            #[cfg(windows)]
            (Some(Fallback::ConfirmAcrylic), _, true) => "Reselect Acrylic to enable desktop blur.",
            #[cfg(windows)]
            (Some(Fallback::Remote), _, false) => "远程会话使用纯色",
            #[cfg(windows)]
            (Some(Fallback::Remote), _, true) => "Remote session: using Solid.",
            #[cfg(windows)]
            (Some(Fallback::Effects), _, false) => "系统透明效果不可用，已使用纯色",
            #[cfg(windows)]
            (Some(Fallback::Effects), _, true) => "System transparency unavailable. Using Solid.",
            #[cfg(windows)]
            (Some(Fallback::Renderer), _, false) => "透明合成不可用，已使用纯色",
            #[cfg(windows)]
            (Some(Fallback::Renderer), _, true) => "Transparent renderer unavailable. Using Solid.",
            #[cfg(windows)]
            (Some(Fallback::Readability), _, false) => "对比度不足，已使用纯色",
            #[cfg(windows)]
            (Some(Fallback::Readability), _, true) => "Insufficient contrast. Using Solid.",
            #[cfg(windows)]
            (Some(Fallback::Attribute), _, false) => "系统不支持或未确认材质，已使用纯色",
            #[cfg(windows)]
            (Some(Fallback::Attribute), _, true) => {
                "Backdrop unsupported or rejected. Using Solid."
            }
            (Some(Fallback::CompositionUnverified), _, false) => {
                "无法确认窗口透明合成，使用纯色并保留选择。"
            }
            (Some(Fallback::CompositionUnverified), _, true) => {
                "Composition unverified. Using Solid; choice retained."
            }
            #[cfg(windows)]
            (None, Provider::SystemRequested(_), false) => {
                "系统已接受材质请求，实际显示由 Windows 决定。"
            }
            #[cfg(windows)]
            (None, Provider::SystemRequested(_), true) => {
                "Windows accepted the request; rendering may vary."
            }
            (None, Provider::AppGlass, false) => "应用内玻璃：渐变和高光，不模糊桌面。",
            (None, Provider::AppGlass, true) => {
                "In-app Glass: tint and rim lighting, no desktop blur."
            }
            (None, Provider::Opaque, false) => "不透明背景，不依赖系统透明效果。",
            (None, Provider::Opaque, true) => "Opaque background, no system transparency required.",
        }
    }

    // Only the title rows and rail sit directly on the system material.
    // Keep all workspace, overlay and status tokens exactly as configured.
    pub(crate) fn shell_tokens(self, t: crate::ui::Tokens) -> crate::ui::Tokens {
        #[cfg(windows)]
        if let Provider::SystemRequested(alpha) | Provider::DirectAlpha(alpha) = self.provider {
            return native::shell_tokens(t, alpha);
        }
        t
    }

    /// Evaluate the wordmark on the painted chrome, not the workspace. The
    /// normal native tint uses the nominal chrome color: the actual desktop
    /// composite cannot be inferred, and worst-case black wallpaper would
    /// make a light brand tint darker even on the ordinary light backdrop.
    pub(crate) fn wordmark_backgrounds(self, t: &crate::ui::Tokens, opacity: u8) -> [u32; 2] {
        match self.provider {
            Provider::Opaque => t.shell_stops(),
            #[cfg(windows)]
            Provider::SystemRequested(alpha) | Provider::DirectAlpha(alpha) => {
                if alpha >= native::NOMINAL_WORDMARK_MIN_ALPHA {
                    [t.background; 2]
                } else {
                    // Extra transparency: prefer a robust contrast range.
                    native::extremes(t.background, alpha)
                }
            }
            Provider::AppGlass => glass_stops(t, opacity),
        }
    }

    pub(crate) fn backdrop(self, t: &crate::ui::Tokens, opacity: u8) -> gpui_kit::Background {
        use gpui_kit::{linear_color_stop, linear_gradient, rgb};
        if self.provider == Provider::Opaque {
            return t.shell_backdrop();
        }
        #[cfg(windows)]
        if let Provider::SystemRequested(alpha) | Provider::DirectAlpha(alpha) = self.provider {
            // Diagnostics only. Compare the exact same RGB against the unmodified
            // system material, rather than comparing two unrelated gradients.
            let alpha = if probe_enabled() {
                match std::env::var("JANUS_MICA_ALT_REFERENCE").as_deref() {
                    Ok("opaque") => 255,
                    Ok("native") => 0,
                    _ => alpha,
                }
            } else {
                alpha
            };
            return gpui_kit::rgba((t.background << 8) | u32::from(alpha)).into();
        }
        let [from, to] = glass_stops(t, opacity);
        linear_gradient(
            32.,
            linear_color_stop(rgb(from), 0.),
            linear_color_stop(rgb(to), 1.),
        )
    }

    pub(crate) fn frame(self, t: &crate::ui::Tokens) -> u32 {
        if self.provider == Provider::AppGlass {
            crate::ui::mix_rgb(t.line, 0xffffff, 44)
        } else {
            t.line
        }
    }
}

// The glass frame uses only the explicit frame tint and neutral frost,
// never an implicit wash derived from button colours.
pub(crate) fn glass_stops(t: &crate::ui::Tokens, opacity: u8) -> [u32; 2] {
    use crate::ui::mix_rgb;
    // Reserve more contrast for the wallpaper. A mid-grey frame consumes the
    // same contrast budget as the image, so a lower tint mix alone would just
    // lower the safe image opacity. Keep the user's frame hue at the far stop.
    let glint = if t.ink == crate::ui::Tokens::LIGHT.ink {
        0xffffff
    } else {
        0
    };
    [
        mix_rgb(t.surface, glint, 80 + u32::from(opacity.min(100)) / 5),
        mix_rgb(t.background, glint, 60),
    ]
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
    fn requested_material_is_not_proof_of_composition() {
        assert_eq!(
            PICKER,
            [
                Material::Solid,
                Material::Mica,
                Material::Acrylic,
                Material::MicaAlt,
                Material::Glass,
                Material::Transparent
            ]
        );
        for (i, requested) in PICKER.into_iter().enumerate() {
            let result = resolve(i, false);
            assert_eq!(result.requested, requested);
            assert_eq!(resolve(i, true).effective, Material::Solid);
            assert_eq!(result.fallback.is_some(), matches!(i, 1..=3 | 5));
            assert_eq!(
                result.effective,
                if i == 4 {
                    Material::Glass
                } else {
                    Material::Solid
                }
            );
        }
    }

    #[test]
    fn brand_wordmark_uses_the_resolved_caption_backdrop_not_the_workspace() {
        use crate::ui::{Tokens, contrast};
        use janus_services::ThemeMode;

        // Untinted Mica Alt uses the uniform light shell background; its
        // conservative opaque fallback can support a visible lift.
        let mica = resolve(3, false);
        let mut default_coat = Tokens::LIGHT;
        default_coat.set_window_background(default_coat.background);
        let default_wordmark = mica
            .shell_tokens(default_coat)
            .with_brand_wordmark(
                ThemeMode::Light,
                0x1265d7,
                mica.wordmark_backgrounds(&default_coat, 100),
                false,
            )
            .brand_wordmark;
        assert_eq!(default_wordmark, 0x1b6bd9);

        let mut coat = Tokens::LIGHT;
        coat.set_window_background(0xece8da);
        for (i, bg) in [
            (0, coat.shell_stops()),
            (3, coat.shell_stops()), // when native Mica Alt isn't proven
            (4, glass_stops(&coat, 72)),
        ] {
            let material = resolve(i, false);
            let stops = material.wordmark_backgrounds(&coat, 72);
            assert_eq!(stops, bg);
            let wordmark = material
                .shell_tokens(coat)
                .with_brand_wordmark(ThemeMode::Light, 0xf2a85c, stops, false)
                .brand_wordmark;
            assert!(stops.into_iter().all(|bg| contrast(wordmark, bg) >= 4.5));
        }

        #[cfg(windows)]
        {
            let material = Resolution {
                requested: Material::MicaAlt,
                effective: Material::MicaAlt,
                provider: Provider::SystemRequested(native::NOMINAL_WORDMARK_MIN_ALPHA),
                fallback: None,
            };
            let stops = material.wordmark_backgrounds(&default_coat, 100);
            assert_eq!(stops, [default_coat.background; 2]);
            assert_eq!(
                material
                    .shell_tokens(default_coat)
                    .with_brand_wordmark(ThemeMode::Light, 0x1265d7, stops, false)
                    .brand_wordmark,
                default_wordmark
            );

            let translucent = Resolution {
                provider: Provider::SystemRequested(170),
                ..material
            };
            let stops = translucent.wordmark_backgrounds(&coat, 72);
            assert_eq!(stops, native::extremes(coat.background, 170));
            assert_ne!(stops, coat.shell_stops());
            let mark = translucent
                .shell_tokens(coat)
                .with_brand_wordmark(ThemeMode::Light, 0x1265d7, stops, false)
                .brand_wordmark;
            assert!(stops.into_iter().all(|bg| contrast(mark, bg) >= 4.5));
        }
    }

    #[test]
    fn glass_keeps_the_workspace_opaque_and_legible() {
        use crate::ui::{Tokens, contrast};
        for t in [Tokens::LIGHT, Tokens::DARK] {
            for opacity in [0, 50, 100] {
                let [a, b] = glass_stops(&t, opacity);
                assert_ne!(a, b);
                let green = t.with_appearance(0x00a64e, false);
                assert_ne!(green.accent, t.accent);
                assert_eq!(glass_stops(&green, opacity), [a, b]);
                for bg in [a, b] {
                    for text in [t.ink, t.ink_muted, t.accent] {
                        assert!(contrast(text, bg) >= 4.5);
                    }
                }
                assert_ne!(resolve(4, false).frame(&t), t.line);
                assert_eq!(resolve(4, true).frame(&t), t.line);
                assert_eq!(resolve(1, false).backdrop(&t, opacity), t.shell_backdrop());
            }
        }
    }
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
