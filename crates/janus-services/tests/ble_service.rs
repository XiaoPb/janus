#![cfg(feature = "ble-native")]
use futures_util::{Stream, StreamExt, stream};
use janus_services::{AppEvent, AppService, EventFilter, ServiceMode, TransportType, ble::*};
use janus_transports::TransportError;
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

type R<T> = Result<T, TransportError>;
const RX: Path = Path {
    service: 1,
    characteristic: 9,
};
const TX: Path = Path {
    service: 2,
    characteristic: 9,
};
fn config() -> BleConfig<u8> {
    BleConfig {
        id: 8,
        rx: RX,
        tx: TX,
        without_response: false,
    }
}
type Gate = std::sync::Arc<std::sync::Mutex<mpsc::Receiver<()>>>;
struct Fake(mpsc::Sender<()>, Option<Gate>);
impl BleBackend for Fake {
    type Id = u8;
    type Connection = Self;
    async fn advertisements(&self) -> R<impl Stream<Item = Advertisement<u8>> + '_> {
        Err::<stream::Empty<_>, _>(TransportError::Operation("unexpected scan".into()))
    }
    async fn connect(&self, id: &u8) -> R<Self> {
        assert_eq!(*id, 8);
        Ok(Self(self.0.clone(), self.1.clone()))
    }
}
impl Gatt for Fake {
    async fn discover(&mut self) -> R<Vec<Channel>> {
        Ok([RX, TX]
            .map(|path| Channel {
                path,
                notify: path == RX,
                write: path == TX,
                write_without_response: false,
            })
            .to_vec())
    }
    async fn subscribe(&self, rx: Path) -> R<impl Stream<Item = R<Vec<u8>>> + '_> {
        assert_eq!(rx, RX);
        Ok(stream::iter([Ok(b"temp=3\n".to_vec())]).chain(stream::pending()))
    }
    async fn write(&self, tx: Path, data: &[u8], without_response: bool) -> R<()> {
        assert_eq!(tx, TX);
        assert!(!without_response);
        if data == b"fail" {
            return Err(TransportError::Operation("write rejected".into()));
        }
        assert_eq!(data, b"go");
        Ok(())
    }
    async fn disconnect(self) -> R<()> {
        if let Some(gate) = self.1 {
            // The test intentionally stalls the worker until drop has returned.
            gate.lock().unwrap().recv_timeout(WAIT).unwrap();
        }
        self.0.send(()).unwrap();
        Ok(())
    }
}
const WAIT: Duration = Duration::from_secs(3);
#[test]
fn service_routes_notifications_and_confirmed_writes_then_drains_close() {
    let (tx, closed) = mpsc::channel();
    let mut app = AppService::new();
    let events = app.subscribe(EventFilter::all());
    let ticket = app.begin_ble(Fake(tx, None), config()).unwrap();
    let end = Instant::now() + WAIT;
    let ready = loop {
        assert!(Instant::now() < end);
        if let Ok(r) = ticket.try_recv() {
            break r.unwrap();
        }
        thread::yield_now()
    };
    let id = app.attach_ble(ready).unwrap();
    let live = app.live_session(app.session_key(id).unwrap()).unwrap();
    assert_eq!(
        live.capabilities.boundary,
        janus_services::Boundary::Notification
    );
    assert!(matches!(
        live.capabilities.rx,
        janus_services::Route::Gatt { .. }
    ));
    assert!(!live.capabilities.topics);
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(),AppEvent::Connected{device_id,transport:TransportType::BleNative} if device_id==id)
    );
    app.send(id, b"go").unwrap();
    let (mut rx, mut sent, mut plot) = (false, false, false);
    while !(rx && sent && plot) {
        assert!(Instant::now() < end);
        app.pump();
        for e in events.try_iter() {
            match e {
                AppEvent::FrameReceived { device_id, frame } => {
                    assert_eq!(device_id, id);
                    match frame.raw.as_slice() {
                        b"go" => {
                            assert_eq!(frame.channel, format!("ble/{:032x}/{:032x}/tx", 2, 9));
                            sent = true
                        }
                        b"temp=3\n" => {
                            assert_eq!(frame.channel, format!("ble/{:032x}/{:032x}/rx", 1, 9));
                            rx = true
                        }
                        _ => panic!(),
                    }
                }
                AppEvent::PlotPoint { channel, value, .. } => {
                    assert_eq!(channel, "temp");
                    assert_eq!(value, 3.);
                    plot = true
                }
                _ => {}
            }
        }
        thread::yield_now();
    }
    assert_eq!(app.devices_stats(id), Some((7, 2)));
    app.disconnect(id).unwrap();
    assert!(app.send(id, b"go").is_err());
    closed.recv_timeout(WAIT).unwrap();
    while app.is_connected(id) {
        assert!(Instant::now() < end);
        app.pump();
        thread::yield_now();
    }
    app.pump();
    assert_eq!(
        events
            .try_iter()
            .filter(|e| matches!(e, AppEvent::Disconnected { .. }))
            .count(),
        1
    );
}
#[test]
fn no_mock_access_invalid_paths_and_abandonment_leave_no_connection() {
    let (tx, closed) = mpsc::channel();
    assert!(
        AppService::with_mode(ServiceMode::Mock)
            .begin_ble(Fake(tx.clone(), None), config())
            .is_err()
    );
    let app = AppService::new();
    let events = app.subscribe(EventFilter::all());
    let cfg = BleConfig { tx: RX, ..config() };
    assert!(
        app.begin_ble(Fake(tx.clone(), None), cfg)
            .unwrap()
            .recv_timeout(WAIT)
            .unwrap()
            .is_err()
    );
    closed.recv_timeout(WAIT).unwrap();
    drop(app.begin_ble(Fake(tx, None), config()).unwrap());
    closed.recv_timeout(WAIT).unwrap();
    assert!(events.try_recv().is_err());
}

#[test]
fn failed_gatt_write_is_reported_once_before_disconnect() {
    let (tx, closed) = mpsc::channel();
    let mut app = AppService::new();
    let events = app.subscribe(EventFilter::all());
    let ready = app
        .begin_ble(Fake(tx, None), config())
        .unwrap()
        .recv_timeout(WAIT)
        .unwrap()
        .unwrap();
    let id = app.attach_ble(ready).unwrap();
    app.send(id, b"fail").unwrap();
    closed.recv_timeout(WAIT).unwrap();
    let end = Instant::now() + WAIT;
    while app.is_connected(id) {
        assert!(Instant::now() < end);
        app.pump();
        thread::yield_now();
    }
    app.pump();
    let terminal: Vec<_> = events
        .try_iter()
        .filter(|e| matches!(e, AppEvent::Error { .. } | AppEvent::Disconnected { .. }))
        .collect();
    assert!(
        matches!(&terminal[..],[AppEvent::Error{device_id,error},AppEvent::Disconnected{device_id:closed_id,..}] if *device_id==id && *closed_id==id && error.to_string().contains("write rejected")),
        "{terminal:?}"
    );
}

#[test]
fn dropping_pending_or_attached_session_does_not_wait_for_gatt_cleanup() {
    for attach in [false, true] {
        let (tx, closed) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let mut app = AppService::new();
        let ready = app
            .begin_ble(
                Fake(tx, Some(std::sync::Arc::new(std::sync::Mutex::new(gate)))),
                config(),
            )
            .unwrap()
            .recv_timeout(WAIT)
            .unwrap()
            .unwrap();
        if attach {
            app.attach_ble(ready).unwrap();
        } else {
            drop(ready);
        }
        drop(app);
        release.send(()).unwrap();
        closed.recv_timeout(WAIT).unwrap();
    }
}
