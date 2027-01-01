//! Unified live session lifecycle and ordered event pump.

use std::{
    collections::{HashMap, VecDeque},
    io,
    sync::Arc,
};

use janus_core::{ConnectParams, DeviceId, Direction, Error, SerialPortInfo, SessionKey};
use janus_protocols::PlainTextProtocol;
use janus_transports::{
    DataPacket, SerialConfig, SerialTransport, TcpTransport,
    session::{Capabilities, Control, Event, RequestId, SendRequest, Session, Transport as _},
};

#[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
use janus_transports::session::{IdleCloseOutcome, IdleCloseWitness};

const EVENT_BUDGET: usize = 32;

#[derive(Clone, Debug, PartialEq)]
pub enum DeviceEvent {
    Packet(DataPacket),
    #[cfg(feature = "ble-native")]
    GattPacket(DataPacket, crate::ble::Path),
    Text {
        line: String,
        direction: Direction,
    },
    Disconnected {
        reason: String,
    },
    Error(Error),
    Transport(SessionKey, u64, Event),
}

pub(crate) struct DeviceHandle {
    key: SessionKey,
    session: Session,
    events: flume::Receiver<Event>,
    startup: VecDeque<Event>,
    protocol: PlainTextProtocol,
    sequence: u64,

    closed: bool,
    ble: bool,
}

/// Status for one exact transport epoch, not its reconnectable device profile.
/// Byte counters are L0 payload totals; they may lead queued display events.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveSession {
    pub state: crate::TransportState,
    pub capabilities: Capabilities,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

/// Owns each live session and translates its ordered L0 stream for legacy consumers.
pub struct SessionManager {
    devices: HashMap<DeviceId, DeviceHandle>,
    wake_tx: flume::Sender<()>,
    wake_rx: flume::Receiver<()>,
}

impl Default for SessionManager {
    fn default() -> Self {
        Self::new()
    }
}

/// Backwards compatible name used by AppService.
pub type DeviceManager = SessionManager;

impl SessionManager {
    pub fn new() -> Self {
        let (wake_tx, wake_rx) = flume::bounded(1);
        Self {
            devices: HashMap::new(),
            wake_tx,
            wake_rx,
        }
    }

    pub fn wakeups(&self) -> flume::Receiver<()> {
        self.wake_rx.clone()
    }

    pub fn scan_serial(&self) -> Result<Vec<SerialPortInfo>, Error> {
        janus_transports::list_serial_ports()
            .map(|ports| {
                ports
                    .into_iter()
                    .map(|port| SerialPortInfo {
                        port_name: port.port_name,
                        manufacturer: port.manufacturer,
                        product: port.product,
                    })
                    .collect()
            })
            .map_err(|e| Error::Operation(e.to_string()))
    }

    pub fn connect(&mut self, device_id: DeviceId, params: &ConnectParams) -> Result<(), Error> {
        let key = SessionKey {
            session_id: device_id,
            epoch: 1,
        };
        // Keep the public synchronous helper on the same ordinary path.
        if self.devices.contains_key(&device_id) {
            return Err(Error::Operation("session already connected".into()));
        }
        let ready = Self::prepare_serial(params)?;
        self.register_opened(key, ready);
        Ok(())
    }

    pub(crate) fn prepare_serial(params: &ConnectParams) -> Result<DeviceHandle, Error> {
        let transport = SerialTransport::new(SerialConfig {
            port_name: params.port_name.clone(),
            baud_rate: params.baud_rate,
            data_bits: params.data_bits,
            parity: params.parity,
            stop_bits: params.stop_bits,
            flow_control: params.flow_control,
        });
        DeviceHandle::open(Session::from(transport)).map_err(|e| {
            Error::Operation(
                report_transport_io(janus_core::diagnostic::Domain::Uart, e).to_string(),
            )
        })
    }

    pub fn connect_tcp(
        &mut self,
        device_id: DeviceId,
        addr: std::net::SocketAddr,
    ) -> Result<(), Error> {
        let key = SessionKey {
            session_id: device_id,
            epoch: 1,
        };
        let transport =
            TcpTransport::new(addr).map_err(|e| Error::InvalidConfiguration(e.to_string()))?;
        self.connect_session_io(key, Session::from(transport))
            .map_err(|e| {
                Error::Operation(
                    report_transport_io(janus_core::diagnostic::Domain::Tcp, e).to_string(),
                )
            })
    }

    pub fn connect_session(&mut self, key: SessionKey, session: Session) -> Result<(), Error> {
        self.connect_session_io(key, session)
            .map_err(|e| Error::Operation(e.to_string()))
    }

    pub fn connect_session_io(&mut self, key: SessionKey, session: Session) -> io::Result<()> {
        let id = key.session_id;
        if self.devices.contains_key(&id) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "session already connected",
            ));
        }
        let ready = DeviceHandle::open(session)?;
        self.register_opened(key, ready);
        Ok(())
    }

    pub(crate) fn register_opened(&mut self, key: SessionKey, mut ready: DeviceHandle) {
        ready.key = key;
        ready.session.notify_on_event(self.wake_tx.clone());
        self.devices.insert(key.session_id, ready);
    }

    pub fn key(&self, id: DeviceId) -> Option<SessionKey> {
        self.devices.get(&id).map(|h| h.key)
    }
    pub fn capabilities(&self, id: DeviceId) -> Option<&Capabilities> {
        self.devices.get(&id).map(|h| h.session.capabilities())
    }

    pub(crate) fn rtt_reset_witness(
        &self,
        key: SessionKey,
        method: janus_transports::session::RttResetMethod,
    ) -> Option<janus_transports::session::RttResetWitness> {
        self.devices
            .get(&key.session_id)
            .filter(|h| h.key == key)
            .and_then(|h| h.session.rtt_reset_witness_for(method))
    }

    pub(crate) fn reset_rtt_if_idle(
        &self,
        key: SessionKey,
        witness: janus_transports::session::RttResetWitness,
        deadline: std::time::Instant,
    ) -> Result<RequestId, Error> {
        self.devices
            .get(&key.session_id)
            .filter(|h| h.key == key)
            .ok_or(Error::Disconnected(key.session_id))?
            .session
            .reset_rtt_if_idle(witness, deadline)
            .map_err(|e| Error::Operation(e.to_string()))
    }

    pub(crate) fn cancel_rtt_reset(&self, key: SessionKey) -> Result<(), Error> {
        self.devices
            .get(&key.session_id)
            .filter(|h| h.key == key)
            .ok_or(Error::Disconnected(key.session_id))?
            .session
            .close()
            .map_err(|e| Error::Operation(e.to_string()))
    }

    pub(crate) fn protocol_admission_idle(&self, key: SessionKey, pristine: bool) -> bool {
        self.devices
            .get(&key.session_id)
            .is_some_and(|h| h.key == key && h.session.protocol_admission_idle(pristine))
    }

    pub fn send_request(
        &mut self,
        key: SessionKey,
        request: SendRequest,
    ) -> Result<RequestId, Error> {
        let handle = self
            .devices
            .get(&key.session_id)
            .filter(|h| h.key == key)
            .ok_or(Error::Disconnected(key.session_id))?;
        handle
            .session
            .send(request)
            .map_err(|e| Error::Operation(e.to_string()))
    }
    pub(crate) fn send_typed(
        &mut self,
        key: SessionKey,
        request: SendRequest,
        owner: &std::sync::Arc<()>,
        active: impl FnOnce() -> bool,
    ) -> Result<RequestId, Error> {
        self.send_typed_before(key, request, owner, None, active)
    }
    pub(crate) fn send_typed_before(
        &mut self,
        key: SessionKey,
        request: SendRequest,
        owner: &std::sync::Arc<()>,
        deadline: Option<std::time::Instant>,
        active: impl FnOnce() -> bool,
    ) -> Result<RequestId, Error> {
        let handle = self
            .devices
            .get(&key.session_id)
            .filter(|h| h.key == key)
            .ok_or(Error::Disconnected(key.session_id))?;
        handle
            .session
            .send_typed_before(owner, request, deadline, active)
            .map_err(|e| Error::Operation(e.to_string()))
    }
    pub(crate) fn send_default_stream_before(
        &mut self,
        key: SessionKey,
        request: SendRequest,
        deadline: std::time::Instant,
    ) -> Result<RequestId, Error> {
        let handle = self
            .devices
            .get(&key.session_id)
            .filter(|h| h.key == key)
            .ok_or(Error::Disconnected(key.session_id))?;
        handle
            .session
            .send_default_stream_before(request, deadline)
            .map_err(|e| Error::Operation(e.to_string()))
    }
    pub fn execute(&mut self, key: SessionKey, command: Control) -> Result<RequestId, Error> {
        let handle = self
            .devices
            .get(&key.session_id)
            .filter(|h| h.key == key)
            .ok_or(Error::Disconnected(key.session_id))?;
        handle
            .session
            .execute(command)
            .map_err(|e| Error::Operation(e.to_string()))
    }

    pub(crate) fn request_stop(&mut self, id: DeviceId) -> bool {
        if let Some(h) = self.devices.get(&id).filter(|h| h.ble) {
            let _ = h.session.close();
            true
        } else {
            false
        }
    }
    #[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
    pub(crate) fn idle_close_witness(&self, key: SessionKey) -> Option<IdleCloseWitness> {
        let handle = self
            .devices
            .get(&key.session_id)
            .filter(|handle| handle.key == key)?;
        handle.session.idle_close_witness()
    }

    #[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
    pub(crate) fn request_idle_close(
        &self,
        key: SessionKey,
        witness: IdleCloseWitness,
    ) -> IdleCloseOutcome {
        let Some(handle) = self
            .devices
            .get(&key.session_id)
            .filter(|handle| handle.key == key)
        else {
            return IdleCloseOutcome::Stale;
        };
        handle.session.close_if_idle(witness)
    }

    /// Request shutdown. Continue draining until Disconnected removes the handle.
    pub fn disconnect(&mut self, id: DeviceId) -> Result<(), Error> {
        let h = self.devices.get(&id).ok_or(Error::DeviceNotFound(id))?;
        h.session
            .close()
            .map_err(|e| Error::Operation(e.to_string()))
    }
    pub fn is_connected(&self, id: DeviceId) -> bool {
        self.devices.contains_key(&id)
    }
    pub fn send(&mut self, id: DeviceId, data: &[u8]) -> Result<(), Error> {
        let key = self.key(id).ok_or(Error::Disconnected(id))?;
        self.send_request(key, SendRequest::bytes(Arc::<[u8]>::from(data)))
            .map(drop)
    }

    pub fn drain(&mut self, id: DeviceId) -> Vec<DeviceEvent> {
        self.drain_limit(id, EVENT_BUDGET)
    }

    /// Capture the current bounded queue watermark. New events arriving while
    /// draining stay queued for the ordinary fair dispatcher.
    pub(crate) fn drain_ready_snapshot(&mut self, id: DeviceId) -> Vec<DeviceEvent> {
        let available = self
            .devices
            .get(&id)
            .map_or(0, |h| h.startup.len().saturating_add(h.events.len()));
        self.drain_limit(id, available)
    }

    /// Timer completion is latency-sensitive while GUI FIFO work is queued.
    /// Take only the currently admitted L0 waterline for this session, with
    /// a hard bound of one transport queue plus one normal startup budget.
    /// Never select an ACK out of order or ingest arrivals indefinitely.
    pub(crate) fn drain_timer_ready_snapshot(&mut self, id: DeviceId) -> Vec<DeviceEvent> {
        let available = self.devices.get(&id).map_or(0, |h| {
            let cap = h
                .events
                .capacity()
                .unwrap_or(EVENT_BUDGET)
                .saturating_add(EVENT_BUDGET);
            h.startup.len().saturating_add(h.events.len()).min(cap)
        });
        self.drain_limit(id, available)
    }

    /// Sparse round-robin progress during an extended GUI backlog. Select
    /// only a currently ready exact epoch, excluding pending timer sessions
    /// (they have their own waterline). One raw L0 event, never a whole batch.
    pub(crate) fn drain_deferred_ui_one(
        &mut self,
        after: Option<SessionKey>,
        pending_timers: &[SessionKey],
    ) -> Option<(SessionKey, Vec<DeviceEvent>)> {
        let ordinal = |key: SessionKey| (key.session_id, key.epoch);
        let mut keys: Vec<_> = self
            .devices
            .values()
            .filter_map(|h| {
                ((!h.startup.is_empty() || !h.events.is_empty())
                    && !pending_timers.contains(&h.key))
                .then_some(h.key)
            })
            .collect();
        keys.sort_unstable_by_key(|&key| ordinal(key));
        let key = after
            .and_then(|after| {
                keys.iter()
                    .copied()
                    .find(|&key| ordinal(key) > ordinal(after))
            })
            .or_else(|| keys.first().copied())?;
        Some((key, self.drain_limit(key.session_id, 1)))
    }

    fn drain_limit(&mut self, id: DeviceId, limit: usize) -> Vec<DeviceEvent> {
        let Some(handle) = self.devices.get_mut(&id) else {
            return vec![];
        };
        let mut out = Vec::new();
        for _ in 0..limit {
            let Some(event) = handle
                .startup
                .pop_front()
                .or_else(|| handle.events.try_recv().ok())
            else {
                break;
            };
            handle.sequence += 1;
            Self::translate(handle, handle.sequence, event, &mut out);
            if handle.closed {
                break;
            }
        }
        if handle.closed {
            self.devices.remove(&id);
        } else if !handle.events.is_empty() || !handle.startup.is_empty() {
            let _ = self.wake_tx.try_send(());
        }
        out
    }

    fn translate(
        handle: &mut DeviceHandle,
        sequence: u64,
        event: Event,
        out: &mut Vec<DeviceEvent>,
    ) {
        let topics = handle.session.capabilities().topics;
        if let Event::Data { packet, .. } = &event
            && !topics
            && packet.boundary != crate::Boundary::Datagram
            && !matches!(packet.route, crate::Route::RttUp(_))
        {
            let legacy = DataPacket {
                timestamp: packet.timestamp,
                direction: packet.direction,
                payload: packet.payload.to_vec(),
            };
            #[cfg(feature = "ble-native")]
            if let Some(path) = crate::ble::Path::from_route(&packet.route) {
                out.push(DeviceEvent::GattPacket(legacy, path));
                out.push(DeviceEvent::Transport(handle.key, sequence, event));
                return;
            }
            match packet.direction {
                Direction::Tx => out.push(DeviceEvent::Text {
                    line: String::from_utf8_lossy(&packet.payload).into_owned(),
                    direction: Direction::Tx,
                }),
                Direction::Rx => out.extend(handle.protocol.feed(&packet.payload).into_iter().map(
                    |line| DeviceEvent::Text {
                        line: line.text,
                        direction: Direction::Rx,
                    },
                )),
            }
            out.push(DeviceEvent::Packet(legacy));
        }
        out.push(DeviceEvent::Transport(handle.key, sequence, event.clone()));
        match event {
            Event::Error(e) => out.push(DeviceEvent::Error(Error::Operation(e.to_string()))),
            Event::Closed { reason } => {
                handle.closed = true;
                out.extend(
                    handle
                        .protocol
                        .flush()
                        .into_iter()
                        .map(|line| DeviceEvent::Text {
                            line: line.text,
                            direction: Direction::Rx,
                        }),
                );
                out.push(DeviceEvent::Disconnected { reason });
            }
            _ => {}
        }
    }

    pub(crate) fn close_with_tail(&mut self, id: DeviceId) -> Result<Vec<DeviceEvent>, Error> {
        let mut h = self.devices.remove(&id).ok_or(Error::DeviceNotFound(id))?;
        h.session
            .close()
            .map_err(|e| Error::Operation(e.to_string()))?;
        let mut out = Vec::new();
        while !h.closed {
            let event = match h.startup.pop_front() {
                Some(event) => event,
                None => h
                    .events
                    .recv()
                    .map_err(|e| Error::Operation(e.to_string()))?,
            };
            h.sequence += 1;
            let sequence = h.sequence;
            Self::translate(&mut h, sequence, event, &mut out);
        }
        Ok(out)
    }
    pub fn disconnect_all(&mut self) {
        for (_, h) in self.devices.drain() {
            let _ = h.session.close();
        }
    }
    pub fn connected_ids(&self) -> Vec<DeviceId> {
        let mut ids: Vec<_> = self.devices.keys().copied().collect();
        ids.sort_unstable();
        ids
    }
    #[cfg(any(test, feature = "test-fixtures"))]
    pub(crate) fn fixture_queued_l0_events(&self, key: SessionKey) -> Option<usize> {
        let h = self.devices.get(&key.session_id).filter(|h| h.key == key)?;
        Some(h.startup.len().saturating_add(h.events.len()))
    }

    pub(crate) fn live_session(&self, key: SessionKey) -> Option<LiveSession> {
        let h = self.devices.get(&key.session_id).filter(|h| h.key == key)?;
        let (rx_bytes, tx_bytes) = h.session.stats();
        Some(LiveSession {
            state: h.session.state(),
            capabilities: h.session.capabilities().clone(),
            rx_bytes,
            tx_bytes,
        })
    }

    pub fn stats(&self, id: DeviceId) -> Option<(u64, u64)> {
        self.devices.get(&id).map(|h| h.session.stats())
    }
}

pub(crate) fn transport_io(error: janus_transports::TransportError) -> io::Error {
    use janus_transports::TransportError as T;
    let kind = match &error {
        T::Io(kind, _) => *kind,
        T::InvalidConfiguration(_) => io::ErrorKind::InvalidInput,
        T::Diagnosed { incident, .. } => incident.io_kind.unwrap_or(io::ErrorKind::Other),
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, error)
}

/// Reports one failed pre-open handshake, retaining the typed transport
/// source and original kind. Already reported errors are forwarded intact.
pub(crate) fn report_transport_io(
    domain: janus_core::diagnostic::Domain,
    error: io::Error,
) -> io::Error {
    use janus_core::diagnostic::{self as d, Incident, Operation, Severity, reason_from_io};
    if d::incident_from_io(&error).is_some() {
        return error;
    }
    let incident = error
        .get_ref()
        .and_then(|e| e.downcast_ref::<janus_transports::TransportError>())
        .map(|e| e.diagnostic(domain, Operation::Open))
        .unwrap_or_else(|| {
            let reason = reason_from_io(error.kind());
            let severity = match reason {
                d::Reason::Invalid | d::Reason::PermissionDenied | d::Reason::Conflict => {
                    Severity::Warn
                }
                _ => Severity::Error,
            };
            Incident::new(domain, Operation::Open, reason, severity)
                .with_io(error.kind(), error.raw_os_error())
        });
    d::reported_io(incident, error)
}

impl DeviceHandle {
    pub(crate) fn discard_rtt_reconnect(self, active: Arc<std::sync::atomic::AtomicBool>) {
        let _ = self.session.close();
        // Keep the operation live until the actual driver release terminal
        // event; not merely until the asynchronously closing Session drops.
        let _ = std::thread::Builder::new()
            .name("janus-rtt-reconnect-discard".into())
            .spawn(move || {
                let mut startup = self.startup;
                while let Some(event) = startup.pop_front().or_else(|| self.events.recv().ok()) {
                    if matches!(event, Event::Closed { .. }) {
                        break;
                    }
                }
                drop(active);
            });
    }

    pub(crate) fn is_typed_sealed(&self) -> bool {
        self.session.is_typed_sealed()
    }

    pub(crate) fn seal_typed(&self, owner: &std::sync::Arc<()>) -> Result<(), Error> {
        self.session
            .seal_typed(owner)
            .map_err(|e| Error::Operation(e.to_string()))
    }

    #[cfg(all(windows, feature = "mcp-local-dev"))]
    pub(crate) fn is_open(&self) -> bool {
        self.session.state() == crate::TransportState::Open
    }

    pub(crate) fn open(mut session: Session) -> io::Result<Self> {
        let events = session.take_events().map_err(transport_io)?;
        session.open().map_err(transport_io)?;
        let mut startup = VecDeque::new();
        loop {
            let event = events.recv().map_err(io::Error::other)?;
            match event {
                Event::Error(e) => return Err(transport_io(e)),
                Event::Closed { reason } => return Err(io::Error::other(reason)),
                Event::Opened => {
                    startup.push_back(event);
                    break;
                }
                _ => startup.push_back(event),
            }
        }
        Ok(Self {
            key: SessionKey {
                session_id: 0,
                epoch: 0,
            },
            ble: session.capabilities().boundary
                == janus_transports::session::Boundary::Notification,
            session,
            events,
            startup,
            protocol: PlainTextProtocol::default(),
            sequence: 0,
            closed: false,
        })
    }
}

#[cfg(feature = "ble-native")]
mod ble {
    use super::*;
    use janus_transports::ble::{
        BleBackend, BleConfig, BleMonitorConfig, BleMonitorTransport, BleTransport, Path,
    };
    pub struct PreparedBle {
        handle: DeviceHandle,
        pub(crate) paths: Option<[Path; 2]>,
        pub(crate) standard_enabled: bool,
        pub(crate) peer: String,
        pub(crate) started: std::time::Instant,
    }
    impl PreparedBle {
        /// Hold a native opening reservation through the async driver shutdown.
        pub(crate) fn discard_with_guard(self, guard: Arc<()>) {
            use std::time::{Duration, Instant};
            let DeviceHandle {
                session, events, ..
            } = self.handle;
            let _ = session.close();
            drop(session);
            let drain = move || {
                // A finite fallback for a faulty driver. Physical occupancy
                // must still be checked by the next native opener.
                let until = Instant::now() + Duration::from_secs(30);
                while let Ok(event) = events.recv_deadline(until) {
                    if matches!(event, Event::Closed { .. }) {
                        break;
                    }
                }
                drop(guard);
            };
            // A failed helper spawn should not silently release the guard while
            // the driver is still closing. The fallback is bounded as above.
            let drain = Arc::new(std::sync::Mutex::new(Some(drain)));
            let worker = drain.clone();
            if std::thread::Builder::new()
                .name("janus-lua-ble-close".into())
                .spawn(move || {
                    if let Some(drain) = worker.lock().ok().and_then(|mut cb| cb.take()) {
                        drain();
                    }
                })
                .is_err()
                && let Some(drain) = drain.lock().ok().and_then(|mut cb| cb.take())
            {
                drain();
            }
        }

        pub(crate) fn open<B: BleBackend>(
            backend: B,
            cfg: BleConfig<B::Id>,
        ) -> Result<Self, Error> {
            Self::with_scope(backend, cfg, false)
        }
        pub(crate) fn open_monitor<B: BleBackend>(
            backend: B,
            cfg: BleMonitorConfig<B::Id>,
        ) -> Result<Self, Error> {
            Self::open_monitor_scoped(backend, cfg, false)
        }
        pub(crate) fn open_monitor_scoped<B: BleBackend>(
            backend: B,
            cfg: BleMonitorConfig<B::Id>,
            initial_read: bool,
        ) -> Result<Self, Error> {
            let started = std::time::Instant::now();
            let peer = backend.address(&cfg.id);
            let transport = BleMonitorTransport::new(backend, cfg);
            let handle = DeviceHandle::open(Session::from(if initial_read {
                transport.with_initial_read()
            } else {
                transport
            }))
            .map_err(|e| {
                Error::Operation(
                    report_transport_io(janus_core::diagnostic::Domain::Ble, e).to_string(),
                )
            })?;
            Ok(Self {
                handle,
                paths: None,
                standard_enabled: true,
                peer,
                started,
            })
        }

        pub(crate) fn with_scope<B: BleBackend>(
            backend: B,
            cfg: BleConfig<B::Id>,
            primary_only: bool,
        ) -> Result<Self, Error> {
            let started = std::time::Instant::now();
            let paths = [cfg.rx, cfg.tx];
            let peer = backend.address(&cfg.id);
            let transport = BleTransport::new(backend, cfg);
            let transport = if primary_only {
                transport
            } else {
                transport.with_standard_gatt(
                    janus_protocols::ble_gatt::CHARACTERISTICS
                        .iter()
                        .map(|c| Path {
                            service: janus_protocols::ble_gatt::uuid16(c.service),
                            characteristic: janus_protocols::ble_gatt::uuid16(c.characteristic),
                        })
                        .collect(),
                )
            };
            let handle = DeviceHandle::open(Session::from(if primary_only {
                transport.primary_only()
            } else {
                transport
            }))
            .map_err(|e| {
                Error::Operation(
                    report_transport_io(janus_core::diagnostic::Domain::Ble, e).to_string(),
                )
            })?;
            Ok(Self {
                handle,
                paths: Some(paths),
                standard_enabled: !primary_only,
                peer,
                started,
            })
        }
    }
    impl SessionManager {
        pub(crate) fn ble_session(&self, key: SessionKey) -> Option<&Session> {
            self.devices
                .get(&key.session_id)
                .filter(|h| {
                    h.key == key
                        && h.ble
                        && h.session.state() == janus_transports::session::State::Open
                })
                .map(|h| &h.session)
        }
        pub(crate) fn attach_ble(&mut self, id: DeviceId, ready: PreparedBle) -> Result<(), Error> {
            if self.devices.contains_key(&id) {
                return Err(Error::AlreadyConnected(id));
            }
            self.register_opened(
                SessionKey {
                    session_id: id,
                    epoch: 1,
                },
                ready.handle,
            );
            Ok(())
        }
    }
}
#[cfg(feature = "ble-native")]
pub use ble::PreparedBle;

#[cfg(test)]
mod tests {
    use super::*;
    use janus_transports::session::{Boundary, Packet, Route};
    use std::time::Instant;

    #[test]
    fn preopen_report_preserves_typed_kind_id_and_exact_domain() {
        use janus_core::diagnostic::{self as d, Domain, Reason};
        let source = transport_io(janus_transports::TransportError::Io(
            io::ErrorKind::PermissionDenied,
            "private endpoint".into(),
        ));
        let first = report_transport_io(Domain::RttBridge, source);
        let incident = d::incident_from_io(&first).unwrap();
        assert_eq!(first.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(incident.domain, Domain::RttBridge);
        assert_eq!(incident.reason, Reason::PermissionDenied);
        assert!(!incident.to_string().contains("private"));
        let again = report_transport_io(Domain::Tcp, first);
        assert_eq!(d::incident_from_io(&again), Some(incident));
        assert!(again.to_string().contains(&incident.id.to_string()));
    }

    #[test]
    fn data_events_keep_the_transport_sequence_and_legacy_decode() {
        let session = Session::from(SerialTransport::new(SerialConfig::default()));
        let key = SessionKey {
            session_id: 9,
            epoch: 4,
        };
        let mut handle = DeviceHandle {
            key,
            session,
            events: flume::bounded(1).1,
            protocol: PlainTextProtocol::default(),
            sequence: 0,
            startup: VecDeque::new(),
            closed: false,
            ble: false,
        };
        let packet = Packet {
            timestamp: Instant::now(),
            direction: Direction::Rx,
            route: Route::Default,
            boundary: Boundary::Stream,
            payload: Arc::from(&b"hello\n"[..]),
            retain: false,
            mqtt_qos: None,
        };
        let mut events = Vec::new();
        SessionManager::translate(
            &mut handle,
            1,
            Event::Data {
                packet,
                request_id: None,
            },
            &mut events,
        );
        assert!(
            matches!(&events[..], [DeviceEvent::Text { line, direction: Direction::Rx }, DeviceEvent::Packet(p), DeviceEvent::Transport(k, 1, Event::Data { .. })] if line == "hello" && p.payload == b"hello\n" && *k == key)
        );
    }

    #[test]
    fn auxiliary_rtt_routes_do_not_enter_legacy_protocol_feed() {
        let mut handle = DeviceHandle {
            key: SessionKey {
                session_id: 3,
                epoch: 1,
            },
            session: Session::from(SerialTransport::new(SerialConfig::default())),
            events: flume::bounded(1).1,
            protocol: PlainTextProtocol::default(),
            sequence: 0,
            startup: VecDeque::new(),
            closed: false,
            ble: false,
        };
        let packet = Packet {
            timestamp: Instant::now(),
            direction: Direction::Rx,
            route: Route::RttUp(3),
            boundary: Boundary::Stream,
            payload: Arc::from(&b"distinct\n"[..]),
            retain: false,
            mqtt_qos: None,
        };
        let mut events = Vec::new();
        SessionManager::translate(
            &mut handle,
            1,
            Event::Data {
                packet,
                request_id: None,
            },
            &mut events,
        );
        assert!(
            matches!(events.as_slice(), [DeviceEvent::Transport(_, 1, Event::Data { packet, .. })]
            if packet.route == Route::RttUp(3) && packet.payload.as_ref() == b"distinct\n")
        );
    }

    #[test]
    fn sparse_cursor_tracks_current_epochs_skips_pending_and_rotates_one_event() {
        let mut manager = SessionManager::default();
        let a = SessionKey {
            session_id: 1,
            epoch: 1,
        };
        let b = SessionKey {
            session_id: 2,
            epoch: 3,
        };
        let c = SessionKey {
            session_id: 3,
            epoch: 1,
        };
        let insert = |manager: &mut SessionManager, key, items: Vec<Event>| {
            let (tx, events) = flume::bounded(items.len());
            for item in items {
                tx.send(item).unwrap();
            }
            manager.register_opened(
                key,
                DeviceHandle {
                    key,
                    events,
                    session: Session::from(SerialTransport::new(SerialConfig::default())),
                    startup: VecDeque::new(),
                    protocol: PlainTextProtocol::default(),
                    sequence: 0,
                    closed: false,
                    ble: false,
                },
            );
        };
        let data = |value| Event::Data {
            packet: Packet {
                timestamp: Instant::now(),
                direction: Direction::Rx,
                route: Route::Default,
                boundary: Boundary::Stream,
                payload: Arc::from([value]),
                retain: false,
                mqtt_qos: None,
            },
            request_id: None,
        };
        insert(
            &mut manager,
            a,
            vec![
                data(1),
                Event::Closed {
                    reason: "old epoch".into(),
                },
            ],
        );
        insert(&mut manager, b, vec![data(2), data(3)]);
        insert(&mut manager, c, vec![data(4)]);
        let take = |manager: &mut SessionManager, after, pending: &[SessionKey], expected, seq| {
            let (key, events) = manager.drain_deferred_ui_one(after, pending).unwrap();
            assert_eq!(key, expected);
            let transport: Vec<_> = events
                .iter()
                .filter_map(|event| match event {
                    DeviceEvent::Transport(k, sequence, _) => Some((*k, *sequence)),
                    _ => None,
                })
                .collect();
            assert_eq!(transport, [(expected, seq)]);
            key
        };
        let cursor = take(&mut manager, None, &[c], a, 1);
        let cursor = take(&mut manager, Some(cursor), &[c], b, 1);
        let cursor = take(&mut manager, Some(cursor), &[c], a, 2);
        assert!(manager.key(a.session_id).is_none());
        let replacement = SessionKey { epoch: 2, ..a };
        insert(&mut manager, replacement, vec![data(5)]);
        let cursor = take(&mut manager, Some(cursor), &[c], replacement, 1);
        let cursor = take(&mut manager, Some(cursor), &[c], b, 2);
        assert!(manager.drain_deferred_ui_one(Some(cursor), &[c]).is_none());
        let _ = take(&mut manager, Some(cursor), &[], c, 1);
        assert!(manager.drain_deferred_ui_one(None, &[]).is_none());
    }

    #[test]
    fn closing_after_a_full_batch_flushes_tail_and_final_events_once() {
        let mut manager = SessionManager::default();
        let key = SessionKey {
            session_id: 7,
            epoch: 2,
        };
        let (tx, events) = flume::bounded(EVENT_BUDGET + 2);
        let session = Session::from(SerialTransport::new(SerialConfig::default()));
        manager.register_opened(
            key,
            DeviceHandle {
                key,
                session,
                events,
                startup: VecDeque::new(),
                protocol: PlainTextProtocol::default(),
                sequence: 0,
                closed: false,
                ble: false,
            },
        );
        for _ in 0..EVENT_BUDGET {
            tx.send(Event::Data {
                packet: Packet {
                    timestamp: Instant::now(),
                    direction: Direction::Rx,
                    route: Route::Default,
                    boundary: Boundary::Stream,
                    payload: Arc::from(&b"x"[..]),
                    retain: false,
                    mqtt_qos: None,
                },
                request_id: None,
            })
            .unwrap();
        }
        tx.send(Event::Error(janus_transports::TransportError::NotOpen))
            .unwrap();
        tx.send(Event::Closed {
            reason: "EOF".into(),
        })
        .unwrap();
        let wake = manager.wakeups();
        wake.try_recv().unwrap();
        assert!(
            manager
                .send_request(SessionKey { epoch: 1, ..key }, SendRequest::bytes(vec![1]))
                .is_err()
        );
        let first = manager.drain(7);
        assert_eq!(
            first
                .iter()
                .filter(|e| matches!(e, DeviceEvent::Packet(_)))
                .count(),
            EVENT_BUDGET
        );
        wake.try_recv().unwrap();
        let tail = manager.close_with_tail(7).unwrap();
        assert!(
            matches!(&tail[..],[DeviceEvent::Transport(_,33,Event::Error(_)),DeviceEvent::Error(_),
            DeviceEvent::Transport(_,34,Event::Closed {..}),DeviceEvent::Text{line,..},DeviceEvent::Disconnected{..}] if line == &"x".repeat(EVENT_BUDGET))
        );
        assert!(manager.drain(7).is_empty());
    }

    #[test]
    fn wakeups_channel_is_capacity_one_and_default_constructs_it() {
        let mut manager = SessionManager::default();
        let wakeups = manager.wakeups();
        assert!(wakeups.try_recv().is_err());
        assert!(manager.drain(44).is_empty());
    }
}
