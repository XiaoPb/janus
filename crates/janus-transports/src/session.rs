//! Shared command and ordered event contract for all live transports.
//! A session has one event consumer. Fan-out belongs to the service bus.
use crate::TransportError;
use flume::{Receiver, Sender};
use janus_core::Direction;
use parking_lot::Mutex;
use std::{
    collections::BTreeMap,
    sync::{Arc, Weak},
    thread,
    time::Instant,
};

pub type RequestId = u64;
type Result<T> = std::result::Result<T, TransportError>;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Route {
    Default,
    /// Native RTT auxiliary Up stream; never admissible as a send target.
    RttUp(u8),
    Gatt {
        service: u128,
        characteristic: u128,
    },
    Topic(String),
    /// Exact source or explicitly configured UDP destination (including IPv6 scope).
    UdpPeer(std::net::SocketAddr),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Boundary {
    Stream,
    Notification,
    Message,
    /// A complete UDP datagram, including a valid zero-length payload.
    Datagram,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Capabilities {
    pub boundary: Boundary,
    pub rx: Route,
    pub tx: Route,
    pub topics: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendRequest {
    pub route: Route,
    pub payload: Arc<[u8]>,
    /// MQTT 3.1.1, QoS 0 only.
    pub retain: bool,
}

impl SendRequest {
    pub fn bytes(payload: impl Into<Arc<[u8]>>) -> Self {
        Self {
            route: Route::Default,
            payload: payload.into(),
            retain: false,
        }
    }
    pub fn topic(topic: impl Into<String>, payload: impl Into<Arc<[u8]>>) -> Self {
        Self {
            route: Route::Topic(topic.into()),
            ..Self::bytes(payload)
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Packet {
    pub timestamp: Instant,
    pub direction: Direction,
    pub route: Route,
    pub boundary: Boundary,
    pub payload: Arc<[u8]>,
    pub retain: bool,
    /// Actual MQTT QoS; absent for byte transports and untyped sources.
    pub mqtt_qos: Option<crate::mqtt::MqttQos>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Opening,
    Opened,
    Data {
        packet: Packet,
        request_id: Option<RequestId>,
    },
    SendFailed {
        request_id: RequestId,
        error: TransportError,
    },
    /// Modem input levels for an explicit UART request, before its completion.
    SerialLinesRead {
        request_id: RequestId,
        status: crate::SerialLineStatus,
    },
    /// A UART output command accepted by the driver, before its completion.
    SerialLineSet {
        request_id: RequestId,
        control: crate::SerialLineControl,
    },
    /// Broker grant from a validated SUBACK, before its terminal completion.
    MqttSubscriptionGranted {
        request_id: RequestId,
        qos: crate::mqtt::MqttQos,
    },
    CommandCompleted {
        request_id: RequestId,
        result: Result<()>,
    },
    /// Local RTT reset receipt emitted only after the old driver has returned
    /// (and released its claim), immediately before its Closed event.
    RttResetFinished {
        request_id: RequestId,
        outcome: RttResetOutcome,
    },
    Error(TransportError),
    Closing,
    Closed {
        reason: String,
    },
}

#[derive(Clone, Debug)]
pub enum Control {
    Subscribe(String),
    /// MQTT filter with an explicit requested QoS. QoS 1/2 require Clean Session.
    MqttSubscribe(String, crate::mqtt::MqttQos),
    /// Advanced SUBSCRIBE options; never accepted on a 3.1.1 connection.
    Mqtt5Subscribe(String, crate::mqtt::Mqtt5SubscribeOptions),
    /// MQTT publication. QoS 1/2 complete on PUBACK/PUBCOMP, require Clean Session,
    /// and are never replayed automatically after disconnect.
    MqttPublish(SendRequest, crate::mqtt::MqttQos),
    Unsubscribe(String),
    ConfigureSerial(janus_core::ConnectParams),
    /// Change only framing, preserving the active flow mode (legacy Lua).
    ConfigureSerialFraming(janus_core::ConnectParams),
    SetSerialLine(crate::SerialLineControl),
    ReadSerialLines,
    /// Exact GATT path and mode. Success is normal TX completion; it is never
    /// proof of a device's application-level response.
    #[cfg(feature = "ble-native")]
    GattWrite(SendRequest, crate::ble::WriteMode),
}

#[derive(Debug)]
pub(crate) enum Command {
    Send(RequestId, SendRequest),
    Subscribe(
        RequestId,
        crate::mqtt::MqttTopicFilter,
        crate::mqtt::MqttQos,
    ),
    Mqtt5Subscribe(
        RequestId,
        crate::mqtt::MqttTopicFilter,
        crate::mqtt::Mqtt5SubscribeOptions,
    ),
    MqttPublish(RequestId, SendRequest, crate::mqtt::MqttQos),
    Unsubscribe(RequestId, crate::mqtt::MqttTopicFilter),
    ConfigureSerial(RequestId, janus_core::ConnectParams),
    ConfigureSerialFraming(RequestId, janus_core::ConnectParams),
    SetSerialLine(RequestId, crate::SerialLineControl),
    ReadSerialLines(RequestId),
    /// Never exposed through Control, MCP, Lua or generic send APIs.
    ResetRtt(RequestId, RttResetMethod, Instant),
    #[cfg(feature = "ble-native")]
    GattWrite(RequestId, SendRequest, crate::ble::WriteMode),
    #[cfg(feature = "ble-native")]
    BleMonitorRead(RequestId, crate::ble::Path),
    Close,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    #[default]
    Closed,
    Opening,
    Open,
    Closing,
}

#[derive(Default)]
struct Progress {
    state: State,
    open_cycle: u64,
    mqtt_recovering: bool,
    next: RequestId,
    pending: BTreeMap<RequestId, Operation>,
    // A failed write might have transmitted a partial request. Track actual
    // write admission, not only successful byte totals, per open cycle.
    write_admitted: bool,
    typed_owner: Option<Weak<()>>,
    rtt_reset_config: Option<(crate::rtt::Config, bool)>,
    rtt_reset: Option<RttResetPending>,
    rx: u64,
    tx: u64,
}

/// Explicit local operator choice. HardwarePin sends one probe hardware-reset
/// request; the board wiring and actual reboot cannot be inferred from its ACK.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RttResetMethod {
    System,
    HardwarePin,
}

/// An SDK-confirmed reset is not evidence that target firmware has booted or
/// that the previous RTT metadata is valid. A fresh connection must verify it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RttResetOutcome {
    NotIssued,
    /// The hardware-reset preparation failed before the reset API was invoked.
    /// The causal error belongs to this receipt, not a second generic error.
    NotIssuedWithError(TransportError),
    Confirmed,
    Unknown(TransportError),
}

struct RttResetPending {
    id: RequestId,
    method: RttResetMethod,
    issued: bool,
    outcome: Option<RttResetOutcome>,
}

#[derive(Clone, Copy)]
enum Operation {
    Write,
    Control,
}

#[derive(Clone)]
pub(crate) struct Output {
    events: Sender<Event>,
    wake: Arc<Mutex<Option<Sender<()>>>>,
    progress: Arc<Mutex<Progress>>,
    boundary: Boundary,
}

impl Output {
    // Never block on the bounded event queue while holding the admission lock.
    fn emit(&self, event: Event) {
        if self.events.send(event).is_ok()
            && let Some(wake) = self.wake.lock().as_ref()
        {
            let _ = wake.try_send(());
        }
    }

    pub(crate) fn suspend_mqtt_admission(&self, suspended: bool) {
        self.progress.lock().mqtt_recovering = suspended;
    }
    pub(crate) fn is_closing(&self) -> bool {
        self.progress.lock().state == State::Closing
    }

    pub(crate) fn opened(&self) {
        let mut p = self.progress.lock();
        if p.state == State::Opening {
            p.state = State::Open;
        }
        drop(p);
        self.emit(Event::Opened);
    }

    /// Capability comes from the *actual* successful probe-rs attachment, not
    /// the requested backend (which may have fallen back). Native/Bridge never
    /// call this, and anonymous probes cannot supply a stable reconnect target.
    pub(crate) fn opened_rtt_reset_capable(&self, config: crate::rtt::Config, hardware_pin: bool) {
        let mut p = self.progress.lock();
        if p.state == State::Opening {
            p.rtt_reset_config = Some((config, hardware_pin));
            p.state = State::Open;
        }
        drop(p);
        self.emit(Event::Opened);
    }

    fn reset_can_issue(
        p: &Progress,
        id: RequestId,
        method: RttResetMethod,
        deadline: Instant,
    ) -> bool {
        p.state == State::Open
            && Instant::now() < deadline
            && p.pending.is_empty()
            && p.rtt_reset
                .as_ref()
                .is_some_and(|r| r.id == id && r.method == method && !r.issued)
    }

    /// Advisory precheck before expensive preparation. The issue gate is
    /// independently checked under the same admission lock after preparation.
    pub(crate) fn rtt_reset_can_issue(
        &self,
        id: RequestId,
        method: RttResetMethod,
        deadline: Instant,
    ) -> bool {
        Self::reset_can_issue(&self.progress.lock(), id, method, deadline)
    }

    pub(crate) fn begin_rtt_reset(
        &self,
        id: RequestId,
        method: RttResetMethod,
        deadline: Instant,
    ) -> bool {
        let mut p = self.progress.lock();
        if !Self::reset_can_issue(&p, id, method, deadline) {
            return false;
        }
        p.rtt_reset.as_mut().expect("checked exact reset").issued = true;
        true
    }

    pub(crate) fn fail_rtt_reset_before_issue(
        &self,
        id: RequestId,
        method: RttResetMethod,
        error: TransportError,
    ) {
        let mut p = self.progress.lock();
        if let Some(reset) = p
            .rtt_reset
            .as_mut()
            .filter(|r| r.id == id && r.method == method && !r.issued && r.outcome.is_none())
        {
            reset.outcome = Some(RttResetOutcome::NotIssuedWithError(error.diagnosed(
                janus_core::diagnostic::Domain::Rtt,
                janus_core::diagnostic::Operation::Reset,
            )));
        }
    }

    /// Store, rather than emit, the SDK result: the receipt is published by
    /// finish only after the driver has dropped its old core/probe and Claim.
    pub(crate) fn finish_rtt_reset_call(&self, id: RequestId, result: Result<()>) {
        let mut p = self.progress.lock();
        if let Some(reset) = p
            .rtt_reset
            .as_mut()
            .filter(|r| r.id == id && r.issued && r.outcome.is_none())
        {
            reset.outcome = Some(match result {
                Ok(()) => RttResetOutcome::Confirmed,
                Err(error) => RttResetOutcome::Unknown(error.diagnosed(
                    janus_core::diagnostic::Domain::Rtt,
                    janus_core::diagnostic::Operation::Reset,
                )),
            });
        }
    }

    pub(crate) fn rx(&self, route: Route, payload: Vec<u8>, retain: bool) {
        self.received(route, payload, retain, None);
    }

    pub(crate) fn mqtt_received(
        &self,
        topic: String,
        payload: Vec<u8>,
        retain: bool,
        qos: crate::mqtt::MqttQos,
    ) {
        self.received(Route::Topic(topic), payload, retain, Some(qos));
    }
    fn received(
        &self,
        route: Route,
        payload: Vec<u8>,
        retain: bool,
        mqtt_qos: Option<crate::mqtt::MqttQos>,
    ) {
        self.progress.lock().rx += payload.len() as u64;
        self.emit(Event::Data {
            packet: Packet {
                timestamp: Instant::now(),
                direction: Direction::Rx,
                route,
                boundary: self.boundary,
                payload: payload.into(),
                retain,
                mqtt_qos,
            },
            request_id: None,
        });
    }

    pub(crate) fn sent(&self, id: RequestId, request: SendRequest, result: Result<()>) {
        self.sent_with_qos(id, request, result, None);
    }
    pub(crate) fn mqtt_sent(
        &self,
        id: RequestId,
        request: SendRequest,
        qos: crate::mqtt::MqttQos,
        result: Result<()>,
    ) {
        self.sent_with_qos(id, request, result, Some(qos));
    }
    fn sent_with_qos(
        &self,
        id: RequestId,
        request: SendRequest,
        result: Result<()>,
        mqtt_qos: Option<crate::mqtt::MqttQos>,
    ) {
        let mut p = self.progress.lock();
        if p.pending.remove(&id).is_none() {
            return;
        }
        let event = match result {
            Ok(()) => {
                p.tx += request.payload.len() as u64;
                Event::Data {
                    packet: Packet {
                        timestamp: Instant::now(),
                        direction: Direction::Tx,
                        route: request.route,
                        boundary: self.boundary,
                        payload: request.payload,
                        retain: request.retain,
                        mqtt_qos,
                    },
                    request_id: Some(id),
                }
            }
            Err(error) => Event::SendFailed {
                request_id: id,
                error,
            },
        };
        drop(p);
        self.emit(event);
    }

    pub(crate) fn completed(&self, id: RequestId, result: Result<()>) {
        if self.progress.lock().pending.remove(&id).is_some() {
            self.emit(Event::CommandCompleted {
                request_id: id,
                result,
            });
        }
    }

    pub(crate) fn serial_line_set(
        &self,
        id: RequestId,
        control: crate::SerialLineControl,
        result: Result<()>,
    ) {
        if result.is_err() {
            return self.completed(id, result);
        }
        if self.progress.lock().pending.remove(&id).is_some() {
            self.emit(Event::SerialLineSet {
                request_id: id,
                control,
            });
            self.emit(Event::CommandCompleted {
                request_id: id,
                result,
            });
        }
    }

    pub(crate) fn serial_lines_read(&self, id: RequestId, result: Result<crate::SerialLineStatus>) {
        let status = match result {
            Ok(status) => status,
            Err(error) => return self.completed(id, Err(error)),
        };
        if self.progress.lock().pending.remove(&id).is_some() {
            self.emit(Event::SerialLinesRead {
                request_id: id,
                status,
            });
            self.emit(Event::CommandCompleted {
                request_id: id,
                result: Ok(()),
            });
        }
    }

    pub(crate) fn mqtt_subscription_granted(&self, id: RequestId, qos: crate::mqtt::MqttQos) {
        if self.progress.lock().pending.remove(&id).is_some() {
            // Both events are delivered on the same ordered Session stream.
            self.emit(Event::MqttSubscriptionGranted {
                request_id: id,
                qos,
            });
            self.emit(Event::CommandCompleted {
                request_id: id,
                result: Ok(()),
            });
        }
    }
    fn finish(&self, result: Result<()>) {
        let (pending, recovering, reset) = {
            let mut p = self.progress.lock();
            p.state = State::Closing;
            p.rtt_reset_config = None;
            (
                std::mem::take(&mut p.pending),
                p.mqtt_recovering,
                p.rtt_reset.take(),
            )
        };
        self.emit(Event::Closing);
        for (request_id, op) in pending {
            use janus_core::diagnostic::{
                Domain, Incident, Operation as DiagnosticOp, Reason, Severity,
            };
            let error = if recovering {
                TransportError::Operation(
                    "MQTT operation outcome unknown after recovery ended".into(),
                )
            } else {
                TransportError::Diagnosed {
                    incident: Incident::new(
                        Domain::Other,
                        DiagnosticOp::Unknown,
                        Reason::Cancelled,
                        Severity::Warn,
                    ),
                    message: "operation failed: cancelled on close".into(),
                }
            };
            self.emit(match op {
                Operation::Write => Event::SendFailed { request_id, error },
                Operation::Control => Event::CommandCompleted {
                    request_id,
                    result: Err(error),
                },
            });
        }
        // A panic or early worker exit after issuance is always unknown. An
        // SDK confirmation is downgraded if subsequent driver cleanup failed.
        let result = if let Some(reset) = reset {
            let outcome = if !reset.issued {
                match reset.outcome {
                    Some(RttResetOutcome::NotIssuedWithError(error)) => {
                        RttResetOutcome::NotIssuedWithError(error)
                    }
                    _ => RttResetOutcome::NotIssued,
                }
            } else {
                match (reset.outcome, result.as_ref()) {
                    (Some(RttResetOutcome::Unknown(error)), _) => RttResetOutcome::Unknown(error),
                    (Some(RttResetOutcome::Confirmed), Ok(())) => RttResetOutcome::Confirmed,
                    (_, Err(error)) => RttResetOutcome::Unknown(error.clone().diagnosed(
                        janus_core::diagnostic::Domain::Rtt,
                        janus_core::diagnostic::Operation::Reset,
                    )),
                    _ => RttResetOutcome::Unknown(
                        TransportError::Operation("RTT reset outcome unknown".into()).diagnosed(
                            janus_core::diagnostic::Domain::Rtt,
                            janus_core::diagnostic::Operation::Reset,
                        ),
                    ),
                }
            };
            let carried = reset.issued || matches!(outcome, RttResetOutcome::NotIssuedWithError(_));
            self.emit(Event::RttResetFinished {
                request_id: reset.id,
                outcome,
            });
            // The receipt owns its causal preparation or issued failure. Keep
            // unrelated pre-issue transport IO failures as normal lifecycle errors.
            if carried { Ok(()) } else { result }
        } else {
            result
        };
        let reason = match result {
            Ok(()) => "closed".to_owned(),
            Err(e) => {
                let reason = e.to_string();
                self.emit(Event::Error(e));
                reason
            }
        };
        {
            let mut p = self.progress.lock();
            p.state = State::Closed;
            p.mqtt_recovering = false;
        }
        self.emit(Event::Closed { reason });
    }
}

type Driver = Box<dyn FnMut(Receiver<Command>, Output) -> Result<()> + Send>;

/// Shared nonblocking handle. Calling open after Closed starts a fresh cycle.
/// Each cycle owns the driver until its final event has been queued.
pub struct Session {
    #[cfg(feature = "ble-native")]
    pub(crate) gatt: Option<crate::ble::SharedCatalog>,
    capabilities: Capabilities,
    #[cfg(feature = "ble-native")]
    pub(crate) ble_monitor_read: Option<Vec<crate::ble::Path>>,
    mqtt5: bool,
    serial_lines: bool,
    driver: Arc<Mutex<Driver>>,
    output: Output,
    events: Option<Receiver<Event>>,
    commands: Option<Sender<Command>>,
}

const LIMIT: usize = 32;

/// Session-local, non-cloneable observation of one open cycle.
pub struct IdleCloseWitness {
    owner: Weak<Mutex<Progress>>,
    cycle: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use]
pub enum IdleCloseOutcome {
    /// Close was queued; the worker has not confirmed shutdown.
    Requested,
    Busy,
    Stale,
    Unavailable,
}

/// Non-cloneable exact local session/cycle authorization witness. The caller
/// still owns human confirmation and its deadline; this only seals admission.
pub struct RttResetWitness {
    owner: Weak<Mutex<Progress>>,
    cycle: u64,
    reconnect: crate::rtt::Config,
    method: RttResetMethod,
}

impl RttResetWitness {
    pub fn method(&self) -> RttResetMethod {
        self.method
    }

    pub fn reconnect_config(&self) -> &crate::rtt::Config {
        &self.reconnect
    }
}

impl Session {
    /// False for explicitly receive-only BLE monitoring sessions.
    pub fn can_send(&self) -> bool {
        #[cfg(feature = "ble-native")]
        if self.is_ble_monitor() {
            return false;
        }
        true
    }
    #[cfg(feature = "ble-native")]
    pub fn is_ble_monitor(&self) -> bool {
        self.ble_monitor_read.is_some()
    }
    #[cfg(feature = "ble-native")]
    pub fn ble_monitor_readable_paths(&self) -> Vec<crate::ble::Path> {
        if self.is_ble_monitor() {
            self.standard_gatt_readable_paths()
        } else {
            Vec::new()
        }
    }
    #[cfg(feature = "ble-native")]
    pub fn standard_gatt_enabled(&self) -> bool {
        self.is_ble_monitor()
            || self
                .gatt
                .as_ref()
                .is_some_and(|c| c.lock().standard_enabled)
    }
    /// Standard GATT readable paths discovered on the actual open link.
    #[cfg(feature = "ble-native")]
    pub fn standard_gatt_readable_paths(&self) -> Vec<crate::ble::Path> {
        self.gatt
            .as_ref()
            .map(|c| c.lock().standard_readable.clone())
            .unwrap_or_default()
    }
    /// Explicit monitor read. A successful read emits exactly one routed RX
    /// packet and one command completion, never a private Lua read.
    #[cfg(feature = "ble-native")]
    pub fn read_ble_monitor(&self, path: crate::ble::Path) -> Result<RequestId> {
        if !self.standard_gatt_readable_paths().contains(&path) {
            return Err(TransportError::Unsupported);
        }
        self.submit(Operation::Control, |id| Command::BleMonitorRead(id, path))
    }
    pub fn rtt_reset_capable(&self) -> bool {
        self.rtt_reset_capable_for(RttResetMethod::System)
    }

    pub fn rtt_reset_capable_for(&self, method: RttResetMethod) -> bool {
        let p = self.output.progress.lock();
        p.state == State::Open
            && p.rtt_reset_config
                .as_ref()
                .is_some_and(|(_, hardware)| method == RttResetMethod::System || *hardware)
            && p.rtt_reset.is_none()
            && p.typed_owner.is_none()
    }

    pub fn rtt_reset_witness(&self) -> Option<RttResetWitness> {
        self.rtt_reset_witness_for(RttResetMethod::System)
    }

    pub fn rtt_reset_witness_for(&self, method: RttResetMethod) -> Option<RttResetWitness> {
        let p = self.output.progress.lock();
        if p.state != State::Open
            || p.open_cycle == u64::MAX
            || p.rtt_reset.is_some()
            || p.typed_owner.is_some()
        {
            return None;
        }
        let (config, hardware) = p.rtt_reset_config.as_ref()?;
        if method == RttResetMethod::HardwarePin && !*hardware {
            return None;
        }
        Some(RttResetWitness {
            owner: Arc::downgrade(&self.output.progress),
            cycle: p.open_cycle,
            reconnect: config.clone(),
            method,
        })
    }

    pub fn reset_rtt_if_idle(
        &self,
        witness: RttResetWitness,
        deadline: Instant,
    ) -> Result<RequestId> {
        let progress = &self.output.progress;
        if !Weak::ptr_eq(&witness.owner, &Arc::downgrade(progress)) {
            return Err(TransportError::NotOpen);
        }
        let mut p = progress.lock();
        if p.state != State::Open || p.open_cycle == u64::MAX || p.open_cycle != witness.cycle {
            return Err(TransportError::NotOpen);
        }
        if !p
            .rtt_reset_config
            .as_ref()
            .is_some_and(|(_, hardware)| witness.method == RttResetMethod::System || *hardware)
            || p.typed_owner.is_some()
            || p.rtt_reset.is_some()
        {
            return Err(TransportError::Unsupported);
        }
        if !p.pending.is_empty() || p.mqtt_recovering {
            return Err(TransportError::Operation(
                "RTT reset requires an idle command queue".into(),
            ));
        }
        let id = p.next.checked_add(1).ok_or(TransportError::QueueFull)?;
        if Instant::now() >= deadline {
            return Err(TransportError::Operation(
                "RTT reset confirmation expired".into(),
            ));
        }
        self.commands
            .as_ref()
            .ok_or(TransportError::NotOpen)?
            .try_send(Command::ResetRtt(id, witness.method, deadline))
            .map_err(|e| {
                if matches!(e, flume::TrySendError::Full(_)) {
                    TransportError::QueueFull
                } else {
                    TransportError::NotOpen
                }
            })?;
        // All ordinary admissions share this lock. The driver also acquires it
        // before issuance; it cannot observe the command without this seal.
        p.next = id;
        p.rtt_reset = Some(RttResetPending {
            id,
            method: witness.method,
            issued: false,
            outcome: None,
        });
        Ok(id)
    }
    /// A protocol owner may inspect the exact open session before claiming it.
    /// This is not a reservation or send authorization. AppService serializes
    /// admission; a pristine claim rejects even earlier failed writes.
    pub fn protocol_admission_idle(&self, pristine: bool) -> bool {
        let p = self.output.progress.lock();
        p.state == State::Open
            && !p.mqtt_recovering
            && p.rtt_reset.is_none()
            && p.pending.is_empty()
            && (!pristine || !p.write_admitted)
    }

    /// Capture the exact open cycle for an operator's later idle-close action.
    /// Does not reserve the transport or change what the ordinary UI can do.
    pub fn idle_close_witness(&self) -> Option<IdleCloseWitness> {
        let p = self.output.progress.lock();
        (p.state == State::Open && p.open_cycle != u64::MAX).then(|| IdleCloseWitness {
            owner: Arc::downgrade(&self.output.progress),
            cycle: p.open_cycle,
        })
    }

    /// Enqueue close only if this exact cycle remains open and has no pending
    /// send/control. Uses the same admission lock as both operations; does not
    /// wait for the device, change normal close, or cancel any queued work.
    pub fn close_if_idle(&self, witness: IdleCloseWitness) -> IdleCloseOutcome {
        use IdleCloseOutcome::*;
        let progress = &self.output.progress;
        if !Weak::ptr_eq(&witness.owner, &Arc::downgrade(progress)) {
            return Stale;
        }
        let mut p = progress.lock();
        if p.state != State::Open || p.open_cycle == u64::MAX || p.open_cycle != witness.cycle {
            return Stale;
        }
        if p.mqtt_recovering || p.rtt_reset.is_some() || !p.pending.is_empty() {
            return Busy;
        }
        if !self
            .commands
            .as_ref()
            .is_some_and(|queue| queue.try_send(Command::Close).is_ok())
        {
            return Unavailable;
        }
        p.state = State::Closing;
        Requested
    }

    #[cfg(feature = "ble-native")]
    pub fn ble_channels(&self) -> Vec<crate::ble::Channel> {
        self.gatt
            .as_ref()
            .map(|v| v.lock().channels.clone())
            .unwrap_or_default()
    }
    #[cfg(feature = "ble-native")]
    pub fn ble_unavailable_notifications(&self) -> Vec<crate::ble::Path> {
        self.gatt
            .as_ref()
            .map(|v| v.lock().unavailable.clone())
            .unwrap_or_default()
    }
    fn addressed_write(&self, route: &Route) -> bool {
        #[cfg(feature = "ble-native")]
        if let (Some(gatt), Some(path)) = (&self.gatt, crate::ble::Path::from_route(route)) {
            return gatt
                .lock()
                .channels
                .iter()
                .any(|c| c.path == path && (c.write || c.write_without_response));
        }
        let _ = route;
        false
    }

    pub(crate) fn with_serial_lines(mut self) -> Self {
        self.serial_lines = true;
        self
    }

    pub(crate) fn with_mqtt5(mut self, enabled: bool) -> Self {
        self.mqtt5 = enabled;
        self
    }

    pub(crate) fn new(
        capabilities: Capabilities,
        driver: impl FnMut(Receiver<Command>, Output) -> Result<()> + Send + 'static,
    ) -> Self {
        let (events, rx) = flume::bounded(128);
        Self {
            output: Output {
                events,
                wake: Default::default(),
                progress: Default::default(),
                boundary: capabilities.boundary,
            },
            #[cfg(feature = "ble-native")]
            gatt: None,
            capabilities,
            #[cfg(feature = "ble-native")]
            ble_monitor_read: None,
            mqtt5: false,
            serial_lines: false,
            driver: Arc::new(Mutex::new(Box::new(driver))),
            events: Some(rx),
            commands: None,
        }
    }

    /// Irreversible for this prepared session: generic writes and controls
    /// are denied even if the owner later drops its capability.
    pub fn seal_typed(&self, owner: &Arc<()>) -> Result<()> {
        let mut p = self.output.progress.lock();
        if p.state != State::Open
            || p.write_admitted
            || p.rtt_reset.is_some()
            || !p.pending.is_empty()
            || p.typed_owner.is_some()
        {
            return Err(TransportError::Unsupported);
        }
        p.typed_owner = Some(Arc::downgrade(owner));
        Ok(())
    }

    /// True only for the irreversible typed-session seal.
    pub fn is_typed_sealed(&self) -> bool {
        self.output.progress.lock().typed_owner.is_some()
    }

    /// Typed owner admission. Only the immutable default stream or configured
    /// UDP peer is permitted, and the active lease is rechecked under the
    /// same progress lock immediately before admission to the driver FIFO.
    pub fn send_typed(
        &self,
        owner: &Arc<()>,
        request: SendRequest,
        active: impl FnOnce() -> bool,
    ) -> Result<RequestId> {
        self.send_typed_before(owner, request, None, active)
    }

    pub fn send_typed_before(
        &self,
        owner: &Arc<()>,
        mut request: SendRequest,
        deadline: Option<Instant>,
        active: impl FnOnce() -> bool,
    ) -> Result<RequestId> {
        let caps = &self.capabilities;
        if request.retain || caps.topics {
            return Err(TransportError::Unsupported);
        }
        match caps.boundary {
            Boundary::Stream
                if caps.tx == Route::Default
                    && caps.rx == Route::Default
                    && request.route == Route::Default => {}
            Boundary::Datagram => {
                let Route::UdpPeer(peer) = &caps.tx else {
                    return Err(TransportError::Unsupported);
                };
                if request.route != Route::Default && request.route != Route::UdpPeer(*peer) {
                    return Err(TransportError::Unsupported);
                }
                if request.payload.len() > crate::udp::MAX_UDP_PAYLOAD {
                    return Err(TransportError::Unsupported);
                }
                request.route = Route::UdpPeer(*peer);
            }
            _ => return Err(TransportError::Unsupported),
        }
        self.submit_guarded(Operation::Write, deadline, Some(owner), active, |id| {
            Command::Send(id, request)
        })
    }

    /// Admit an already-validated exact default byte-stream request only
    /// before its monotonic operator deadline; never marks a failed admission
    /// as an admitted write. Other routes keep their existing send API.
    pub fn send_default_stream_before(
        &self,
        request: SendRequest,
        deadline: Instant,
    ) -> Result<RequestId> {
        let caps = &self.capabilities;
        if caps.boundary != Boundary::Stream
            || caps.rx != Route::Default
            || caps.tx != Route::Default
            || caps.topics
            || request.route != Route::Default
            || request.retain
        {
            return Err(TransportError::Unsupported);
        }
        self.submit_before(Operation::Write, Some(deadline), |id| {
            Command::Send(id, request)
        })
    }

    fn submit(&self, op: Operation, make: impl FnOnce(RequestId) -> Command) -> Result<RequestId> {
        self.submit_before(op, None, make)
    }
    fn submit_before(
        &self,
        op: Operation,
        deadline: Option<Instant>,
        make: impl FnOnce(RequestId) -> Command,
    ) -> Result<RequestId> {
        self.submit_guarded(op, deadline, None, || true, make)
    }
    fn submit_guarded(
        &self,
        op: Operation,
        deadline: Option<Instant>,
        owner: Option<&Arc<()>>,
        active: impl FnOnce() -> bool,
        make: impl FnOnce(RequestId) -> Command,
    ) -> Result<RequestId> {
        if matches!(op, Operation::Write) && !self.can_send() {
            return Err(TransportError::Unsupported);
        }
        let mut p = self.output.progress.lock();
        if p.state != State::Open || p.mqtt_recovering || p.rtt_reset.is_some() {
            return Err(TransportError::NotOpen);
        }
        match (&p.typed_owner, owner) {
            (None, None) => {}
            (Some(stored), Some(owner)) if stored.ptr_eq(&Arc::downgrade(owner)) => {}
            _ => return Err(TransportError::Unsupported),
        }
        if p.pending.len() >= LIMIT {
            return Err(TransportError::QueueFull);
        }
        p.next += 1;
        let id = p.next;
        let command = make(id);
        if !active() || deadline.is_some_and(|at| Instant::now() >= at) {
            return Err(TransportError::Operation(
                "send admission deadline expired".into(),
            ));
        }
        self.commands
            .as_ref()
            .ok_or(TransportError::NotOpen)?
            .try_send(command)
            .map_err(|e| {
                if matches!(e, flume::TrySendError::Full(_)) {
                    TransportError::QueueFull
                } else {
                    TransportError::NotOpen
                }
            })?;
        p.pending.insert(id, op);
        if matches!(op, Operation::Write) {
            p.write_admitted = true;
        }
        Ok(id)
    }
}

/// Object-safe contract for every live connection. Sending accepts work into
/// a bounded queue. Only Data(Tx) confirms a successful local write.
pub trait Transport: Send {
    fn capabilities(&self) -> &Capabilities;
    fn state(&self) -> State;
    fn stats(&self) -> (u64, u64);
    fn notify_on_event(&self, wake: Sender<()>);
    fn take_events(&mut self) -> Result<Receiver<Event>>;
    fn open(&mut self) -> Result<()>;
    fn send(&self, request: SendRequest) -> Result<RequestId>;
    fn execute(&self, command: Control) -> Result<RequestId>;
    fn close(&self) -> Result<()>;
}

impl Transport for Session {
    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }
    fn state(&self) -> State {
        self.output.progress.lock().state
    }
    fn stats(&self) -> (u64, u64) {
        let p = self.output.progress.lock();
        (p.rx, p.tx)
    }
    /// Coalesce readiness for several sessions into one capacity-one signal.
    /// The event queue remains the source of truth.
    fn notify_on_event(&self, wake: Sender<()>) {
        *self.output.wake.lock() = Some(wake.clone());
        let _ = wake.try_send(());
    }

    fn take_events(&mut self) -> Result<Receiver<Event>> {
        self.events
            .take()
            .ok_or_else(|| TransportError::Operation("event receiver already taken".into()))
    }

    fn open(&mut self) -> Result<()> {
        let mut p = self.output.progress.lock();
        if p.state != State::Closed {
            return Err(TransportError::AlreadyOpen);
        }
        if self.output.events.is_disconnected() {
            return Err(TransportError::NotOpen);
        }
        let (tx, rx) = flume::bounded(LIMIT + 1);
        let driver = self.driver.clone();
        let out = self.output.clone();
        thread::Builder::new()
            .name("janus-session".into())
            .spawn(move || {
                let mut run = driver.lock();
                out.emit(Event::Opening);
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(rx, out.clone())))
                        .unwrap_or_else(|_| {
                            Err(TransportError::Operation(
                                "transport worker panicked".into(),
                            ))
                        });
                out.finish(result);
            })
            .map_err(|e| TransportError::OpenFailed(e.to_string()))?;
        p.state = State::Opening;
        // Exhausted identity never becomes eligible again, without changing
        // the semantics of the application's ordinary open/close actions.
        p.open_cycle = p.open_cycle.saturating_add(1);
        p.rx = 0;
        p.tx = 0;
        p.write_admitted = false;
        p.rtt_reset_config = None;
        p.rtt_reset = None;
        self.commands = Some(tx);
        Ok(())
    }

    fn send(&self, mut request: SendRequest) -> Result<RequestId> {
        let caps = &self.capabilities;
        if caps.boundary == Boundary::Datagram {
            // Default is only an alias for the immutable configured peer.
            // A listener without a TX peer cannot send; a received source
            // never authorizes a destination.
            let Route::UdpPeer(peer) = &caps.tx else {
                return Err(TransportError::Unsupported);
            };
            if request.route == Route::Default {
                request.route = Route::UdpPeer(*peer);
            }
            if request.route != Route::UdpPeer(*peer) || request.retain {
                return Err(TransportError::Unsupported);
            }
            if request.payload.len() > crate::udp::MAX_UDP_PAYLOAD {
                return Err(TransportError::InvalidConfiguration(
                    "UDP payload exceeds 65507 bytes".into(),
                ));
            }
        } else if caps.topics {
            if !matches!(&request.route, Route::Topic(t) if crate::mqtt::valid_topic(t) && request.payload.len() <= crate::mqtt::LIMIT - 2 - t.len())
            {
                return Err(TransportError::InvalidConfiguration(
                    "expected an exact MQTT topic and a packet within 1 MiB".into(),
                ));
            }
        } else {
            if request.route == Route::Default {
                request.route = caps.tx.clone();
            }
            if request.retain || (request.route != caps.tx && !self.addressed_write(&request.route))
            {
                return Err(TransportError::Unsupported);
            }
        }
        self.submit(Operation::Write, |id| Command::Send(id, request))
    }

    fn execute(&self, command: Control) -> Result<RequestId> {
        match command {
            #[cfg(feature = "ble-native")]
            Control::GattWrite(request, mode) => {
                let path = crate::ble::Path::from_route(&request.route)
                    .filter(|_| {
                        !request.retain && self.capabilities.boundary == Boundary::Notification
                    })
                    .ok_or(TransportError::Unsupported)?;
                if !self.gatt.as_ref().is_some_and(|catalog| {
                    catalog
                        .lock()
                        .channels
                        .iter()
                        .any(|channel| channel.path == path && mode.supports(channel))
                }) {
                    return Err(TransportError::Unsupported);
                }
                self.submit(Operation::Write, |id| Command::GattWrite(id, request, mode))
            }
            Control::ConfigureSerial(params) if self.capabilities.boundary == Boundary::Stream => {
                self.submit(Operation::Control, |id| {
                    Command::ConfigureSerial(id, params)
                })
            }
            Control::ConfigureSerialFraming(params) if self.serial_lines => self
                .submit(Operation::Control, |id| {
                    Command::ConfigureSerialFraming(id, params)
                }),
            Control::SetSerialLine(control) if self.serial_lines => {
                self.submit(Operation::Control, |id| Command::SetSerialLine(id, control))
            }
            Control::ReadSerialLines if self.serial_lines => {
                self.submit(Operation::Control, Command::ReadSerialLines)
            }
            Control::Subscribe(topic) if self.capabilities.topics => self.execute(
                Control::MqttSubscribe(topic, crate::mqtt::MqttQos::AtMostOnce),
            ),
            Control::MqttSubscribe(topic, qos) if self.capabilities.topics => {
                let filter = crate::mqtt::MqttTopicFilter::parse(topic)
                    .map_err(|e| TransportError::InvalidConfiguration(e.to_string()))?;
                self.submit(Operation::Control, |id| Command::Subscribe(id, filter, qos))
            }
            Control::Mqtt5Subscribe(topic, options) if self.mqtt5 => {
                let filter = crate::mqtt::MqttTopicFilter::parse(topic)
                    .and_then(|filter| options.validate_filter(&filter).map(|()| filter))
                    .map_err(|e| TransportError::InvalidConfiguration(e.to_string()))?;
                self.submit(Operation::Control, |id| {
                    Command::Mqtt5Subscribe(id, filter, options)
                })
            }
            Control::MqttPublish(request, qos) if self.capabilities.topics => {
                if qos == crate::mqtt::MqttQos::AtMostOnce {
                    return self.send(request);
                }
                if !matches!(&request.route, Route::Topic(t) if crate::mqtt::valid_topic(t) && request.payload.len()<=crate::mqtt::LIMIT-4-t.len())
                {
                    return Err(TransportError::InvalidConfiguration(
                        "invalid MQTT publication".into(),
                    ));
                }
                self.submit(Operation::Write, |id| {
                    Command::MqttPublish(id, request, qos)
                })
            }
            Control::Unsubscribe(topic) if self.capabilities.topics => {
                let filter = crate::mqtt::MqttTopicFilter::parse(topic)
                    .map_err(|e| TransportError::InvalidConfiguration(e.to_string()))?;
                self.submit(Operation::Control, |id| Command::Unsubscribe(id, filter))
            }
            _ => Err(TransportError::Unsupported),
        }
    }

    /// One queue slot is reserved for shutdown even under heavy load.
    fn close(&self) -> Result<()> {
        let mut p = self.output.progress.lock();
        if matches!(p.state, State::Open | State::Opening) {
            p.state = State::Closing;
            if let Some(tx) = &self.commands {
                let _ = tx.try_send(Command::Close);
            }
        }
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    const WAIT: Duration = Duration::from_secs(3);

    fn stream_caps() -> Capabilities {
        Capabilities {
            boundary: Boundary::Stream,
            rx: Route::Default,
            tx: Route::Default,
            topics: false,
        }
    }

    #[test]
    fn typed_owner_is_exclusive_and_guard_checked_under_admission() {
        let mut session = Session::new(stream_caps(), move |commands, out| {
            out.opened();
            assert!(matches!(
                commands.recv_timeout(WAIT).unwrap(),
                Command::Close
            ));
            Ok(())
        });
        let events = session.take_events().unwrap();
        session.open().unwrap();
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
        let owner = Arc::new(());
        session.seal_typed(&owner).unwrap();
        assert!(session.send(SendRequest::bytes([1])).is_err());
        assert!(
            session
                .send_default_stream_before(SendRequest::bytes([1]), Instant::now() + WAIT)
                .is_err()
        );
        assert!(
            session
                .send_typed(&Arc::new(()), SendRequest::bytes([1]), || true)
                .is_err()
        );
        assert!(
            session
                .send_typed(&owner, SendRequest::bytes([1]), || {
                    assert!(session.output.progress.try_lock().is_none());
                    false
                })
                .is_err()
        );
        assert!(
            session
                .send_typed_before(
                    &owner,
                    SendRequest::bytes([1]),
                    Some(Instant::now()),
                    || true
                )
                .is_err()
        );
        assert!(session.protocol_admission_idle(true));
        session.close().unwrap();
        while !matches!(events.recv_timeout(WAIT).unwrap(), Event::Closed { .. }) {}
    }

    #[test]
    fn expired_default_stream_admission_never_marks_or_queues_write() {
        let mut session = Session::new(stream_caps(), move |commands, out| {
            out.opened();
            // Only a Close may reach the worker, not an expired Send.
            assert!(matches!(
                commands.recv_timeout(WAIT).unwrap(),
                Command::Close
            ));
            Ok(())
        });
        let events = session.take_events().unwrap();
        session.open().unwrap();
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
        assert!(
            session
                .send_default_stream_before(SendRequest::bytes([1, 2]), Instant::now())
                .is_err()
        );
        assert!(session.protocol_admission_idle(true));
        session.close().unwrap();
        while !matches!(events.recv_timeout(WAIT).unwrap(), Event::Closed { .. }) {}
    }

    #[test]
    fn protocol_pristine_requires_no_write_admission_even_after_failure() {
        let (hold, release) = flume::bounded::<()>(1);
        let mut session = Session::new(stream_caps(), move |commands, out| {
            out.opened();
            loop {
                match commands.recv_timeout(WAIT).unwrap() {
                    Command::Send(id, request) => {
                        release.recv_timeout(WAIT).unwrap();
                        out.sent(
                            id,
                            request,
                            Err(TransportError::Operation("partial write uncertain".into())),
                        );
                    }
                    Command::Close => return Ok(()),
                    _ => panic!("unexpected command"),
                }
            }
        });
        let events = session.take_events().unwrap();
        session.open().unwrap();
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
        assert!(session.protocol_admission_idle(true));
        let id = session.send(SendRequest::bytes([1, 2])).unwrap();
        assert!(!session.protocol_admission_idle(true));
        assert!(!session.protocol_admission_idle(false));
        hold.send(()).unwrap();
        assert!(
            matches!(events.recv_timeout(WAIT).unwrap(),Event::SendFailed{request_id,..} if request_id==id)
        );
        assert_eq!(session.stats(), (0, 0));
        assert!(session.protocol_admission_idle(false));
        assert!(
            !session.protocol_admission_idle(true),
            "failed writes are not pristine"
        );
        session.close().unwrap();
        while !matches!(events.recv_timeout(WAIT).unwrap(), Event::Closed { .. }) {}
        session.open().unwrap();
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
        assert!(
            session.protocol_admission_idle(true),
            "fresh cycle resets write-admission evidence"
        );
        session.close().unwrap();
    }

    #[test]
    fn serial_output_events_only_report_success_and_precede_completion() {
        let mut session = Session::new(stream_caps(), |commands, out| {
            out.opened();
            for result in [Ok(()), Err(TransportError::Unsupported)] {
                let Command::SetSerialLine(id, control) = commands.recv_timeout(WAIT).unwrap()
                else {
                    panic!("UART output control expected")
                };
                out.serial_line_set(id, control, result);
                // A second emission must not duplicate either terminal event.
                out.serial_line_set(id, control, Ok(()));
            }
            assert!(matches!(
                commands.recv_timeout(WAIT).unwrap(),
                Command::Close
            ));
            Ok(())
        })
        .with_serial_lines();
        let events = session.take_events().unwrap();
        session.open().unwrap();
        let next = || events.recv_timeout(WAIT).unwrap();
        assert_eq!(next(), Event::Opening);
        assert_eq!(next(), Event::Opened);
        let control = crate::SerialLineControl::Dtr(true);
        let ok = session.execute(Control::SetSerialLine(control)).unwrap();
        assert_eq!(
            next(),
            Event::SerialLineSet {
                request_id: ok,
                control
            }
        );
        assert_eq!(
            next(),
            Event::CommandCompleted {
                request_id: ok,
                result: Ok(())
            }
        );
        let fail = session
            .execute(Control::SetSerialLine(crate::SerialLineControl::Rts(true)))
            .unwrap();
        assert_eq!(
            next(),
            Event::CommandCompleted {
                request_id: fail,
                result: Err(TransportError::Unsupported)
            }
        );
        session.close().unwrap();
        assert_eq!(next(), Event::Closing);
        assert!(matches!(next(), Event::Closed { .. }));
    }

    #[test]
    fn idle_close_refuses_both_pending_work_classes_then_enqueues_only_once() {
        let (release, gate) = flume::bounded(0);
        let mut session = Session::new(stream_caps(), move |commands, out| {
            out.opened();
            gate.recv_timeout(WAIT).unwrap();
            let Command::Send(id, payload) = commands.recv_timeout(WAIT).unwrap() else {
                panic!("write expected")
            };
            out.sent(id, payload, Ok(()));
            gate.recv_timeout(WAIT).unwrap();
            let Command::ConfigureSerial(id, _) = commands.recv_timeout(WAIT).unwrap() else {
                panic!("control expected")
            };
            out.completed(id, Ok(()));
            assert!(matches!(
                commands.recv_timeout(WAIT).unwrap(),
                Command::Close
            ));
            assert!(commands.try_recv().is_err());
            Ok(())
        });
        let events = session.take_events().unwrap();
        assert!(session.idle_close_witness().is_none());
        session.open().unwrap();
        let next = || events.recv_timeout(WAIT).unwrap();
        assert_eq!(next(), Event::Opening);
        assert_eq!(next(), Event::Opened);
        let send = session.send(SendRequest::bytes([8])).unwrap();
        let control = session
            .execute(Control::ConfigureSerial(
                janus_core::ConnectParams::default(),
            ))
            .unwrap();
        assert_eq!(
            session.close_if_idle(session.idle_close_witness().unwrap()),
            IdleCloseOutcome::Busy
        );
        assert_eq!(session.state(), State::Open);
        release.send_timeout((), WAIT).unwrap();
        assert!(matches!(next(), Event::Data { request_id: Some(id), .. } if id == send));
        assert_eq!(
            session.close_if_idle(session.idle_close_witness().unwrap()),
            IdleCloseOutcome::Busy
        );
        release.send_timeout((), WAIT).unwrap();
        assert!(
            matches!(next(), Event::CommandCompleted { request_id, .. } if request_id == control)
        );
        let repeat = session.idle_close_witness().unwrap();
        assert_eq!(
            session.close_if_idle(session.idle_close_witness().unwrap()),
            IdleCloseOutcome::Requested
        );
        assert_eq!(session.close_if_idle(repeat), IdleCloseOutcome::Stale);
        assert_eq!(
            session.send(SendRequest::bytes([9])),
            Err(TransportError::NotOpen)
        );
        assert_eq!(next(), Event::Closing);
        assert!(matches!(next(), Event::Closed { .. }));
    }

    #[test]
    fn idle_close_rejects_wrong_session_and_prior_open_cycle() {
        let mut session = Session::new(stream_caps(), |commands, out| {
            out.opened();
            assert!(matches!(
                commands.recv_timeout(WAIT).unwrap(),
                Command::Close
            ));
            assert!(commands.try_recv().is_err());
            Ok(())
        });
        let mut other = Session::new(stream_caps(), |commands, out| {
            out.opened();
            assert!(matches!(
                commands.recv_timeout(WAIT).unwrap(),
                Command::Close
            ));
            Ok(())
        });
        let events = session.take_events().unwrap();
        let other_events = other.take_events().unwrap();
        let opened = |rx: &Receiver<Event>| {
            assert_eq!(rx.recv_timeout(WAIT).unwrap(), Event::Opening);
            assert_eq!(rx.recv_timeout(WAIT).unwrap(), Event::Opened);
        };
        let closed = |rx: &Receiver<Event>| {
            assert_eq!(rx.recv_timeout(WAIT).unwrap(), Event::Closing);
            assert!(matches!(
                rx.recv_timeout(WAIT).unwrap(),
                Event::Closed { .. }
            ));
        };
        session.open().unwrap();
        opened(&events);
        other.open().unwrap();
        opened(&other_events);
        assert_eq!(
            other.close_if_idle(session.idle_close_witness().unwrap()),
            IdleCloseOutcome::Stale
        );
        assert_eq!(other.state(), State::Open);
        let closing = session.idle_close_witness().unwrap();
        let old = session.idle_close_witness().unwrap();
        session.close().unwrap();
        assert_eq!(session.close_if_idle(closing), IdleCloseOutcome::Stale);
        closed(&events);
        session.open().unwrap();
        opened(&events);
        assert_eq!(session.close_if_idle(old), IdleCloseOutcome::Stale);
        assert_eq!(session.state(), State::Open);
        assert_eq!(
            session.close_if_idle(session.idle_close_witness().unwrap()),
            IdleCloseOutcome::Requested
        );
        closed(&events);
        other.close().unwrap();
        closed(&other_events);
    }

    #[test]
    fn idle_close_does_not_mark_closing_when_worker_queue_is_unavailable() {
        let (notify, dropped) = flume::bounded(1);
        let (release, gate) = flume::bounded(1);
        let mut session = Session::new(stream_caps(), move |commands, out| {
            out.opened();
            drop(commands);
            notify.send(()).unwrap();
            gate.recv_timeout(WAIT).unwrap();
            Ok(())
        });
        let events = session.take_events().unwrap();
        session.open().unwrap();
        dropped.recv_timeout(WAIT).unwrap();
        assert_eq!(
            session.close_if_idle(session.idle_close_witness().unwrap()),
            IdleCloseOutcome::Unavailable
        );
        assert_eq!(session.state(), State::Open);
        release.send(()).unwrap();
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Closing);
        assert!(matches!(
            events.recv_timeout(WAIT).unwrap(),
            Event::Closed { .. }
        ));
    }

    #[test]
    fn raw_packets_do_not_report_mqtt_qos() {
        let mut session = Session::new(
            Capabilities {
                boundary: Boundary::Stream,
                rx: Route::Default,
                tx: Route::Default,
                topics: false,
            },
            |commands, out| {
                out.opened();
                out.rx(Route::Default, vec![9], false);
                if let Ok(Command::Send(id, request)) = commands.recv_timeout(WAIT) {
                    out.sent(id, request, Ok(()));
                }
                Ok(())
            },
        );
        let events = session.take_events().unwrap();
        session.open().unwrap();
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
        assert!(
            matches!(events.recv_timeout(WAIT).unwrap(),Event::Data{packet,request_id:None} if packet.mqtt_qos.is_none())
        );
        let id = session.send(SendRequest::bytes([7])).unwrap();
        assert!(
            matches!(events.recv_timeout(WAIT).unwrap(),Event::Data{packet,request_id:Some(request)} if request==id && packet.mqtt_qos.is_none())
        );
    }

    #[test]
    fn saturated_commands_reserve_close_and_each_request_completes_once() {
        let (release, gate) = flume::bounded(1);
        let mut session = Session::new(
            Capabilities {
                boundary: Boundary::Stream,
                rx: Route::Default,
                tx: Route::Default,
                topics: false,
            },
            move |commands, out| {
                out.opened();
                gate.recv_timeout(WAIT).unwrap();
                assert_eq!(commands.len(), LIMIT + 1);
                // A device can disconnect before any queued command executes.
                Err(TransportError::Operation("unplugged".into()))
            },
        );
        let transport: &mut dyn Transport = &mut session;
        let events = transport.take_events().unwrap();
        assert!(transport.take_events().is_err());
        assert_eq!(
            transport.send(SendRequest::bytes(vec![1])),
            Err(TransportError::NotOpen)
        );
        transport.open().unwrap();
        let next = || events.recv_timeout(WAIT).unwrap();
        assert_eq!(next(), Event::Opening);
        assert_eq!(next(), Event::Opened);
        assert_eq!(
            transport.execute(Control::Subscribe("x".into())),
            Err(TransportError::Unsupported)
        );
        assert_eq!(
            transport.send(SendRequest::topic("x", vec![1])),
            Err(TransportError::Unsupported)
        );
        let ids = (0..LIMIT)
            .map(|_| transport.send(SendRequest::bytes(vec![1])).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            transport.send(SendRequest::bytes(vec![2])),
            Err(TransportError::QueueFull)
        );
        transport.close().unwrap();
        transport.close().unwrap();
        release.send(()).unwrap();
        assert_eq!(next(), Event::Closing);
        for id in ids {
            assert!(matches!(next(),Event::SendFailed { request_id, .. } if request_id == id));
        }
        assert!(matches!(next(), Event::Error(_)));
        assert!(matches!(next(), Event::Closed { .. }));
        assert_eq!(transport.state(), State::Closed);
        assert!(events.try_recv().is_err());
    }
}
