//! App service: the single entry point the UI talks to (Phase 1 stub, Phase 4
//! real backend).
//!
//! Two modes coexist so the UI never has to branch:
//!
//! - [`ServiceMode::Mock`]: virtual COM1/COM2 devices and a synthetic signal,
//!   used by tests and by demos on machines without hardware.
//! - [`ServiceMode::Hardware`]: real serial ports and TCP clients through
//!   [`DeviceManager`](crate::DeviceManager), decoded with a session-local
//!   protocol (plain text by default).
//!
//! Both modes publish the same [`AppEvent`]s on the same [`EventBus`], so pages
//! subscribing to `TextLine`/`PlotPoint` behave identically.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use janus_core::{
    ConnectParams, DeviceId, DeviceStatus, Direction, Error, SerialPortInfo, TransportType,
};

use crate::{
    AppEvent, DeviceEvent, DeviceManager, EventBus, EventFilter, PlotPipeline, PlotSample,
    SettingsStore,
};
use janus_protocols::{DecodeEvent, TextCodec, session::Session};
mod binding;
mod lua_connect;
mod lua_listener;
pub use lua_connect::{LuaConnections, LuaProfile};
pub use lua_listener::{LuaTcpListeners, LuaTcpPeer};
#[cfg(all(windows, feature = "mcp-local-dev"))]
mod mcp_uart_open;
#[cfg(all(windows, feature = "mcp-local-dev"))]
pub use mcp_uart_open::{
    McpUartOpenConsent, McpUartOpenGrant, McpUartOpenRefusal, McpUartOpenState, McpUartOpened,
};

mod commands;
#[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
mod mcp_recording;
#[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
mod mcp_uart_close;
pub use commands::{CommandPreview, ProtocolCommand};
#[cfg(all(windows, feature = "mcp-local-dev"))]
pub use mcp_recording::{
    McpCaptureAction, McpCaptureConsent, McpCaptureStatus, McpUartCaptureGrant,
};
#[cfg(all(windows, feature = "mcp-local-dev"))]
pub use mcp_uart_close::{McpUartCloseConsent, McpUartCloseRefusal};
mod modbus_read;
mod modbus_simulator;
mod rtt_reset;
pub use rtt_reset::{
    PinnedRttReconnect, PreparedRttReconnect, RttResetId, RttResetMethod, RttResetPreview,
    RttResetStatus,
};
mod factory_jobs;
pub use factory_jobs::{FactoryHistoryEntry, FactoryTask};
mod protocol;
pub use modbus_read::{
    ModbusTarget, ModbusWritePreview, RemoteModbusWriteOrigin, RemoteModbusWriteStatus,
};
pub use modbus_simulator::{ModbusSimulatorOwner, ModbusSimulatorStatus};
pub use protocol::dashboard;
pub use protocol::{
    GH_DEFAULT_FPS, GH_FRAME_ID, GhBatch, GhFrame, GhGroup, MessageProtocol, ProtocolConfig,
    ProtocolRecord, ProtocolSnapshot, ProtocolSummary, TypedPhase, TypedPreview, TypedStatus,
    gh_field_label, preview_json_lines, preview_protocol, preview_udp_protocol,
};
#[cfg(all(windows, feature = "mcp-local-dev"))]
pub use protocol::{McpGhRpcLinkStatusConsent, McpGhRpcQueryRefusal};
pub use protocol::{ModbusPhase, ModbusStatus};
fn is_line(id: &str) -> bool {
    matches!(
        id,
        "plain-text" | "json-lines" | "line-delimited" | "line-regex"
    )
}

pub use binding::{RpcBatch, StreamBinding};
use janus_transports::DataPacket;

/// How often mock devices publish a sample.
const STUB_INTERVAL: Duration = Duration::from_millis(100);
/// Mock channel name shown on the plot page.
pub const STUB_CHANNEL: &str = "stub-signal";
/// Legacy scalar name. Hardware PlotPoint now carries the actual field key.
pub const TEXT_CHANNEL: &str = "text-value";

/// Backend used by [`AppService`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ServiceMode {
    /// Real serial ports and TCP clients (default).
    #[default]
    Hardware,
    /// Virtual COM1/COM2 devices with synthetic data.
    Mock,
}

/// Wires one device: a mock generator thread or a real byte stream.
enum Connection {
    Mock {
        stop: Arc<AtomicBool>,
        generation: Arc<AtomicU64>,
        worker: Option<JoinHandle<()>>,
    },
    Hardware {
        generation: Arc<AtomicU64>,
        stream: PlainStream,
    },
}

impl Connection {
    fn generation(&self) -> Arc<AtomicU64> {
        match self {
            Self::Mock { generation, .. } | Self::Hardware { generation, .. } => {
                Arc::clone(generation)
            }
        }
    }
}

#[cfg(feature = "ble-native")]
#[derive(Default)]
struct BleLineState {
    partial: std::collections::HashSet<crate::ble::Path>,
    text: Option<janus_protocols::PlainTextProtocol>,
}

/// One decoder per connection, never shared with the lossy display decoder.
struct PlainStream {
    #[cfg(feature = "ble-native")]
    paths: Option<[crate::ble::Path; 2]>,
    #[cfg(feature = "ble-native")]
    ble_lines: Box<BleLineState>,
    // An independent protocol feed, not a second physical connection. It has
    // no command capability and survives a rebind of the custom byte stream.
    #[cfg(feature = "ble-native")]
    standard_gatt: Option<Box<PlainStream>>,
    // Matched, read-only Modbus replies for the exact Raw binding.
    modbus_read: Option<Box<PlainStream>>,
    // One explicitly configured concrete MQTT topic view; never a byte stream.
    mqtt_feed: Option<Box<protocol::mqtt_feed::MqttFeed>>,
    source: &'static str,
    // Local recording name only; not a durable device or authorization identity.
    csv_connection_id: Option<String>,
    diagnostic_domain: janus_core::diagnostic::Domain,
    diagnostic_receipts: std::collections::VecDeque<janus_core::diagnostic::Incident>,
    terminal_diagnostic: Option<janus_core::diagnostic::DiagnosticId>,
    udp_multi_source: bool,
    // Derived from the confirmed serial configuration at attach. Online
    // framing changes invalidate it until an explicit new connection.
    modbus_serial_gap: Option<Duration>,
    started: Instant,
    boundary: Instant,
    codec: Session,
    protocol: &'static janus_protocols::ProtocolDescriptor,
    rpc: Option<Box<RpcBatch>>,
    key: Option<String>,
    partial: bool,
    skip_tail: bool,
    last_ts: f64,
    history: Box<protocol::History>,
}

impl PlainStream {
    fn new(source: &'static str, started: Instant) -> Self {
        Self {
            #[cfg(feature = "ble-native")]
            paths: None,
            #[cfg(feature = "ble-native")]
            ble_lines: Default::default(),
            #[cfg(feature = "ble-native")]
            standard_gatt: None,
            modbus_read: None,
            mqtt_feed: None,
            source,
            csv_connection_id: None,
            diagnostic_domain: match source {
                "serial" => janus_core::diagnostic::Domain::Uart,
                "tcp" => janus_core::diagnostic::Domain::Tcp,
                "udp" => janus_core::diagnostic::Domain::Udp,
                "ble" => janus_core::diagnostic::Domain::Ble,
                "mqtt" => janus_core::diagnostic::Domain::Mqtt,
                "rtt" => janus_core::diagnostic::Domain::Rtt,
                _ => janus_core::diagnostic::Domain::Other,
            },
            diagnostic_receipts: std::collections::VecDeque::new(),
            terminal_diagnostic: None,
            udp_multi_source: false,
            modbus_serial_gap: None,
            started,
            boundary: started,
            codec: Session::Lines(Box::<TextCodec>::default()),
            protocol: &janus_protocols::PLAIN_TEXT_V1,
            rpc: None,
            key: None,
            partial: false,
            skip_tail: false,
            last_ts: 0.0,
            history: Box::default(),
        }
    }

    /// Report only at the ordered service boundary, before handing the
    /// classified event to the desktop. A causal fatal error reuses its ID.
    fn diagnose_event(&mut self, session: crate::SessionKey, event: &mut crate::TransportEvent) {
        use janus_core::diagnostic::{self as d, Operation};
        let is_terminal = matches!(event, crate::TransportEvent::Error(_));
        let (error, operation, request) = match event {
            crate::TransportEvent::Error(error) => (error, Operation::Unknown, None),
            crate::TransportEvent::SendFailed { request_id, error } => {
                (error, Operation::Send, Some(*request_id))
            }
            crate::TransportEvent::CommandCompleted {
                request_id,
                result: Err(error),
            } => (error, Operation::Command, Some(*request_id)),
            crate::TransportEvent::RttResetFinished {
                request_id,
                outcome:
                    janus_transports::session::RttResetOutcome::Unknown(error)
                    | janus_transports::session::RttResetOutcome::NotIssuedWithError(error),
            } => (error, Operation::Reset, Some(*request_id)),
            _ => return,
        };
        let mut incident = error
            .diagnostic(self.diagnostic_domain, operation)
            .with_session(session);
        if incident.reason == d::Reason::Cancelled {
            return;
        }
        if let Some(request) = request {
            incident = incident.with_request(request);
        }
        if let Some(previous) = self
            .diagnostic_receipts
            .iter()
            .find(|previous| previous.id == incident.id)
        {
            // Retain original operation/request across terminal Error.
            incident = *previous;
        } else {
            d::report(incident);
            // More than L0's 32 pending requests: closing may resolve those
            // between the causal failed completion and final Error event.
            const RECEIPTS: usize = 64;
            if self.diagnostic_receipts.len() >= RECEIPTS {
                self.diagnostic_receipts.pop_front();
            }
            self.diagnostic_receipts.push_back(incident);
        }
        if is_terminal {
            self.terminal_diagnostic = Some(incident.id);
        }
        *error = janus_transports::TransportError::Diagnosed {
            incident,
            message: error.to_string(),
        };
    }

    // Only routes which this ordinary stream binding represents exactly.
    // MQTT topics, UDP peers and auxiliary RTT streams need separate sources.
    fn dashboard_raw_route(&self) -> Option<crate::Route> {
        #[cfg(feature = "ble-native")]
        if self.source == "ble" {
            return self.paths.map(|[rx, _]| rx.into());
        }
        match self.source {
            "serial" | "tcp" | "rtt" => Some(crate::Route::Default),
            _ => None,
        }
    }

    fn dashboard_raw_receive(&mut self, packet: &crate::Packet) {
        if packet.direction == Direction::Rx
            && packet.timestamp >= self.boundary
            && self.dashboard_raw_route().as_ref() == Some(&packet.route)
        {
            let time_ms = packet
                .timestamp
                .saturating_duration_since(self.started)
                .as_millis() as u64;
            self.history.dashboard_raw.record(time_ms, packet);
        }
    }

    fn raw_channel(&self, direction: Direction) -> String {
        let label = match direction {
            Direction::Rx => "rx",
            Direction::Tx => "tx",
        };
        #[cfg(feature = "ble-native")]
        if let Some([rx, tx]) = self.paths {
            let path = match direction {
                Direction::Rx => rx,
                Direction::Tx => tx,
            };
            return format!(
                "ble/{:032x}/{:032x}/{label}",
                path.service, path.characteristic
            );
        }
        format!("{}/{label}", self.source)
    }
    fn reset(&mut self) {
        self.boundary = Instant::now();
        match &mut self.codec {
            Session::Structured(codec) => {
                let _ = codec.finish();
            }
            Session::Lines(codec) => {
                codec.finish();
            }
            Session::Rpc(codec) => {
                let _ = codec.finish();
            }
        }
        #[cfg(feature = "ble-native")]
        {
            self.ble_lines.text = None;
            if let Some([rx, _]) = self.paths {
                self.partial = is_line(self.protocol.id) && self.ble_lines.partial.contains(&rx);
            }
        }
        self.skip_tail = self.partial;
    }

    fn receive(
        &mut self,
        packet: &DataPacket,
        device_id: DeviceId,
        generation: u64,
        bus: &EventBus,
        pipeline: &mut PlotPipeline,
    ) {
        let mut bytes = packet.payload.as_slice();
        if packet.direction != Direction::Rx || bytes.is_empty() {
            return;
        }
        if is_line(self.protocol.id) {
            self.partial = !bytes.ends_with(b"\n");
            if packet.timestamp < self.boundary {
                self.skip_tail = self.partial;
                return;
            }
            if self.skip_tail {
                let Some(end) = bytes.iter().position(|b| *b == b'\n') else {
                    return;
                };
                bytes = &bytes[end + 1..];
                self.skip_tail = false;
            }
        } else if packet.timestamp < self.boundary {
            return;
        }
        #[cfg(feature = "ble-native")]
        if self.paths.is_some() && is_line(self.protocol.id) {
            for line in self
                .ble_lines
                .text
                .get_or_insert_with(Default::default)
                .feed(bytes)
            {
                bus.publish(AppEvent::TextLine {
                    device_id,
                    direction: Direction::Rx,
                    line: line.text,
                });
            }
        }
        let time_ms = packet
            .timestamp
            .saturating_duration_since(self.started)
            .as_millis() as u64;
        self.history.observed(time_ms);
        if *self.protocol == binding::RAW {
            return;
        }
        // Wave decoders own their boundaries (CR, binary length, sentinel).
        // Never split binary bytes at a coincidental LF for CSV capture.
        if crate::is_waveform(self.protocol.id) {
            let offer = self
                .history
                .csv
                .as_ref()
                .is_some_and(|sink| packet.timestamp >= sink.since);
            self.decode_received(bytes, packet, (device_id, generation), bus, pipeline, offer);
            return;
        }
        let excluded = self.history.csv.as_mut().map_or(0, |sink| {
            sink.simple_excluded_prefix(bytes, packet.timestamp)
        });
        let source = (device_id, generation);
        if excluded > 0 {
            self.decode_received(&bytes[..excluded], packet, source, bus, pipeline, false);
        }
        if excluded < bytes.len() {
            self.decode_received(&bytes[excluded..], packet, source, bus, pipeline, true);
        }
    }

    /// Receive one exact UDP data packet, not a stream chunk. A listener can
    /// observe multiple sources; qualify decoded field identities by the
    /// actual peer so charts/CSV never combine unrelated sources into a line.
    fn receive_datagram(&mut self, packet: &crate::Packet) {
        let crate::Route::UdpPeer(peer) = packet.route else {
            return;
        };
        if packet.boundary != crate::Boundary::Datagram
            || packet.direction != Direction::Rx
            || packet.timestamp < self.boundary
        {
            return;
        }
        let time_ms = packet
            .timestamp
            .saturating_duration_since(self.started)
            .as_millis() as u64;
        self.history.observed(time_ms);
        if packet.payload.is_empty() || *self.protocol == binding::RAW {
            return;
        }
        let route = format!("udp/{peer}/rx");
        let multi = self.udp_multi_source;
        let history = &mut self.history;
        let (errors, unmatched) = MessageProtocol::receive_codec(
            &mut self.codec,
            self.protocol.id,
            &packet.payload,
            |mut fields, mut text| {
                if multi {
                    for (name, _) in &mut fields {
                        *name = format!("{peer}/{name}");
                    }
                    for (name, _) in &mut text {
                        *name = format!("{peer}/{name}");
                    }
                }
                if let Some(sink) = &mut history.csv
                    && packet.timestamp >= sink.since
                {
                    for (name, value) in &fields {
                        sink.offer_numbers(time_ms, name, *value);
                    }
                    for (name, value) in &text {
                        sink.offer_text(time_ms, name, value);
                    }
                }
                history.record(&route, time_ms, fields, text);
            },
        );
        history.message_diagnostics(errors, unmatched);
    }

    fn decode_received(
        &mut self,
        bytes: &[u8],
        packet: &DataPacket,
        (device_id, generation): (DeviceId, u64),
        bus: &EventBus,
        pipeline: &mut PlotPipeline,
        offer: bool,
    ) {
        let time_ms = packet
            .timestamp
            .saturating_duration_since(self.started)
            .as_millis() as u64;
        let route = self.raw_channel(Direction::Rx);
        let codec = match &mut self.codec {
            Session::Structured(codec) => {
                // Do not fan out high-rate data via the unbounded event bus.
                codec.feed_into(bytes, |event| {
                    if offer
                        && let Some(sink) = &mut self.history.csv
                        && packet.timestamp >= sink.since
                    {
                        sink.offer(&event, time_ms);
                    }
                    self.history.observe_raw(
                        device_id,
                        generation,
                        &route,
                        time_ms,
                        packet.timestamp,
                        &event,
                    );
                    self.history.event(&route, time_ms, event);
                });
                if !offer
                    && let janus_protocols::session::StructuredDecoder::Wave(wave) = codec.as_ref()
                    && let Some(sink) = &mut self.history.csv
                {
                    sink.skip_partial_wave(wave.partial());
                }
                return;
            }
            Session::Rpc(codec) => {
                for chunk in bytes.chunks(1024) {
                    let frames = codec.feed(chunk);
                    for f in &frames {
                        self.history.rpc(f.is_ok())
                    }
                    self.rpc.get_or_insert_default().append(frames);
                }
                return;
            }
            Session::Lines(codec) => codec,
        };
        for decoded in codec.feed(bytes) {
            let (channel, value) = match decoded {
                DecodeEvent::Sample { channel, value } => (channel, value),
                DecodeEvent::Diagnostic(_) => {
                    self.history.error();
                    continue;
                }
                DecodeEvent::Text(text) => {
                    if offer && let Some(sink) = &mut self.history.csv {
                        sink.offer_text(time_ms, "text", &text);
                    }
                    self.history
                        .record(&route, time_ms, vec![], vec![("text".into(), text)]);
                    continue;
                }
            };
            if offer && let Some(sink) = &mut self.history.csv {
                sink.offer_numbers(time_ms, &channel, value);
            }
            self.history
                .record(&route, time_ms, vec![(channel.clone(), value)], vec![]);
            if self.key.as_ref().is_some_and(|key| key != &channel) {
                continue;
            }
            // One OS read can complete multiple frames at the same instant.
            let ts = packet
                .timestamp
                .saturating_duration_since(self.started)
                .as_secs_f64()
                .max(self.last_ts.next_up());
            self.last_ts = ts;
            pipeline.push_stream(
                self.source,
                *self.protocol,
                device_id,
                generation,
                &channel,
                PlotSample { ts, value },
            );
            bus.publish(AppEvent::PlotPoint {
                device_id,
                channel,
                ts,
                value,
                generation,
            });
        }
    }
}

pub(crate) mod mqtt_service;
mod network;
pub use network::{
    ListenerStartReason, NetworkTarget, PreparedNetwork, Rfc2217ServerState, Rfc2217ServerStatus,
    TcpAcceptedPeer, TcpListenerStatus,
};

/// Coordinates devices, the event bus, settings and the plot cache.
pub struct AppService {
    factory_jobs: factory_jobs::Jobs,
    pub(crate) automation: crate::automation::Manager,
    pub(crate) automation_devices: HashMap<DeviceId, crate::automation_plans::DeviceIdentity>,
    lua_leases: lua_connect::Leases,
    lua_tcp_leases: lua_listener::Leases,
    mode: ServiceMode,
    event_bus: EventBus,
    settings: SettingsStore,
    devices: DeviceManager,
    connections: HashMap<DeviceId, Connection>,
    pipeline: PlotPipeline,
    recordings: HashMap<DeviceId, crate::recorder::Recorder>,
    recording_epoch: u64,
    #[cfg(all(windows, feature = "mcp-local-dev"))]
    mcp_capture: mcp_recording::Runtime,
    #[cfg(all(windows, feature = "mcp-local-dev"))]
    mcp_uart_open: mcp_uart_open::Runtime,
    #[cfg(all(test, windows))]
    fixture_uart_registry: HashMap<DeviceId, (crate::SessionKey, Arc<AtomicBool>)>,
    retired_queries: std::collections::VecDeque<(StreamBinding, TypedStatus)>,
    csv_monitors: HashMap<(DeviceId, &'static str), crate::protocol_csv::Monitor>,
    pub(crate) mqtt_views: crate::mqtt_workspace::Views,
    mqtt_sessions: HashMap<DeviceId, mqtt_service::Actor>,
    next_device_id: DeviceId,
    tcp_listeners: network::TcpListeners,
    rfc2217_servers: network::Rfc2217Servers,
    rtt_resets: rtt_reset::Resets,
    modbus_write_tickets: modbus_read::ModbusWriteTickets,
    modbus_simulator: Option<crate::modbus_simulator::Simulator>,
    modbus_simulator_owner: Option<modbus_simulator::SimulatorOwnerLease>,
    modbus_simulator_observed: Option<crate::modbus_simulator::SimulatorStats>,
}

impl Default for AppService {
    fn default() -> Self {
        Self::new()
    }
}

impl AppService {
    /// Creates the production service (real serial ports and TCP clients).
    pub fn new() -> Self {
        Self::with_mode(ServiceMode::Hardware)
    }

    /// Creates a service in the requested mode.
    pub fn with_mode(mode: ServiceMode) -> Self {
        Self {
            factory_jobs: Default::default(),
            mode,
            lua_leases: Default::default(),
            lua_tcp_leases: Default::default(),
            automation: Default::default(),
            automation_devices: HashMap::new(),
            event_bus: EventBus::default(),
            settings: SettingsStore::load(),
            devices: DeviceManager::new(),
            connections: HashMap::new(),
            pipeline: PlotPipeline::default(),
            recordings: HashMap::new(),
            recording_epoch: 0,
            #[cfg(all(windows, feature = "mcp-local-dev"))]
            mcp_capture: Default::default(),
            #[cfg(all(windows, feature = "mcp-local-dev"))]
            mcp_uart_open: Default::default(),
            #[cfg(all(test, windows))]
            fixture_uart_registry: HashMap::new(),
            retired_queries: Default::default(),
            csv_monitors: HashMap::new(),
            mqtt_views: Default::default(),
            mqtt_sessions: HashMap::new(),
            next_device_id: 1,
            tcp_listeners: Default::default(),
            rfc2217_servers: Default::default(),
            rtt_resets: Default::default(),
            modbus_write_tickets: Default::default(),
            modbus_simulator: None,
            modbus_simulator_owner: None,
            modbus_simulator_observed: None,
        }
    }

    pub fn mode(&self) -> ServiceMode {
        self.mode
    }

    /// Enumerates devices available for connecting.
    ///
    /// Mock mode returns the two virtual ports; hardware mode asks the OS and
    /// surfaces scan failures as an empty list so the page can still render.
    pub fn scan_serial(&self) -> Vec<SerialPortInfo> {
        match self.mode {
            ServiceMode::Mock => vec![
                SerialPortInfo {
                    port_name: "COM1".to_owned(),
                    manufacturer: Some("Janus Stub".to_owned()),
                    product: Some("Virtual Serial Device 1".to_owned()),
                },
                SerialPortInfo {
                    port_name: "COM2".to_owned(),
                    manufacturer: Some("Janus Stub".to_owned()),
                    product: Some("Virtual Serial Device 2".to_owned()),
                },
            ],
            ServiceMode::Hardware => self.devices.scan_serial().unwrap_or_default(),
        }
    }

    /// Scans serial ports and keeps the error for the UI to display.
    pub fn scan_serial_checked(&self) -> Result<Vec<SerialPortInfo>, Error> {
        match self.mode {
            ServiceMode::Mock => Ok(self.scan_serial()),
            ServiceMode::Hardware => self.devices.scan_serial().map_err(|error| {
                use janus_core::diagnostic::{
                    self as d, Domain, Incident, Operation, Reason, Severity,
                };
                let id = d::report(Incident::new(
                    Domain::Uart,
                    Operation::Scan,
                    Reason::Failed,
                    Severity::Error,
                ));
                Error::Operation(format!("{error} [{id}]"))
            }),
        }
    }

    pub fn connect(&mut self, params: ConnectParams) -> Result<DeviceId, Error> {
        validate_params(&params)?;
        self.ensure_serial_not_bridged(&params.port_name)?;
        #[cfg(all(windows, feature = "mcp-local-dev"))]
        self.ensure_mcp_uart_reservation_free()?;

        let started = Instant::now();
        let device_id = self.next_device_id;
        match self.mode {
            ServiceMode::Mock => {
                if !self
                    .scan_serial()
                    .iter()
                    .any(|port| port.port_name == params.port_name)
                {
                    return Err(Error::InvalidConfiguration(format!(
                        "unknown stub serial port: {}",
                        params.port_name
                    )));
                }
            }
            ServiceMode::Hardware => {
                let serial = DeviceManager::prepare_serial(&params)?;
                self.attach_opened_serial(&params, serial, started)?;
                self.settings.remember_connection(params);
                return Ok(device_id);
            }
        }

        self.next_device_id += 1;
        let generation = Arc::new(AtomicU64::new(0));
        self.connections.insert(
            device_id,
            Connection::Mock {
                stop: Arc::new(AtomicBool::new(false)),
                generation,
                worker: None,
            },
        );
        self.start_stub(device_id, &params.port_name)?;
        self.settings.remember_connection(params);
        self.publish_connected(device_id, TransportType::Serial);
        Ok(device_id)
    }

    fn attach_opened_serial(
        &mut self,
        params: &ConnectParams,
        ready: crate::device_manager::DeviceHandle,
        started: Instant,
    ) -> Result<crate::SessionKey, Error> {
        let id = self.next_device_id;
        let next = id
            .checked_add(1)
            .ok_or_else(|| Error::Operation("UART session capacity exhausted".into()))?;
        if self.mode != ServiceMode::Hardware
            || self.connections.contains_key(&id)
            || self.devices.key(id).is_some()
        {
            return Err(Error::Operation("UART attachment unavailable".into()));
        }
        let key = crate::SessionKey {
            session_id: id,
            epoch: 1,
        };
        let typed = ready.is_typed_sealed();
        self.devices.register_opened(key, ready);
        self.next_device_id = next;
        let mut stream = PlainStream::new("serial", started);
        // A sealed typed lease starts in Raw before any connection event or
        // packet can reach the normal dispatcher. Legacy profiles keep Text.
        if typed {
            stream.protocol = &binding::RAW;
        }

        stream.modbus_serial_gap = modbus_read::serial_gap(params);
        self.connections.insert(
            id,
            Connection::Hardware {
                generation: Arc::new(AtomicU64::new(0)),
                stream,
            },
        );
        self.automation_devices
            .insert(id, crate::automation::serial_identity(&params.port_name));
        self.publish_connected(id, TransportType::Serial);
        Ok(key)
    }

    /// Open a TCP client explicitly, without changing saved serial settings.
    pub fn connect_tcp(&mut self, addr: std::net::SocketAddr) -> Result<DeviceId, Error> {
        if self.mode != ServiceMode::Hardware {
            return Err(Error::InvalidConfiguration(
                "TCP requires hardware mode".into(),
            ));
        }
        let device_id = self.next_device_id;
        let stream = PlainStream::new("tcp", Instant::now());
        self.devices.connect_tcp(device_id, addr)?;
        self.next_device_id += 1;
        self.connections.insert(
            device_id,
            Connection::Hardware {
                generation: Arc::new(AtomicU64::new(0)),
                stream,
            },
        );
        self.automation_devices.insert(
            device_id,
            crate::automation_plans::DeviceIdentity::Tcp {
                endpoint: addr.to_string(),
            },
        );
        self.publish_connected(device_id, TransportType::Tcp);
        Ok(device_id)
    }

    fn publish_connected(&self, device_id: DeviceId, transport: TransportType) {
        self.event_bus.publish(AppEvent::Connected {
            device_id,
            transport,
        });
        self.event_bus.publish(AppEvent::Status {
            device_id,
            status: DeviceStatus::Connected,
        });
    }

    fn start_stub(&mut self, device_id: DeviceId, port_name: &str) -> Result<(), Error> {
        let Some(Connection::Mock {
            stop,
            generation,
            worker,
            ..
        }) = self.connections.get_mut(&device_id)
        else {
            return Ok(());
        };
        let stop = Arc::clone(stop);
        let generation = Arc::clone(generation);
        let event_bus = self.event_bus.clone();
        let label = port_name.to_owned();
        let started = Instant::now();
        let handle = thread::Builder::new()
            .name(format!("janus-stub-{label}"))
            .spawn(move || {
                let mut sample = 0_u64;
                while !stop.load(Ordering::Acquire) {
                    thread::sleep(STUB_INTERVAL);
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    let value = ((sample % 20) as f64 - 10.0) / 2.0;
                    event_bus.publish(AppEvent::TextLine {
                        device_id,
                        line: format!("{label} stub sample {sample}: {value:.1}"),
                        direction: Direction::Rx,
                    });
                    event_bus.publish(AppEvent::PlotPoint {
                        device_id,
                        channel: STUB_CHANNEL.to_owned(),
                        ts: started.elapsed().as_secs_f64(),
                        value,
                        generation: generation.load(Ordering::Acquire),
                    });
                    sample += 1;
                }
            })
            .map_err(|error| Error::Operation(format!("failed to start stub data: {error}")))?;
        *worker = Some(handle);
        Ok(())
    }

    fn close_hardware(&mut self, device_id: DeviceId) -> Result<(), Error> {
        for event in self.devices.close_with_tail(device_id)? {
            self.handle_device_event(device_id, event);
        }
        Ok(())
    }

    pub fn disconnect(&mut self, device_id: DeviceId) -> Result<(), Error> {
        self.disconnect_at(device_id, Instant::now())
    }

    fn disconnect_at(&mut self, device_id: DeviceId, requested_at: Instant) -> Result<(), Error> {
        if let Some(key) = self.session_key(device_id) {
            self.factory_jobs.disconnected(key);
            self.cancel_modbus_write_for(key);
            self.cancel_rtt_reset_for(key);
        }
        #[cfg(all(windows, feature = "mcp-local-dev"))]
        self.mcp_capture_transport_lost(device_id);
        if self.mode == ServiceMode::Hardware {
            if let Some(a) = self.mqtt_sessions.get(&device_id) {
                let key = a.key;
                return self
                    .disconnect_mqtt(key)
                    .map(drop)
                    .map_err(|e| Error::Operation(e.to_string()));
            }
            if self.devices.request_stop(device_id) {
                return Ok(());
            }
            // Preserve the transaction deadline decision at the user request.
            // Transport shutdown can block while its ordered tail is collected.
            if let Some(Connection::Hardware { stream, .. }) = self.connections.get_mut(&device_id)
            {
                stream
                    .history
                    .transactions
                    .begin_local_disconnect(requested_at);
            }
            return self.close_hardware(device_id);
        }
        let connection = self
            .connections
            .remove(&device_id)
            .ok_or(Error::DeviceNotFound(device_id))?;
        if let Connection::Mock {
            stop,
            worker: Some(worker),
            ..
        } = connection
        {
            stop.store(true, Ordering::Release);
            let _ = worker.join();
        }
        self.event_bus.publish(AppEvent::Disconnected {
            device_id,
            reason: "disconnected by user".to_owned(),
        });
        self.event_bus.publish(AppEvent::Status {
            device_id,
            status: DeviceStatus::Disconnected,
        });
        Ok(())
    }

    /// Hardware success means queued. Observe TX or SendFailed for the outcome.
    pub fn send(&mut self, device_id: DeviceId, data: &[u8]) -> Result<(), Error> {
        if !self.connections.contains_key(&device_id) {
            return Err(Error::Disconnected(device_id));
        }
        match self.mode {
            ServiceMode::Mock => {
                self.event_bus.publish(AppEvent::TextLine {
                    device_id,
                    line: String::from_utf8_lossy(data).into_owned(),
                    direction: Direction::Tx,
                });
                Ok(())
            }
            ServiceMode::Hardware => {
                if let Some(key) = self.session_key(device_id) {
                    self.reject_lua_typed(key)?;
                }
                if let Some(Connection::Hardware { stream, .. }) =
                    self.connections.get_mut(&device_id)
                {
                    stream.history.transactions.before_external()?;
                }
                if self
                    .session_key(device_id)
                    .is_some_and(|k| self.automation.exclusive(k))
                {
                    return Err(Error::Operation("automation busy".into()));
                }
                let result = self.devices.send(device_id, data);
                if result.is_ok()
                    && let Some(key) = self.session_key(device_id)
                {
                    self.cancel_modbus_write_for(key);
                }
                result
            }
        }
    }

    /// Select one exact plain-text field. Until bound, every named field is
    /// forwarded. Consumers must compare BOTH device ID and returned generation:
    /// reconnect allocates a new device ID and starts at generation zero.
    pub fn bind_plot_key(&mut self, device_id: DeviceId, key: &str) -> Result<u64, Error> {
        if let Some(session) = self.session_key(device_id) {
            self.reject_lua_typed(session)?;
        }
        let key = key.trim();
        if key.is_empty()
            || key.contains('=')
            || key.chars().any(char::is_control)
            || key.len() + 2 > janus_protocols::plain_text::MAX_PENDING_BYTES
        {
            return Err(Error::InvalidConfiguration("invalid plot field".into()));
        }
        let connection = self
            .connections
            .get_mut(&device_id)
            .ok_or(Error::DeviceNotFound(device_id))?;
        let Connection::Hardware { stream, .. } = connection else {
            return Err(Error::InvalidConfiguration(
                "requires a hardware stream".into(),
            ));
        };
        if *stream.protocol != janus_protocols::PLAIN_TEXT_V1 {
            return Err(Error::InvalidConfiguration(
                "requires plain-text binding".into(),
            ));
        }
        stream.key = Some(key.to_owned());
        self.clear_plot(device_id)
    }

    fn require_idle_protocol_operation(&self, device_id: DeviceId) -> Result<(), Error> {
        if let Some(key) = self.session_key(device_id) {
            self.reject_lua_typed(key)?;
        }
        if let Some(Connection::Hardware { stream, .. }) = self.connections.get(&device_id)
            && stream.history.transactions.blocks_reset()
        {
            return Err(Error::InvalidConfiguration(
                "stop the protocol operation before resetting or rebinding; reconnect if interrupted".into(),
            ));
        }
        Ok(())
    }

    pub fn clear_plot(&mut self, device_id: DeviceId) -> Result<u64, Error> {
        self.require_idle_csv(device_id)?;
        self.require_idle_protocol_operation(device_id)?;
        self.retire_query(device_id);
        self.reset_plot(device_id)
    }
    fn reset_plot(&mut self, device_id: DeviceId) -> Result<u64, Error> {
        let connection = self
            .connections
            .get_mut(&device_id)
            .ok_or(Error::DeviceNotFound(device_id))?;
        if let Connection::Hardware { stream, .. } = connection {
            stream.reset();
            stream.rpc = None;
            stream.history.clear();
            stream.modbus_read = None;
            if *stream.protocol == binding::RAW && matches!(stream.source, "serial" | "tcp") {
                stream.ensure_modbus_read_feed();
            }
            self.pipeline.remove_stream(stream.source, device_id);
        }
        Ok(connection.generation().fetch_add(1, Ordering::AcqRel) + 1)
    }

    /// Await this single-consumer readiness signal, then call dispatch_ready.
    pub fn wakeups(&self) -> flume::Receiver<()> {
        self.devices.wakeups()
    }

    /// Run without a timer or GUI. Only hold a weak reference while idle.
    pub fn into_background(self) -> std::io::Result<Arc<std::sync::Mutex<Self>>> {
        let ready = self.wakeups();
        let service = Arc::new(std::sync::Mutex::new(self));
        let weak = Arc::downgrade(&service);
        thread::Builder::new()
            .name("janus-dispatch".into())
            .spawn(move || {
                while ready.recv().is_ok() {
                    let Some(service) = weak.upgrade() else { break };
                    let Ok(mut app) = service.lock() else { break };
                    app.dispatch_ready();
                }
            })?;
        Ok(service)
    }

    pub fn session_key(&self, id: DeviceId) -> Option<crate::SessionKey> {
        self.devices
            .key(id)
            .or_else(|| self.mqtt_sessions.get(&id).map(|a| a.key))
    }

    /// Look up an exact session, never another epoch or a retired MQTT actor.
    /// Closing/closed transports remain visible until their final events drain.
    /// This is a UI hint, not a guarantee that a subsequent request is accepted.
    pub fn live_session(&self, key: crate::SessionKey) -> Option<crate::LiveSession> {
        self.devices.live_session(key)
    }

    /// Fixture-only instantaneous L0 waterline. This neither drains nor
    /// prioritizes events; state, byte counters and wakes can lead this queue.
    #[cfg(feature = "test-fixtures")]
    #[doc(hidden)]
    pub fn fixture_queued_l0_events(&self, key: crate::SessionKey) -> Option<usize> {
        self.devices.fixture_queued_l0_events(key)
    }

    pub fn capabilities(&self, id: DeviceId) -> Option<&crate::Capabilities> {
        self.devices.capabilities(id)
    }

    pub(crate) fn automation_ready(&self, key: crate::SessionKey) -> bool {
        #[cfg(feature = "ble-native")]
        if self.is_ble_monitor(key) {
            return false;
        }
        if self.lua_typed_session(key) || self.rtt_reset_admitted_for(key) {
            return false;
        }
        if let Some(Connection::Hardware { stream, .. }) = self.connections.get(&key.session_id)
            && stream.history.transactions.check_external().is_err()
        {
            return false;
        }
        #[cfg(feature = "ble-native")]
        if self.devices.ble_session(key).is_some_and(|s| s.gatt_busy()) {
            return false;
        }
        self.live_session(key)
            .is_some_and(|s| s.state == crate::TransportState::Open)
    }
    pub fn send_request(
        &mut self,
        key: crate::SessionKey,
        request: crate::SendRequest,
    ) -> Result<crate::RequestId, Error> {
        self.ensure_manual_send(key)?;
        let result = self.devices.send_request(key, request);
        if result.is_ok() {
            self.cancel_modbus_write_for(key);
        }
        result
    }

    fn ensure_manual_send(&mut self, key: crate::SessionKey) -> Result<(), Error> {
        #[cfg(feature = "ble-native")]
        if self.is_ble_monitor(key) {
            return Err(Error::Operation(
                "BLE standard GATT connection is read-only".into(),
            ));
        }
        self.reject_lua_typed(key)?;
        if self.automation.exclusive(key) {
            return Err(Error::Operation("automation busy".into()));
        }
        if self.session_key(key.session_id) == Some(key)
            && let Some(Connection::Hardware { stream, .. }) =
                self.connections.get_mut(&key.session_id)
        {
            stream.history.transactions.before_external()?;
        }
        Ok(())
    }

    /// Submit a local operator's control under the same session/transaction
    /// guard as manual sends. Script-owned actions retain their own guard.
    pub fn execute_manual(
        &mut self,
        key: crate::SessionKey,
        control: crate::Control,
    ) -> Result<crate::RequestId, Error> {
        self.ensure_manual_send(key)?;
        self.execute(key, control)
    }

    pub fn execute(
        &mut self,
        key: crate::SessionKey,
        control: crate::Control,
    ) -> Result<crate::RequestId, Error> {
        // Native UI, Lua, MCP and automatic modem polls also use this direct
        // control entry. Do not let any one of them bypass a Modbus owner.
        self.reject_lua_typed(key)?;
        if self.session_key(key.session_id) == Some(key)
            && matches!(self.connections.get(&key.session_id),Some(Connection::Hardware{stream,..}) if stream.history.transactions.factory_reserved)
        {
            return Err(Error::Operation("factory session is exclusive".into()));
        }
        if self.modbus_claimed(key) {
            return Err(Error::Operation("Modbus session is exclusive".into()));
        }
        if matches!(&control, crate::Control::Mqtt5Subscribe(..))
            && self.mqtt_version(key) != Some(crate::mqtt::MqttVersion::V5)
        {
            return Err(Error::InvalidConfiguration(
                "MQTT 5 subscription options require a live MQTT 5 session".into(),
            ));
        }
        match &control {
            crate::Control::Subscribe(filter)
            | crate::Control::MqttSubscribe(filter, _)
            | crate::Control::Mqtt5Subscribe(filter, _) => {
                self.mqtt_views.validate(key, filter)?;
                let filter = filter.clone();
                let id = self.devices.execute(key, control)?;
                self.mqtt_views.pending(key, id, filter);
                Ok(id)
            }
            crate::Control::MqttPublish(_, _) => {
                self.ensure_manual_send(key)?;
                self.devices.execute(key, control)
            }
            crate::Control::Unsubscribe(filter) => {
                let filter = self.mqtt_views.validate_remove(key, filter)?;
                let id = self.devices.execute(key, control)?;
                self.mqtt_views.pending_remove(key, id, filter);
                Ok(id)
            }
            _ => {
                let framing = matches!(
                    &control,
                    crate::Control::ConfigureSerial(_) | crate::Control::ConfigureSerialFraming(_)
                );
                let serial_control = matches!(
                    &control,
                    crate::Control::ConfigureSerial(_)
                        | crate::Control::ConfigureSerialFraming(_)
                        | crate::Control::SetSerialLine(_)
                        | crate::Control::ReadSerialLines
                )
                .then(|| control.clone());
                let result = self.devices.execute(key, control);
                if result.is_ok()
                    && let Some(control) = serial_control.as_ref()
                {
                    self.modbus_note_admitted_control(key, control);
                }
                if result.is_ok()
                    && framing
                    && let Some(Connection::Hardware { stream, .. }) =
                        self.connections.get_mut(&key.session_id)
                {
                    stream.modbus_serial_gap = None;
                }
                result
            }
        }
    }

    /// Compatibility entry point for manually driven embedders.
    pub fn pump(&mut self) {
        self.dispatch_ready();
        self.tick_factory_jobs();
        #[cfg(all(windows, feature = "mcp-local-dev"))]
        {
            self.poll_mcp_uart_capture();
            self.settle_mcp_uart_open(Instant::now());
        }
    }

    /// Dispatch one fair, bounded batch after a readiness notification.
    pub fn dispatch_ready(&mut self) {
        self.reap_lua_connections();
        self.reap_lua_tcp_listeners();
        if self.mode != ServiceMode::Hardware {
            return;
        }
        let ids = self.devices.connected_ids();
        for device_id in ids {
            for event in self.devices.drain(device_id) {
                self.handle_device_event(device_id, event);
            }
        }
        self.reap_lua_closing_guards();
    }

    /// Settle already-admitted periodic writes when a reliable GUI FIFO
    /// backlog temporarily defers normal dispatch. Only exact current timer
    /// sessions with pending ACKs are eligible, using their bounded waterline.
    /// All preceding events still go through the same recording, protocol,
    /// automation, and EventBus path; other sessions stay queued for the
    /// ordinary fair dispatcher. This is not permission to submit a write.
    pub fn dispatch_pending_timer_ready(&mut self) {
        if self.mode != ServiceMode::Hardware {
            return;
        }
        for key in self.automation.pending_timer_sessions() {
            if self.devices.key(key.session_id) != Some(key) {
                continue;
            }
            for event in self.devices.drain_timer_ready_snapshot(key.session_id) {
                self.handle_device_event(key.session_id, event);
            }
        }
    }

    /// Sparse ordinary-session progress even while GUI work remains. A
    /// caller maintains the exact-epoch cursor; a disconnected or replaced
    /// session cannot consume a turn reserved for its old handle.
    pub fn dispatch_deferred_ui_one(
        &mut self,
        after: Option<crate::SessionKey>,
    ) -> Option<crate::SessionKey> {
        if self.mode != ServiceMode::Hardware {
            return None;
        }
        let pending = self.automation.pending_timer_sessions();
        let (key, events) = self.devices.drain_deferred_ui_one(after, &pending)?;
        for event in events {
            self.handle_device_event(key.session_id, event);
        }
        Some(key)
    }

    fn handle_device_event(&mut self, device_id: DeviceId, event: DeviceEvent) {
        #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
        if let Some((expected_key, binding)) = self
            .recordings
            .get(&device_id)
            .and_then(crate::recorder::Recorder::fixture_source)
        {
            #[cfg(all(windows, feature = "mcp-local-dev"))]
            if self
                .recordings
                .get(&device_id)
                .is_some_and(crate::recorder::Recorder::live_bounded)
                && matches!(&event, DeviceEvent::Transport(key, _, crate::TransportEvent::Closing | crate::TransportEvent::Closed { .. } | crate::TransportEvent::Error(_)) if *key == expected_key)
            {
                self.mcp_capture_transport_lost(device_id);
            }
            let mut same_current = false;
            #[cfg(all(windows, feature = "mcp-local-dev"))]
            if self
                .recordings
                .get(&device_id)
                .is_some_and(crate::recorder::Recorder::live_bounded)
            {
                same_current = self.mcp_uart_source_is_current(expected_key, binding);
            }
            #[cfg(test)]
            if !same_current {
                #[cfg(feature = "mcp-local-dev")]
                let synthetic = self
                    .recordings
                    .get(&device_id)
                    .is_some_and(|r| !r.live_bounded());
                #[cfg(not(feature = "mcp-local-dev"))]
                let synthetic = true;
                same_current = synthetic
                    && self.stream_binding(device_id).ok() == Some(binding)
                    && self.fixture_uart_witness(expected_key).is_some();
            }
            if let Some(writer) = self.recordings.get_mut(&device_id) {
                if !same_current {
                    writer.stop();
                } else if let DeviceEvent::Transport(
                    key,
                    sequence,
                    crate::TransportEvent::Data { packet, .. },
                ) = &event
                    && *key == expected_key
                    && packet.route == crate::Route::Default
                    && packet.boundary == crate::Boundary::Stream
                    && !packet.retain
                    && packet.mqtt_qos.is_none()
                {
                    // Only provenance-bearing L0 data from the exact session
                    // is eligible. The duplicate legacy DeviceId projection
                    // must never enter an owned capture. A changed binding
                    // cannot reuse the old capture even for that session.
                    writer.offer_fixture_data(*sequence, packet);
                }
            }
        }
        let ordinary_session = self
            .session_key(device_id)
            .is_some_and(|key| !self.lua_owns_session(key));
        let Some(Connection::Hardware { stream, generation }) =
            self.connections.get_mut(&device_id)
        else {
            return;
        };
        match event {
            DeviceEvent::Transport(session, sequence, mut event) => {
                if self.devices.key(device_id) == Some(session)
                    && let crate::TransportEvent::Data { packet, .. } = &event
                {
                    stream.dashboard_raw_receive(packet);
                }
                if let Some(writer) = self.recordings.get_mut(&device_id) {
                    match &event {
                        crate::TransportEvent::Data { packet, .. } => {
                            writer.offer_v2(session, sequence, packet)
                        }
                        crate::TransportEvent::Error(error) => writer.abort_v2(
                            Some(sequence),
                            crate::capture_v2::AbortReason::SourceGap,
                            &error.to_string(),
                        ),
                        _ => {}
                    }
                }
                self.automation.observe(session, sequence, &event);
                stream
                    .history
                    .transactions
                    .modbus
                    .initialize(session, stream.started);
                stream.history.transactions.transport(session, &event);
                if ordinary_session && self.devices.key(device_id) == Some(session) {
                    stream.project_modbus_read(session, &event);
                }
                stream.diagnose_event(session, &mut event);
                self.rtt_resets.observe(session, &event);
                if stream.source == "mqtt" {
                    self.mqtt_views.observe(session, sequence, &event);
                    self.observe_mqtt_dashboard(session, &event);
                    self.handle_mqtt_event(session, &event);
                } else if stream.source == "udp" {
                    if let crate::TransportEvent::Data { packet, .. } = &event {
                        stream.receive_datagram(packet);
                    }
                } else {
                    #[cfg(feature = "ble-native")]
                    if self.devices.key(device_id) == Some(session)
                        && let crate::TransportEvent::Data { packet, .. } = &event
                    {
                        if stream.protocol.id == "ble-gatt" {
                            stream.receive_standard_gatt(packet);
                        } else if let Some(gatt) = stream.standard_gatt.as_mut()
                            && let crate::Route::Gatt {
                                service,
                                characteristic,
                            } = packet.route
                            && janus_protocols::ble_gatt::characteristic_info(
                                service,
                                characteristic,
                            )
                            .is_some()
                        {
                            // Process only the authoritative L0 event, never its
                            // duplicate legacy GattPacket projection.
                            gatt.receive_standard_gatt(packet);
                        }
                    }
                }
                self.event_bus.publish(AppEvent::Transport {
                    session,
                    sequence,
                    event,
                });
            }
            #[cfg(feature = "ble-native")]
            DeviceEvent::GattPacket(packet, path) => {
                if let Some(writer) = self.recordings.get_mut(&device_id) {
                    #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
                    let legacy = writer.fixture_owner().is_none();
                    #[cfg(not(all(windows, any(test, feature = "mcp-local-dev"))))]
                    let legacy = true;
                    if legacy {
                        writer.offer_gatt(&packet, path.service, path.characteristic);
                    }
                }
                // Track partial lines even on unselected paths to avoid decoding old tails on rebind.
                if packet.direction == Direction::Rx && !packet.payload.is_empty() {
                    if packet.payload.ends_with(b"\n") {
                        stream.ble_lines.partial.remove(&path);
                    } else {
                        stream.ble_lines.partial.insert(path);
                    }
                }
                if packet.direction == Direction::Tx
                    && packet.timestamp >= stream.boundary
                    && is_line(stream.protocol.id)
                    && stream.paths.is_some_and(|[_, tx]| tx == path)
                {
                    self.event_bus.publish(AppEvent::TextLine {
                        device_id,
                        direction: Direction::Tx,
                        line: String::from_utf8_lossy(&packet.payload).into_owned(),
                    });
                }
                if stream.paths.is_some_and(|[rx, _]| rx == path) {
                    stream.receive(
                        &packet,
                        device_id,
                        generation.load(Ordering::Acquire),
                        &self.event_bus,
                        &mut self.pipeline,
                    );
                }
                let suffix = match packet.direction {
                    Direction::Rx => "rx",
                    Direction::Tx => "tx",
                };
                self.event_bus.publish(AppEvent::FrameReceived {
                    device_id,
                    frame: janus_core::Frame {
                        device_id,
                        timestamp: packet.timestamp,
                        channel: format!(
                            "ble/{:032x}/{:032x}/{suffix}",
                            path.service, path.characteristic
                        ),
                        value: None,
                        raw: packet.payload,
                        direction: packet.direction,
                    },
                });
            }
            DeviceEvent::Packet(packet) => {
                if let Some(writer) = self.recordings.get_mut(&device_id) {
                    #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
                    let legacy = writer.fixture_owner().is_none();
                    #[cfg(not(all(windows, any(test, feature = "mcp-local-dev"))))]
                    let legacy = true;
                    if legacy {
                        writer.offer(&packet);
                    }
                }
                stream.receive(
                    &packet,
                    device_id,
                    generation.load(Ordering::Acquire),
                    &self.event_bus,
                    &mut self.pipeline,
                );
                self.event_bus.publish(AppEvent::FrameReceived {
                    device_id,
                    frame: janus_core::Frame {
                        device_id,
                        timestamp: packet.timestamp,
                        channel: stream.raw_channel(packet.direction),
                        value: None,
                        raw: packet.payload,
                        direction: packet.direction,
                    },
                });
            }
            DeviceEvent::Text { line, direction } => {
                if *stream.protocol == binding::RAW {
                    return;
                }
                self.event_bus.publish(AppEvent::TextLine {
                    device_id,
                    line,
                    direction,
                });
            }
            DeviceEvent::Disconnected { reason } => {
                #[cfg(feature = "ble-native")]
                if let Some(mut codec) = stream.ble_lines.text.take()
                    && let Some(line) = codec.flush()
                {
                    self.event_bus.publish(AppEvent::TextLine {
                        device_id,
                        direction: Direction::Rx,
                        line: line.text,
                    });
                }
                self.pipeline.remove_stream(stream.source, device_id);
                self.retire_query(device_id);
                if let Some(writer) = self.recordings.get_mut(&device_id) {
                    // The dispatcher is already processing the boundary. Do
                    // not recursively drain when the last event is a close.
                    writer.stop();
                }
                self.automation.disconnected(device_id);
                self.automation_devices.remove(&device_id);
                self.connections.remove(&device_id);
                self.finish_rtt_disconnect(device_id);
                self.event_bus
                    .publish(AppEvent::Disconnected { device_id, reason });
                self.event_bus.publish(AppEvent::Status {
                    device_id,
                    status: DeviceStatus::Disconnected,
                });
            }
            DeviceEvent::Error(error) => {
                if let Some(writer) = self.recordings.get_mut(&device_id) {
                    writer.interrupt(error.to_string());
                }
                stream.reset();
                if let Some(mut sink) = stream.history.csv.take() {
                    sink.transport_gap();
                }
                stream.history.transactions.cancel();
                stream.history.gap();
                stream.history.error();
                #[cfg(feature = "ble-native")]
                if let Some(gatt) = stream.standard_gatt.as_mut() {
                    if let Some(mut sink) = gatt.history.csv.take() {
                        sink.transport_gap();
                    }
                    gatt.history.gap();
                    gatt.history.error();
                }
                if let Some(modbus) = stream.modbus_read.as_mut() {
                    if let Some(mut sink) = modbus.history.csv.take() {
                        sink.transport_gap();
                    }
                    modbus.history.gap();
                    modbus.history.error();
                }
                if let Some(mqtt) = stream.mqtt_feed.as_mut() {
                    if let Some(mut sink) = mqtt.stream.history.csv.take() {
                        sink.transport_gap();
                    }
                    mqtt.stream.history.gap();
                    mqtt.stream.history.error();
                }
                let error = if let Some(id) = stream.terminal_diagnostic.take() {
                    match error {
                        Error::Operation(message) => Error::Operation(format!("{message} [{id}]")),
                        other => other,
                    }
                } else {
                    error
                };
                self.event_bus.publish(AppEvent::Error { device_id, error });
            }
        }
    }

    /// Capture packets delivered by the dispatcher from now until stop. Opening and
    /// final sync run asynchronously: poll recording_status for the outcome.
    pub fn start_recording(
        &mut self,
        id: DeviceId,
        segment: &std::path::Path,
        binary: bool,
        text: bool,
    ) -> std::io::Result<()> {
        self.start_writer(id, segment, binary, text, false)
    }
    /// Start a flat file family at an absolute preferred prefix.
    /// The worker appends suffixes and selects a free name without replacing any file.
    pub fn start_terminal_recording(
        &mut self,
        id: DeviceId,
        segment: &std::path::Path,
        binary: bool,
        text: bool,
    ) -> std::io::Result<()> {
        if !crate::recording::valid_terminal_prefix(segment) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "invalid log prefix",
            ));
        }
        if !self
            .session_key(id)
            .and_then(|session| self.live_session(session))
            .is_some_and(|session| session.state == crate::TransportState::Open)
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotConnected,
                "terminal session is not open",
            ));
        }
        self.start_writer(id, segment, binary, text, true)
    }
    /// Start a typed, lossless capture on the exact open transport session.
    /// File creation, validation, writes and final publication run on the worker.
    pub fn start_capture_v2(
        &mut self,
        id: DeviceId,
        final_path: &std::path::Path,
    ) -> std::io::Result<()> {
        use std::io::{Error, ErrorKind};
        let Some(Connection::Hardware { stream, .. }) = self.connections.get(&id) else {
            return Err(Error::new(
                ErrorKind::NotConnected,
                "no hardware connection",
            ));
        };
        let transport = match stream.source {
            "serial" => TransportType::Serial,
            "ble" => TransportType::BleNative,
            "tcp" => TransportType::Tcp,
            "udp" => TransportType::Udp,
            "rtt" => TransportType::Rtt,
            "mqtt" => TransportType::Mqtt,
            _ => {
                return Err(Error::new(
                    ErrorKind::InvalidInput,
                    "unsupported capture transport",
                ));
            }
        };
        let key = self
            .session_key(id)
            .filter(|key| {
                self.live_session(*key)
                    .is_some_and(|session| session.state == crate::TransportState::Open)
            })
            .ok_or_else(|| Error::new(ErrorKind::NotConnected, "terminal session is not open"))?;
        if self.lua_typed_session(key) || self.rtt_reset_admitted_for(key) {
            return Err(ErrorKind::PermissionDenied.into());
        }
        if !final_path.is_absolute()
            || final_path
                .extension()
                .is_none_or(|ext| !ext.eq_ignore_ascii_case("jcap"))
        {
            return Err(Error::new(ErrorKind::InvalidInput, "invalid capture path"));
        }
        if self.recordings.get(&id).is_some_and(|r| !r.done()) {
            return Err(Error::new(
                ErrorKind::WouldBlock,
                "previous recording still running",
            ));
        }
        #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
        if self
            .recordings
            .get(&id)
            .is_some_and(|r| r.fixture_owner().is_some())
        {
            return Err(ErrorKind::WouldBlock.into());
        }
        let writer = crate::recorder::Recorder::start_v2(final_path, key, transport)?;
        self.recordings.insert(id, writer);
        Ok(())
    }

    fn start_writer(
        &mut self,
        id: DeviceId,
        segment: &std::path::Path,
        binary: bool,
        text: bool,
        flat: bool,
    ) -> std::io::Result<()> {
        if self
            .session_key(id)
            .is_some_and(|key| self.lua_typed_session(key) || self.rtt_reset_admitted_for(key))
        {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        let Some(Connection::Hardware { stream, .. }) = self.connections.get(&id) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotConnected,
                "no hardware connection",
            ));
        };
        if stream.source == "udp" {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "UDP datagrams require JCAP capture",
            ));
        }
        if self.recordings.get(&id).is_some_and(|r| !r.done()) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "previous recording still running",
            ));
        }
        #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
        if self
            .recordings
            .get(&id)
            .is_some_and(|r| r.fixture_owner().is_some())
        {
            return Err(std::io::ErrorKind::WouldBlock.into());
        }
        self.recording_epoch += 1;
        let key = crate::SessionKey {
            session_id: id,
            epoch: self.recording_epoch,
        };
        let writer = crate::recorder::Recorder::start(segment, key, binary, text, flat)?;
        self.recordings.insert(id, writer);
        Ok(())
    }

    /// Close the producer without waiting for disk I/O. Terminal logs retain
    /// the ready transport tail at the moment Stop is pressed.
    pub fn stop_recording(&mut self, id: DeviceId) -> std::io::Result<()> {
        let writer = self
            .recordings
            .get_mut(&id)
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "no recording"))?;
        #[cfg(all(windows, any(test, feature = "mcp-local-dev")))]
        if writer.fixture_owner().is_some() {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        if writer.mark_terminal_stop(Instant::now()) {
            for event in self.devices.drain_ready_snapshot(id) {
                self.handle_device_event(id, event);
            }
        }
        if let Some(writer) = self.recordings.get_mut(&id) {
            writer.stop();
        }
        Ok(())
    }

    pub fn terminal_recording_path(&self, id: DeviceId) -> Option<&std::path::Path> {
        self.recordings.get(&id)?.terminal_path()
    }

    pub fn recording_status(&self, id: DeviceId) -> Option<crate::RecordingStatus> {
        self.recordings.get(&id).map(|r| r.status())
    }

    pub fn subscribe(&self, filter: EventFilter) -> mpsc::Receiver<AppEvent> {
        self.event_bus.subscribe(filter)
    }

    pub fn event_bus(&self) -> &EventBus {
        &self.event_bus
    }

    pub fn settings(&self) -> &SettingsStore {
        &self.settings
    }

    pub fn settings_mut(&mut self) -> &mut SettingsStore {
        &mut self.settings
    }

    pub fn pipeline(&self) -> &PlotPipeline {
        &self.pipeline
    }

    /// Stores a plotted sample in the bounded per-channel cache.
    pub fn push_plot_sample(&mut self, channel: &str, sample: PlotSample) -> bool {
        self.pipeline.push(channel, sample)
    }

    pub fn is_connected(&self, device_id: DeviceId) -> bool {
        self.connections.contains_key(&device_id)
    }

    /// Received/sent byte counters for one device, forwarded from
    /// [`DeviceManager::stats`].
    ///
    /// Returns `None` while the device is not connected to a real transport:
    /// mock connections have no transport, so the UI shows no counter for them.
    pub fn devices_stats(&self, device_id: DeviceId) -> Option<(u64, u64)> {
        if !self.is_connected(device_id) {
            return None;
        }
        self.devices.stats(device_id)
    }
}

impl Drop for AppService {
    fn drop(&mut self) {
        if let Some(mut simulator) = self.modbus_simulator.take() {
            let _ = simulator.stop();
        }
        #[cfg(all(windows, feature = "mcp-local-dev"))]
        self.mcp_uart_open.cancel();
        self.drain_csv();
        for (_, connection) in self.connections.drain() {
            if let Connection::Mock {
                stop,
                worker: Some(worker),
                ..
            } = connection
            {
                stop.store(true, Ordering::Release);
                let _ = worker.join();
            }
        }
        self.devices.disconnect_all();
    }
}

/// Rejects serial parameters no backend can honour.
pub fn validate_params(params: &ConnectParams) -> Result<(), Error> {
    if params.port_name.trim().is_empty() {
        return Err(Error::InvalidConfiguration(
            "serial port name must not be empty".to_owned(),
        ));
    }
    if params.baud_rate == 0
        || !(5..=8).contains(&params.data_bits)
        || !(1..=2).contains(&params.stop_bits)
    {
        return Err(Error::InvalidConfiguration(
            "serial settings are outside the supported range".to_owned(),
        ));
    }
    Ok(())
}

pub use janus_protocols::parse_key_value;

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::AppEventKind;

    #[test]
    fn dashboard_raw_observes_only_exact_rx_and_binding_boundary() {
        let started = Instant::now();
        let packet = |route, direction, timestamp| crate::Packet {
            timestamp,
            direction,
            route,
            boundary: crate::Boundary::Stream,
            payload: Arc::from([0xffu8, 0, 42]),
            retain: false,
            mqtt_qos: None,
        };
        let mut stream = PlainStream::new("rtt", started);
        stream.dashboard_raw_receive(&packet(crate::Route::Default, Direction::Rx, started));
        stream.dashboard_raw_receive(&packet(crate::Route::RttUp(3), Direction::Rx, started));
        stream.dashboard_raw_receive(&packet(crate::Route::Default, Direction::Tx, started));
        assert_eq!(stream.history.dashboard_raw.mark(), (1, 0));
        assert_eq!(
            stream.history.dashboard_raw.rows().next().unwrap().bytes(),
            &[0xff, 0, 42]
        );
        stream.history.clear();
        stream.boundary = started + Duration::from_millis(10);
        stream.dashboard_raw_receive(&packet(crate::Route::Default, Direction::Rx, started));
        assert_eq!(stream.history.dashboard_raw.mark(), (0, 0));
        stream.dashboard_raw_receive(&packet(
            crate::Route::Default,
            Direction::Rx,
            stream.boundary,
        ));
        assert_eq!(
            stream.history.dashboard_raw.rows().next().unwrap().time_ms,
            10
        );
        for source in ["mqtt", "udp"] {
            let mut stream = PlainStream::new(source, started);
            stream.dashboard_raw_receive(&packet(crate::Route::Default, Direction::Rx, started));
            assert_eq!(stream.history.dashboard_raw.mark(), (0, 0));
        }
    }

    #[cfg(feature = "ble-native")]
    #[test]
    fn dashboard_raw_excludes_other_ble_characteristics() {
        let started = Instant::now();
        let mut stream = PlainStream::new("ble", started);
        let rx = crate::ble::Path {
            service: 17,
            characteristic: 18,
        };
        let tx = crate::ble::Path {
            service: 17,
            characteristic: 19,
        };
        stream.paths = Some([rx, tx]);
        let mut p = crate::Packet {
            timestamp: started,
            direction: Direction::Rx,
            route: tx.into(),
            boundary: crate::Boundary::Notification,
            payload: Arc::from([1u8]),
            retain: false,
            mqtt_qos: None,
        };
        stream.dashboard_raw_receive(&p);
        assert_eq!(stream.history.dashboard_raw.mark(), (0, 0));
        p.route = rx.into();
        stream.dashboard_raw_receive(&p);
        assert_eq!(stream.history.dashboard_raw.mark(), (1, 0));
    }
    #[test]
    fn diagnostic_receipt_tracks_cause_across_close_and_not_identical_unrelated_failures() {
        use janus_core::diagnostic::{Domain, Operation, Reason};
        use janus_transports::TransportError;
        let key = crate::SessionKey {
            session_id: 7,
            epoch: 9,
        };
        let mut stream = PlainStream::new("tcp", Instant::now());
        stream.diagnostic_domain = Domain::Rfc2217;
        let cause = TransportError::Operation("private endpoint and credential".into());
        let mut first = crate::TransportEvent::SendFailed {
            request_id: 17,
            error: cause.clone(),
        };
        stream.diagnose_event(key, &mut first);
        let crate::TransportEvent::SendFailed { error: typed, .. } = first else {
            panic!()
        };
        let incident = typed.diagnostic(Domain::Other, Operation::Unknown);
        assert_eq!(incident.domain, Domain::Rfc2217);
        assert_eq!(incident.session, Some(key));
        assert_eq!(incident.request, Some(17));
        assert!(!incident.to_string().contains("credential"));
        stream.diagnose_event(key, &mut crate::TransportEvent::Closing);
        let mut other = crate::TransportEvent::SendFailed {
            request_id: 18,
            error: cause,
        };
        stream.diagnose_event(key, &mut other);
        let mut terminal = crate::TransportEvent::Error(typed);
        stream.diagnose_event(key, &mut terminal);
        let crate::TransportEvent::Error(error) = terminal else {
            panic!()
        };
        assert_eq!(error.diagnostic(Domain::Tcp, Operation::Unknown), incident);
        assert_eq!(stream.diagnostic_receipts.len(), 2);
        assert_eq!(stream.terminal_diagnostic, Some(incident.id));
        assert_eq!(incident.reason, Reason::Failed);
        assert!(
            error
                .display_with_diagnostic()
                .contains(&incident.id.to_string())
        );
    }

    #[test]
    fn mock_scan_returns_virtual_serial_ports() {
        let service = AppService::with_mode(ServiceMode::Mock);

        let ports = service.scan_serial();

        assert_eq!(ports.len(), 2);
        assert_eq!(ports[0].port_name, "COM1");
        assert_eq!(ports[1].port_name, "COM2");
    }

    #[test]
    fn mock_connect_publishes_lifecycle_and_periodic_data() {
        let mut service = AppService::with_mode(ServiceMode::Mock);
        let events = service.subscribe(EventFilter::all());
        let device_id = service.connect(ConnectParams::default()).unwrap();

        assert_eq!(
            events.recv_timeout(Duration::from_millis(100)),
            Ok(AppEvent::Connected {
                device_id,
                transport: TransportType::Serial,
            })
        );
        assert_eq!(
            events.recv_timeout(Duration::from_millis(100)),
            Ok(AppEvent::Status {
                device_id,
                status: DeviceStatus::Connected,
            })
        );
        assert!(matches!(
            events.recv_timeout(Duration::from_millis(500)),
            Ok(AppEvent::TextLine {
                device_id: id,
                direction: Direction::Rx,
                ..
            }) if id == device_id
        ));
        assert!(matches!(
            events.recv_timeout(Duration::from_millis(100)),
            Ok(AppEvent::PlotPoint {
                device_id: id,
                channel,
                ..
            }) if id == device_id && channel == STUB_CHANNEL
        ));

        service.disconnect(device_id).unwrap();
    }

    #[test]
    fn send_and_disconnect_enforce_connection_state() {
        let mut service = AppService::with_mode(ServiceMode::Mock);
        let events = service.subscribe(EventFilter::all());
        let device_id = service.connect(ConnectParams::default()).unwrap();
        let _ = events.try_iter().count();

        service.send(device_id, b"hello").unwrap();
        assert_eq!(
            events.try_recv(),
            Ok(AppEvent::TextLine {
                device_id,
                line: "hello".to_owned(),
                direction: Direction::Tx,
            })
        );

        service.disconnect(device_id).unwrap();
        assert_eq!(
            service.send(device_id, b"late"),
            Err(Error::Disconnected(device_id))
        );
        assert_eq!(
            service.disconnect(device_id),
            Err(Error::DeviceNotFound(device_id))
        );
    }

    #[test]
    fn clearing_plot_increments_generation_and_rejects_missing_device() {
        let mut service = AppService::with_mode(ServiceMode::Mock);
        let device_id = service.connect(ConnectParams::default()).unwrap();

        assert_eq!(service.clear_plot(device_id), Ok(1));
        assert_eq!(service.clear_plot(device_id), Ok(2));
        assert_eq!(
            service.clear_plot(device_id + 1),
            Err(Error::DeviceNotFound(device_id + 1))
        );

        service.disconnect(device_id).unwrap();
    }

    #[test]
    fn invalid_serial_parameters_are_rejected_without_starting_a_worker() {
        let mut service = AppService::with_mode(ServiceMode::Mock);
        let bad_params = ConnectParams {
            baud_rate: 0,
            ..ConnectParams::default()
        };

        assert!(matches!(
            service.connect(bad_params),
            Err(Error::InvalidConfiguration(_))
        ));
        assert_eq!(
            service.event_bus().subscribe(EventFilter::all()).try_recv(),
            Err(mpsc::TryRecvError::Empty)
        );
    }

    #[test]
    fn mock_connect_rejects_unknown_stub_port() {
        let mut service = AppService::with_mode(ServiceMode::Mock);

        let error = service
            .connect(ConnectParams {
                port_name: "COM9".to_owned(),
                ..ConnectParams::default()
            })
            .unwrap_err();

        assert!(matches!(error, Error::InvalidConfiguration(_)));
        assert_eq!(service.next_device_id, 1);
    }

    #[test]
    fn event_kind_filter_selects_mock_text() {
        let mut service = AppService::with_mode(ServiceMode::Mock);
        let receiver = service.subscribe(EventFilter::all().event_kind(AppEventKind::TextLine));
        let id = service.connect(ConnectParams::default()).unwrap();
        assert_eq!(receiver.try_iter().next(), None);
        service.send(id, b"tx").unwrap();
        assert!(matches!(
            receiver.try_recv(),
            Ok(AppEvent::TextLine {
                direction: Direction::Tx,
                ..
            })
        ));
        service.disconnect(id).unwrap();
    }

    #[test]
    fn key_value_lines_are_parsed_into_plot_points() {
        assert_eq!(parse_key_value("hr=72.5"), Some(("hr", 72.5)));
        assert_eq!(parse_key_value(" spo2 = 98 "), Some(("spo2", 98.0)));
        assert_eq!(parse_key_value("hr=NaN"), None);
        assert_eq!(parse_key_value("=72"), None);
        assert_eq!(parse_key_value("no value here"), None);
        assert_eq!(parse_key_value("hr=fast"), None);
    }

    #[test]
    #[ignore = "accesses the host serial adapter; run explicitly in an approved environment"]
    fn hardware_mode_on_a_missing_port_reports_an_error() {
        let mut service = AppService::with_mode(ServiceMode::Hardware);

        let error = service
            .connect(ConnectParams {
                port_name: "COM_DOES_NOT_EXIST".to_owned(),
                ..ConnectParams::default()
            })
            .unwrap_err();

        assert!(matches!(error, Error::Operation(_)));
        assert_eq!(service.next_device_id, 1);
        assert!(service.connections.is_empty());
    }

    #[test]
    fn plot_samples_are_kept_in_a_bounded_pipeline() {
        let mut service = AppService::with_mode(ServiceMode::Mock);

        for index in 0..2000 {
            service.push_plot_sample(
                "hr",
                PlotSample {
                    ts: index as f64,
                    value: index as f64,
                },
            );
        }

        assert!(service.pipeline().total_samples() <= service.pipeline().capacity());
        assert_eq!(service.pipeline().channels(), vec!["hr"]);
    }

    #[test]
    fn devices_stats_reports_none_without_a_transport() {
        let mut service = AppService::with_mode(ServiceMode::Mock);
        assert_eq!(service.devices_stats(0), None);

        let device_id = service.connect(ConnectParams::default()).unwrap();
        // Mock connections own no transport, so there is nothing to count.
        assert_eq!(service.devices_stats(device_id), None);
        assert_eq!(service.devices_stats(device_id + 1), None);

        service.disconnect(device_id).unwrap();
        assert_eq!(service.devices_stats(device_id), None);
    }
}

#[cfg(test)]
mod serial_tests {
    use super::*;
    #[test]
    fn same_field_on_different_transports_has_distinct_history() {
        let mut app = AppService::new();
        for (id, source, transport) in [
            (1, "tcp", TransportType::Tcp),
            (2, "ble", TransportType::BleNative),
        ] {
            app.connections.insert(
                id,
                Connection::Hardware {
                    stream: PlainStream::new(source, Instant::now()),
                    generation: Arc::new(AtomicU64::new(0)),
                },
            );
            let binding = app.stream_binding(id).unwrap();
            assert_eq!(binding.transport, transport);
            app.bind_protocol(
                binding,
                "json-lines",
                1,
                Some(crate::NumericMapping {
                    pointer: "/v",
                    channel: "v",
                }),
            )
            .unwrap();
            app.handle_device_event(id, packet(b"{\"v\":"));
        }
        app.handle_device_event(2, packet(b"2}\n"));
        app.handle_device_event(1, packet(b"1}\n"));
        assert_eq!(
            app.pipeline()
                .latest("tcp/1/json-lines/v1/1/v")
                .unwrap()
                .value,
            1.
        );
        assert_eq!(
            app.pipeline()
                .latest("ble/2/json-lines/v1/1/v")
                .unwrap()
                .value,
            2.
        );
    }

    #[test]
    fn protocol_revision_is_atomic_per_device_and_preserves_raw_packets() {
        let mut app = AppService::new();
        attach(&mut app, 1);
        attach(&mut app, 2);
        let rx = app.subscribe(EventFilter::all());
        let before = app.stream_binding(1).unwrap();
        let map = || {
            Some(crate::NumericMapping {
                pointer: "/raw/x",
                channel: "temperature",
            })
        };
        assert!(
            app.bind_protocol(
                StreamBinding {
                    transport: TransportType::Tcp,
                    ..before
                },
                "json-lines",
                1,
                map()
            )
            .is_err()
        );
        let bound = app.bind_protocol(before, "json-lines", 1, map()).unwrap();
        app.handle_device_event(1, packet(b"{\"raw\":"));
        app.handle_device_event(2, packet(b"temperature=7\n"));
        assert!(app.bind_protocol(before, "plain-text", 1, None).is_err());
        assert!(app.bind_protocol(bound, "json-lines", 2, map()).is_err());
        assert!(app.bind_protocol(bound, "json-lines", 1, None).is_err());
        assert!(app.bind_plot_key(1, "other").is_err());
        app.handle_device_event(1, packet(b"{\"x\":42}}\n\xff\nx=5\n{\"raw\":"));
        assert_eq!(
            app.pipeline()
                .latest("serial/1/json-lines/v1/1/temperature")
                .unwrap()
                .value,
            42.
        );
        let next = app.bind_protocol(bound, "plain-text", 1, None).unwrap();
        assert_eq!(app.pipeline().channels(), ["serial/2/plain/0/temperature"]);
        app.handle_device_event(1, packet(b"x=2\nx=3\n"));
        let mut raw = Vec::new();
        let mut points = Vec::new();
        for event in rx.try_iter() {
            match event {
                AppEvent::FrameReceived {
                    device_id: 1,
                    frame,
                } => raw.extend(frame.raw),
                AppEvent::PlotPoint {
                    device_id: 1,
                    channel,
                    generation,
                    value,
                    ..
                } => points.push((channel, generation, value)),
                _ => {}
            }
        }
        assert_eq!(raw, b"{\"raw\":{\"x\":42}}\n\xff\nx=5\n{\"raw\":x=2\nx=3\n");
        assert_eq!(
            points,
            [
                ("temperature".into(), bound.generation, 42.),
                ("x".into(), next.generation, 3.)
            ]
        );
    }

    #[test]
    fn rpc_is_bounded_generation_scoped_and_never_plotted() {
        use janus_protocols::rpc::RpcFrame;
        let mut app = AppService::new();
        attach(&mut app, 1);
        let rpc = app
            .bind_protocol(app.stream_binding(1).unwrap(), "rpc", 1, None)
            .unwrap();
        let frame = RpcFrame::command(b"k", None, None, b"\nx=3\n").unwrap();
        let bytes = frame.encode().unwrap();
        app.handle_device_event(1, packet(&bytes[..2]));
        app.handle_device_event(1, packet(&bytes[2..]));
        app.handle_device_event(1, packet(&bytes.repeat(256)));
        let batch = app.drain_rpc(rpc).unwrap();
        assert_eq!(batch.frames, vec![Ok(frame); 256]);
        assert_eq!(batch.dropped, 1);
        assert_eq!(app.pipeline().channel_count(), 0);
        app.handle_device_event(1, packet(&bytes));
        app.handle_device_event(1, packet(&bytes[..2]));
        app.clear_plot(1).unwrap();
        app.handle_device_event(1, packet(&bytes[2..]));
        assert!(app.drain_rpc(rpc).is_err());
        assert!(
            app.drain_rpc(app.stream_binding(1).unwrap())
                .unwrap()
                .frames
                .is_empty()
        );
    }

    fn attach(app: &mut AppService, id: DeviceId) {
        app.connections.insert(
            id,
            Connection::Hardware {
                stream: PlainStream::new("serial", Instant::now()),
                generation: Arc::new(AtomicU64::new(0)),
            },
        );
    }

    fn packet(payload: &[u8]) -> DeviceEvent {
        DeviceEvent::Packet(DataPacket {
            payload: payload.to_vec(),
            timestamp: Instant::now(),
            direction: Direction::Rx,
        })
    }

    #[test]
    fn independent_streams_filter_fields_and_preserve_raw_bytes() {
        let mut app = AppService::with_mode(ServiceMode::Hardware);
        attach(&mut app, 1);
        attach(&mut app, 2);
        let rx = app.subscribe(EventFilter::all());
        assert!(app.bind_plot_key(1, "bad=key").is_err());
        let generation = app.bind_plot_key(1, "temp").unwrap();
        app.handle_device_event(1, packet(b"te"));
        app.handle_device_event(2, packet(b"humidity=3\nfoo=5\n"));
        app.handle_device_event(1, packet(b"mp=2\r\nhumidity=9\ntemp=NaN\n\xff=6\n"));
        app.handle_device_event(
            1,
            DeviceEvent::Packet(DataPacket {
                payload: b"temp=7\n".to_vec(),
                timestamp: Instant::now(),
                direction: Direction::Tx,
            }),
        );
        let mut raw = Vec::new();
        let mut points = Vec::new();
        for event in rx.try_iter() {
            match event {
                AppEvent::FrameReceived {
                    device_id: 1,
                    frame,
                } if frame.direction == Direction::Rx => raw.extend(frame.raw),
                AppEvent::PlotPoint {
                    device_id,
                    channel,
                    generation,
                    ts,
                    value,
                } => points.push((device_id, channel, generation, value, ts)),
                _ => {}
            }
        }
        assert_eq!(raw, b"temp=2\r\nhumidity=9\ntemp=NaN\n\xff=6\n");
        assert_eq!(points.len(), 3);
        assert!(points[1].4 > points[0].4);
        let values: Vec<_> = points
            .into_iter()
            .map(|(id, key, g, v, _)| (id, key, g, v))
            .collect();
        assert_eq!(
            values,
            [
                (2, "humidity".into(), 0, 3.),
                (2, "foo".into(), 0, 5.),
                (1, "temp".into(), generation, 2.)
            ]
        );
    }

    #[test]
    fn stale_and_partial_packets_cannot_cross_clear_error_or_reconnect() {
        let mut app = AppService::with_mode(ServiceMode::Hardware);
        attach(&mut app, 1);
        let rx = app.subscribe(EventFilter::all());
        let stale = DeviceEvent::Packet(DataPacket {
            payload: b"temp=8\nold".to_vec(),
            timestamp: Instant::now() - Duration::from_secs(1),
            direction: Direction::Rx,
        });
        let gen1 = app.clear_plot(1).unwrap();
        app.handle_device_event(1, stale);
        app.handle_device_event(1, packet(b"temp=1\ntemp=2\nold"));
        app.handle_device_event(1, DeviceEvent::Error(Error::Operation("gap".into())));
        app.handle_device_event(1, packet(b"temp=3\nold"));
        let gen2 = app.bind_plot_key(1, "temp").unwrap();
        app.handle_device_event(1, packet(b"temp=4\ntemp=5\n"));
        app.handle_device_event(
            1,
            DeviceEvent::Disconnected {
                reason: "closed".into(),
            },
        );
        attach(&mut app, 2);
        app.handle_device_event(1, packet(b"temp=6\n"));
        app.handle_device_event(2, packet(b"temp=7\n"));
        assert!(app.bind_plot_key(1, "temp").is_err());
        let points: Vec<_> = rx
            .try_iter()
            .filter_map(|event| match event {
                AppEvent::PlotPoint {
                    device_id,
                    generation,
                    value,
                    ..
                } => Some((device_id, generation, value)),
                _ => None,
            })
            .collect();
        assert_eq!(points, [(1, gen1, 2.), (1, gen2, 5.), (2, 0, 7.)]);
    }

    #[test]
    fn serial_retention_is_session_keyed_bounded_and_cleared() {
        let mut app = AppService::with_mode(ServiceMode::Hardware);
        attach(&mut app, 1);
        attach(&mut app, 10);
        app.handle_device_event(10, packet(b"temp=100\n"));
        app.handle_device_event(1, packet(b"temp=21\nhumidity=70\n"));
        for i in 0..63 {
            app.handle_device_event(1, packet(format!("key{i}=1\n").as_bytes()));
        }
        assert_eq!(app.pipeline().dropped(), 1);
        assert_eq!(app.pipeline().channel_count(), 65);
        assert_eq!(
            app.pipeline()
                .latest("serial/1/plain/0/temp")
                .unwrap()
                .value,
            21.
        );
        assert_eq!(
            app.pipeline()
                .latest("serial/1/plain/0/humidity")
                .unwrap()
                .value,
            70.
        );
        app.bind_plot_key(1, "temp").unwrap();
        assert_eq!(app.pipeline().channel_count(), 1);
        app.handle_device_event(1, packet(b"temp=22\nhumidity=71\n"));
        assert_eq!(
            app.pipeline()
                .latest("serial/1/plain/1/temp")
                .unwrap()
                .value,
            22.
        );
        app.handle_device_event(
            1,
            DeviceEvent::Disconnected {
                reason: "end".into(),
            },
        );
        app.handle_device_event(1, packet(b"temp=88\n"));
        assert_eq!(app.pipeline().channels(), vec!["serial/10/plain/0/temp"]);
    }

    fn await_result(app: &AppService, id: DeviceId) -> crate::RecordingStatus {
        let start = Instant::now();
        loop {
            let status = app.recording_status(id).unwrap();
            if matches!(
                status,
                crate::RecordingStatus::Failed(_) | crate::RecordingStatus::Finished
            ) {
                return status;
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "stalled: {status:?}"
            );
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn recording_taps_each_packet_once_and_drains_split_lines_on_disconnect() {
        use std::fs;
        let root = std::env::temp_dir().join(format!(
            "janus-writer-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let a = root.join("nested").join("a");
        let b = root.join("b");
        let mut app = AppService::new();
        assert!(app.start_recording(1, &a, true, true).is_err());
        attach(&mut app, 1);
        attach(&mut app, 2);
        assert!(app.start_recording(1, &a, false, false).is_err());
        // Even invalid JSON must be captured byte-for-byte, independent of parsing.
        app.bind_protocol(
            app.stream_binding(1).unwrap(),
            "json-lines",
            1,
            Some(crate::NumericMapping {
                pointer: "/x",
                channel: "x",
            }),
        )
        .unwrap();
        app.start_recording(1, &a, true, true).unwrap();
        assert!(app.start_recording(1, &b, true, true).is_err());
        app.start_recording(2, &b, false, true).unwrap();
        app.handle_device_event(1, packet(&[0xe4]));
        app.handle_device_event(2, packet(b"other"));
        app.handle_device_event(
            1,
            DeviceEvent::Text {
                line: "display only".into(),
                direction: Direction::Rx,
            },
        );
        app.handle_device_event(1, packet(b"\xb8\xad\r\ntail"));
        app.handle_device_event(
            1,
            DeviceEvent::Packet(DataPacket {
                payload: b"go\r\nnext".to_vec(),
                direction: Direction::Tx,
                timestamp: Instant::now(),
            }),
        );
        app.handle_device_event(
            1,
            DeviceEvent::Disconnected {
                reason: "test".into(),
            },
        );
        app.stop_recording(2).unwrap();
        app.handle_device_event(2, packet(b"not captured"));
        assert_eq!(await_result(&app, 1), crate::RecordingStatus::Finished);
        assert_eq!(await_result(&app, 2), crate::RecordingStatus::Finished);
        assert_eq!(
            fs::read(a.join("capture.bin")).unwrap(),
            "中\r\ntailgo\r\nnext".as_bytes()
        );
        assert_eq!(
            fs::read_to_string(a.join("capture.idx"))
                .unwrap()
                .lines()
                .count(),
            4
        );
        let text = fs::read_to_string(a.join("capture.txt")).unwrap();
        assert_eq!(
            text.lines()
                .map(|l| l.split_once('\t').unwrap().1)
                .collect::<Vec<_>>(),
            ["RX\t中", "TX\tgo", "TX\tnext", "RX\ttail"]
        );
        assert!(!b.join("capture.bin").exists());
        let other = fs::read_to_string(b.join("capture.txt")).unwrap();
        assert!(other.ends_with("\tRX\tother\n"));
        app.start_recording(2, &b, true, true).unwrap();
        assert!(matches!(
            await_result(&app, 2),
            crate::RecordingStatus::Failed(_)
        ));
        drop(app);
        assert_eq!(fs::read_to_string(b.join("capture.txt")).unwrap(), other);
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(feature = "ble-native")]
mod ble_service;
#[cfg(feature = "ble-native")]
pub(crate) mod ota_target;
