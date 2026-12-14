use super::*;
use futures_util::stream;
use std::sync::{Arc, Mutex};
const RX: Path = Path {
    service: 1,
    characteristic: 2,
};
const TX: Path = Path {
    service: 3,
    characteristic: 2,
};
fn config() -> BleConfig<u8> {
    BleConfig {
        id: 10,
        rx: RX,
        tx: TX,
        without_response: true,
    }
}
#[derive(Default, Clone)]
struct Fake {
    calls: Arc<Mutex<Vec<&'static str>>>,
    ends: bool,
}
impl Fake {
    fn log(&self, event: &'static str) {
        self.calls.lock().unwrap().push(event);
    }
}
struct Lease(Fake);
impl Drop for Lease {
    fn drop(&mut self) {
        self.0.log("release")
    }
}
impl BleBackend for Fake {
    type Id = u8;
    type Connection = Fake;
    async fn advertisements(&self) -> Result<impl Stream<Item = Advertisement<u8>> + '_> {
        self.log("scan");
        let lease = Lease(self.clone());
        Ok(stream::iter([Advertisement {
            id: 10,
            name: None,
            rssi: Some(-80),
        }])
        .chain(stream::pending())
        .map(move |ad| {
            let _ = &lease;
            ad
        }))
    }
    async fn connect(&self, id: &u8) -> Result<Self> {
        assert_eq!(*id, 10);
        self.log("connect");
        Ok(self.clone())
    }
}
impl Gatt for Fake {
    async fn discover(&mut self) -> Result<Vec<Channel>> {
        self.log("discover");
        Ok(vec![
            Channel {
                path: RX,
                notify: true,
                write: false,
                write_without_response: false,
            },
            Channel {
                path: TX,
                notify: false,
                write: false,
                write_without_response: true,
            },
        ])
    }
    async fn subscribe(&self, path: Path) -> Result<impl Stream<Item = Result<Vec<u8>>> + '_> {
        assert_eq!(path, RX);
        self.log("subscribe");
        let lease = Lease(self.clone());
        let tail = if self.ends {
            stream::empty().left_stream()
        } else {
            stream::pending().right_stream()
        };
        Ok(stream::iter([Ok(vec![0, 255])])
            .chain(tail)
            .map(move |data| {
                let _ = &lease;
                data
            }))
    }
    async fn write(&self, path: Path, data: &[u8], without: bool) -> Result<()> {
        assert_eq!(path, TX);
        assert_eq!(data, [1, 2]);
        assert!(without);
        self.log("write");
        Ok(())
    }
    async fn disconnect(self) -> Result<()> {
        self.log("disconnect");
        Ok(())
    }
}
#[tokio::test]
async fn scan_stops_and_releases_lease() {
    let b = Fake::default();
    let (stop, rx) = oneshot::channel();
    let mut stop = Some(stop);
    let end = scan(&b, LIMIT, rx, |ad| {
        assert_eq!(ad.id, 10);
        assert_eq!(ad.rssi, Some(-80));
        stop.take().unwrap().send(()).unwrap();
    })
    .await
    .unwrap();
    assert_eq!(end, ScanEnd::Cancelled);
    let (_stop, rx) = oneshot::channel();
    assert_eq!(
        scan(&b, Duration::from_millis(5), rx, |_| {})
            .await
            .unwrap(),
        ScanEnd::TimedOut
    );
    assert_eq!(
        *b.calls.lock().unwrap(),
        ["scan", "release", "scan", "release"]
    );
}
#[tokio::test]
async fn discover_then_validate_paths_and_properties() {
    let b = Fake::default();
    let mut channels = discover(&b, &10).await.unwrap();
    assert_eq!(
        *b.calls.lock().unwrap(),
        ["connect", "discover", "disconnect"]
    );
    assert!(validate(&channels, &config()).is_ok());
    assert!(
        validate(
            &channels,
            &BleConfig {
                without_response: false,
                ..config()
            }
        )
        .is_err()
    );
    assert!(validate(&channels[..1], &config()).is_err());
    channels.push(channels[0]);
    assert!(validate(&channels, &config()).is_err());
}
#[test]
fn incompatible_selection_disconnects_before_open() {
    let b = Fake::default();
    let mut t = BleTransport::new(b.clone(), BleConfig { rx: TX, ..config() });
    assert!(matches!(t.open(), Err(Error::InvalidConfiguration(_))));
    assert_eq!(
        *b.calls.lock().unwrap(),
        ["connect", "discover", "disconnect"]
    );
}
#[test]
fn writes_and_notifications_release_in_order() {
    let b = Fake::default();
    let mut t = BleTransport::new(b.clone(), config());
    let packets = t.subscribe();
    let events = t.subscribe_events();
    assert_eq!(t.send(&[]), Err(Error::NotOpen));
    t.open().unwrap();
    assert_eq!(t.open(), Err(Error::AlreadyOpen));
    assert_eq!(events.recv_timeout(LIMIT).unwrap(), TransportEvent::Open);
    let rx = packets.recv_timeout(LIMIT).unwrap();
    assert_eq!((rx.direction, rx.payload), (Direction::Rx, vec![0, 255]));
    t.send(&[1, 2]).unwrap();
    let tx = packets.recv_timeout(LIMIT).unwrap();
    assert_eq!((tx.direction, tx.payload), (Direction::Tx, vec![1, 2]));
    t.close().unwrap();
    t.close().unwrap();
    assert!(matches!(
        events.recv_timeout(LIMIT),
        Ok(TransportEvent::Disconnected { .. })
    ));
    assert_eq!(
        *b.calls.lock().unwrap(),
        [
            "connect",
            "discover",
            "subscribe",
            "write",
            "release",
            "disconnect"
        ]
    );
}
#[test]
fn remote_end_reports_failure_and_releases_lease() {
    let b = Fake {
        ends: true,
        ..Default::default()
    };
    let mut t = BleTransport::new(b.clone(), config());
    let events = t.subscribe_events();
    t.open().unwrap();
    assert_eq!(events.recv_timeout(LIMIT).unwrap(), TransportEvent::Open);
    assert!(matches!(
        events.recv_timeout(LIMIT),
        Ok(TransportEvent::Error(_))
    ));
    assert!(matches!(
        events.recv_timeout(LIMIT),
        Ok(TransportEvent::Disconnected { .. })
    ));
    assert!(t.close().is_err());
    assert_eq!(
        *b.calls.lock().unwrap(),
        ["connect", "discover", "subscribe", "release", "disconnect"]
    );
}
