//! Worker owns no transport. One outstanding request; writes complete on the matching TX.
use super::*;
use crate::lua_protocol::{Invocation, Operation, State};
use crate::lua_transport::{PacketKind, PacketQueue};
use flume::{Receiver, Sender};
use janus_transports::mqtt::MqttQos;
use serde_json::Value;
enum Request {
    Protocol(Invocation),
    Send(Vec<u8>, Sender<u64>),
    PublishMqtt(Vec<u8>, MqttQos, bool, Sender<u64>),
    Read(usize, Instant, Sender<Vec<u8>>),
    ReadPacket(PacketKind, Instant, PacketReply),
    Finish(Result<(), String>),
}
type PacketReply = Sender<Result<Option<Packet>, &'static str>>;

pub struct ExternalHost {
    pub(crate) protocol_state: State,
    deadline: Arc<std::sync::OnceLock<Instant>>,
    requests: Sender<Request>,
    cancel: Arc<AtomicBool>,
    mqtt_tx: Option<String>,
}
pub(super) struct Bridge {
    pub(super) protocol: Option<Invocation>,
    protocol_owner: Option<(crate::StreamBinding, u64)>,
    deadline: Arc<std::sync::OnceLock<Instant>>,
    requests: Receiver<Request>,
    pub(super) cancel: Arc<AtomicBool>,
    read: Option<PendingRead>,
    write: Option<Sender<u64>>,
    bytes: VecDeque<u8>,
    packets: Option<PacketQueue>,
    mqtt_options: Option<(MqttQos, bool)>,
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
    pub(crate) fn invoke_protocol(&mut self, op: Operation) -> Result<Value, String> {
        let (tx, rx) = flume::bounded(1);
        self.requests
            .try_send(Request::Protocol(Invocation { op, tx }))
            .map_err(|_| "host unavailable")?;
        self.wait(rx)?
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
        let deadline = Arc::new(std::sync::OnceLock::new());
        let cancel = Arc::new(AtomicBool::new(false));
        (
            Self {
                deadline: deadline.clone(),
                requests: rx,
                cancel: cancel.clone(),
                protocol: None,
                protocol_owner: None,
                read: None,
                write: None,
                bytes: Default::default(),
                packets: None,
                mqtt_options: None,
            },
            ExternalHost {
                deadline,
                protocol_state: State::default(),
                requests: tx,
                cancel,
                mqtt_tx: None,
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
    pub(super) fn take_mqtt_options(&mut self) -> Option<(MqttQos, bool)> {
        self.mqtt_options.take()
    }
    pub(super) fn accepts_retained_packets(&self) -> bool {
        self.packets.is_some()
    }
    pub(super) fn receive(&mut self, key: SessionKey, packet: &Packet) -> Result<(), String> {
        if let Some(packets) = &mut self.packets {
            packets.observe(key, packet)?;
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
    pub(super) fn poll_protocol(
        &mut self,
        service: &mut AppService,
        b: Option<crate::StreamBinding>,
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
            // Reading the already configured parser consumes RX rather than
            // retaining a second copy of the same stream in the raw FIFO.
            if matches!(call.op, Operation::Frame { .. }) {
                self.bytes.clear();
                if let Some(packets) = &mut self.packets {
                    let _ = packets.read_bytes(WINDOW);
                }
            }
            match call.poll(service, b, tx, rx) {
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
    pub(super) fn poll(&mut self) -> Result<Next, String> {
        self.check()?;
        if self.protocol.is_some() {
            return Ok(Next::Idle);
        }
        if self.read.is_none() {
            match self.requests.try_recv() {
                Ok(Request::Send(bytes, tx)) => {
                    self.write = Some(tx);
                    return Ok(Next::Send(bytes));
                }
                Ok(Request::PublishMqtt(bytes, qos, retain, tx)) => {
                    self.mqtt_options = Some((qos, retain));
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
}
