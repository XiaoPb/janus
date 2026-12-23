use janus_core::ConnectParams;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    English,
    #[default]
    SimplifiedChinese,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowBounds {
    pub width: u32,
    pub height: u32,
}

impl Default for WindowBounds {
    fn default() -> Self {
        Self {
            width: 960,
            height: 640,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsStore {
    language: Language,
    theme_mode: ThemeMode,
    window_bounds: WindowBounds,
    font_size: u8,
    data_path: String,
    recent_connections: Vec<ConnectParams>,
}

impl Default for SettingsStore {
    fn default() -> Self {
        Self {
            language: Language::default(),
            theme_mode: ThemeMode::default(),
            window_bounds: WindowBounds::default(),
            font_size: 14,
            data_path: Self::default_data_path(),
            recent_connections: Vec::new(),
        }
    }
}

impl SettingsStore {
    pub fn load() -> Self {
        Self::default()
    }

    pub fn save(&self) {
        // Phase 1 keeps preferences in memory; disk persistence is scheduled later.
        // Phase 5.2
    }

    pub fn language(&self) -> Language {
        self.language
    }

    pub fn set_language(&mut self, language: Language) {
        self.language = language;
    }

    pub fn theme_mode(&self) -> ThemeMode {
        self.theme_mode
    }

    pub fn set_theme_mode(&mut self, theme_mode: ThemeMode) {
        self.theme_mode = theme_mode;
    }

    pub fn window_bounds(&self) -> WindowBounds {
        self.window_bounds
    }

    pub fn set_window_bounds(&mut self, window_bounds: WindowBounds) {
        self.window_bounds = window_bounds;
    }

    pub fn font_size(&self) -> u8 {
        self.font_size
    }

    pub fn set_font_size(&mut self, font_size: u8) {
        self.font_size = font_size.clamp(10, 24);
    }

    /// Persist a location token for portable installations, never a CWD-relative path.
    pub const DATA_ALIAS: &'static str = "data";

    pub fn data_directory() -> Option<std::path::PathBuf> {
        let exe = std::env::current_exe().ok()?;
        let parent = exe.parent().filter(|dir| dir.is_absolute())?;
        Some(parent.join(Self::DATA_ALIAS))
    }

    pub fn default_data_path() -> String {
        Self::data_directory()
            .and_then(|p| p.into_os_string().into_string().ok())
            .unwrap_or_default()
    }

    pub fn data_path(&self) -> &str {
        &self.data_path
    }

    pub fn set_data_path(&mut self, data_path: String) {
        self.data_path = if data_path == Self::DATA_ALIAS {
            Self::default_data_path()
        } else {
            data_path
        };
    }

    pub fn recent_connections(&self) -> &[ConnectParams] {
        &self.recent_connections
    }

    pub fn remember_connection(&mut self, params: ConnectParams) {
        self.recent_connections.retain(|recent| recent != &params);
        self.recent_connections.insert(0, params);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_default_to_system_theme_and_simplified_chinese() {
        let settings = SettingsStore::load();

        assert_eq!(settings.theme_mode(), ThemeMode::System);
        assert_eq!(settings.language(), Language::SimplifiedChinese);
        assert_eq!(settings.window_bounds(), WindowBounds::default());
        assert_eq!(settings.font_size(), 14);
        assert_eq!(
            std::path::Path::new(settings.data_path()),
            std::env::current_exe()
                .unwrap()
                .parent()
                .unwrap()
                .join("data")
        );
        assert!(settings.recent_connections().is_empty());
    }

    #[test]
    fn font_size_is_clamped_to_supported_range() {
        let mut settings = SettingsStore::default();

        settings.set_font_size(3);
        assert_eq!(settings.font_size(), 10);

        settings.set_font_size(30);
        assert_eq!(settings.font_size(), 24);
    }

    #[test]
    fn recent_connections_do_not_alias_distinct_flow_modes() {
        use janus_core::SerialFlowControl;
        let mut settings = SettingsStore::default();
        let a = ConnectParams::default();
        let b = ConnectParams {
            flow_control: SerialFlowControl::RtsCts,
            ..a.clone()
        };
        settings.remember_connection(a.clone());
        settings.remember_connection(b.clone());
        assert_eq!(settings.recent_connections(), &[b, a]);
    }

    #[test]
    fn remembering_connection_moves_it_to_front_without_duplicates() {
        let mut settings = SettingsStore::default();
        let first = ConnectParams::default();
        let second = ConnectParams {
            port_name: "COM2".to_owned(),
            ..ConnectParams::default()
        };

        settings.remember_connection(first.clone());
        settings.remember_connection(second.clone());
        settings.remember_connection(first.clone());

        assert_eq!(settings.recent_connections(), &[first, second]);
    }
}
