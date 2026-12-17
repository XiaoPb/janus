//! Packet-aware receive inbox for one run-authorized device route.
//!
//! The application service remains the only transport event consumer. A queue
//! accepts an already-routed event, never opens a device or subscribes itself.

use crate::{
    AppEvent, AppEventKind, AppService, Boundary, BoundedRecvError, BoundedSubscription, Control,
    Direction, EventFilter, Packet, RequestId, Route, SessionKey, TransportEvent, TransportState,
};
use janus_transports::mqtt::MqttQos;
use std::{
    collections::VecDeque,
    num::NonZeroUsize,
    sync::Arc,
    time::{Duration, Instant},
};

const MAX_PACKETS: usize = 256;
const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PacketKind {
    BleNotification,
    MqttMessage,
}

impl PacketKind {
    fn for_route(route: &Route) -> Option<Self> {
        match route {
            Route::Gatt { .. } => Some(Self::BleNotification),
            Route::Topic(topic)
                if !topic.is_empty()
                    && topic.len() <= u16::MAX as usize
                    && !topic.contains(['\0', '#', '+']) =>
            {
                Some(Self::MqttMessage)
            }
            _ => None,
        }
    }

    fn boundary(self) -> Boundary {
        match self {
            Self::BleNotification => Boundary::Notification,
            Self::MqttMessage => Boundary::Message,
        }
    }
}

#[derive(Debug)]
struct Entry {
    timestamp: Instant,
    payload: Arc<[u8]>,
    retain: bool,
    mqtt_qos: Option<MqttQos>,
}

/// Consume complete notifications/publications, or legacy raw bytes, from the
/// same bounded FIFO. The exact route is stored once, not once per packet.
#[derive(Debug)]
pub(crate) struct PacketQueue {
    key: SessionKey,
    route: Route,
    kind: PacketKind,
    watermark: Instant,
    entries: VecDeque<Entry>,
    /// Number of bytes pinned by the entries' backing allocations.
    bytes: usize,
    /// Bytes already consumed from the front entry by a legacy byte read.
    consumed: usize,
}

impl PacketQueue {
    pub(crate) fn new(
        key: SessionKey,
        route: Route,
        watermark: Instant,
    ) -> Result<Self, &'static str> {
        let kind = PacketKind::for_route(&route).ok_or("packet receive requires an exact route")?;
        Ok(Self {
            key,
            route,
            kind,
            watermark,
            entries: VecDeque::new(),
            bytes: 0,
            consumed: 0,
        })
    }

    /// False indicates an unrelated event. Once admitted, a full queue is a
    /// run failure rather than silent packet loss or replacement.
    pub(crate) fn observe(
        &mut self,
        key: SessionKey,
        packet: &Packet,
    ) -> Result<bool, &'static str> {
        if self.key != key
            || self.route != packet.route
            || packet.direction != Direction::Rx
            || packet.boundary != self.kind.boundary()
            || packet.timestamp < self.watermark
        {
            return Ok(false);
        }
        if self.entries.len() >= MAX_PACKETS || packet.payload.len() > MAX_BYTES - self.bytes {
            return Err("script RX overflow");
        }
        self.entries.push_back(Entry {
            timestamp: packet.timestamp,
            payload: packet.payload.clone(),
            retain: packet.retain,
            mqtt_qos: packet.mqtt_qos,
        });
        self.bytes += packet.payload.len();
        Ok(true)
    }

    pub(crate) fn has_bytes(&self) -> bool {
        self.entries.iter().enumerate().any(|(idx, entry)| {
            !entry.retain && entry.payload.len() > if idx == 0 { self.consumed } else { 0 }
        })
    }

    pub(crate) fn read_bytes(&mut self, max: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(max.min(self.bytes - self.consumed));
        while out.len() < max {
            let Some(front) = self.entries.front() else {
                break;
            };
            // Legacy byte readers did not receive MQTT retained replay.
            if front.retain {
                self.pop_front();
                continue;
            }
            let remaining = &front.payload[self.consumed..];
            let take = remaining.len().min(max - out.len());
            out.extend_from_slice(&remaining[..take]);
            self.consumed += take;
            if self.consumed == front.payload.len() {
                self.pop_front();
            }
        }
        out
    }

    /// Return a single original packet. A prior partial raw read is reported
    /// rather than misrepresenting the remaining suffix as a complete packet.
    pub(crate) fn take_until(
        &mut self,
        kind: PacketKind,
        until: Instant,
    ) -> Result<Option<Packet>, &'static str> {
        if kind != self.kind {
            return Err("packet kind does not match device route");
        }
        if self.consumed != 0 {
            return Err("finish the partial raw read before reading packets");
        }
        if self
            .entries
            .front()
            .is_some_and(|entry| entry.timestamp > until)
        {
            return Ok(None);
        }
        Ok(self.pop_front().map(|entry| Packet {
            timestamp: entry.timestamp,
            direction: Direction::Rx,
            route: self.route.clone(),
            boundary: self.kind.boundary(),
            payload: entry.payload,
            retain: entry.retain,
            mqtt_qos: entry.mqtt_qos,
        }))
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.bytes = 0;
        self.consumed = 0;
    }

    fn pop_front(&mut self) -> Option<Entry> {
        let entry = self.entries.pop_front()?;
        self.bytes -= entry.payload.len();
        self.consumed = 0;
        Some(entry)
    }
}

const ACK_WINDOW: Duration = Duration::from_secs(5);
const SUBSCRIPTION_EVENTS: NonZeroUsize = NonZeroUsize::new(16).unwrap();

type SubResult = Result<MqttQos, &'static str>;

enum SubscriptionState {
    Waiting {
        events: BoundedSubscription,
        grant: Option<MqttQos>,
    },
    Done(SubResult),
}

/// SUBACK admission for a single exact topic on a provisional Lua connection.
/// Poll from the app's regular event pump. Failure does not itself close the
/// transport: the caller still owns and must retire the provisional connection.
pub struct LuaMqttRxSubscription {
    key: SessionKey,
    request_id: RequestId,
    wanted: MqttQos,
    deadline: Instant,
    state: SubscriptionState,
}

impl AppService {
    /// The caller must own the provisional connection and have separately
    /// authorized this concrete RX topic for the current run.
    pub fn begin_lua_mqtt_rx(
        &mut self,
        key: SessionKey,
        route: &Route,
        qos: MqttQos,
        deadline: Instant,
    ) -> Result<LuaMqttRxSubscription, &'static str> {
        let Route::Topic(topic) = route else {
            return Err("invalid MQTT RX topic grant");
        };
        if PacketKind::for_route(route) != Some(PacketKind::MqttMessage)
            || topic.starts_with("$share/")
            || topic.starts_with("$queue/")
        {
            return Err("invalid MQTT RX topic grant");
        }
        let now = Instant::now();
        if now >= deadline {
            return Err("MQTT SUBACK timeout");
        }
        if self.mqtt_version(key).is_none()
            || !self
                .live_session(key)
                .is_some_and(|live| live.state == TransportState::Open)
            || self
                .automation_snapshot(key)
                .is_some_and(|active| active.active())
        {
            return Err("MQTT session unavailable");
        }
        let events = self.event_bus().subscribe_bounded(
            EventFilter::device(key.session_id).event_kind(AppEventKind::Transport),
            SUBSCRIPTION_EVENTS,
        );
        let request_id = self
            .execute(key, Control::MqttSubscribe(topic.clone(), qos))
            .map_err(|_| "MQTT subscription unavailable")?;
        Ok(LuaMqttRxSubscription {
            key,
            request_id,
            wanted: qos,
            deadline: deadline.min(now + ACK_WINDOW),
            state: SubscriptionState::Waiting {
                events,
                grant: None,
            },
        })
    }
}

impl LuaMqttRxSubscription {
    /// None means the exact request still awaits its SUBACK and completion.
    /// A negative acknowledgment, event loss or session close fails closed.
    pub fn try_complete(&mut self) -> Result<Option<MqttQos>, &'static str> {
        let result = match &mut self.state {
            SubscriptionState::Done(result) => return result.map(Some),
            SubscriptionState::Waiting { events, grant } => Self::observe(
                self.key,
                self.request_id,
                self.wanted,
                self.deadline,
                events,
                grant,
            ),
        };
        match result {
            Ok(None) => Ok(None),
            Ok(Some(qos)) => {
                self.state = SubscriptionState::Done(Ok(qos));
                Ok(Some(qos))
            }
            Err(reason) => {
                self.state = SubscriptionState::Done(Err(reason));
                Err(reason)
            }
        }
    }

    fn observe(
        key: SessionKey,
        request: RequestId,
        wanted: MqttQos,
        deadline: Instant,
        events: &BoundedSubscription,
        grant: &mut Option<MqttQos>,
    ) -> Result<Option<MqttQos>, &'static str> {
        if Instant::now() >= deadline {
            return Err("MQTT SUBACK timeout");
        }
        // Bound one call's work even if new events arrive continuously.
        for _ in 0..SUBSCRIPTION_EVENTS.get() {
            let event = match events.try_recv() {
                Ok(event) => event,
                Err(BoundedRecvError::Empty) => return Ok(None),
                Err(BoundedRecvError::Closed | BoundedRecvError::Lagged { .. }) => {
                    return Err("MQTT subscription event stream lost");
                }
            };
            let AppEvent::Transport { session, event, .. } = event else {
                continue;
            };
            if session != key {
                continue;
            }
            match event {
                TransportEvent::MqttSubscriptionGranted { request_id, qos }
                    if request_id == request =>
                {
                    if qos > wanted || grant.replace(qos).is_some() {
                        return Err("invalid MQTT SUBACK");
                    }
                }
                TransportEvent::CommandCompleted { request_id, result }
                    if request_id == request =>
                {
                    result.map_err(|_| "MQTT subscription rejected")?;
                    return grant.map(Some).ok_or("missing MQTT SUBACK");
                }
                TransportEvent::Error(_)
                | TransportEvent::Closing
                | TransportEvent::Closed { .. } => {
                    return Err("MQTT session unavailable");
                }
                _ => {}
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const KEY: SessionKey = SessionKey {
        session_id: 7,
        epoch: 2,
    };

    impl PacketQueue {
        fn take(&mut self, kind: PacketKind) -> Result<Option<Packet>, &'static str> {
            self.take_until(kind, Instant::now() + Duration::from_millis(20))
        }
    }

    fn subscription_ticket(bus: &crate::EventBus, key: SessionKey) -> LuaMqttRxSubscription {
        LuaMqttRxSubscription {
            key,
            request_id: 41,
            wanted: MqttQos::AtLeastOnce,
            deadline: Instant::now() + Duration::from_secs(3),
            state: SubscriptionState::Waiting {
                events: bus.subscribe_bounded(
                    EventFilter::device(key.session_id).event_kind(AppEventKind::Transport),
                    SUBSCRIPTION_EVENTS,
                ),
                grant: None,
            },
        }
    }

    fn publish_event(bus: &crate::EventBus, session: SessionKey, event: TransportEvent) {
        bus.publish(AppEvent::Transport {
            session,
            sequence: 1,
            event,
        });
    }

    #[test]
    fn subscription_requires_matching_grant_then_completion() {
        let bus = crate::EventBus::default();
        let mut ticket = subscription_ticket(&bus, KEY);
        let stale = SessionKey { epoch: 1, ..KEY };
        publish_event(
            &bus,
            stale,
            TransportEvent::MqttSubscriptionGranted {
                request_id: 41,
                qos: MqttQos::AtMostOnce,
            },
        );
        publish_event(
            &bus,
            KEY,
            TransportEvent::MqttSubscriptionGranted {
                request_id: 99,
                qos: MqttQos::AtMostOnce,
            },
        );
        assert_eq!(ticket.try_complete(), Ok(None));
        publish_event(
            &bus,
            KEY,
            TransportEvent::CommandCompleted {
                request_id: 41,
                result: Ok(()),
            },
        );
        assert_eq!(ticket.try_complete(), Err("missing MQTT SUBACK"));
    }

    #[test]
    fn subscription_fails_on_excessive_qos_disconnect_lag_or_deadline() {
        let bus = crate::EventBus::default();
        let mut ticket = subscription_ticket(&bus, KEY);
        publish_event(
            &bus,
            KEY,
            TransportEvent::MqttSubscriptionGranted {
                request_id: 41,
                qos: MqttQos::ExactlyOnce,
            },
        );
        assert_eq!(ticket.try_complete(), Err("invalid MQTT SUBACK"));

        let mut ticket = subscription_ticket(&bus, KEY);
        publish_event(&bus, KEY, TransportEvent::Closing);
        assert_eq!(ticket.try_complete(), Err("MQTT session unavailable"));

        let mut ticket = subscription_ticket(&bus, KEY);
        for _ in 0..=SUBSCRIPTION_EVENTS.get() {
            publish_event(&bus, KEY, TransportEvent::Opened);
        }
        assert_eq!(
            ticket.try_complete(),
            Err("MQTT subscription event stream lost")
        );

        let mut ticket = subscription_ticket(&bus, KEY);
        ticket.deadline = Instant::now();
        assert_eq!(ticket.try_complete(), Err("MQTT SUBACK timeout"));
    }

    fn topic() -> Route {
        Route::Topic("lab//results".into())
    }

    fn gatt() -> Route {
        Route::Gatt {
            service: 0x0123,
            characteristic: 0x4567,
        }
    }

    fn publication(now: Instant, payload: &[u8]) -> Packet {
        Packet {
            timestamp: now,
            direction: Direction::Rx,
            route: topic(),
            boundary: Boundary::Message,
            payload: Arc::from(payload),
            retain: false,
            mqtt_qos: Some(MqttQos::AtLeastOnce),
        }
    }

    #[test]
    fn mqtt_packets_keep_boundaries_order_and_metadata_even_with_empty_payload() {
        let now = Instant::now();
        let mut q = PacketQueue::new(KEY, topic(), now).unwrap();
        let a = Packet {
            retain: true,
            ..publication(now, b"")
        };
        let b = Packet {
            timestamp: now + Duration::from_millis(1),
            retain: false,
            mqtt_qos: Some(MqttQos::ExactlyOnce),
            ..publication(now, b"\x00\xff")
        };
        assert_eq!(q.observe(KEY, &a), Ok(true));
        assert!(!q.has_bytes());
        assert_eq!(q.observe(KEY, &b), Ok(true));
        assert!(q.take(PacketKind::BleNotification).is_err());
        assert_eq!(q.take(PacketKind::MqttMessage), Ok(Some(a)));
        let observed = q.take(PacketKind::MqttMessage).unwrap().unwrap();
        assert!(Arc::ptr_eq(&b.payload, &observed.payload));
        assert_eq!(observed, b);
        assert_eq!(q.take(PacketKind::MqttMessage), Ok(None));
    }

    #[test]
    fn rejects_old_epoch_other_session_wrong_route_tx_and_stale_packets() {
        let now = Instant::now();
        let mut q = PacketQueue::new(KEY, gatt(), now).unwrap();
        let accepted = Packet {
            boundary: Boundary::Notification,
            route: gatt(),
            retain: false,
            mqtt_qos: None,
            ..publication(now, b"rx")
        };
        let other = SessionKey {
            session_id: 5,
            ..KEY
        };
        let stale = SessionKey { epoch: 1, ..KEY };
        let wrong_route = Route::Gatt {
            service: 0x123,
            characteristic: 0x890,
        };
        assert_eq!(q.observe(other, &accepted), Ok(false));
        assert_eq!(q.observe(stale, &accepted), Ok(false));
        for packet in [
            Packet {
                route: wrong_route,
                ..accepted.clone()
            },
            Packet {
                timestamp: now - Duration::from_millis(1),
                ..accepted.clone()
            },
            Packet {
                direction: Direction::Tx,
                ..accepted.clone()
            },
            Packet {
                boundary: Boundary::Stream,
                ..accepted.clone()
            },
        ] {
            assert_eq!(q.observe(KEY, &packet), Ok(false));
        }
        assert_eq!(q.take(PacketKind::BleNotification), Ok(None));
        assert_eq!(q.observe(KEY, &accepted), Ok(true));
        assert_eq!(q.take(PacketKind::BleNotification), Ok(Some(accepted)));
    }

    #[test]
    fn rejects_wildcard_and_stream_routes() {
        let now = Instant::now();
        for route in [
            Route::Default,
            Route::Topic("".into()),
            Route::Topic("+/results".into()),
            Route::Topic("lab/#".into()),
            Route::Topic("lab/\0".into()),
        ] {
            assert!(PacketQueue::new(KEY, route, now).is_err());
        }
    }

    #[test]
    fn raw_and_typed_reads_share_storage_and_never_return_a_truncated_packet() {
        let now = Instant::now();
        let mut q = PacketQueue::new(KEY, topic(), now).unwrap();
        let a = publication(now, b"abc");
        let b = publication(now, b"def");
        q.observe(KEY, &a).unwrap();
        q.observe(KEY, &b).unwrap();
        assert_eq!(q.read_bytes(1), b"a");
        assert!(q.take(PacketKind::MqttMessage).is_err());
        assert_eq!(q.read_bytes(2), b"bc");
        assert_eq!(q.take(PacketKind::MqttMessage), Ok(Some(b)));
        assert!(!q.has_bytes());
    }

    #[test]
    fn retained_replay_is_typed_only_and_late_packets_survive_for_the_next_read() {
        let now = Instant::now();
        let mut q = PacketQueue::new(KEY, topic(), now).unwrap();
        let replay = Packet {
            retain: true,
            ..publication(now, b"old")
        };
        let late = publication(now + Duration::from_millis(1), b"new");
        q.observe(KEY, &replay).unwrap();
        assert!(!q.has_bytes());
        q.observe(KEY, &late).unwrap();
        assert_eq!(
            q.take_until(PacketKind::MqttMessage, now),
            Ok(Some(replay.clone()))
        );
        assert_eq!(q.take_until(PacketKind::MqttMessage, now), Ok(None));
        assert_eq!(
            q.take_until(PacketKind::MqttMessage, late.timestamp),
            Ok(Some(late))
        );
        q.observe(KEY, &replay).unwrap();
        q.observe(KEY, &publication(now, b"current")).unwrap();
        assert_eq!(q.read_bytes(32), b"current");
    }

    #[test]
    fn caps_empty_records_and_pinned_bytes() {
        let now = Instant::now();
        let mut q = PacketQueue::new(KEY, topic(), now).unwrap();
        let large = publication(now, &vec![0; MAX_BYTES]);
        let empty = publication(now, b"");
        q.observe(KEY, &large).unwrap();
        assert_eq!(q.read_bytes(MAX_BYTES - 1).len(), MAX_BYTES - 1);
        assert_eq!(
            q.observe(KEY, &publication(now, b"x")),
            Err("script RX overflow")
        );
        assert_eq!(q.read_bytes(1), [0]);
        for _ in 0..MAX_PACKETS {
            assert_eq!(q.observe(KEY, &empty), Ok(true));
        }
        assert_eq!(q.observe(KEY, &empty), Err("script RX overflow"));
        assert_eq!(q.take(PacketKind::MqttMessage), Ok(Some(empty.clone())));
        assert_eq!(q.observe(KEY, &empty), Ok(true));
    }
}
