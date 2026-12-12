//! Business layer (L2) for Janus.
//!
//! `AppService` is the only thing the UI talks to. It owns the device manager,
//! the event bus, user settings and the plot cache, and it is the single place
//! where transport and protocol results become UI-facing events.

mod app_service;
mod device_manager;
mod event_bus;
mod plot_pipeline;
mod settings;

pub use app_service::{
    AppService, STUB_CHANNEL, ServiceMode, TEXT_CHANNEL, parse_key_value, validate_params,
};
pub use device_manager::{DeviceEvent, DeviceManager};
pub use event_bus::{AppEvent, AppEventKind, EventBus, EventFilter};
pub use janus_core::{
    ConnectParams, DeviceId, DeviceStatus, Direction, Error, Parity, SerialPortInfo, TransportType,
};
pub use plot_pipeline::{PlotChannel, PlotPipeline, PlotSample};
pub use settings::{Language, SettingsStore, ThemeMode, WindowBounds};
