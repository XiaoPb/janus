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
const EXTRA: Path = Path {
    service: 4,
    characteristic: 2,
};
const FAIL: Path = Path {
    service: 5,
    characteristic: 2,
};
#[derive(Default, Clone)]
struct Fake {
    multi: bool,
    dual_mode: bool,
    writes: Arc<Mutex<Vec<(Path, bool)>>>,
    calls: Arc<Mutex<Vec<&'static str>>>,
    ends: bool,
    burst: Option<Arc<Burst>>,
}
struct Burst {
    notifications: Mutex<Option<channel::Receiver<u8>>>,
    started: mpsc::Sender<()>,
    release: tokio::sync::Notify,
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
        let mut channels = vec![
            Channel {
                path: RX,
                notify: true,
                write: false,
                write_without_response: false,
            },
            Channel {
                path: TX,
                notify: false,
                write: self.dual_mode,
                write_without_response: true,
            },
        ];
        if self.multi {
            channels.push(Channel {
                path: EXTRA,
                notify: true,
                write: true,
                write_without_response: false,
            });
            channels.push(Channel {
                path: FAIL,
                notify: true,
                write: false,
                write_without_response: false,
            });
        }
        Ok(channels)
    }
    async fn subscribe(&self, path: Path) -> Result<impl Stream<Item = Result<Vec<u8>>> + '_> {
        if self.multi && path == FAIL {
            return Err(Error::Unsupported);
        }
        assert!(path == RX || self.multi && path == EXTRA);
        self.log("subscribe");
        let lease = Lease(self.clone());
        let tail = if self.ends {
            stream::empty().left_stream()
        } else {
            stream::pending().right_stream()
        };
        if let Some(burst) = &self.burst {
            let rx = burst.notifications.lock().unwrap().take().unwrap();
            return Ok(stream::unfold((rx, lease), |(mut rx, lease)| async move {
                let value = rx.recv().await?;
                Some((Ok(vec![value]), (rx, lease)))
            })
            .left_stream());
        }
        Ok(stream::iter([Ok(vec![0, 255])])
            .chain(tail)
            .map(move |data| {
                let _ = &lease;
                data
            })
            .right_stream())
    }
    async fn write(&self, path: Path, data: &[u8], without: bool) -> Result<()> {
        self.writes.lock().unwrap().push((path, without));
        if self.multi && path == EXTRA {
            assert!(!without);
            assert_eq!(data, [4]);
            self.log("extra-write");
            return Ok(());
        }
        assert_eq!(path, TX);
        assert_eq!(data, [1, 2]);
        assert!(without || self.dual_mode);
        self.log("write");
        if let Some(burst) = &self.burst {
            burst.started.send(()).unwrap();
            burst.release.notified().await;
        }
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

#[test]
fn slow_write_keeps_draining_bounded_notifications_and_close_cancels() {
    let (tx, rx) = channel::channel(16);
    let (started, start) = mpsc::channel();
    let burst = Arc::new(Burst {
        notifications: Mutex::new(Some(rx)),
        started,
        release: tokio::sync::Notify::new(),
    });
    let b = Fake {
        burst: Some(burst.clone()),
        ..Default::default()
    };
    let mut t = BleTransport::new(b.clone(), config());
    let packets = t.subscribe();
    let wait = Duration::from_secs(2);
    t.open().unwrap();
    let ack = t.begin_send(&[1, 2]).unwrap();
    start.recv_timeout(wait).unwrap();
    for base in [0, 16, 32, 48] {
        for i in base..base + 16 {
            tx.try_send(i).unwrap();
        }
        for i in base..base + 16 {
            let p = packets.recv_timeout(wait).unwrap();
            assert_eq!((p.direction, p.payload), (Direction::Rx, vec![i]));
        }
    }
    assert_eq!(ack.try_recv(), Err(mpsc::TryRecvError::Empty));
    burst.release.notify_one();
    assert_eq!(ack.recv_timeout(wait).unwrap(), Ok(()));
    // The receiver can wake before the worker drops its final Sender.
    // A bounded wait distinguishes that race from a duplicate completion.
    assert_eq!(
        ack.recv_timeout(wait),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
    assert_eq!(packets.recv_timeout(wait).unwrap().direction, Direction::Tx);
    let pending = t.begin_send(&[1, 2]).unwrap();
    start.recv_timeout(wait).unwrap();
    let queued = t.begin_send(&[1, 2]).unwrap();
    assert!(t.begin_send(&[1, 2]).is_err());
    let now = Instant::now();
    t.close().unwrap();
    assert!(now.elapsed() < wait);
    for reply in [pending, queued] {
        assert_eq!(reply.recv_timeout(wait).unwrap(), Err(Error::NotOpen));
        assert_eq!(
            reply.recv_timeout(wait),
            Err(mpsc::RecvTimeoutError::Disconnected)
        );
    }
    assert!(packets.try_recv().is_err());
    assert_eq!(
        *b.calls.lock().unwrap(),
        [
            "connect",
            "discover",
            "subscribe",
            "write",
            "write",
            "release",
            "disconnect"
        ]
    );
}

#[test]
fn session_drains_notify_and_cancels_a_slow_write() {
    use crate::session::{Event, Transport as _};
    let (tx, rx) = channel::channel(16);
    let (started, start) = mpsc::channel();
    let burst = Arc::new(Burst {
        notifications: Mutex::new(Some(rx)),
        started,
        release: tokio::sync::Notify::new(),
    });
    let fake = Fake {
        burst: Some(burst),
        ..Default::default()
    };
    let mut session = Session::from(BleTransport::new(fake, config()));
    let events = session.take_events().unwrap();
    let next = || events.recv_timeout(Duration::from_secs(2)).unwrap();
    session.open().unwrap();
    assert_eq!(next(), Event::Opening);
    assert_eq!(next(), Event::Opened);
    let id = session.send(SendRequest::bytes(vec![1, 2])).unwrap();
    start.recv_timeout(Duration::from_secs(2)).unwrap();
    tx.try_send(7).unwrap();
    assert!(
        matches!(next(),Event::Data {packet,request_id:None} if packet.payload.as_ref()==[7] && packet.route == session.capabilities().rx)
    );
    session.close().unwrap();
    assert!(matches!(next(),Event::SendFailed {request_id,..} if request_id==id));
    assert_eq!(next(), Event::Closing);
    assert!(matches!(next(), Event::Closed { .. }));
}

#[test]
fn multiple_notifications_keep_full_paths_and_address_writes_independently() {
    use crate::session::{Event, Transport as _};
    let fake = Fake {
        multi: true,
        ..Default::default()
    };
    let mut session = Session::from(BleTransport::new(fake.clone(), config()));
    let events = session.take_events().unwrap();
    let next = || events.recv_timeout(Duration::from_secs(2)).unwrap();
    session.open().unwrap();
    assert_eq!(next(), Event::Opening);
    assert_eq!(next(), Event::Opened);
    let mut seen = vec![];
    for _ in 0..2 {
        let Event::Data {
            packet,
            request_id: None,
        } = next()
        else {
            panic!("expected RX")
        };
        seen.push(Path::from_route(&packet.route).unwrap());
    }
    assert!(seen.contains(&RX) && seen.contains(&EXTRA));
    assert_eq!(session.ble_unavailable_notifications(), vec![FAIL]);
    assert!(
        !session
            .ble_channels()
            .iter()
            .find(|c| c.path == FAIL)
            .unwrap()
            .notify
    );
    for path in [RX, FAIL] {
        assert!(matches!(
            session.send(SendRequest {
                route: path.into(),
                ..SendRequest::bytes(vec![4])
            }),
            Err(Error::Unsupported)
        ));
    }
    for (request, expected) in [
        (
            SendRequest {
                route: EXTRA.into(),
                ..SendRequest::bytes(vec![4])
            },
            EXTRA,
        ),
        (SendRequest::bytes(vec![1, 2]), TX),
    ] {
        let id = session.send(request).unwrap();
        assert!(
            matches!(next(),Event::Data{packet,request_id:Some(req)} if req==id && packet.route==expected.into())
        );
    }
    session.close().unwrap();
    assert_eq!(next(), Event::Closing);
    assert!(matches!(next(), Event::Closed { .. }));
    assert_eq!(
        fake.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|&&s| s == "release")
            .count(),
        2
    );
}

#[test]
fn addressed_ble_write_mode_checks_capability_and_preserves_exact_tx_event() {
    use crate::session::{Control, Event, Transport as _};
    let fake = Fake {
        multi: true,
        dual_mode: true,
        ..Default::default()
    };
    let mut session = Session::from(BleTransport::new(fake.clone(), config()));
    let events = session.take_events().unwrap();
    let next = || events.recv_timeout(Duration::from_secs(2)).unwrap();
    let send = |path: Path, bytes: &[u8]| SendRequest {
        route: path.into(),
        ..SendRequest::bytes(bytes)
    };
    session.open().unwrap();
    assert_eq!(next(), Event::Opening);
    assert_eq!(next(), Event::Opened);
    for _ in 0..2 {
        assert!(
            matches!(next(),Event::Data{packet,request_id:None} if packet.direction==Direction::Rx)
        );
    }

    for request in [
        SendRequest::bytes([4]),
        send(EXTRA, &[4]),
        send(RX, &[4]),
        send(Path { service: 99, ..TX }, &[4]),
    ] {
        assert_eq!(
            session.execute(Control::GattWrite(request, WriteMode::WithoutResponse)),
            Err(Error::Unsupported)
        );
    }
    let mut retained = send(TX, &[1, 2]);
    retained.retain = true;
    assert_eq!(
        session.execute(Control::GattWrite(retained, WriteMode::WithResponse)),
        Err(Error::Unsupported)
    );
    assert!(fake.writes.lock().unwrap().is_empty());
    assert!(events.try_recv().is_err());

    // TX defaults to no-response but an explicit request overrides it, even
    // when both modes are supported. EXTRA has the same UUID, different service.
    for (request, mode, path, payload) in [
        (send(TX, &[1, 2]), WriteMode::WithResponse, TX, &[1, 2][..]),
        (send(EXTRA, &[4]), WriteMode::WithResponse, EXTRA, &[4][..]),
        (
            send(TX, &[1, 2]),
            WriteMode::WithoutResponse,
            TX,
            &[1, 2][..],
        ),
    ] {
        let id = session.execute(Control::GattWrite(request, mode)).unwrap();
        assert!(matches!(next(),Event::Data{packet,request_id:Some(req)}
            if req==id && packet.route==path.into() && packet.direction==Direction::Tx
              && packet.boundary==Boundary::Notification && packet.payload.as_ref()==payload));
    }
    let id = session.send(SendRequest::bytes([1, 2])).unwrap();
    assert!(
        matches!(next(),Event::Data{packet,request_id:Some(req)} if req==id && packet.route==TX.into())
    );
    assert_eq!(
        *fake.writes.lock().unwrap(),
        vec![(TX, false), (EXTRA, false), (TX, true), (TX, true)]
    );
    session.close().unwrap();
    assert_eq!(next(), Event::Closing);
    assert!(matches!(next(), Event::Closed { .. }));
    assert!(events.try_recv().is_err());
}
#[test]
fn addressed_write_waits_for_backend_and_cancels_without_success() {
    use crate::session::{Control, Event, Transport as _};
    let (tx, rx) = channel::channel(16);
    let (started, start) = mpsc::channel();
    let burst = Arc::new(Burst {
        notifications: Mutex::new(Some(rx)),
        started,
        release: tokio::sync::Notify::new(),
    });
    let fake = Fake {
        dual_mode: true,
        burst: Some(burst.clone()),
        ..Default::default()
    };
    let mut session = Session::from(BleTransport::new(fake, config()));
    let events = session.take_events().unwrap();
    let wait = Duration::from_secs(2);
    let next = || events.recv_timeout(wait).unwrap();
    session.open().unwrap();
    assert_eq!(next(), Event::Opening);
    assert_eq!(next(), Event::Opened);
    let write = || {
        Control::GattWrite(
            SendRequest {
                route: TX.into(),
                ..SendRequest::bytes([1, 2])
            },
            WriteMode::WithResponse,
        )
    };
    let id = session.execute(write()).unwrap();
    start.recv_timeout(wait).unwrap();
    tx.try_send(7).unwrap();
    assert!(
        matches!(next(),Event::Data{packet,request_id:None} if packet.direction==Direction::Rx && packet.route==RX.into() && packet.payload.as_ref()==[7])
    );
    assert!(
        events.try_recv().is_err(),
        "must not complete before backend success"
    );
    burst.release.notify_one();
    assert!(
        matches!(next(),Event::Data{packet,request_id:Some(request)} if request==id && packet.direction==Direction::Tx && packet.route==TX.into())
    );
    let pending = session.execute(write()).unwrap();
    start.recv_timeout(wait).unwrap();
    session.close().unwrap();
    assert!(matches!(next(),Event::SendFailed{request_id,..} if request_id==pending));
    assert_eq!(next(), Event::Closing);
    assert!(matches!(next(), Event::Closed { .. }));
    assert!(events.try_recv().is_err());
}

#[test]
fn lease_reconnect_retains_route_and_isolates_boot_traffic() {
    use crate::session::{Event, Transport as _};
    let fake = Fake {
        multi: true,
        ..Default::default()
    };
    let mut session = Session::from(BleTransport::new(fake.clone(), config()));
    let events = session.take_events().unwrap();
    let next = || events.recv_timeout(Duration::from_secs(2)).unwrap();
    session.open().unwrap();
    assert_eq!(next(), Event::Opening);
    assert_eq!(next(), Event::Opened);
    for _ in 0..2 {
        assert!(matches!(next(), Event::Data { .. }));
    }
    let lease = session.lease_gatt().unwrap();
    assert!(session.lease_gatt().is_err());
    let mut tap = lease.subscribe(EXTRA).unwrap();
    assert_eq!(lease.max_write_len(EXTRA), Some(20));
    assert!(lease.write(EXTRA, &[4], Some(false)).is_err());
    lease.write(EXTRA, &[4], Some(true)).unwrap();
    lease.reconnect(None).unwrap();
    lease.write(TX, &[1, 2], Some(false)).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    assert_eq!(
        runtime
            .block_on(async { timeout(Duration::from_secs(2), tap.recv()).await })
            .unwrap(),
        Some(vec![0, 255])
    );
    drop(lease);
    assert!(session.lease_gatt().is_err());
    assert_eq!(next(), Event::Closing);
    assert!(matches!(next(), Event::Closed { .. }));
    assert_eq!(
        fake.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|&&s| s == "connect")
            .count(),
        2
    );
}
