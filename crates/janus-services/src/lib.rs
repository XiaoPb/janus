//! Business layer (L2) for Janus.
//!
//! [`AppService`] owns live state. [`AppFacade`] exposes isolated protocol previews.

mod app_service;
pub use app_service::{FactoryHistoryEntry, FactoryTask, dashboard};
pub use app_service::{LuaConnections, LuaProfile, LuaTcpListeners, LuaTcpPeer};
pub use app_service::{
    PinnedRttReconnect, PreparedRttReconnect, RttResetId, RttResetMethod, RttResetPreview,
    RttResetStatus,
};
pub use janus_protocols::ble_gatt;
pub mod acquisition;
pub mod automation;
pub mod lua_protocol;
pub use janus_tools::automation as automation_plans;
pub use janus_tools::factory;
#[cfg(feature = "ble-native")]
mod ble_scan;
mod device_manager;
mod event_bus;
mod facade;
mod lua_transport;
pub use lua_transport::LuaMqttRxSubscription;
pub mod factory_app3220;
pub mod factory_files;
pub mod factory_mpt;
pub mod factory_rpc;
pub mod gh3220_capture;
mod modbus_simulator;
pub mod mqtt;
mod plot_pipeline;
mod settings;
pub use modbus_simulator::{
    SimulatorConfig as ModbusSimulatorConfig, SimulatorStats as ModbusSimulatorStats,
    Table as ModbusSimulatorTable, Value as ModbusSimulatorValue,
};

pub use app_service::{
    AppService, CommandPreview, GH_DEFAULT_FPS, GH_FRAME_ID, GhBatch, GhFrame, GhGroup,
    ListenerStartReason, MessageProtocol, ModbusPhase, ModbusSimulatorOwner, ModbusSimulatorStatus,
    ModbusStatus, ModbusTarget, ModbusWritePreview, NetworkTarget, PreparedNetwork,
    ProtocolCommand, ProtocolConfig, ProtocolRecord, ProtocolSnapshot, ProtocolSummary,
    RemoteModbusWriteOrigin, RemoteModbusWriteStatus, Rfc2217ServerState, Rfc2217ServerStatus,
    RpcBatch, STUB_CHANNEL, ServiceMode, StreamBinding, TEXT_CHANNEL, TcpAcceptedPeer,
    TcpListenerStatus, TypedPhase, TypedPreview, TypedStatus, gh_field_label, parse_key_value,
    preview_json_lines, preview_protocol, preview_udp_protocol, validate_params,
};
#[cfg(all(windows, feature = "mcp-local-dev"))]
pub use app_service::{McpCaptureAction, McpCaptureConsent, McpCaptureStatus, McpUartCaptureGrant};
#[cfg(all(windows, feature = "mcp-local-dev"))]
pub use app_service::{McpGhRpcLinkStatusConsent, McpGhRpcQueryRefusal};
#[cfg(all(windows, feature = "mcp-local-dev"))]
pub use app_service::{McpUartCloseConsent, McpUartCloseRefusal};
#[cfg(all(windows, feature = "mcp-local-dev"))]
pub use app_service::{
    McpUartOpenConsent, McpUartOpenGrant, McpUartOpenRefusal, McpUartOpenState, McpUartOpened,
};

pub use device_manager::{DeviceEvent, DeviceManager, LiveSession, SessionManager};
pub use event_bus::{
    AppEvent, AppEventKind, BoundedRecvError, BoundedSubscription, EventBus, EventFilter,
};
pub use facade::{AppFacade, MockFacade, decode_hex};
pub use janus_core::{
    ConnectParams, DeviceId, DeviceStatus, Direction, Error, LiveSource, Parity, PlotSource,
    SerialFlowControl, SerialPortInfo, SessionKey, TransportType,
};
pub use janus_protocols::capabilities::{Gh3220Command, GhRpcCommand};
pub use janus_protocols::line_rules;
pub use janus_protocols::modbus::{
    Mode as ModbusMode, Operation as ModbusOperation, ReadFunction as ModbusReadFunction,
    ReadRequest as ModbusReadRequest, Reply as ModbusReply, WriteAck as ModbusWriteAck,
    WriteRequest as ModbusWriteRequest, WriteValues as ModbusWriteValues,
};
pub use janus_protocols::session::NumericMapping;
pub use janus_protocols::{CodecError, DecodeEvent, ProtocolDescriptor};
pub use janus_tools::ota;
pub use janus_transports::session::{
    Boundary, Capabilities, Control, Event as TransportEvent, Packet, RequestId, Route,
    SendRequest, Session as TransportSession, State as TransportState, Transport,
};
pub use janus_transports::{SerialLineControl, SerialLineStatus};
pub use plot_pipeline::{PlotChannel, PlotPipeline, PlotSample};
pub use settings::{Language, SettingsStore, ThemeMode, WindowBounds};

mod csv_preview;
pub mod csv_replay;
pub mod indexed_csv;
pub mod indexed_csv_export;
mod wave_table;
pub use csv_preview::{
    CsvSegment, CsvSegments, MAX_CSV_PREVIEW_BYTES, MAX_PLOT_CELLS, MAX_PLOT_COLUMNS,
    MAX_PLOT_CSV_BYTES, MAX_PLOT_ROWS, index_plot_csv, read_csv_preview, read_plot_csv,
    read_plot_csv_content, read_plot_csv_head, read_plot_csv_segment, write_plot_export,
};
pub use wave_table::{WaveTable, read_wave_text};
pub mod protocol_mock;
pub mod recording;

mod recorder;
pub use recorder::RecordingStatus;

#[cfg(feature = "ble-native")]
pub use ble_scan::{
    BleScanCancel, BleScanUpdate, GhStats, ScanDevice, gh3220_target, scan_ble, scan_ble_stream,
};
#[cfg(feature = "ble-native")]
pub use device_manager::PreparedBle;
#[cfg(feature = "ble-native")]
pub use janus_protocols::gh3220::version_query as gh3220_version_query;
#[cfg(feature = "ble-native")]
pub use janus_transports::ble;
pub mod capture_export;
pub mod capture_v2;
mod mqtt_workspace;
pub mod raw_replay;
pub mod viewport;
pub use mqtt_workspace::{
    MqttMessage, MqttProfile, MqttSnapshot, load_mqtt_profiles, save_mqtt_profiles,
};

mod protocol_profiles;
pub use protocol_profiles::{
    list_protocol_profiles, load_protocol_profile, load_protocol_profile_with_legacy,
    save_protocol_profile, save_protocol_profile_with_legacy,
};

pub mod protocol_csv;
pub use janus_protocols::waveform::supported as is_waveform;
pub use janus_protocols::{command_schema, function_mask, profile, simple_schema};
pub use protocol_csv::ProtocolCsvStatus;

#[cfg(feature = "ble-native")]
pub use app_service::ota_target::{OtaEvent, OtaJob};

pub use janus_transports::{DialScope, MAX_UDP_PAYLOAD, UdpConfig, rtt};

/// Create a local non-reparse diagnostic directory with the same boundary as recording.
pub fn guard_diagnostic_directory(path: &std::path::Path) -> std::io::Result<Vec<std::fs::File>> {
    protocol_csv::naming::create_recording_directory(path)
}

/// Hold a previously validated local diagnostic directory without creating it.
pub fn guard_existing_diagnostic_directory(
    path: &std::path::Path,
) -> std::io::Result<Vec<std::fs::File>> {
    protocol_csv::naming::checked_directory(path)
}
