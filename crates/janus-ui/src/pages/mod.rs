//! Page modules: one file per sidebar route.
//!
//! Every page renders from a borrowed [`PageContext`]; pages never own backend
//! state, so switching routes is free and the service stays the single source of
//! truth.

use std::path::{Path, PathBuf};

/// Resolve the platform default and preserve existing Documents aliases; never use CWD.
pub(crate) fn resolve_recording_root(folder: &str, home: Option<PathBuf>) -> Option<PathBuf> {
    if folder.trim().is_empty() || folder == janus_services::SettingsStore::DATA_ALIAS {
        return crate::platform_paths::default_recording_root();
    }
    let path = Path::new(folder);
    if path
        .components()
        .any(|v| matches!(v, std::path::Component::ParentDir))
    {
        return None;
    }
    if path.is_absolute() {
        return Some(path.to_owned());
    }
    if !path.starts_with("Documents") {
        return None;
    }
    Some(home.filter(|base| base.is_absolute())?.join(path))
}

pub(crate) mod choice;
pub mod connect;
pub(crate) mod dashboard;
#[cfg(windows)]
#[path = "plot/workspace/csv_picker.rs"]
mod file_picker;
pub mod plot;
pub mod settings;
pub mod terminal;
pub mod tools;

use janus_services::{AppService, ConnectParams, Language, SerialPortInfo, ServiceMode, ThemeMode};
pub mod home;
pub mod protocols;
use crate::components::app_icon::IconId;

use crate::{DeviceTab, DeviceView, locale_id};

/// Width inside the workspace frame, including page padding. The layout
/// probe may render at a different logical size than the host window.
pub(crate) fn workspace_width(app: &crate::JanusApp, window: &gpui_kit::Window) -> f32 {
    if app.in_session_window() {
        return f32::from(window.viewport_size().width)
            - 2. * (crate::state::navigation::FRAME_INSET
                + crate::state::navigation::FRAME_STROKE);
    }
    app.layout_probe.as_ref().map_or_else(
        || f32::from(window.viewport_size().width),
        |probe| probe.1.0,
    ) - app.rail.width()
        - 2. * (crate::state::navigation::FRAME_INSET + crate::state::navigation::FRAME_STROKE)
}

/// Data a page needs from the app shell, borrowed for one render pass.
pub struct PageContext<'a> {
    pub preferences: &'a settings::Preferences,
    pub toolbox: &'a tools::Toolbox,
    pub(crate) devices_ui: &'a connect::DeviceWorkspace,
    pub service: &'a AppService,
    pub active: &'a DeviceTab,
    pub view: Option<&'a DeviceView>,
    pub available_ports: &'a [SerialPortInfo],
    pub scan_error: Option<&'a str>,
    pub last_error: Option<&'a str>,
    pub language: Language,
    pub theme: ThemeMode,
    pub tokens: crate::ui::Tokens,
    pub plot_paused: bool,
    /// Serial frame settings the connect page edits.
    pub serial_params: &'a ConnectParams,
    /// Ports that currently own a connected device tab.
    pub connected_ports: &'a [String],
}

impl PageContext<'_> {
    pub fn locale(&self) -> &'static str {
        locale_id(self.language)
    }

    pub fn mock(&self) -> bool {
        self.service.mode() == ServiceMode::Mock
    }
}

/// Only module roots live in the rail. Session and dataset IDs stay with their owners.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Route {
    Home,
    Uart,
    Ble,
    Tcp,
    Rtt,
    Mqtt,
    Protocols,
    Dashboard,
    Plot,
    Tools,
    Settings,
}
impl Route {
    pub const ALL: [Self; 11] = [
        Self::Home,
        Self::Uart,
        Self::Ble,
        Self::Tcp,
        Self::Rtt,
        Self::Mqtt,
        Self::Protocols,
        Self::Dashboard,
        Self::Plot,
        Self::Tools,
        Self::Settings,
    ];
    pub fn key(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Uart => "uart",
            Self::Ble => "ble",
            Self::Tcp => "tcp",
            Self::Rtt => "rtt",
            Self::Mqtt => "mqtt",
            Self::Protocols => "protocols",
            Self::Dashboard => "dashboard",
            Self::Plot => "plot",
            Self::Tools => "tools",
            Self::Settings => "settings",
        }
    }
    pub fn icon(self) -> IconId {
        match self {
            Self::Home => IconId::Home,
            Self::Uart => IconId::Uart,
            Self::Ble => IconId::Ble,
            Self::Tcp => IconId::Tcp,
            Self::Rtt => IconId::Terminal,
            Self::Mqtt => IconId::Mqtt,
            Self::Protocols => IconId::Protocols,
            Self::Dashboard => IconId::Dashboard,
            Self::Plot => IconId::Plot,
            Self::Tools => IconId::Tools,
            Self::Settings => IconId::Settings,
        }
    }
    pub fn is_device(self) -> bool {
        matches!(
            self,
            Self::Uart | Self::Ble | Self::Tcp | Self::Rtt | Self::Mqtt
        )
    }
    pub fn title(self, language: Language) -> String {
        let locale = locale_id(language);
        let key = format!("module_{}", self.key());
        rust_i18n::t!(&key, locale = locale).to_string()
    }
    pub fn pinned(self, language: Language) -> String {
        if self.is_device() || self == Self::Plot {
            let locale = locale_id(language);
            let key = format!("start_{}", self.key());
            rust_i18n::t!(&key, locale = locale).to_string()
        } else {
            self.title(language)
        }
    }
    // Transitional link used by the legacy terminal's disconnected empty state.
    #[allow(non_upper_case_globals)]
    pub const Connect: Self = Self::Uart;
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unique_routes_have_bilingual_fixed_entries() {
        assert_eq!(
            Route::ALL
                .map(Route::key)
                .into_iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            11
        );
        for lang in [Language::English, Language::SimplifiedChinese] {
            for route in Route::ALL {
                let title = route.title(lang);
                let tab = route.pinned(lang);
                assert!(!title.starts_with("module_") && !tab.starts_with("start_"));
                assert_eq!(title != tab, route.is_device() || route == Route::Plot);
            }
        }
    }
}
