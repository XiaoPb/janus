use super::*;
use crate::session::{Command, Output as SessionOutput};

/// Explicit receive-only BLE session. The selected characteristic paths are
/// verified against the exact device's current GATT discovery on each open.
#[derive(Clone)]
pub struct BleMonitorConfig<I> {
    pub id: I,
    pub notify: Vec<Path>,
    pub read: Vec<Path>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MonitorChannel {
    pub path: Path,
    pub notify: bool,
    pub read: bool,
}

fn monitor_channels<C: Gatt>(conn: &C, mut list: Vec<Channel>) -> Vec<MonitorChannel> {
    list.sort_by_key(|c| (c.path.service, c.path.characteristic));
    list.chunk_by(|a, b| a.path == b.path)
        .filter_map(|group| match group {
            [c] => Some(MonitorChannel {
                path: c.path,
                notify: c.notify,
                read: conn.readable(c.path),
            }),
            _ => None,
        })
        .collect()
}

/// Explicit discovery only. Never reads characteristic values or subscribes.
pub async fn discover_monitor<B: BleBackend>(
    backend: &B,
    id: &B::Id,
) -> Result<Vec<MonitorChannel>> {
    discover_capabilities(backend, id)
        .await
        .map(|(_, monitor)| monitor)
}

/// One discovery probe returns both the raw and the standard route capabilities.
pub async fn discover_capabilities<B: BleBackend>(
    backend: &B,
    id: &B::Id,
) -> Result<(Vec<Channel>, Vec<MonitorChannel>)> {
    let mut conn = bounded(backend.connect(id)).await?;
    let result = bounded(conn.discover()).await.map(|list| {
        let monitor = monitor_channels(&conn, list.clone());
        (list, monitor)
    });
    let closed = bounded(conn.disconnect()).await;
    result.and_then(|list| closed.map(|()| list))
}

pub struct BleMonitorTransport<B: BleBackend = NativeBle> {
    backend: B,
    cfg: BleMonitorConfig<B::Id>,
    initial_read: bool,
}

impl<B: BleBackend> BleMonitorTransport<B> {
    pub fn new(backend: B, cfg: BleMonitorConfig<B::Id>) -> Self {
        Self {
            backend,
            cfg,
            initial_read: false,
        }
    }
    pub fn with_initial_read(mut self) -> Self {
        self.initial_read = true;
        self
    }
}

fn validate_monitor<I>(cfg: &BleMonitorConfig<I>, channels: &[MonitorChannel]) -> Result<()> {
    if cfg.notify.is_empty() && cfg.read.is_empty() {
        return Err(Error::InvalidConfiguration(
            "BLE monitor needs selected read or notification paths".into(),
        ));
    }
    for (paths, check) in [
        (
            &cfg.notify,
            (|c: &MonitorChannel| c.notify) as fn(&MonitorChannel) -> bool,
        ),
        (
            &cfg.read,
            (|c: &MonitorChannel| c.read) as fn(&MonitorChannel) -> bool,
        ),
    ] {
        for (index, path) in paths.iter().enumerate() {
            if paths[..index].contains(path)
                || !channels.iter().any(|c| c.path == *path && check(c))
            {
                return Err(Error::InvalidConfiguration(
                    "BLE monitor path is duplicated, ambiguous, missing, or lacks requested capability".into(),
                ));
            }
        }
    }
    Ok(())
}

async fn serve_monitor<C: Gatt, I>(
    conn: &mut C,
    cfg: &BleMonitorConfig<I>,
    commands: &flume::Receiver<Command>,
    out: &SessionOutput,
    catalog: &SharedCatalog,
    initial_read: bool,
) -> Result<()> {
    let list = bounded(conn.discover()).await?;
    let channels = monitor_channels(conn, list);
    let (notify, read) = if initial_read {
        // On the actual link intersect the previous probe with current capabilities.
        let notify = cfg
            .notify
            .iter()
            .copied()
            .filter(|p| channels.iter().any(|c| c.path == *p && c.notify))
            .collect::<Vec<_>>();
        let read = cfg
            .read
            .iter()
            .copied()
            .filter(|p| channels.iter().any(|c| c.path == *p && c.read))
            .collect::<Vec<_>>();
        (notify, read)
    } else {
        validate_monitor(cfg, &channels)?;
        (cfg.notify.clone(), cfg.read.clone())
    };
    let mut rx = futures_util::stream::SelectAll::new();
    let deadline = tokio::time::Instant::now() + LIMIT;
    let mut active = Vec::new();
    let mut unavailable = Vec::new();
    for &path in &notify {
        let sub = tokio::time::timeout_at(deadline, conn.subscribe(path)).await;
        let stream = match sub {
            Ok(Ok(stream)) => stream,
            Ok(Err(_)) if initial_read => {
                unavailable.push(path);
                continue;
            }
            Ok(Err(e)) => return Err(e),
            Err(_) => return Err(Error::Operation("BLE monitor subscription timeout".into())),
        };
        active.push(path);
        let stream = futures_util::stream::unfold(Some(Box::pin(stream)), move |next| async move {
            let mut stream = next?;
            let item = stream
                .next()
                .await
                .unwrap_or_else(|| Err(Error::Operation("BLE monitor notifications ended".into())));
            let next = item.is_ok().then_some(stream);
            Some(((path, item), next))
        });
        rx.push(Box::pin(stream));
    }
    if active.is_empty() && read.is_empty() {
        return Err(Error::InvalidConfiguration(
            "BLE standard GATT has no available data routes".into(),
        ));
    }
    *catalog.lock() = Catalog {
        standard_readable: read.clone(),
        unavailable,
        channels: channels
            .iter()
            .filter(|c| notify.contains(&c.path) || read.contains(&c.path))
            .map(|c| Channel {
                path: c.path,
                notify: active.contains(&c.path),
                write: false,
                write_without_response: false,
            })
            .collect(),
        ..Catalog::default()
    };
    out.opened();
    if initial_read {
        let deadline = tokio::time::Instant::now() + LIMIT;
        for &path in &read {
            if out.is_closing() {
                return Ok(());
            }
            let result = tokio::time::timeout_at(deadline, conn.read(path))
                .await
                .map_err(|_| {
                    Error::Operation("BLE initial read did not settle; reconnect the device".into())
                })?;
            match result {
                Ok(bytes) if bytes.len() <= 512 => out.rx(path.into(), bytes, false),
                Ok(_) => {
                    report_optional_read(&Error::Operation("GATT value exceeds 512 bytes".into()))
                }
                Err(e) => report_optional_read(&e),
            }
            if tokio::time::Instant::now() >= deadline {
                break;
            }
        }
    }
    let disconnected = conn.monitor_disconnected();
    futures_util::pin_mut!(disconnected);
    loop {
        if out.is_closing() {
            return Ok(());
        }
        tokio::select! {
            command = commands.recv_async() => match command {
                Ok(Command::Close) | Err(_) => return Ok(()),
                Ok(Command::BleMonitorRead(id, path)) => {
                    if out.is_closing() {
                        out.completed(id, Err(Error::NotOpen));
                        continue;
                    }
                    if !read.contains(&path) {
                        out.completed(id, Err(Error::Unsupported));
                        continue;
                    }
                    let result = match timeout(LIMIT,conn.read(path)).await {
                        Ok(result) => result.and_then(|bytes| { if bytes.len()>512 { return Err(Error::Operation("GATT value exceeds 512 bytes".into())); } out.rx(path.into(),bytes,false); Ok(()) }),
                        Err(_) => { let error=Error::Operation("BLE read did not settle; reconnect the device".into()); out.completed(id,Err(error.clone())); return Err(error); }
                    };
                    out.completed(id, result);
                }
                Ok(Command::Send(id, request) | Command::GattWrite(id, request, _) | Command::MqttPublish(id, request, _)) => {
                    out.sent(id, request, Err(Error::Unsupported));
                }
                Ok(Command::Subscribe(id, ..) | Command::Mqtt5Subscribe(id, ..) | Command::Unsubscribe(id, ..)
                    | Command::ConfigureSerial(id, _) | Command::ConfigureSerialFraming(id, _)
                    | Command::SetSerialLine(id, _) | Command::ReadSerialLines(id)
                    | Command::ResetRtt(id, ..)) => out.completed(id, Err(Error::Unsupported)),
            },
            result = &mut disconnected => return result,
            item = rx.next(), if !rx.is_empty() => {
                match item {
                    Some((path, Ok(bytes))) => out.rx(path.into(), bytes, false),
                    Some((path, Err(_))) if initial_read => { catalog.lock().fail(path); },
                    Some((_, Err(e))) => return Err(e),
                    None => return Err(Error::Operation("BLE monitor notifications ended".into())),
                }
            }
        }
    }
}

impl<B: BleBackend> From<BleMonitorTransport<B>> for Session {
    fn from(transport: BleMonitorTransport<B>) -> Self {
        let BleMonitorTransport {
            backend,
            cfg,
            initial_read,
        } = transport;
        let readable = cfg.read.clone();
        let rx = cfg
            .notify
            .first()
            .or_else(|| cfg.read.first())
            .copied()
            .map(Route::from)
            .unwrap_or(Route::Default);
        let catalog: SharedCatalog = Default::default();
        let shared_catalog = catalog.clone();
        let mut session = Session::new(
            Capabilities {
                boundary: Boundary::Notification,
                rx,
                tx: Route::Default,
                topics: false,
            },
            move |commands, out| {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|e| Error::OpenFailed(e.to_string()))?;
                runtime.block_on(async {
                    let mut conn = bounded(backend.connect(&cfg.id)).await?;
                    let result = serve_monitor(
                        &mut conn,
                        &cfg,
                        &commands,
                        &out,
                        &shared_catalog,
                        initial_read,
                    )
                    .await;
                    *shared_catalog.lock() = Catalog::default();
                    let close = bounded(conn.disconnect()).await;
                    result.and(close)
                })
            },
        );
        session.ble_monitor_read = Some(readable);
        session.gatt = Some(catalog);
        session
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{Control, Event, Transport as SessionTransport};
    use futures_util::stream;
    use std::sync::{Arc, Mutex};
    const READ: Path = Path {
        service: 1,
        characteristic: 10,
    };
    const NOTIFY: Path = Path {
        service: 2,
        characteristic: 10,
    };
    const UNKNOWN: Path = Path {
        service: 3,
        characteristic: 10,
    };
    #[derive(Default, Clone)]
    struct Fake {
        calls: Arc<Mutex<Vec<(&'static str, Option<Path>)>>>,
        duplicate: bool,
    }
    impl Fake {
        fn record(&self, name: &'static str, path: Option<Path>) {
            self.calls.lock().unwrap().push((name, path));
        }
    }
    struct Subscription(Fake, Path);
    impl Drop for Subscription {
        fn drop(&mut self) {
            self.0.record("release", Some(self.1));
        }
    }
    impl BleBackend for Fake {
        type Id = u8;
        type Connection = Fake;
        async fn advertisements(&self) -> Result<impl Stream<Item = Advertisement<u8>> + '_> {
            panic!("monitor must never scan");
            #[allow(unreachable_code)]
            Ok(stream::empty())
        }
        async fn connect(&self, id: &u8) -> Result<Self> {
            assert_eq!(*id, 1);
            self.record("connect", None);
            Ok(self.clone())
        }
    }
    impl Gatt for Fake {
        fn readable(&self, path: Path) -> bool {
            path == READ
        }
        async fn read(&self, path: Path) -> Result<Vec<u8>> {
            assert_eq!(path, READ);
            self.record("read", Some(path));
            Ok(vec![7, 99])
        }
        async fn discover(&mut self) -> Result<Vec<Channel>> {
            self.record("discover", None);
            let mut list = vec![
                Channel {
                    path: READ,
                    notify: false,
                    write: true,
                    write_without_response: true,
                },
                Channel {
                    path: NOTIFY,
                    notify: true,
                    write: true,
                    write_without_response: true,
                },
            ];
            if self.duplicate {
                list.push(list[0]);
            }
            Ok(list)
        }
        async fn subscribe(&self, path: Path) -> Result<impl Stream<Item = Result<Vec<u8>>> + '_> {
            assert_eq!(path, NOTIFY);
            self.record("subscribe", Some(path));
            let lease = Subscription(self.clone(), path);
            Ok(stream::iter([Ok(vec![42])])
                .chain(stream::pending())
                .map(move |value| {
                    let _ = &lease;
                    value
                }))
        }
        async fn write(&self, _: Path, _: &[u8], _: bool) -> Result<()> {
            panic!("monitor must never issue a write");
        }
        async fn disconnect(self) -> Result<()> {
            self.record("disconnect", None);
            Ok(())
        }
    }
    fn prepare(
        fake: Fake,
        notify: Vec<Path>,
        read: Vec<Path>,
    ) -> (Session, flume::Receiver<Event>) {
        let mut session: Session = BleMonitorTransport::new(
            fake,
            BleMonitorConfig {
                id: 1,
                notify,
                read,
            },
        )
        .into();
        let events = SessionTransport::take_events(&mut session).unwrap();
        SessionTransport::open(&mut session).unwrap();
        (session, events)
    }
    fn opened(events: &flume::Receiver<Event>) {
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Opening
        ));
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Opened
        ));
    }
    fn packet(events: &flume::Receiver<Event>, path: Path, data: &[u8]) {
        let Event::Data { packet, request_id } =
            events.recv_timeout(Duration::from_secs(3)).unwrap()
        else {
            panic!("expected RX data");
        };
        assert_eq!(packet.direction, Direction::Rx);
        assert_eq!(packet.route, path.into());
        assert_eq!(packet.boundary, Boundary::Notification);
        assert_eq!(packet.payload.as_ref(), data);
        assert_eq!(request_id, None);
    }
    fn closed(session: &Session, events: &flume::Receiver<Event>) {
        SessionTransport::close(session).unwrap();
        assert_eq!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Closing
        );
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Closed { .. }
        ));
    }
    #[test]
    fn auto_monitor_reads_once_and_preserves_future_polling() {
        let fake = Fake::default();
        let mut session: Session = BleMonitorTransport::new(
            fake.clone(),
            BleMonitorConfig {
                id: 1,
                notify: vec![NOTIFY],
                read: vec![READ],
            },
        )
        .with_initial_read()
        .into();
        let events = session.take_events().unwrap();
        session.open().unwrap();
        opened(&events);
        packet(&events, READ, &[7, 99]);
        packet(&events, NOTIFY, &[42]);
        assert_eq!(session.standard_gatt_readable_paths(), vec![READ]);
        assert!(!session.can_send());
        assert!(session.read_ble_monitor(UNKNOWN).is_err());
        let id = session.read_ble_monitor(READ).unwrap();
        packet(&events, READ, &[7, 99]);
        assert!(
            matches!(events.recv_timeout(Duration::from_secs(3)).unwrap(),Event::CommandCompleted {request_id,result:Ok(())} if request_id==id)
        );
        closed(&session, &events);
        let calls = fake.calls.lock().unwrap();
        assert_eq!(calls.iter().filter(|(op, _)| *op == "connect").count(), 1);
        assert_eq!(calls.iter().filter(|(op, _)| *op == "read").count(), 2);
    }
    #[test]
    fn read_only_pure_read_has_no_write_and_no_implicit_read() {
        let fake = Fake::default();
        let (session, events) = prepare(fake.clone(), vec![], vec![READ]);
        opened(&events);
        assert!(session.is_ble_monitor());
        assert!(!session.can_send());
        assert_eq!(session.ble_monitor_readable_paths(), vec![READ]);
        assert!(
            session
                .ble_channels()
                .iter()
                .all(|c| !c.write && !c.write_without_response)
        );
        assert_eq!(
            *fake.calls.lock().unwrap(),
            vec![("connect", None), ("discover", None)]
        );
        assert!(SessionTransport::send(&session, SendRequest::bytes(vec![1])).is_err());
        let request = SendRequest {
            route: READ.into(),
            ..SendRequest::bytes(vec![1])
        };
        assert!(SessionTransport::send(&session, request.clone()).is_err());
        assert!(
            SessionTransport::execute(
                &session,
                Control::GattWrite(request, WriteMode::WithResponse)
            )
            .is_err()
        );
        assert!(session.lease_gatt().is_err());
        assert!(session.read_ble_monitor(UNKNOWN).is_err());
        #[cfg(windows)]
        assert!(
            session
                .begin_gatt_read(READ, Instant::now() + Duration::from_secs(1))
                .is_err()
        );
        let id = session.read_ble_monitor(READ).unwrap();
        packet(&events, READ, &[7, 99]);
        assert!(
            matches!(events.recv_timeout(Duration::from_secs(3)).unwrap(), Event::CommandCompleted { request_id, result: Ok(()) } if request_id == id)
        );
        closed(&session, &events);
        assert_eq!(
            *fake.calls.lock().unwrap(),
            vec![
                ("connect", None),
                ("discover", None),
                ("read", Some(READ)),
                ("disconnect", None)
            ]
        );
    }
    #[test]
    fn notification_only_and_mixed_emit_independent_boundaries() {
        for read in [vec![], vec![READ]] {
            let fake = Fake::default();
            let (session, events) = prepare(fake.clone(), vec![NOTIFY], read.clone());
            opened(&events);
            packet(&events, NOTIFY, &[42]);
            assert!(session.read_ble_monitor(NOTIFY).is_err());
            if read.is_empty() {
                assert!(session.read_ble_monitor(READ).is_err());
            } else {
                let id = session.read_ble_monitor(READ).unwrap();
                packet(&events, READ, &[7, 99]);
                assert!(
                    matches!(events.recv_timeout(Duration::from_secs(3)).unwrap(), Event::CommandCompleted { request_id, result: Ok(()) } if request_id == id)
                );
            }
            closed(&session, &events);
            let calls = fake.calls.lock().unwrap();
            assert_eq!(
                calls[calls.len() - 2..],
                [("release", Some(NOTIFY)), ("disconnect", None)]
            );
        }
    }
    #[test]
    fn discovery_excludes_ambiguous_paths_without_io() {
        let fake = Fake {
            duplicate: true,
            ..Fake::default()
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        assert_eq!(
            runtime.block_on(discover_monitor(&fake, &1)).unwrap(),
            vec![MonitorChannel {
                path: NOTIFY,
                notify: true,
                read: false
            }]
        );
        assert_eq!(
            *fake.calls.lock().unwrap(),
            vec![("connect", None), ("discover", None), ("disconnect", None)]
        );
        let (session, events) = prepare(fake.clone(), vec![], vec![READ]);
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Opening
        ));
        assert_eq!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Closing
        );
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Error(_)
        ));
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(3)).unwrap(),
            Event::Closed { .. }
        ));
        assert!(!session.can_send());
        assert!(
            !fake
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|(name, _)| *name == "read" || *name == "subscribe")
        );
    }
}
