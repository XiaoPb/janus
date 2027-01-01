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
    standard_fixture: bool,
    standard_reads: Arc<Mutex<Vec<Path>>>,
    standard_read_fails: Arc<std::sync::atomic::AtomicBool>,
    writes: Arc<Mutex<Vec<(Path, bool)>>>,
    calls: Arc<Mutex<Vec<&'static str>>>,
    ends: bool,
    burst: Option<Arc<Burst>>,
    #[cfg(windows)]
    read_burst: Option<Arc<ReadBurst>>,
    #[cfg(windows)]
    duplicate_read: bool,
}
#[cfg(windows)]
struct ReadBurst {
    started: mpsc::Sender<Path>,
    release: tokio::sync::Notify,
    fail: std::sync::atomic::AtomicBool,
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
    fn readable(&self, path: Path) -> bool {
        if self.standard_fixture {
            return path == EXTRA || path == TX;
        }
        #[cfg(windows)]
        {
            self.read_burst.is_some() && (path == RX || self.duplicate_read && path == EXTRA)
        }
        #[cfg(not(windows))]
        {
            false
        }
    }
    async fn read(&self, path: Path) -> Result<Vec<u8>> {
        if self.standard_fixture {
            self.standard_reads.lock().unwrap().push(path);
            if self
                .standard_read_fails
                .swap(false, std::sync::atomic::Ordering::AcqRel)
            {
                return Err(Error::Operation("fixture ATT error".into()));
            }
            return Ok(vec![99]);
        }
        #[cfg(windows)]
        {
            let read = self.read_burst.as_ref().ok_or(Error::Unsupported)?;
            read.started.send(path).unwrap();
            read.release.notified().await;
            if read.fail.swap(false, std::sync::atomic::Ordering::AcqRel) {
                Err(Error::Operation("fixture ATT error".into()))
            } else {
                Ok(vec![99])
            }
        }
        #[cfg(not(windows))]
        {
            Err(Error::Unsupported)
        }
    }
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
        #[cfg(windows)]
        if self.duplicate_read {
            let duplicated = Channel {
                path: EXTRA,
                notify: false,
                write: false,
                write_without_response: false,
            };
            channels.extend([duplicated, duplicated]);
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

#[cfg(windows)]
#[test]
fn read_is_exact_private_and_does_not_consume_notifications() {
    use crate::session::{Event, Transport as _};
    let (notify_tx, notify_rx) = channel::channel(8);
    let (started, started_rx) = mpsc::channel();
    let reads = Arc::new(ReadBurst {
        started,
        release: tokio::sync::Notify::new(),
        fail: Default::default(),
    });
    let (unused, _) = mpsc::channel();
    let fake = Fake {
        read_burst: Some(reads.clone()),
        duplicate_read: true,
        burst: Some(Arc::new(Burst {
            notifications: Mutex::new(Some(notify_rx)),
            started: unused,
            release: tokio::sync::Notify::new(),
        })),
        ..Default::default()
    };
    let mut session = Session::from(BleTransport::new(fake, config()));
    let events = session.take_events().unwrap();
    let wait = Duration::from_secs(2);
    let next = || events.recv_timeout(wait).unwrap();
    session.open().unwrap();
    assert_eq!(next(), Event::Opening);
    assert_eq!(next(), Event::Opened);
    assert_eq!(session.ble_readable_paths(), vec![RX]);
    assert_eq!(
        session.begin_gatt_read(EXTRA, Instant::now() + wait).err(),
        Some(Error::Unsupported)
    );
    assert_eq!(
        session.begin_gatt_read(TX, Instant::now() + wait).err(),
        Some(Error::Unsupported)
    );
    assert_eq!(
        session
            .begin_gatt_read(Path { service: 8, ..RX }, Instant::now() + wait)
            .err(),
        Some(Error::Unsupported)
    );
    let mut read = session.begin_gatt_read(RX, Instant::now() + wait).unwrap();
    assert_eq!(started_rx.recv_timeout(wait).unwrap(), RX);
    assert!(session.begin_gatt_read(RX, Instant::now() + wait).is_err());
    assert!(session.lease_gatt().is_err());
    notify_tx.try_send(7).unwrap();
    assert!(
        matches!(next(),Event::Data{packet,request_id:None} if packet.direction==Direction::Rx && packet.route==RX.into() && *packet.payload==[7])
    );
    assert_eq!(read.try_result().unwrap(), None);
    reads.release.notify_one();
    let until = Instant::now() + wait;
    loop {
        if let Some(bytes) = read.try_result().unwrap() {
            assert_eq!(bytes, vec![99]);
            break;
        }
        assert!(Instant::now() < until);
        thread::yield_now();
    }
    assert!(events.try_recv().is_err());
    session.close().unwrap();
    assert_eq!(next(), Event::Closing);
    assert!(matches!(next(), Event::Closed { .. }));
}

#[cfg(windows)]
#[test]
fn abandoned_timed_out_and_closed_reads_never_supply_other_results() {
    use crate::session::{Event, Transport as _};
    let (notify_tx, notify_rx) = channel::channel(8);
    let (started, read_started) = mpsc::channel();
    let reads = Arc::new(ReadBurst {
        started,
        release: tokio::sync::Notify::new(),
        fail: Default::default(),
    });
    let (started, write_started) = mpsc::channel();
    let write = Arc::new(Burst {
        notifications: Mutex::new(Some(notify_rx)),
        started,
        release: tokio::sync::Notify::new(),
    });
    let fake = Fake {
        read_burst: Some(reads.clone()),
        burst: Some(write.clone()),
        ..Default::default()
    };
    let mut session = Session::from(BleTransport::new(fake, config()));
    let events = session.take_events().unwrap();
    let wait = Duration::from_secs(2);
    let next = || events.recv_timeout(wait).unwrap();
    let good_deadline = || Instant::now() + wait;
    let spin_read = |session: &Session, deadline: Instant| {
        let until = good_deadline();
        loop {
            match session.begin_gatt_read(RX, deadline) {
                Ok(read) => break read,
                Err(Error::Operation(s)) if s == "GATT read busy" && Instant::now() < until => {
                    thread::yield_now()
                }
                Err(error) => panic!("{error}"),
            }
        }
    };
    let finished = |read: &mut PendingGattRead| {
        let until = good_deadline();
        loop {
            match read.try_result() {
                Ok(None) if Instant::now() < until => thread::yield_now(),
                result => break result,
            }
        }
    };
    session.open().unwrap();
    assert_eq!(next(), Event::Opening);
    assert_eq!(next(), Event::Opened);
    let port = session.gatt.as_ref().unwrap().lock().port.clone().unwrap();

    for explicit_timeout in [false, true] {
        let id = session.send(SendRequest::bytes([1, 2])).unwrap();
        if let Err(wait_error) = write_started.recv_timeout(wait) {
            panic!(
                "write {id:?} did not reach the adapter: {wait_error}; session event: {:?}",
                events.try_recv()
            );
        }
        let deadline = if explicit_timeout {
            Instant::now() + Duration::from_millis(30)
        } else {
            good_deadline()
        };
        let mut queued = session.begin_gatt_read(RX, deadline).unwrap();
        if explicit_timeout {
            assert_eq!(finished(&mut queued), Err(lease::read_timeout()));
        }
        drop(queued);
        assert!(session.begin_gatt_read(RX, good_deadline()).is_err());
        if !explicit_timeout {
            // Hold the first native write so the abandoned read occupies the
            // only queued slot. A session request ID does not imply admission
            // to the native queue: the real driver reports QueueFull.
            let competed = session.send(SendRequest::bytes([1, 2])).unwrap();
            let rejected = next();
            assert!(
                matches!(&rejected, Event::SendFailed { request_id, error: Error::QueueFull }
                         if *request_id == competed),
                "expected a per-request queue rejection, got {rejected:?}"
            );
            assert!(write_started.try_recv().is_err());
        }
        write.release.notify_one();
        assert!(matches!(next(),Event::Data{request_id:Some(req),..} if req==id));
        // TX completion can precede cleanup of the queued read. Do not submit
        // the next write until the worker has retired that read.
        let until = good_deadline();
        while port.has_pending_read() {
            assert!(Instant::now() < until, "abandoned GATT read did not retire");
            thread::sleep(Duration::from_millis(1));
        }
    }

    let mut expired = spin_read(&session, Instant::now() + Duration::from_millis(120));
    assert_eq!(read_started.recv_timeout(wait).unwrap(), RX);
    assert_eq!(finished(&mut expired), Err(lease::read_timeout()));
    assert!(session.begin_gatt_read(RX, good_deadline()).is_err());
    notify_tx.try_send(88).unwrap();
    assert!(matches!(next(),Event::Data{packet,request_id:None} if *packet.payload==[88]));
    reads.release.notify_one();
    let mut failed = spin_read(&session, good_deadline());
    assert_eq!(read_started.recv_timeout(wait).unwrap(), RX);
    reads.fail.store(true, std::sync::atomic::Ordering::Release);
    reads.release.notify_one();
    assert_eq!(
        finished(&mut failed),
        Err(Error::Operation("fixture ATT error".into()))
    );
    assert!(
        events.try_recv().is_err(),
        "read application error stays private"
    );
    assert!(
        read_started.try_recv().is_err(),
        "abandoned requests never reached adapter"
    );

    let mut active = session.begin_gatt_read(RX, good_deadline()).unwrap();
    assert_eq!(read_started.recv_timeout(wait).unwrap(), RX);
    session.close().unwrap();
    assert_eq!(next(), Event::Closing);
    assert!(matches!(next(), Event::Closed { .. }));
    assert_eq!(finished(&mut active), Err(Error::NotOpen));
    assert_eq!(
        session.begin_gatt_read(RX, good_deadline()).err(),
        Some(Error::NotOpen)
    );
    assert!(events.try_recv().is_err());
}

#[test]
fn secondary_private_notifications_preserve_primary_and_revoke_on_drop() {
    use crate::session::{Event, Transport as _};
    let fake = Fake {
        multi: true,
        ..Default::default()
    };
    let mut session = Session::from(BleTransport::new(fake.clone(), config()).primary_only());
    let events = session.take_events().unwrap();
    let next = || events.recv_timeout(Duration::from_secs(2)).unwrap();
    session.open().unwrap();
    assert_eq!(next(), Event::Opening);
    assert_eq!(next(), Event::Opened);
    assert!(
        matches!(next(), Event::Data { packet, .. } if Path::from_route(&packet.route)==Some(RX))
    );
    let deadline = || Instant::now() + Duration::from_secs(2);
    assert!(matches!(
        session.begin_gatt_notifications(RX, deadline()),
        Err(Error::Unsupported)
    ));
    assert!(matches!(
        session.begin_gatt_notifications(TX, deadline()),
        Err(Error::Unsupported)
    ));
    assert!(matches!(
        session.begin_gatt_notifications(EXTRA, Instant::now()),
        Err(Error::InvalidConfiguration(_))
    ));
    let mut ticket = session.begin_gatt_notifications(EXTRA, deadline()).unwrap();
    assert!(session.lease_gatt().is_err());
    assert!(session.begin_gatt_notifications(EXTRA, deadline()).is_err());
    let until = deadline();
    loop {
        if let Some(packet) = ticket.try_next().unwrap() {
            assert_eq!(packet, [0, 255]);
            break;
        }
        assert!(Instant::now() < until, "missing private notification");
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(events.try_recv().is_err(), "secondary notification leaked");
    drop(ticket);
    let until = deadline();
    loop {
        if fake.calls.lock().unwrap().contains(&"release") {
            break;
        }
        assert!(
            Instant::now() < until,
            "secondary subscription not released"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    let mut failed = session.begin_gatt_notifications(FAIL, deadline()).unwrap();
    let until = deadline();
    loop {
        match failed.try_ready() {
            Err(Error::Unsupported) => break,
            Ok(false) => {}
            other => panic!("unexpected notification setup result: {other:?}"),
        }
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(2));
    }
    session.close().unwrap();
    assert_eq!(next(), Event::Closing);
    assert!(matches!(next(), Event::Closed { .. }));
}

#[test]
fn standard_auto_read_and_notify_share_raw_link_and_keep_exact_routes() {
    use crate::session::{Event, Transport as _};
    let fake = Fake {
        multi: true,
        standard_fixture: true,
        ..Default::default()
    };
    let mut session =
        Session::from(BleTransport::new(fake.clone(), config()).with_standard_gatt(vec![EXTRA]));
    let events = session.take_events().unwrap();
    let next = || events.recv_timeout(Duration::from_secs(3)).unwrap();
    session.open().unwrap();
    assert_eq!(next(), Event::Opening);
    assert_eq!(next(), Event::Opened);
    assert!(session.standard_gatt_enabled());
    assert_eq!(session.standard_gatt_readable_paths(), vec![EXTRA]);
    assert!(
        session.read_ble_monitor(TX).is_err(),
        "same characteristic UUID in another service must not be read"
    );
    let mut seen = Vec::new();
    for _ in 0..3 {
        match next() {
            Event::Data {
                packet,
                request_id: None,
            } => seen.push((
                Path::from_route(&packet.route).unwrap(),
                packet.payload.to_vec(),
            )),
            other => panic!("unexpected event {other:?}"),
        }
    }
    assert!(seen.contains(&(RX, vec![0, 255])));
    assert!(seen.contains(&(EXTRA, vec![0, 255])));
    assert!(seen.contains(&(EXTRA, vec![99])));
    assert_eq!(*fake.standard_reads.lock().unwrap(), vec![EXTRA]);
    assert!(fake.writes.lock().unwrap().is_empty());
    assert!(session.can_send());
    let id = session.read_ble_monitor(EXTRA).unwrap();
    assert!(
        matches!(next(),Event::Data {packet,request_id:None} if packet.route==EXTRA.into() && packet.payload.as_ref()==[99])
    );
    assert!(matches!(next(),Event::CommandCompleted {request_id,result:Ok(())} if request_id==id));
    let send = session.send(SendRequest::bytes(vec![1, 2])).unwrap();
    assert!(
        matches!(next(),Event::Data {packet,request_id:Some(id)} if id==send && packet.route==TX.into())
    );
    session.close().unwrap();
    assert_eq!(next(), Event::Closing);
    assert!(matches!(next(), Event::Closed { .. }));
    let calls = fake.calls.lock().unwrap();
    assert_eq!(calls.iter().filter(|x| **x == "connect").count(), 1);
    assert_eq!(calls.iter().filter(|x| **x == "subscribe").count(), 2);
}

#[test]
fn standard_read_failure_preserves_raw_and_primary_only_never_reads() {
    use crate::session::{Event, Transport as _};
    for primary_only in [false, true] {
        let fake = Fake {
            multi: true,
            standard_fixture: true,
            ..Default::default()
        };
        fake.standard_read_fails
            .store(true, std::sync::atomic::Ordering::Release);
        let transport = BleTransport::new(fake.clone(), config()).with_standard_gatt(vec![EXTRA]);
        let mut session = Session::from(if primary_only {
            transport.primary_only()
        } else {
            transport
        });
        let events = session.take_events().unwrap();
        let next = || events.recv_timeout(Duration::from_secs(3)).unwrap();
        session.open().unwrap();
        assert_eq!(next(), Event::Opening);
        assert_eq!(next(), Event::Opened);
        for _ in 0..if primary_only { 1 } else { 2 } {
            assert!(matches!(
                next(),
                Event::Data {
                    request_id: None,
                    ..
                }
            ));
        }
        assert_eq!(session.standard_gatt_enabled(), !primary_only);
        assert_eq!(
            fake.standard_reads.lock().unwrap().len(),
            usize::from(!primary_only)
        );
        if primary_only {
            assert!(session.read_ble_monitor(EXTRA).is_err());
        } else {
            let request = session.read_ble_monitor(EXTRA).unwrap();
            assert!(
                matches!(next(),Event::Data{packet,..} if packet.route==EXTRA.into() && packet.payload.as_ref()==[99])
            );
            assert!(
                matches!(next(),Event::CommandCompleted{request_id,result:Ok(())} if request_id==request)
            );
        }
        let send = session.send(SendRequest::bytes(vec![1, 2])).unwrap();
        assert!(
            matches!(next(),Event::Data{packet,request_id:Some(id)} if packet.route==TX.into() && id==send)
        );
        session.close().unwrap();
        assert_eq!(next(), Event::Closing);
        assert!(matches!(next(), Event::Closed { .. }));
    }
}

#[cfg(windows)]
#[test]
fn standard_pending_read_is_cancelled_without_a_late_packet() {
    use crate::session::{Event, Transport as _};
    let (started, read_started) = mpsc::channel();
    let reads = Arc::new(ReadBurst {
        started,
        release: tokio::sync::Notify::new(),
        fail: Default::default(),
    });
    let fake = Fake {
        read_burst: Some(reads.clone()),
        ..Default::default()
    };
    let mut session =
        Session::from(BleTransport::new(fake.clone(), config()).with_standard_gatt(vec![RX]));
    let events = session.take_events().unwrap();
    let wait = Duration::from_secs(3);
    let next = || events.recv_timeout(wait).unwrap();
    session.open().unwrap();
    assert_eq!(next(), Event::Opening);
    assert_eq!(next(), Event::Opened);
    assert_eq!(read_started.recv_timeout(wait).unwrap(), RX);
    reads.release.notify_one();
    let mut seen = Vec::new();
    for _ in 0..2 {
        if let Event::Data { packet, .. } = next() {
            seen.push(packet.payload.to_vec());
        }
    }
    assert!(seen.contains(&vec![99]) && seen.contains(&vec![0, 255]));
    let id = session.read_ble_monitor(RX).unwrap();
    assert_eq!(read_started.recv_timeout(wait).unwrap(), RX);
    session.close().unwrap();
    assert_eq!(next(), Event::Closing);
    assert!(matches!(next(),Event::CommandCompleted{request_id,result:Err(_)} if request_id==id));
    assert!(matches!(next(), Event::Closed { .. }));
    reads.release.notify_one();
    assert!(events.try_recv().is_err());
    assert!(fake.writes.lock().unwrap().is_empty());
}
