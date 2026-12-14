//! Page modules: one file per sidebar route.
//!
//! Every page renders from a borrowed [`PageContext`]; pages never own backend
//! state, so switching routes is free and the service stays the single source of
//! truth.

pub mod connect;
pub mod plot;
pub mod settings;
pub mod terminal;
pub mod tools;

use janus_services::{AppService, ConnectParams, Language, SerialPortInfo, ServiceMode, ThemeMode};
use rust_i18n::t;

use crate::{DeviceTab, DeviceView, locale_id};

/// Data a page needs from the app shell, borrowed for one render pass.
pub struct PageContext<'a> {
    pub service: &'a AppService,
    pub active: &'a DeviceTab,
    pub view: Option<&'a DeviceView>,
    pub available_ports: &'a [SerialPortInfo],
    pub scan_error: Option<&'a str>,
    pub last_error: Option<&'a str>,
    pub language: Language,
    pub theme: ThemeMode,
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

/// Sidebar routes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Connect,
    Terminal,
    Plot,
    Tools,
    Settings,
}

impl Route {
    pub fn title(self, language: Language) -> String {
        let locale = locale_id(language);
        match self {
            Self::Connect => t!("connections", locale = locale).to_string(),
            Self::Terminal => t!("terminal", locale = locale).to_string(),
            Self::Plot => t!("plot", locale = locale).to_string(),
            Self::Tools => t!("tools", locale = locale).to_string(),
            Self::Settings => t!("settings", locale = locale).to_string(),
        }
    }
}
