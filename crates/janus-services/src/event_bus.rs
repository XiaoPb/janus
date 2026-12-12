use std::sync::{Arc, Mutex, mpsc};

use janus_core::{DeviceId, DeviceStatus, Direction, Error, Frame, TransportType};

#[derive(Clone, Debug, PartialEq)]
pub enum AppEvent {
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

type Subscriber = (EventFilter, mpsc::Sender<AppEvent>);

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
            .push((filter, sender));
        receiver
    }

    pub fn publish(&self, event: AppEvent) {
        self.subscribers
            .lock()
            .expect("event bus lock poisoned")
            .retain(|(filter, subscriber)| {
                if filter.matches(&event) {
                    subscriber.send(event.clone()).is_ok()
                } else {
                    true
                }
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
}
