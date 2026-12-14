use std::{
    collections::VecDeque,
    num::NonZeroUsize,
    sync::{Arc, Mutex, Weak, mpsc},
};

use janus_core::{DeviceId, DeviceStatus, Direction, Error, Frame, TransportType};

#[derive(Clone, Debug, PartialEq)]
pub enum AppEvent {
    /// Ordered, lossless at source. Use a bounded subscription for live views.
    Transport {
        session: janus_core::SessionKey,
        sequence: u64,
        event: crate::TransportEvent,
    },
    Connected {
        device_id: DeviceId,
        transport: TransportType,
    },
    Disconnected {
        device_id: DeviceId,
        reason: String,
    },
    FrameReceived {
        device_id: DeviceId,
        frame: Frame,
    },
    TextLine {
        device_id: DeviceId,
        line: String,
        direction: Direction,
    },
    PlotPoint {
        device_id: DeviceId,
        channel: String,
        ts: f64,
        value: f64,
        generation: u64,
    },
    Error {
        device_id: DeviceId,
        error: Error,
    },
    Status {
        device_id: DeviceId,
        status: DeviceStatus,
    },
}

impl AppEvent {
    fn device_id(&self) -> DeviceId {
        match self {
            Self::Transport { session, .. } => session.session_id,
            Self::Connected { device_id, .. }
            | Self::Disconnected { device_id, .. }
            | Self::FrameReceived { device_id, .. }
            | Self::TextLine { device_id, .. }
            | Self::PlotPoint { device_id, .. }
            | Self::Error { device_id, .. }
            | Self::Status { device_id, .. } => *device_id,
        }
    }

    fn kind(&self) -> AppEventKind {
        match self {
            Self::Transport { .. } => AppEventKind::Transport,
            Self::Connected { .. } => AppEventKind::Connected,
            Self::Disconnected { .. } => AppEventKind::Disconnected,
            Self::FrameReceived { .. } => AppEventKind::FrameReceived,
            Self::TextLine { .. } => AppEventKind::TextLine,
            Self::PlotPoint { .. } => AppEventKind::PlotPoint,
            Self::Error { .. } => AppEventKind::Error,
            Self::Status { .. } => AppEventKind::Status,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppEventKind {
    Transport,
    Connected,
    Disconnected,
    FrameReceived,
    TextLine,
    PlotPoint,
    Error,
    Status,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EventFilter {
    device_id: Option<DeviceId>,
    event_kind: Option<AppEventKind>,
}

impl EventFilter {
    pub fn all() -> Self {
        Self::default()
    }

    pub fn device(device_id: DeviceId) -> Self {
        Self {
            device_id: Some(device_id),
            event_kind: None,
        }
    }

    pub fn event_kind(mut self, event_kind: AppEventKind) -> Self {
        self.event_kind = Some(event_kind);
        self
    }

    fn matches(&self, event: &AppEvent) -> bool {
        self.device_id.is_none_or(|id| id == event.device_id())
            && self.event_kind.is_none_or(|kind| kind == event.kind())
    }
}

enum Delivery {
    Legacy(mpsc::Sender<AppEvent>),
    Bounded(Weak<Mutex<Mailbox>>),
}

type Subscriber = (EventFilter, Delivery);

struct Mailbox {
    capacity: NonZeroUsize,
    pending: VecDeque<AppEvent>,
    dropped: u64,
    lagged: bool,
}

impl Mailbox {
    fn offer(&mut self, event: &AppEvent) {
        if self.lagged || self.pending.len() == self.capacity.get() {
            self.lagged = true;
            self.dropped = self
                .dropped
                .saturating_add(self.pending.len() as u64)
                .saturating_add(1);
            self.pending.clear();
        } else {
            self.pending.push_back(event.clone());
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundedRecvError {
    Empty,
    Closed,
    /// The stream is invalid. Count includes discarded backlog and all
    /// matching events rejected since, cumulative across recoveries.
    Lagged {
        dropped: u64,
    },
}

/// A bounded live view, not a reliable recorder. Overflow invalidates the
/// whole view rather than replaying stale connection state after a lost
/// transition. No subscriber-controlled callback runs under a bus lock.
pub struct BoundedSubscription {
    mailbox: Arc<Mutex<Mailbox>>,
    bus: Weak<Mutex<Vec<Subscriber>>>,
}

impl BoundedSubscription {
    pub fn try_recv(&self) -> Result<AppEvent, BoundedRecvError> {
        let mut state = self.mailbox.lock().expect("mailbox poisoned");
        if state.lagged {
            return Err(BoundedRecvError::Lagged {
                dropped: state.dropped,
            });
        }
        state.pending.pop_front().ok_or_else(|| {
            if self.bus.strong_count() == 0 {
                BoundedRecvError::Closed
            } else {
                BoundedRecvError::Empty
            }
        })
    }

    /// Lifetime number of lost matching events (saturating).
    pub fn dropped(&self) -> u64 {
        self.mailbox.lock().expect("mailbox poisoned").dropped
    }

    /// Resume admission and return the cumulative loss at this boundary.
    /// Invalidate local state first, then call this BEFORE fetching a new
    /// authoritative snapshot. Events during refresh are queued; reconcile
    /// duplicates by generation/version or re-query state on notifications.
    /// Repeat on renewed lag. There is no atomic snapshot or history replay.
    pub fn resume_for_snapshot(&mut self) -> u64 {
        let mut state = self.mailbox.lock().expect("mailbox poisoned");
        state.lagged = false;
        state.dropped
    }
}

#[derive(Clone, Default)]
pub struct EventBus {
    subscribers: Arc<Mutex<Vec<Subscriber>>>,
}

impl EventBus {
    pub fn subscribe(&self, filter: EventFilter) -> mpsc::Receiver<AppEvent> {
        let (sender, receiver) = mpsc::channel();
        self.subscribers
            .lock()
            .expect("event bus lock poisoned")
            .push((filter, Delivery::Legacy(sender)));
        receiver
    }

    /// Opt-in FIFO bounded by matching event count, not bytes. Producers
    /// never wait for queue space; only short bookkeeping locks are shared.
    /// The first overflow discards backlog plus the incoming event and
    /// latches Lagged until explicit resynchronization.
    pub fn subscribe_bounded(
        &self,
        filter: EventFilter,
        capacity: NonZeroUsize,
    ) -> BoundedSubscription {
        let mailbox = Arc::new(Mutex::new(Mailbox {
            capacity,
            pending: VecDeque::new(),
            dropped: 0,
            lagged: false,
        }));
        self.subscribers
            .lock()
            .expect("event bus lock poisoned")
            .push((filter, Delivery::Bounded(Arc::downgrade(&mailbox))));
        BoundedSubscription {
            mailbox,
            bus: Arc::downgrade(&self.subscribers),
        }
    }

    pub fn publish(&self, event: AppEvent) {
        self.subscribers
            .lock()
            .expect("event bus lock poisoned")
            .retain(|(filter, subscriber)| match subscriber {
                Delivery::Legacy(tx) => !filter.matches(&event) || tx.send(event.clone()).is_ok(),
                Delivery::Bounded(weak) => weak.upgrade().is_some_and(|mailbox| {
                    if filter.matches(&event) {
                        mailbox.lock().expect("mailbox poisoned").offer(&event);
                    }
                    true
                }),
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_line(device_id: DeviceId) -> AppEvent {
        AppEvent::TextLine {
            device_id,
            line: "stub line".to_owned(),
            direction: Direction::Rx,
        }
    }

    #[test]
    fn filter_limits_events_by_device_and_kind() {
        let bus = EventBus::default();
        let receiver = bus.subscribe(EventFilter::device(7).event_kind(AppEventKind::TextLine));

        bus.publish(text_line(8));
        bus.publish(AppEvent::Connected {
            device_id: 7,
            transport: TransportType::Serial,
        });
        bus.publish(text_line(7));

        assert_eq!(receiver.try_iter().collect::<Vec<_>>(), vec![text_line(7)]);
    }

    #[test]
    fn publish_delivers_to_every_matching_subscriber() {
        let bus = EventBus::default();
        let first = bus.subscribe(EventFilter::all());
        let second = bus.subscribe(EventFilter::device(7));
        let event = text_line(7);

        bus.publish(event.clone());

        assert_eq!(first.try_recv(), Ok(event.clone()));
        assert_eq!(second.try_recv(), Ok(event));
    }

    #[test]
    fn publish_removes_disconnected_subscribers() {
        let bus = EventBus::default();
        let receiver = bus.subscribe(EventFilter::all());
        drop(receiver);

        bus.publish(text_line(7));

        assert!(bus.subscribers.lock().unwrap().is_empty());
    }

    #[test]
    fn slow_view_invalidates_stale_state_without_stalling_fast_view() {
        let bus = EventBus::default();
        let fast = bus.subscribe_bounded(EventFilter::all(), NonZeroUsize::MIN);
        let mut slow = bus.subscribe_bounded(EventFilter::device(7), NonZeroUsize::MIN);
        let emit = |event: AppEvent| {
            bus.publish(event.clone());
            assert_eq!(fast.try_recv(), Ok(event));
        };
        emit(AppEvent::Connected {
            device_id: 7,
            transport: TransportType::Serial,
        });
        emit(text_line(8));
        assert_eq!(slow.dropped(), 0);
        emit(AppEvent::Disconnected {
            device_id: 7,
            reason: "closed".into(),
        });
        assert_eq!(
            slow.try_recv(),
            Err(BoundedRecvError::Lagged { dropped: 2 })
        );
        for _ in 0..1000 {
            emit(text_line(7));
        }
        emit(text_line(8));
        assert_eq!(
            slow.try_recv(),
            Err(BoundedRecvError::Lagged { dropped: 1002 })
        );
        assert_eq!(slow.resume_for_snapshot(), 1002);
        assert_eq!(slow.try_recv(), Err(BoundedRecvError::Empty));
        emit(text_line(7));
        assert_eq!(slow.try_recv(), Ok(text_line(7)));
        emit(text_line(7));
        emit(text_line(7));
        assert_eq!(
            slow.try_recv(),
            Err(BoundedRecvError::Lagged { dropped: 1004 })
        );
        assert_eq!(fast.dropped(), 0);
    }

    #[test]
    fn recovery_buffers_during_snapshot_and_closes_after_fifo_drain() {
        let bus = EventBus::default();
        let mut sub = bus.subscribe_bounded(EventFilter::all(), NonZeroUsize::new(2).unwrap());
        for id in 1..=3 {
            bus.publish(text_line(id));
        }
        assert_eq!(sub.resume_for_snapshot(), 3);
        // Simulate an authoritative state read after reconnect. The
        // queued notification overlaps the snapshot and must be idempotent.
        let mut source_online = true;
        let connected = AppEvent::Connected {
            device_id: 7,
            transport: TransportType::Serial,
        };
        bus.publish(connected.clone());
        let mut view_online = source_online;
        source_online = false;
        let disconnected = AppEvent::Disconnected {
            device_id: 7,
            reason: "closed".into(),
        };
        bus.publish(disconnected.clone());
        drop(bus);
        assert!(view_online);
        for expected in [connected, disconnected] {
            let event = sub.try_recv().unwrap();
            assert_eq!(event, expected);
            view_online = matches!(event, AppEvent::Connected { .. });
        }
        assert_eq!(sub.try_recv(), Err(BoundedRecvError::Closed));
        assert_eq!(view_online, source_online);
        assert_eq!(sub.dropped(), 3);
    }

    #[test]
    fn dropped_bounded_receiver_pruned_even_on_nonmatching_publish() {
        let bus = EventBus::default();
        drop(bus.subscribe_bounded(EventFilter::device(7), NonZeroUsize::MIN));
        bus.publish(text_line(8));
        assert!(bus.subscribers.lock().unwrap().is_empty());
    }
}
