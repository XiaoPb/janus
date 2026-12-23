//! Worker owns no transport. One outstanding request; writes complete on the matching TX.
#[cfg(all(windows, feature = "ble-native"))]
use super::ble_read::Call as BleRead;
use super::mqtt_control::{Action as MqttAction, MqttControl, Queued as MqttQueued};
use super::serial_config::{Call as SerialCall, Reply as SerialReply};
use super::*;
use crate::lua_protocol::{Invocation, Operation, State};
use crate::lua_transport::{PacketKind, PacketQueue};
use flume::{Receiver, Sender};
use janus_transports::mqtt::MqttQos;
use serde_json::Value;
enum Request {
    Protocol(Invocation),
    ConfigureSerial(LuaSerialConfig, SerialReply),
    SerialLine(Option<crate::SerialLineControl>, LineReply),
    MqttControl(MqttQueued),
    Send(Vec<u8>, Sender<u64>),
    PublishMqtt(Vec<u8>, MqttQos, bool, Sender<u64>),
    #[cfg(feature = "ble-native")]
    WriteBle(Vec<u8>, crate::ble::WriteMode, Sender<u64>),
    #[cfg(all(windows, feature = "ble-native"))]
    ReadBle(BleRead),
    Read(usize, Instant, Sender<Vec<u8>>),
    ReadPacket(PacketKind, Instant, PacketReply),
    Finish(Result<(), String>),
}
type LineReply = Sender<Result<Option<crate::SerialLineStatus>, &'static str>>;
enum LineCall {
    Queued(Option<crate::SerialLineControl>, LineReply),
    Pending(
        crate::RequestId,
        bool,
        LineReply,
        Instant,
        Option<crate::SerialLineStatus>,
    ),
}
type PacketReply = Sender<Result<Option<Packet>, &'static str>>;

pub struct ExternalHost {
    pub(crate) protocol_state: State,
    #[cfg(feature = "ble-native")]
    ble_protocol_grant: Arc<AtomicBool>,
    serial_grant: Arc<AtomicBool>,
    deadline: Arc<std::sync::OnceLock<Instant>>,
    requests: Sender<Request>,
    cancel: Arc<AtomicBool>,
    mqtt_tx: Option<String>,
    mqtt_rx_control: Option<String>,
    #[cfg(all(windows, feature = "ble-native"))]
    ble_read_path: Arc<std::sync::OnceLock<crate::ble::Path>>,
    #[cfg(feature = "ble-native")]
    ble_tx_capabilities: Option<(bool, bool)>,
    #[cfg(feature = "ble-native")]
    ble_notify_permit: Option<crate::ble::GattNotifyPermit>,
    #[cfg(feature = "ble-native")]
    ble_notify: Option<crate::ble::PendingGattNotifications>,
}
pub(super) struct Bridge {
    pub(super) protocol: Option<Invocation>,
    #[cfg(feature = "ble-native")]
    ble_protocol_grant: Arc<AtomicBool>,
    serial_grant: Arc<AtomicBool>,
    serial: Option<SerialCall>,
    line: Option<LineCall>,
    mqtt: Option<MqttControl>,
    #[cfg(all(windows, feature = "ble-native"))]
    ble_read_path: Arc<std::sync::OnceLock<crate::ble::Path>>,
    #[cfg(all(windows, feature = "ble-native"))]
    ble_read: Option<BleRead>,
    protocol_owner: Option<(crate::StreamBinding, u64)>,
    deadline: Arc<std::sync::OnceLock<Instant>>,
    requests: Receiver<Request>,
    pub(super) cancel: Arc<AtomicBool>,
    read: Option<PendingRead>,
    write: Option<Sender<u64>>,
    bytes: VecDeque<u8>,
    packets: Option<PacketQueue>,
    write_options: Option<ExplicitWrite>,
}
pub(super) enum ExplicitWrite {
    Mqtt(MqttQos, bool),
    #[cfg(feature = "ble-native")]
    Gatt(crate::ble::WriteMode),
}
enum PendingRead {
    Bytes(usize, Instant, Sender<Vec<u8>>),
    Packet(PacketKind, Instant, PacketReply),
}

pub(super) enum Next {
    Send(Vec<u8>),
    Idle,
    Done,
}
impl ExternalHost {
    /// The worker sets this once before invoking any script callbacks.
    pub fn set_deadline(&self, deadline: Instant) {
        let _ = self.deadline.set(deadline);
    }
    pub fn cancellation(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }
    fn wait<T>(&self, rx: Receiver<T>) -> Result<T, String> {
        while !self.cancel.load(Ordering::Acquire) {
            let mut timeout = Duration::from_millis(20);
            if let Some(deadline) = self.deadline.get() {
                timeout = timeout.min(deadline.saturating_duration_since(Instant::now()));
                if timeout.is_zero() {
                    self.cancel.store(true, Ordering::Release);
                    return Err("script timeout".into());
                }
            }
            match rx.recv_timeout(timeout) {
                Ok(v) => return Ok(v),
                Err(flume::RecvTimeoutError::Disconnected) => break,
                Err(_) => {}
            }
        }
        Err("cancelled".into())
    }
    #[cfg(feature = "ble-native")]
    pub(crate) fn may_bind_live_ble_protocol(&self) -> bool {
        self.ble_protocol_grant.load(Ordering::Acquire)
    }
    pub(crate) fn invoke_protocol(&mut self, op: Operation) -> Result<Value, String> {
        let (tx, rx) = flume::bounded(1);
        self.requests
            .try_send(Request::Protocol(Invocation { op, tx }))
            .map_err(|_| "host unavailable")?;
        self.wait(rx)?
    }
    /// Configure only the explicitly granted, run-owned UART. Returns the
    /// applied values after the driver completion; no settings are saved.
    pub fn configure_serial(&mut self, cfg: LuaSerialConfig) -> Result<LuaSerialConfig, String> {
        if !self.serial_grant.load(Ordering::Acquire) {
            return Err("permission denied".into());
        }
        cfg.validate()?;
        let (tx, rx) = flume::bounded(1);
        self.requests
            .try_send(Request::ConfigureSerial(cfg, tx))
            .map_err(|_| "host unavailable")?;
        self.wait(rx)?.map_err(str::to_owned)
    }

    pub fn serial_line(
        &mut self,
        control: Option<crate::SerialLineControl>,
    ) -> Result<Option<crate::SerialLineStatus>, String> {
        if !self.serial_grant.load(Ordering::Acquire)
            || matches!(control, Some(crate::SerialLineControl::Break(_)))
        {
            return Err("permission denied".into());
        }
        let (tx, rx) = flume::bounded(1);
        self.requests
            .try_send(Request::SerialLine(control, tx))
            .map_err(|_| "host unavailable")?;
        self.wait(rx)?.map_err(str::to_owned)
    }

    pub fn mqtt_subscribe(
        &mut self,
        topic: &str,
        qos: MqttQos,
        timeout_ms: u64,
    ) -> Result<MqttQos, String> {
        self.change_mqtt_subscription(topic, MqttAction::Subscribe(qos), timeout_ms)?
            .ok_or_else(|| "missing_suback".into())
    }

    pub fn mqtt_unsubscribe(&mut self, topic: &str, timeout_ms: u64) -> Result<(), String> {
        self.change_mqtt_subscription(topic, MqttAction::Unsubscribe, timeout_ms)?;
        self.protocol_state.clear_mqtt_rx();
        Ok(())
    }

    fn change_mqtt_subscription(
        &mut self,
        topic: &str,
        action: MqttAction,
        timeout_ms: u64,
    ) -> Result<Option<MqttQos>, String> {
        if self.mqtt_rx_control.as_deref() != Some(topic) {
            return Err("permission_denied".into());
        }
        if !(1..=600_000).contains(&timeout_ms) {
            return Err("invalid_argument".into());
        }
        let now = Instant::now();
        let until = self
            .deadline
            .get()
            .copied()
            .unwrap_or(now + TIMEOUT)
            .min(now + TIMEOUT)
            .min(now + Duration::from_millis(timeout_ms));
        let (tx, rx) = flume::bounded(1);
        self.requests
            .try_send(Request::MqttControl(MqttQueued(action, until, tx)))
            .map_err(|_| "host unavailable")?;
        self.wait(rx)?.map_err(str::to_owned)
    }

    pub fn send(&mut self, bytes: &[u8]) -> Result<u64, String> {
        if bytes.is_empty() || bytes.len() > WINDOW {
            return Err("invalid write".into());
        }
        let (tx, rx) = flume::bounded(1);
        self.requests
            .try_send(Request::Send(bytes.to_vec(), tx))
            .map_err(|_| "host unavailable")?;
        self.wait(rx)
    }
    /// Publish to the exact topic granted to this run, completing on the
    /// matching transport TX (PUBACK/PUBCOMP for QoS 1/2).
    pub fn publish_mqtt(
        &mut self,
        topic: &str,
        bytes: &[u8],
        qos: MqttQos,
        retain: bool,
    ) -> Result<u64, String> {
        if self.mqtt_tx.as_deref() != Some(topic) {
            return Err("MQTT publish topic not granted".into());
        }
        if bytes.len() > WINDOW {
            return Err("invalid write".into());
        }
        let (tx, rx) = flume::bounded(1);
        self.requests
            .try_send(Request::PublishMqtt(bytes.to_vec(), qos, retain, tx))
            .map_err(|_| "host unavailable")?;
        self.wait(rx)
    }
    #[cfg(feature = "ble-native")]
    pub(super) fn set_ble_tx_capabilities(&mut self, with_response: bool, without_response: bool) {
        self.ble_tx_capabilities = Some((with_response, without_response));
    }
    /// Explicit write on the single exact TX path of this authorized run.
    #[cfg(feature = "ble-native")]
    pub fn write_ble(&mut self, bytes: &[u8], mode: crate::ble::WriteMode) -> Result<u64, String> {
        use crate::ble::WriteMode;
        let (with, without) = self.ble_tx_capabilities.ok_or("permission_denied")?;
        if !match mode {
            WriteMode::WithResponse => with,
            WriteMode::WithoutResponse => without,
        } {
            return Err("unsupported".into());
        }
        if bytes.is_empty() || bytes.len() > WINDOW {
            return Err("invalid write".into());
        }
        let (tx, rx) = flume::bounded(1);
        self.requests
            .try_send(Request::WriteBle(bytes.to_vec(), mode, tx))
            .map_err(|_| "host unavailable")?;
        self.wait(rx)
    }
    pub fn read(&mut self, max: usize, timeout_ms: u64) -> Result<Vec<u8>, String> {
        if max == 0 || max > WINDOW || timeout_ms > 600_000 {
            return Err("invalid read".into());
        }
        let (tx, rx) = flume::bounded(1);
        self.requests
            .try_send(Request::Read(
                max,
                Instant::now() + Duration::from_millis(timeout_ms),
                tx,
            ))
            .map_err(|_| "host unavailable")?;
        self.wait(rx)
    }
    /// Request an ATT read of the exact granted RX path. The reply is private
    /// to the initiating worker and is not a terminal/notification event.
    #[cfg(all(windows, feature = "ble-native"))]
    pub fn read_ble_characteristic(
        &mut self,
        path: crate::ble::Path,
        timeout_ms: u64,
    ) -> Result<Vec<u8>, String> {
        if self.ble_read_path.get() != Some(&path) {
            return Err("permission_denied".into());
        }
        if !(1..=600_000).contains(&timeout_ms) {
            return Err("invalid_timeout".into());
        }
        let deadline =
            Instant::now() + Duration::from_millis(timeout_ms).min(crate::ble::GATT_READ_TIMEOUT);
        let deadline = self
            .deadline
            .get()
            .map_or(deadline, |script| deadline.min(*script));
        let (tx, rx) = flume::bounded(1);
        if self.cancel.load(Ordering::Acquire) {
            return Err("cancelled".into());
        }
        self.requests
            .try_send(Request::ReadBle(BleRead::new(path, deadline, tx)))
            .map_err(|_| "host unavailable")?;
        loop {
            if self.cancel.load(Ordering::Acquire) {
                return Err("cancelled".into());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("timeout".into());
            }
            match rx.recv_timeout(remaining.min(Duration::from_millis(20))) {
                Ok(answer) if Instant::now() < deadline && !self.cancel.load(Ordering::Acquire) => {
                    return answer.map_err(str::to_owned);
                }
                Ok(_) if self.cancel.load(Ordering::Acquire) => return Err("cancelled".into()),
                Ok(_) => return Err("timeout".into()),
                Err(flume::RecvTimeoutError::Disconnected) => return Err("cancelled".into()),
                Err(flume::RecvTimeoutError::Timeout) => {}
            }
        }
    }

    #[cfg(feature = "ble-native")]
    pub fn install_ble_notify_permit(&mut self, permit: crate::ble::GattNotifyPermit) {
        self.ble_notify_permit = Some(permit);
    }

    /// Invoked by the script worker, never from the UI thread.
    #[cfg(feature = "ble-native")]
    pub fn secondary_ble_notification(
        &mut self,
        op: &str,
        path: crate::ble::Path,
        timeout_ms: u64,
    ) -> Result<Option<Vec<u8>>, String> {
        let permit = self
            .ble_notify_permit
            .as_ref()
            .filter(|p| p.path() == path)
            .ok_or("permission_denied")?;
        if !(1..=15_000).contains(&timeout_ms) {
            return Err("invalid_timeout".into());
        }
        if self.cancel.load(Ordering::Acquire) {
            return Err("cancelled".into());
        }
        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
        let deadline = self
            .deadline
            .get()
            .map_or(deadline, |script| deadline.min(*script));
        if op == "ble_notify_stop" {
            self.ble_notify = None;
            return Ok(None);
        }
        if op == "ble_notify_start" {
            if self.ble_notify.is_some() {
                return Err("busy".into());
            }
            let mut stream = permit.begin(deadline).map_err(|_| "notify_unavailable")?;
            loop {
                if self.cancel.load(Ordering::Acquire) {
                    return Err("cancelled".into());
                }
                if Instant::now() >= deadline {
                    return Err("timeout".into());
                }
                if stream.try_ready().map_err(|_| "notify_unavailable")? {
                    self.ble_notify = Some(stream);
                    return Ok(None);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        if op != "ble_notify_next" {
            return Err("unsupported".into());
        }
        loop {
            if self.cancel.load(Ordering::Acquire) {
                return Err("cancelled".into());
            }
            if Instant::now() >= deadline {
                return Ok(None);
            }
            let stream = self.ble_notify.as_mut().ok_or("not_subscribed")?;
            match stream.try_next() {
                Ok(Some(value)) => return Ok(Some(value)),
                Ok(None) => std::thread::sleep(Duration::from_millis(2)),
                Err(error) => {
                    self.ble_notify = None;
                    return Err(error.to_string());
                }
            }
        }
    }

    /// Read one complete BLE notification on this run's granted RX route.
    pub fn next_notification(&mut self, timeout_ms: u64) -> Result<Option<Packet>, String> {
        self.read_packet(PacketKind::BleNotification, timeout_ms)
    }
    /// Read one complete MQTT publication on this run's granted concrete topic.
    pub fn next_message(&mut self, timeout_ms: u64) -> Result<Option<Packet>, String> {
        self.read_packet(PacketKind::MqttMessage, timeout_ms)
    }
    fn read_packet(&mut self, kind: PacketKind, timeout_ms: u64) -> Result<Option<Packet>, String> {
        if timeout_ms > 600_000 {
            return Err("invalid read timeout".into());
        }
        let (tx, rx) = flume::bounded(1);
        self.requests
            .try_send(Request::ReadPacket(
                kind,
                Instant::now() + Duration::from_millis(timeout_ms),
                tx,
            ))
            .map_err(|_| "host unavailable")?;
        self.wait(rx)?.map_err(str::to_string)
    }
    pub fn finish(&mut self, result: Result<(), String>) {
        let _ = self.requests.try_send(Request::Finish(result));
    }
}
impl Bridge {
    pub(super) fn new() -> (Self, ExternalHost) {
        let (tx, rx) = flume::bounded(1);
        #[cfg(all(windows, feature = "ble-native"))]
        let ble_read_path = Arc::new(std::sync::OnceLock::new());
        let serial_grant = Arc::new(AtomicBool::new(false));
        #[cfg(feature = "ble-native")]
        let ble_protocol_grant = Arc::new(AtomicBool::new(false));
        let deadline = Arc::new(std::sync::OnceLock::new());
        let cancel = Arc::new(AtomicBool::new(false));
        (
            Self {
                deadline: deadline.clone(),
                requests: rx,
                cancel: cancel.clone(),
                protocol: None,
                #[cfg(feature = "ble-native")]
                ble_protocol_grant: ble_protocol_grant.clone(),
                serial_grant: serial_grant.clone(),
                serial: None,
                line: None,
                mqtt: None,
                #[cfg(all(windows, feature = "ble-native"))]
                ble_read_path: ble_read_path.clone(),
                #[cfg(all(windows, feature = "ble-native"))]
                ble_read: None,
                protocol_owner: None,
                read: None,
                write: None,
                bytes: Default::default(),
                packets: None,
                write_options: None,
            },
            ExternalHost {
                deadline,
                protocol_state: State::default(),
                #[cfg(feature = "ble-native")]
                ble_protocol_grant,
                serial_grant,
                requests: tx,
                cancel,
                mqtt_tx: None,
                mqtt_rx_control: None,
                #[cfg(all(windows, feature = "ble-native"))]
                ble_read_path,
                #[cfg(feature = "ble-native")]
                ble_tx_capabilities: None,
                #[cfg(feature = "ble-native")]
                ble_notify_permit: None,
                #[cfg(feature = "ble-native")]
                ble_notify: None,
            },
        )
    }
    pub(super) fn for_route(
        key: SessionKey,
        tx: &Route,
        rx: &Route,
        now: Instant,
    ) -> (Self, ExternalHost) {
        let (mut bridge, mut host) = Self::new();
        bridge.packets = PacketQueue::new(key, rx.clone(), now).ok();
        if let Route::Topic(topic) = tx {
            host.mqtt_tx = Some(topic.clone());
        }
        (bridge, host)
    }
    pub(super) fn take_write_options(&mut self) -> Option<ExplicitWrite> {
        self.write_options.take()
    }
    pub(super) fn accepts_retained_packets(&self) -> bool {
        self.packets.is_some()
    }
    pub(super) fn receive(&mut self, key: SessionKey, packet: &Packet) -> Result<(), String> {
        if let Some(packets) = &mut self.packets {
            if self
                .mqtt
                .as_ref()
                .is_none_or(|m| m.subscribed && !m.poisoned)
            {
                packets.observe(key, packet)?;
            }
            return Ok(());
        }
        let bytes = &packet.payload;
        if self.bytes.len() + bytes.len() > WINDOW {
            return Err("script RX overflow".into());
        }
        self.bytes.extend(bytes.iter().copied());
        Ok(())
    }
    pub(super) fn written(&mut self, id: u64) {
        if let Some(tx) = self.write.take() {
            let _ = tx.try_send(id);
        }
    }
    pub(super) fn check(&self) -> Result<(), String> {
        if self
            .deadline
            .get()
            .is_some_and(|until| Instant::now() >= *until)
        {
            self.cancel.store(true, Ordering::Release);
            return Err("script timeout".into());
        }
        if self.cancel.load(Ordering::Acquire) {
            return Err("cancelled".into());
        }
        Ok(())
    }
    pub(super) fn owns_protocol(
        &self,
        service: &AppService,
        b: Option<crate::StreamBinding>,
    ) -> bool {
        self.protocol
            .as_ref()
            .is_some_and(|call| call.owns(service, b))
            || self.protocol_owner.is_some_and(|(binding, id)| {
                Some(binding) == b
                    && (service.gh3220_factory_active(binding)
                        || service.gh_rpc_config_count(binding).is_some())
                    && service.typed_status(binding).is_some_and(|s| {
                        s.request_id == id
                            && matches!(
                                s.phase,
                                crate::TypedPhase::Matched
                                    | crate::TypedPhase::SentWithoutReply
                                    | crate::TypedPhase::Rejected
                            )
                    })
            })
    }
    #[cfg(feature = "ble-native")]
    pub(super) fn grant_ble_protocol(&self, host: &ExternalHost) -> Result<(), &'static str> {
        if !Arc::ptr_eq(&self.ble_protocol_grant, &host.ble_protocol_grant) || self.check().is_err()
        {
            return Err("permission_denied");
        }
        self.ble_protocol_grant.store(true, Ordering::Release);
        Ok(())
    }

    pub(super) fn poll_protocol(
        &mut self,
        service: &mut AppService,
        _key: SessionKey,
        binding: &mut Option<crate::StreamBinding>,
        tx: &Route,
        rx: Option<&Route>,
    ) -> Result<(), String> {
        if self.protocol.is_none() {
            return Ok(());
        }
        if let Err(e) = self.check() {
            if let Some(call) = self.protocol.take() {
                call.cancel(service);
            }
            return Err(e);
        }
        if let Some(mut call) = self.protocol.take() {
            if call.tx.is_disconnected() {
                call.cancel(service);
                return Err("cancelled".into());
            }
            #[cfg(feature = "ble-native")]
            if matches!(call.op, Operation::BindGh3220) {
                let answer = (|| {
                    self.check()?;
                    if call.tx.is_disconnected() || !self.ble_protocol_grant.load(Ordering::Acquire)
                    {
                        return Err("permission_denied".into());
                    }
                    let (next, cutoff) = service.bind_lua_ble_gh3220(_key, *binding, tx, rx)?;
                    if let Some(cutoff) = cutoff {
                        self.bytes.clear();
                        // The service just validated that RX is the original
                        // exact GATT path. Use its cutoff, not a later clock.
                        self.packets =
                            rx.and_then(|r| PacketQueue::new(_key, r.clone(), cutoff).ok());
                        // Only a verified replacement on this exact run changes the
                        // generation used by the next automation tick.
                        *binding = Some(next);
                    }
                    Ok(Value::Bool(cutoff.is_some()))
                })();
                let _ = call.tx.try_send(answer);
                return Ok(());
            }
            // Reading the already configured parser consumes RX rather than
            // retaining a second copy of the same stream in the raw FIFO.
            if matches!(call.op, Operation::Frame { .. }) {
                self.bytes.clear();
                if let Some(packets) = &mut self.packets {
                    let _ = packets.read_bytes(WINDOW);
                }
            }
            match call.poll(service, *binding, tx, rx) {
                Ok(None) => self.protocol = Some(call),
                Ok(Some(value)) => {
                    if let Operation::Wait {
                        binding,
                        request_id,
                        ..
                    } = call.op
                    {
                        self.protocol_owner = Some((binding, request_id));
                    }
                    let _ = call.tx.try_send(Ok(value));
                }
                Err(error) => {
                    call.cancel(service);
                    let _ = call.tx.try_send(Err(error));
                }
            }
        }
        Ok(())
    }
    pub(super) fn grant_serial_config(&self, host: &ExternalHost) -> Result<(), &'static str> {
        if !Arc::ptr_eq(&self.serial_grant, &host.serial_grant) || self.check().is_err() {
            return Err("permission denied");
        }
        self.serial_grant.store(true, Ordering::Release);
        Ok(())
    }

    pub(super) fn poll_serial(
        &mut self,
        service: &mut AppService,
        key: SessionKey,
    ) -> Result<(), String> {
        if self.line.is_some() {
            self.check()?;
            let now = Instant::now();
            match self.line.take() {
                Some(LineCall::Queued(control, reply)) => {
                    if reply.is_disconnected() {
                        return Err("cancelled".into());
                    }
                    if !self.serial_grant.load(Ordering::Acquire)
                        || service.lua_serial_port(key).is_none()
                        || !service.automation_ready(key)
                    {
                        let _ = reply.try_send(Err("permission denied"));
                    } else {
                        let query = control.is_none();
                        let cmd = control.map_or(
                            crate::Control::ReadSerialLines,
                            crate::Control::SetSerialLine,
                        );
                        let until = self
                            .deadline
                            .get()
                            .copied()
                            .unwrap_or(now + TIMEOUT)
                            .min(now + TIMEOUT);
                        if now >= until {
                            return Err("serial line operation timeout".into());
                        }
                        match service.execute(key, cmd) {
                            Ok(id) => {
                                self.line = Some(LineCall::Pending(id, query, reply, until, None))
                            }
                            Err(_) => {
                                let _ = reply.try_send(Err("serial line operation unavailable"));
                            }
                        }
                    }
                }
                Some(LineCall::Pending(_, _, _, until, _)) if now >= until => {
                    return Err("serial line operation timeout".into());
                }
                state => self.line = state,
            }
        }
        if self.serial.is_none() {
            return Ok(());
        }
        self.check()?;
        let now = Instant::now();
        match self.serial.take() {
            Some(SerialCall::Queued(cfg, reply)) => {
                if reply.is_disconnected() {
                    return Err("cancelled".into());
                }
                let Some(port) = service.lua_serial_port(key) else {
                    let _ = reply.try_send(Err("permission denied"));
                    return Ok(());
                };
                if !self.serial_grant.load(Ordering::Acquire) || !service.automation_ready(key) {
                    let _ = reply.try_send(Err("permission denied"));
                    return Ok(());
                }
                let params = cfg.on_port(port)?;
                self.check()?;
                let until = self
                    .deadline
                    .get()
                    .copied()
                    .unwrap_or(now + TIMEOUT)
                    .min(now + TIMEOUT);
                let control = if cfg.flow_control.is_some() {
                    crate::Control::ConfigureSerial(params)
                } else {
                    crate::Control::ConfigureSerialFraming(params)
                };
                match service.execute(key, control) {
                    Ok(id) => {
                        self.serial = Some(SerialCall::pending(id, cfg, reply, until));
                    }
                    Err(_) => {
                        let _ = reply.try_send(Err("serial configuration unavailable"));
                    }
                }
            }
            Some(SerialCall::Pending { until, .. }) if now >= until => {
                return Err("serial configuration timeout".into());
            }
            state => self.serial = state,
        }
        Ok(())
    }

    pub(super) fn serial_lines_read(
        &mut self,
        id: crate::RequestId,
        status: crate::SerialLineStatus,
    ) {
        if let Some(LineCall::Pending(expected, true, _, _, value)) = &mut self.line
            && *expected == id
        {
            *value = Some(status);
        }
    }

    pub(super) fn serial_completed(&mut self, id: crate::RequestId, ok: bool) {
        if matches!(&self.line, Some(LineCall::Pending(expected, ..)) if *expected == id)
            && let Some(LineCall::Pending(_, query, reply, until, status)) = self.line.take()
        {
            let value = if self.check().is_err() {
                Err("cancelled")
            } else if Instant::now() >= until {
                Err("timeout")
            } else if !ok || (query && status.is_none()) {
                Err("serial line operation rejected")
            } else {
                Ok(status)
            };
            let _ = reply.try_send(value);
        }
        let cancelled = self.check().is_err();
        if self
            .serial
            .as_mut()
            .is_some_and(|call| call.complete(id, ok, Instant::now(), cancelled))
        {
            self.serial = None;
        }
    }

    pub(super) fn grant_mqtt_control(
        &mut self,
        topic: &str,
        host: &mut ExternalHost,
        retire: Arc<AtomicBool>,
    ) -> Result<(), &'static str> {
        if !Arc::ptr_eq(&self.cancel, &host.cancel)
            || self.check().is_err()
            || host.mqtt_tx.is_none()
            || self.mqtt.is_some()
        {
            return Err("permission_denied");
        }
        self.mqtt = Some(MqttControl::new(topic.to_owned(), retire));
        host.mqtt_rx_control = Some(topic.to_owned());
        Ok(())
    }

    pub(super) fn keeps_unsubscribed_mqtt_route(&self, rx: Option<&Route>) -> bool {
        self.mqtt.as_ref().is_some_and(|m| {
            (!m.subscribed || m.poisoned)
                && matches!(rx, Some(Route::Topic(topic)) if topic == &m.topic)
        })
    }

    pub(super) fn poll_mqtt(
        &mut self,
        app: &mut AppService,
        key: SessionKey,
        now: Instant,
    ) -> Result<(), String> {
        let active = self.check().is_ok();
        if let Some(mqtt) = self.mqtt.as_mut() {
            mqtt.drive(app, key, now, active)?;
        }
        Ok(())
    }

    pub(super) fn mqtt_granted(&mut self, id: u64, qos: MqttQos) {
        if let Some(mqtt) = self.mqtt.as_mut() {
            mqtt.granted(id, qos);
        }
    }

    pub(super) fn mqtt_completed(
        &mut self,
        id: u64,
        result: &Result<(), janus_transports::TransportError>,
    ) {
        let active = self.check().is_ok();
        if self
            .mqtt
            .as_mut()
            .is_some_and(|mqtt| mqtt.completed(id, result, Instant::now(), active))
            && let Some(packets) = &mut self.packets
        {
            packets.clear();
        }
    }

    #[cfg(all(windows, feature = "ble-native"))]
    pub(super) fn grant_ble_read(
        &self,
        path: crate::ble::Path,
        host: &ExternalHost,
    ) -> Result<(), &'static str> {
        if !Arc::ptr_eq(&host.ble_read_path, &self.ble_read_path) || self.check().is_err() {
            return Err("permission_denied");
        }
        self.ble_read_path
            .set(path)
            .map_err(|_| "permission_denied")
    }

    #[cfg(all(windows, feature = "ble-native"))]
    pub(super) fn poll_ble_read(
        &mut self,
        app: &AppService,
        key: SessionKey,
    ) -> Result<(), String> {
        if self.ble_read.is_some() {
            self.check()?;
            if self
                .ble_read
                .as_mut()
                .is_some_and(|read| read.poll(self.ble_read_path.get(), app, key))
            {
                self.ble_read = None;
            }
        }
        Ok(())
    }

    pub(super) fn poll(&mut self) -> Result<Next, String> {
        self.check()?;
        #[cfg(all(windows, feature = "ble-native"))]
        if self.ble_read.is_some() {
            return Ok(Next::Idle);
        }
        if self.protocol.is_some()
            || self.serial.is_some()
            || self.line.is_some()
            || self.mqtt.as_ref().is_some_and(MqttControl::busy)
        {
            return Ok(Next::Idle);
        }
        if self.read.is_none() {
            match self.requests.try_recv() {
                #[cfg(all(windows, feature = "ble-native"))]
                Ok(Request::ReadBle(call)) => {
                    self.ble_read = Some(call);
                    return Ok(Next::Idle);
                }
                Ok(Request::MqttControl(call)) => {
                    if let Some(mqtt) = self.mqtt.as_mut() {
                        mqtt.queue(call);
                    } else {
                        let _ = call.2.try_send(Err("permission_denied"));
                    }
                    return Ok(Next::Idle);
                }
                Ok(Request::SerialLine(control, reply)) => {
                    self.line = Some(LineCall::Queued(control, reply));
                    return Ok(Next::Idle);
                }
                Ok(Request::ConfigureSerial(cfg, reply)) => {
                    self.serial = Some(SerialCall::Queued(cfg, reply));
                    return Ok(Next::Idle);
                }

                Ok(Request::Send(bytes, tx)) => {
                    self.write = Some(tx);
                    return Ok(Next::Send(bytes));
                }
                Ok(Request::PublishMqtt(bytes, qos, retain, tx)) => {
                    self.write_options = Some(ExplicitWrite::Mqtt(qos, retain));
                    self.write = Some(tx);
                    return Ok(Next::Send(bytes));
                }
                #[cfg(feature = "ble-native")]
                Ok(Request::WriteBle(bytes, mode, tx)) => {
                    self.write_options = Some(ExplicitWrite::Gatt(mode));
                    self.write = Some(tx);
                    return Ok(Next::Send(bytes));
                }
                Ok(Request::Read(max, until, tx)) => {
                    self.read = Some(PendingRead::Bytes(max, until, tx))
                }
                Ok(Request::ReadPacket(kind, until, tx)) => {
                    self.read = Some(PendingRead::Packet(kind, until, tx))
                }
                Ok(Request::Protocol(call)) => self.protocol = Some(call),
                Ok(Request::Finish(r)) => {
                    r?;
                    return Ok(Next::Done);
                }
                Err(flume::TryRecvError::Disconnected) => return Err("worker closed".into()),
                Err(_) => {}
            }
        }
        let now = Instant::now();
        match self.read.take() {
            Some(PendingRead::Bytes(max, until, tx)) => {
                let ready = self
                    .packets
                    .as_ref()
                    .map_or(!self.bytes.is_empty(), PacketQueue::has_bytes);
                if ready || now >= until {
                    let bytes = match &mut self.packets {
                        Some(packets) => packets.read_bytes(max),
                        None => self.bytes.drain(..max.min(self.bytes.len())).collect(),
                    };
                    let _ = tx.try_send(bytes);
                } else {
                    self.read = Some(PendingRead::Bytes(max, until, tx));
                }
            }
            Some(PendingRead::Packet(kind, until, tx)) => {
                let packet = self
                    .packets
                    .as_mut()
                    .ok_or("packet receive unavailable on this route")
                    .and_then(|packets| packets.take_until(kind, until));
                if matches!(packet, Ok(None)) && now < until {
                    self.read = Some(PendingRead::Packet(kind, until, tx));
                } else {
                    let _ = tx.try_send(packet);
                }
            }
            None => {}
        }
        Ok(Next::Idle)
    }
}
impl Drop for Bridge {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_host_requests_keep_notification_identity_and_timeout() {
        let key = SessionKey {
            session_id: 9,
            epoch: 2,
        };
        let rx = Route::Gatt {
            service: 1,
            characteristic: 2,
        };
        let now = Instant::now();
        let (mut bridge, mut host) = Bridge::for_route(key, &rx, &rx, now);
        let packet = Packet {
            timestamp: now,
            direction: Direction::Rx,
            route: rx,
            boundary: Boundary::Notification,
            payload: Arc::from([0x00, 0xff]),
            retain: false,
            mqtt_qos: None,
        };
        bridge
            .receive(SessionKey { epoch: 1, ..key }, &packet)
            .unwrap();
        bridge
            .receive(
                key,
                &Packet {
                    route: Route::Gatt {
                        service: 1,
                        characteristic: 3,
                    },
                    ..packet.clone()
                },
            )
            .unwrap();
        bridge.receive(key, &packet).unwrap();
        let worker = std::thread::spawn(move || {
            host.set_deadline(Instant::now() + Duration::from_secs(2));
            assert!(host.next_message(0).is_err());
            assert_eq!(host.next_notification(100).unwrap(), Some(packet));
            assert_eq!(host.next_notification(0).unwrap(), None);
            host.finish(Ok(()));
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match bridge.poll().unwrap() {
                Next::Done => break,
                Next::Idle => std::thread::sleep(Duration::from_millis(1)),
                Next::Send(_) => panic!("receive request submitted a write"),
            }
            assert!(Instant::now() < deadline);
        }
        worker.join().unwrap();
    }

    #[test]
    fn expired_script_cannot_leave_a_pending_send_after_a_stall() {
        let (mut bridge, mut host) = Bridge::new();
        host.set_deadline(Instant::now() + Duration::from_millis(15));
        assert!(host.send(b"late").is_err());
        assert!(host.cancellation().load(Ordering::Acquire));
        assert!(bridge.poll().is_err());
        assert!(bridge.write.is_none());
    }

    #[test]
    fn uart_lines_reject_ungranted_and_match_status_to_request() {
        let (mut bridge, mut host) = Bridge::new();
        assert!(host.serial_line(None).is_err());
        bridge.grant_serial_config(&host).unwrap();
        assert!(
            host.serial_line(Some(crate::SerialLineControl::Break(true)))
                .is_err()
        );
        let (tx, rx) = flume::bounded(1);
        let until = Instant::now() + Duration::from_secs(5);
        bridge.line = Some(LineCall::Pending(32, true, tx, until, None));
        let status = crate::SerialLineStatus {
            cts: true,
            dsr: false,
            dcd: true,
            ri: false,
        };
        bridge.serial_lines_read(31, status);
        bridge.serial_completed(31, true);
        assert!(rx.is_empty());
        bridge.serial_lines_read(32, status);
        bridge.serial_completed(32, true);
        assert_eq!(rx.try_recv(), Ok(Ok(Some(status))));
    }

    #[test]
    fn serial_ack_only_wakes_the_granted_host_and_exact_session() {
        let now = Instant::now();
        let key = SessionKey {
            session_id: 21,
            epoch: 3,
        };
        let (mut bridge, mut host) = Bridge::for_route(key, &Route::Default, &Route::Default, now);
        let (_, foreign) = Bridge::new();
        assert!(bridge.grant_serial_config(&foreign).is_err());
        bridge.grant_serial_config(&host).unwrap();
        let cfg = LuaSerialConfig {
            baud_rate: 115200,
            data_bits: 8,
            parity: crate::Parity::None,
            stop_bits: 1,
            flow_control: None,
        };
        host.set_deadline(now + Duration::from_secs(3));
        let (answer, wait) = flume::bounded(1);
        std::thread::scope(|scope| {
            scope.spawn(move || {
                answer.send(host.configure_serial(cfg)).unwrap();
            });
            let horizon = now + Duration::from_secs(2);
            while bridge.serial.is_none() {
                assert!(Instant::now() < horizon, "no request");
                assert!(matches!(bridge.poll().unwrap(), Next::Idle));
                std::thread::sleep(Duration::from_millis(1));
            }
            let Some(SerialCall::Queued(p, reply)) = bridge.serial.take() else {
                panic!("typed request expected")
            };
            assert_eq!(p, cfg);
            bridge.serial = Some(SerialCall::pending(17, p, reply, horizon));
            assert!(matches!(bridge.poll().unwrap(), Next::Idle));
            let mut app = AppService::new();
            app.install_reserved(
                key,
                SendRequest::bytes(vec![]),
                Some(Route::Default),
                Plan::External(Box::new(bridge)),
                now,
                1,
            );
            for (n, event_key, request_id) in
                [(1, key, 18), (1, SessionKey { epoch: 2, ..key }, 17)]
            {
                app.automation.observe(
                    event_key,
                    n,
                    &TransportEvent::CommandCompleted {
                        request_id,
                        result: Ok(()),
                    },
                );
                assert!(wait.is_empty());
                assert!(app.automation.exclusive(key));
            }
            app.automation.observe(
                key,
                2,
                &TransportEvent::CommandCompleted {
                    request_id: 17,
                    result: Ok(()),
                },
            );
            assert_eq!(wait.recv_timeout(Duration::from_secs(1)), Ok(Ok(cfg)));
            let snap = app.automation_snapshot(key).unwrap();
            assert_eq!(
                (snap.submitted, snap.written),
                (0, 0),
                "configuration ACK is not TX"
            );
        });
    }
}
