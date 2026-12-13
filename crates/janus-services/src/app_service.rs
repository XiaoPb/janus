//! App service: the single entry point the UI talks to (Phase 1 stub, Phase 4
//! real backend).
//!
//! Two modes coexist so the UI never has to branch:
//!
//! - [`ServiceMode::Mock`]: virtual COM1/COM2 devices and a synthetic signal,
//!   used by tests and by demos on machines without hardware.
//! - [`ServiceMode::Hardware`]: real serial ports through
//!   [`DeviceManager`](crate::DeviceManager), decoded with the plain text
//!   protocol.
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

/// How often mock devices publish a sample.
const STUB_INTERVAL: Duration = Duration::from_millis(100);
/// Mock channel name shown on the plot page.
pub const STUB_CHANNEL: &str = "stub-signal";
/// Channel produced from `key=value` text lines in hardware mode.
pub const TEXT_CHANNEL: &str = "text-value";

/// Backend used by [`AppService`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ServiceMode {
    /// Real serial ports (default).
    #[default]
    Hardware,
    /// Virtual COM1/COM2 devices with synthetic data.
    Mock,
}

/// Wires one device: a mock generator thread or a real serial transport.
enum Connection {
    Mock {
        stop: Arc<AtomicBool>,
        generation: Arc<AtomicU64>,
        started: Instant,
        worker: Option<JoinHandle<()>>,
    },
    Hardware {
        generation: Arc<AtomicU64>,
        started: Instant,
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

    fn started(&self) -> Instant {
        match self {
            Self::Mock { started, .. } | Self::Hardware { started, .. } => *started,
        }
    }

    /// Seconds since the connection was established.
    fn elapsed_secs(&self) -> f64 {
        self.started().elapsed().as_secs_f64()
    }
}

/// Coordinates devices, the event bus, settings and the plot cache.
pub struct AppService {
    mode: ServiceMode,
    event_bus: EventBus,
    settings: SettingsStore,
    devices: DeviceManager,
    connections: HashMap<DeviceId, Connection>,
    pipeline: PlotPipeline,
    next_device_id: DeviceId,
}

impl Default for AppService {
    fn default() -> Self {
        Self::new()
    }
}

impl AppService {
    /// Creates the production service (real serial ports).
    pub fn new() -> Self {
        Self::with_mode(ServiceMode::Hardware)
    }

    /// Creates a service in the requested mode.
    pub fn with_mode(mode: ServiceMode) -> Self {
        Self {
            mode,
            event_bus: EventBus::default(),
            settings: SettingsStore::load(),
            devices: DeviceManager::new(),
            connections: HashMap::new(),
            pipeline: PlotPipeline::default(),
            next_device_id: 1,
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
            ServiceMode::Hardware => self.devices.scan_serial(),
        }
    }

    pub fn connect(&mut self, params: ConnectParams) -> Result<DeviceId, Error> {
        validate_params(&params)?;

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
            ServiceMode::Hardware => self.devices.connect(device_id, &params)?,
        }

        self.next_device_id += 1;
        let generation = Arc::new(AtomicU64::new(0));
        let started = Instant::now();
        let connection = match self.mode {
            ServiceMode::Mock => Connection::Mock {
                stop: Arc::new(AtomicBool::new(false)),
                generation,
                started,
                worker: None,
            },
            ServiceMode::Hardware => Connection::Hardware {
                generation,
                started,
            },
        };
        self.connections.insert(device_id, connection);

        if self.mode == ServiceMode::Mock {
            self.start_stub(device_id, &params.port_name)?;
        }

        self.settings.remember_connection(params);
        self.event_bus.publish(AppEvent::Connected {
            device_id,
            transport: TransportType::Serial,
        });
        self.event_bus.publish(AppEvent::Status {
            device_id,
            status: DeviceStatus::Connected,
        });
        Ok(device_id)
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

    pub fn disconnect(&mut self, device_id: DeviceId) -> Result<(), Error> {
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
        if self.mode == ServiceMode::Hardware {
            self.devices.disconnect(device_id)?;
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
            ServiceMode::Hardware => self.devices.send(device_id, data),
        }
    }

    pub fn clear_plot(&mut self, device_id: DeviceId) -> Result<u64, Error> {
        let connection = self
            .connections
            .get(&device_id)
            .ok_or(Error::DeviceNotFound(device_id))?;
        Ok(connection.generation().fetch_add(1, Ordering::AcqRel) + 1)
    }

    /// Collects device and transport events and republishes them on the bus.
    ///
    /// Called by the UI pump every ~100ms. Mock connections need no pumping
    /// because their worker publishes directly.
    pub fn pump(&mut self) {
        if self.mode != ServiceMode::Hardware {
            return;
        }
        let ids = self.devices.connected_ids();
        for device_id in ids {
            for event in self.devices.drain(device_id) {
                match event {
                    DeviceEvent::Text { line, direction } => {
                        if direction == Direction::Rx {
                            self.feed_plot_text(device_id, &line);
                        }
                        self.event_bus.publish(AppEvent::TextLine {
                            device_id,
                            line,
                            direction,
                        });
                    }
                    DeviceEvent::Disconnected { reason } => {
                        self.connections.remove(&device_id);
                        self.event_bus
                            .publish(AppEvent::Disconnected { device_id, reason });
                        self.event_bus.publish(AppEvent::Status {
                            device_id,
                            status: DeviceStatus::Disconnected,
                        });
                    }
                    DeviceEvent::Error(error) => {
                        self.event_bus.publish(AppEvent::Error { device_id, error });
                    }
                }
            }
        }
    }

    /// Extracts `key=value` numbers from a received line and plots them.
    ///
    /// Plain text devices have no channel metadata, so this convention is the
    /// cheapest way to drive the chart from real hardware without a bespoke
    /// protocol. The sample is timestamped against the connection start so the
    /// chart's x axis keeps growing like in mock mode.
    fn feed_plot_text(&mut self, device_id: DeviceId, line: &str) {
        let Some((_, value)) = parse_key_value(line) else {
            return;
        };
        let Some(connection) = self.connections.get(&device_id) else {
            return;
        };
        let generation = connection.generation().load(Ordering::Acquire);
        let ts = connection.elapsed_secs();
        self.event_bus.publish(AppEvent::PlotPoint {
            device_id,
            channel: TEXT_CHANNEL.to_owned(),
            ts,
            value,
            generation,
        });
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

/// Parses `key=value` lines where `value` is a finite number.
pub fn parse_key_value(line: &str) -> Option<(&str, f64)> {
    let (key, value) = line.split_once('=')?;
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    let value = value.trim().parse::<f64>().ok()?;
    value.is_finite().then_some((key, value))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::AppEventKind;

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
