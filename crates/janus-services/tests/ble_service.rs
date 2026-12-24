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
    while !(rx && sent) {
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
    assert!(!plot);
    let raw = app.stream_binding(id).unwrap();
    assert_eq!(raw.protocol.id, "raw");
    let stats = app.protocol_summary(raw).unwrap();
    assert_eq!((stats.records, stats.errors), (0, 0));
    assert!(stats.last_rx_ms.is_some());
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

#[derive(Clone)]
struct NotifyOnly(flume::Receiver<Vec<u8>>);
impl BleBackend for NotifyOnly {
    type Id = u8;
    type Connection = Self;
    async fn advertisements(&self) -> R<impl Stream<Item = Advertisement<u8>> + '_> {
        Err::<stream::Empty<_>, _>(TransportError::Operation("unexpected scan".into()))
    }
    async fn connect(&self, id: &u8) -> R<Self> {
        assert_eq!(*id, 8);
        Ok(self.clone())
    }
}
impl Gatt for NotifyOnly {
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
        Ok(self.0.stream().map(Ok))
    }
    async fn write(&self, _: Path, _: &[u8], _: bool) -> R<()> {
        panic!("a decoder must never transmit")
    }
    async fn disconnect(self) -> R<()> {
        Ok(())
    }
}

#[test]
fn gh_notify_reaches_real_service_without_writes_or_cross_generation_fragments() {
    let (send, recv) = flume::bounded(8);
    let mut app = AppService::new();
    let ready = app
        .begin_ble(NotifyOnly(recv), config())
        .unwrap()
        .recv_timeout(WAIT)
        .unwrap()
        .unwrap();
    let id = app.attach_ble(ready).unwrap();
    let gh = || janus_services::ProtocolConfig {
        id: "gh-uprotocol".into(),
        version: 1,
        line: None,
    };
    let token = app
        .bind_protocol_config(app.stream_binding(id).unwrap(), gh())
        .unwrap();
    let frame =
        janus_protocols::gh3220::encode_command(0x0b, &[1, 0, 0, 0, 0, 1, 0, 6, 7, 0, 1, 2, 3, 0])
            .unwrap();
    let events = app.subscribe(EventFilter::all());
    send.send(frame[..6].to_vec()).unwrap();
    let deadline = Instant::now() + WAIT;
    loop {
        assert!(Instant::now() < deadline);
        app.pump();
        if events
            .try_iter()
            .any(|e| matches!(e, AppEvent::FrameReceived { .. }))
        {
            break;
        }
        thread::yield_now()
    }
    let current = app.bind_protocol_config(token, gh()).unwrap();
    assert!(app.protocol_summary(token).is_err());
    send.send(frame[6..].to_vec()).unwrap();
    let mut bad = frame.clone();
    *bad.last_mut().unwrap() ^= 1;
    send.send(bad).unwrap();
    send.send(frame[..9].to_vec()).unwrap();
    send.send(frame[9..].to_vec()).unwrap();
    while app.protocol_summary(current).unwrap().records == 0 {
        assert!(Instant::now() < deadline);
        app.pump();
        thread::yield_now()
    }
    let stats = app.protocol_summary(current).unwrap();
    assert_eq!(
        (stats.records, stats.numeric_fields, stats.errors),
        (1, 1, 1)
    );
    let snap = app.protocol_snapshot(current, 0).unwrap();
    assert_eq!(
        snap.records[0].route,
        format!("ble/{:032x}/{:032x}/rx", 1, 9)
    );
    assert_eq!(snap.records[0].fields, [("f1.raw[0]".into(), 66051.)]);
    assert_eq!(app.devices_stats(id).unwrap().1, 0);
    app.disconnect(id).unwrap();
    while app.is_connected(id) {
        assert!(Instant::now() < deadline);
        app.pump();
        thread::yield_now()
    }
    assert!(app.protocol_summary(current).is_err());
}

fn notify_binding(app: &mut AppService) -> (flume::Sender<Vec<u8>>, janus_services::StreamBinding) {
    let (send, recv) = flume::bounded(8);
    let ready = app
        .begin_ble(NotifyOnly(recv), config())
        .unwrap()
        .recv_timeout(WAIT)
        .unwrap()
        .unwrap();
    let id = app.attach_ble(ready).unwrap();
    let token = app
        .bind_protocol_config(
            app.stream_binding(id).unwrap(),
            janus_services::ProtocolConfig {
                id: "gh-uprotocol".into(),
                version: 1,
                line: None,
            },
        )
        .unwrap();
    (send, token)
}
fn multi(function: u8, mask: u8, frame: u8, gs: bool) -> Vec<u8> {
    assert_eq!(mask.count_ones(), 2);
    let mut bytes = vec![
        function,
        u8::from(gs),
        0,
        0,
        0,
        mask,
        0,
        if gs { 16 } else { 10 },
        frame,
    ];
    if gs {
        bytes.extend([0, 4, 0, 5, 0, 6])
    }
    bytes.extend([0, 0, 0, function, 0, 0, 0, frame, 0]);
    janus_protocols::gh3220::encode_command(11, &bytes).unwrap()
}
fn wait_rows(app: &mut AppService, token: janus_services::StreamBinding, count: u64) {
    let deadline = Instant::now() + WAIT;
    while app.protocol_summary(token).unwrap().records < count {
        assert!(Instant::now() < deadline);
        app.pump();
        thread::yield_now();
    }
}
#[test]
fn ble_groups_keep_sparse_signals_same_timestamp_and_precise_identity() {
    let mut app = AppService::new();
    let (send, a) = notify_binding(&mut app);
    let (other, b) = notify_binding(&mut app);
    send.send(
        [
            multi(1, 3, 255, true),
            multi(2, 5, 10, false),
            multi(1, 3, 0, false),
            multi(2, 5, 12, false),
        ]
        .concat(),
    )
    .unwrap();
    other.send(multi(1, 3, 30, false)).unwrap();
    wait_rows(&mut app, a, 4);
    wait_rows(&mut app, b, 1);
    let groups = app.gh_groups(a).unwrap();
    assert_eq!(groups.len(), 2);
    let first = &groups[0];
    let second = &groups[1];
    assert_eq!(
        (first.function_id, first.cursor, first.fields.len()),
        (1, 2, 5)
    );
    assert_eq!(
        (second.function_id, second.cursor, second.fields.len()),
        (2, 2, 2)
    );
    let rows = app.gh_records(first, 0).unwrap().records;
    let others = app.gh_records(second, 0).unwrap().records;
    assert_eq!(rows[0].time_ms, others[1].time_ms);
    assert_eq!(rows[0].fields.len(), 5);
    assert_eq!(
        rows[1].fields,
        [("f1.raw[0]".into(), 1.), ("f1.raw[1]".into(), 0.)]
    );
    assert_eq!(rows[1].gh.unwrap().ordinal, 2);
    assert!(!rows[1].gh.unwrap().discontinuity);
    assert!(others[1].gh.unwrap().discontinuity);
    let delta = app.gh_records(first, 1).unwrap();
    assert_eq!(
        (delta.cursor, delta.dropped, delta.records.len()),
        (2, 0, 1)
    );
    assert!(std::sync::Arc::ptr_eq(&rows[1], &delta.records[0]));
    let mut forged = first.clone();
    forged.session.epoch += 1;
    assert!(app.gh_records(&forged, 0).is_err());
    forged = first.clone();
    forged.route.push('x');
    assert!(app.gh_records(&forged, 0).is_err());
    forged = first.clone();
    forged.binding = b;
    assert!(app.gh_records(&forged, 0).is_err());
    send.send([multi(1, 5, 1, false), multi(1, 3, 2, false)].concat())
        .unwrap();
    wait_rows(&mut app, a, 6);
    assert!(app.gh_records(first, 0).is_err());
    assert_eq!(app.gh_groups(a).unwrap()[0].cursor, 1);
    assert_eq!(app.gh_records(second, 2).unwrap().dropped, 0);
    let current = app.gh_groups(a).unwrap()[0].clone();
    app.disconnect(a.device_id).unwrap();
    let deadline = Instant::now() + WAIT;
    while app.is_connected(a.device_id) {
        assert!(Instant::now() < deadline);
        app.pump();
        thread::yield_now()
    }
    assert!(app.gh_records(&current, 0).is_err());
    let b_group = app.gh_groups(b).unwrap().remove(0);
    assert_eq!(
        app.gh_records(&b_group, 0).unwrap().records[0]
            .gh
            .unwrap()
            .frame_id,
        30
    );
    app.disconnect(b.device_id).unwrap();
}
#[test]
fn ble_overflow_counts_only_the_requested_function() {
    let mut app = AppService::new();
    let (send, token) = notify_binding(&mut app);
    for i in 0..17 {
        send.send(
            (0..16)
                .flat_map(|n| multi(if n == 0 { 2 } else { 1 }, 3, (16 * i + n) as u8, false))
                .collect(),
        )
        .unwrap();
        wait_rows(&mut app, token, (16 * i + 16) as u64);
    }
    let groups = app.gh_groups(token).unwrap();
    let a = app.gh_records(&groups[0], 0).unwrap();
    let b = app.gh_records(&groups[1], 0).unwrap();
    assert_eq!((a.cursor, b.cursor, a.dropped, b.dropped), (255, 17, 15, 1));
    assert_eq!(a.records.len() + b.records.len(), 256);
    assert_eq!(app.gh_records(&groups[1], 1).unwrap().dropped, 0);
    app.disconnect(token.device_id).unwrap();
}

#[test]
fn metadata_does_not_become_a_trace_and_crc_failure_breaks_continuity() {
    let mut app = AppService::new();
    let (send, token) = notify_binding(&mut app);
    let agc = janus_protocols::gh3220::encode_command(
        11,
        &[2, 4, 0, 0, 0, 1, 0, 10, 1, 0, 0, 0, 5, 7, 0, 0, 0, 0],
    )
    .unwrap();
    let fifo =
        janus_protocols::gh3220::encode_command(11, &[3, 0, 0, 0, 0, 1, 4, 3, 4, 11, 0]).unwrap();
    let mut bad = agc.clone();
    *bad.last_mut().unwrap() ^= 1;
    let next =
        janus_protocols::gh3220::encode_command(11, &[2, 0, 0, 0, 0, 1, 0, 6, 2, 0, 0, 0, 6, 0])
            .unwrap();
    send.send([fifo, agc, bad, next].concat()).unwrap();
    wait_rows(&mut app, token, 3);
    let summary = app.protocol_summary(token).unwrap();
    assert_eq!(
        (
            summary.numeric_fields,
            summary.metadata_fields,
            summary.errors
        ),
        (2, 2, 1)
    );
    let groups = app.gh_groups(token).unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].fields, ["f2.raw[0]"]);
    let rows = app.gh_records(&groups[0], 0).unwrap().records;
    assert_eq!(rows[0].metadata, [("f2.agc[0]".into(), 7.)]);
    assert!(rows[1].gh.unwrap().discontinuity);
    app.disconnect(token.device_id).unwrap();
}

#[test]
fn late_channels_outlive_the_window_and_frame_id_is_a_separate_column() {
    use janus_services::{GH_DEFAULT_FPS, GH_FRAME_ID, gh_field_label};
    let mut app = AppService::new();
    let (send, token) = notify_binding(&mut app);
    send.send(multi(1, 3, 255, false)).unwrap();
    wait_rows(&mut app, token, 1);
    let first = app.gh_groups(token).unwrap().remove(0);
    assert_eq!(first.columns(), ["f1.raw[0]", "f1.raw[1]", GH_FRAME_ID]);
    send.send([multi(1, 3, 0, true), multi(1, 3, 0, false)].concat())
        .unwrap();
    wait_rows(&mut app, token, 3);
    let grown = app.gh_groups(token).unwrap().remove(0);
    assert_eq!(grown.revision, first.revision);
    assert_eq!(grown.fields.len(), 5);
    assert_eq!(grown.columns().last().unwrap(), "Frame ID");
    assert_eq!(gh_field_label(1, GH_FRAME_ID).as_deref(), Some("Frame ID"));
    let batch = app.gh_records(&first, 0).unwrap();
    let frames = batch
        .records
        .iter()
        .map(|r| r.gh.unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        frames.iter().map(|f| f.frame_id).collect::<Vec<_>>(),
        [255, 0, 0]
    );
    assert_eq!(
        frames.iter().map(|f| f.discontinuity).collect::<Vec<_>>(),
        [false, false, true]
    );
    assert_eq!(
        frames
            .iter()
            .map(|f| f.relative_seconds(GH_DEFAULT_FPS))
            .collect::<Vec<_>>(),
        [Some(0.), Some(0.04), Some(0.08)]
    );
    assert_eq!(frames[1].relative_seconds(50.), Some(0.02));
    assert!(frames[1].device_time().is_none());
    assert!(frames[1].relative_seconds(0.).is_none());
    assert!(frames[1].relative_seconds(f64::NAN).is_none());
    assert_eq!(batch.records[1].time_ms, batch.records[2].time_ms);
    assert_eq!(batch.records[2].fields.len(), 2);
    for i in 0..16 {
        send.send(
            (1..=16)
                .flat_map(|n| multi(1, 3, (16 * i + n) as u8, false))
                .collect(),
        )
        .unwrap();
        wait_rows(&mut app, token, (16 * i + 19) as u64);
    }
    let window = app.gh_records(&grown, 0).unwrap();
    assert_eq!(window.dropped, 3);
    assert_eq!(
        window.records[0]
            .gh
            .unwrap()
            .relative_seconds(GH_DEFAULT_FPS),
        Some(0.12)
    );
    assert_eq!(app.gh_groups(token).unwrap()[0].fields, grown.fields);
    assert_eq!(
        app.protocol_snapshot(token, 0).unwrap().fields,
        grown.fields
    );
    app.disconnect(token.device_id).unwrap();
}
#[test]
fn agc_and_duplicate_algorithm_results_never_overwrite_signals() {
    let mut app = AppService::new();
    let (send, token) = notify_binding(&mut app);
    let wire = janus_protocols::gh3220::encode_command(
        11,
        &[
            2, 6, 0, 0, 0, 1, 0, 20, 1, 0, 0, 0, 5, 7, 0, 0, 0, 10, 0x81, 1, 0, 0, 0, 0x81, 2, 0,
            0, 0,
        ],
    )
    .unwrap();
    send.send(wire).unwrap();
    wait_rows(&mut app, token, 1);
    let group = app.gh_groups(token).unwrap().remove(0);
    assert_eq!(group.fields, ["f2.raw[0]", "f2.algo[1]"]);
    assert_eq!(group.agc_fields, ["f2.agc[0]"]);
    assert_eq!(
        group.columns(),
        ["f2.raw[0]", "f2.algo[1]", "Frame ID", "f2.agc[0]"]
    );
    let stats = app.protocol_summary(token).unwrap();
    assert_eq!(
        (
            stats.numeric_fields,
            stats.metadata_fields,
            stats.duplicate_fields
        ),
        (2, 2, 1)
    );
    let rows = app.gh_records(&group, 0).unwrap().records;
    assert_eq!(rows[0].fields[1].1, 1.);
    assert_eq!(rows[0].metadata[0], ("f2.agc[0]".into(), 7.));
    assert_eq!(rows[0].metadata[1].1, 2.);
    app.disconnect(token.device_id).unwrap();
}

fn csv_dir() -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!(
        "janus-record-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&path).unwrap();
    path
}
#[test]
fn ble_terminal_recording_saves_exact_bytes_text_and_notify_route() {
    let root = csv_dir();
    let log = root.join("log");
    let ble = log.join("ble");
    let prefix = ble.join("fixture-RX");
    let mut app = AppService::new();
    let (send, stream) = notify_binding(&mut app);
    let id = stream.device_id;
    let events = app.subscribe(EventFilter::all());
    let wait_rx = |app: &mut AppService, count| {
        let deadline = Instant::now() + WAIT;
        let mut received = 0;
        while received < count {
            assert!(Instant::now() < deadline);
            app.pump();
            for event in events.try_iter() {
                if let AppEvent::FrameReceived { device_id, frame } = event
                    && device_id == id
                {
                    received += frame.raw.len();
                }
            }
            thread::sleep(Duration::from_millis(2));
        }
    };
    send.send(b"before\n".to_vec()).unwrap();
    wait_rx(&mut app, 7);
    assert!(!log.exists());
    assert!(app.recording_status(id).is_none());
    app.start_terminal_recording(id, &prefix, true, true)
        .unwrap();
    send.send(b"alpha".to_vec()).unwrap();
    send.send(b"42\n".to_vec()).unwrap();
    wait_rx(&mut app, 8);
    let ready = app.wakeups();
    while ready.try_recv().is_ok() {}
    // Wait for arrival at L0 but deliberately skip app.pump(): clicking Stop
    // must still include this ready notification in the recorded segment.
    send.send(b"tail\n".to_vec()).unwrap();
    ready.recv_timeout(WAIT).unwrap();
    app.stop_recording(id).unwrap();
    let deadline = Instant::now() + WAIT;
    loop {
        match app.recording_status(id).unwrap() {
            janus_services::RecordingStatus::Finished => break,
            janus_services::RecordingStatus::Failed(error) => panic!("{error}"),
            _ => {
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(2));
            }
        }
    }
    assert_eq!(
        std::fs::read(prefix.with_extension("dat")).unwrap(),
        b"alpha42\ntail\n"
    );
    let text = std::fs::read_to_string(prefix.with_extension("log")).unwrap();
    assert!(
        text.lines()
            .any(|row| row.contains("\tRX\t") && row.ends_with("] alpha"))
    );
    assert!(
        text.lines()
            .any(|row| row.contains("\tRX\t") && row.ends_with("] 42\\n"))
    );
    assert!(!text.contains("before"));
    let sidecar = std::fs::read_to_string(prefix.with_extension("ble.tsv")).unwrap();
    let route = format!("\t{:032x}\t{:032x}", RX.service, RX.characteristic);
    assert_eq!(
        sidecar
            .lines()
            .skip(1)
            .filter(|line| line.contains(&format!("{route}\t")))
            .count(),
        3
    );
    assert!(prefix.with_extension("idx").is_file());
    app.disconnect(id).unwrap();
    assert_eq!(
        app.start_terminal_recording(id, &ble.join("closed-session"), true, true)
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::NotConnected
    );
    for extension in ["dat", "log", "ble.tsv", "idx"] {
        std::fs::remove_file(prefix.with_extension(extension)).unwrap();
    }
    for dir in [&ble, &log, &root] {
        std::fs::remove_dir(dir).unwrap();
    }
}

/// Fixture-only durability wait: the worker may serially flush/sync/publish
/// several real files. Allow a 3-second interval only while actual writer
/// progress advances, plus an absolute budget based on the known file count.
/// A producer that has not actually stopped, failed writer, data gap, stale
/// counters, or stalled writer must still fail, not be hidden by more waiting.
struct CsvFinishWait {
    rows: u64,
    files: usize,
    previous: (u64, u64, usize),
    last_progress: Duration,
    total: Duration,
}
impl CsvFinishWait {
    fn new(rows: u64, files: usize) -> Self {
        Self {
            rows,
            files,
            previous: (0, 0, 0),
            last_progress: Duration::ZERO,
            total: WAIT * (u32::try_from(files).unwrap() + 2),
        }
    }
    fn observe(
        &mut self,
        status: &janus_services::ProtocolCsvStatus,
        elapsed: Duration,
    ) -> Result<bool, &'static str> {
        if status.error.is_some()
            || status.failure.is_some()
            || status.first_gap.is_some()
            || status.publish_failed
        {
            return Err("CSV writer reported failure or data loss");
        }
        if status.active {
            return Err("CSV producer has not stopped");
        }
        if status.queued != self.rows
            || status.written > self.rows
            || status.synced > status.written
            || status.files.len() > self.files
        {
            return Err("CSV row or publication counts are wrong");
        }
        let progress = (status.written, status.synced, status.files.len());
        if progress.0 < self.previous.0
            || progress.1 < self.previous.1
            || progress.2 < self.previous.2
        {
            return Err("CSV durability progress regressed");
        }
        if elapsed >= self.total {
            return Err("CSV absolute durability deadline expired");
        }
        if status.finished {
            return if progress == (self.rows, self.rows, self.files) {
                Ok(true)
            } else {
                Err("CSV finished without all expected durable publications")
            };
        }
        if progress != self.previous {
            self.previous = progress;
            self.last_progress = elapsed;
        }
        if elapsed.saturating_sub(self.last_progress) >= WAIT {
            return Err("CSV made no durability progress");
        }
        Ok(false)
    }
}

fn await_csv(
    app: &AppService,
    b: janus_services::StreamBinding,
    label: &str,
    rows: u64,
    files: usize,
) -> janus_services::ProtocolCsvStatus {
    let start = Instant::now();
    let mut wait = CsvFinishWait::new(rows, files);
    let mut printed = None;
    loop {
        let status = app
            .protocol_csv_status(b)
            .expect("exact binding CSV monitor");
        let elapsed = start.elapsed();
        let progress = (
            status.active,
            status.queued,
            status.written,
            status.synced,
            status.files.len(),
            status.finished,
        );
        if printed != Some(progress) {
            eprintln!(
                "CSV fixture {label}: elapsed_ms={} active={} queued={} written={} synced={} files={} finished={}",
                elapsed.as_millis(),
                progress.0,
                progress.1,
                progress.2,
                progress.3,
                progress.4,
                progress.5
            );
            printed = Some(progress);
        }
        match wait.observe(&status, elapsed) {
            Ok(true) => return status,
            Ok(false) => thread::sleep(Duration::from_millis(2)),
            Err(reason) => panic!(
                "CSV fixture {label} ({reason}) at {}ms: active={} queued={} written={} synced={} files={} finished={} failure={:?} error={:?} gap={:?}",
                elapsed.as_millis(),
                status.active,
                status.queued,
                status.written,
                status.synced,
                status.files.len(),
                status.finished,
                status.failure,
                status.error,
                status.first_gap
            ),
        }
    }
}

#[test]
fn csv_fixture_durability_wait_requires_real_progress_and_terminal_success() {
    use janus_services::ProtocolCsvStatus;
    let mut status = ProtocolCsvStatus {
        queued: 5,
        ..Default::default()
    };
    let mut wait = CsvFinishWait::new(5, 5);
    assert_eq!(wait.observe(&status, Duration::ZERO), Ok(false));
    // Separate real durability milestones may take more than one 3s budget
    // overall, but never reset the watchdog on an unchanged poll.
    status.written = 5;
    status.synced = 1;
    status.files.push("1.csv".into());
    assert_eq!(wait.observe(&status, Duration::from_secs(2)), Ok(false));
    status.synced = 3;
    status.files.extend(["2.csv".into(), "3.csv".into()]);
    assert_eq!(wait.observe(&status, Duration::from_secs(4)), Ok(false));
    status.synced = 5;
    status.files.extend(["4.csv".into(), "5.csv".into()]);
    status.finished = true;
    assert_eq!(wait.observe(&status, Duration::from_secs(6)), Ok(true));

    let mut stalled = CsvFinishWait::new(1, 1);
    let mut pending = ProtocolCsvStatus {
        queued: 1,
        ..Default::default()
    };
    assert_eq!(stalled.observe(&pending, Duration::ZERO), Ok(false));
    assert_eq!(
        stalled.observe(&pending, WAIT),
        Err("CSV made no durability progress")
    );
    pending.active = true;
    assert_eq!(
        CsvFinishWait::new(1, 1).observe(&pending, Duration::ZERO),
        Err("CSV producer has not stopped")
    );
    pending.active = false;
    pending.error = Some("fixture I/O failure".into());
    assert_eq!(
        CsvFinishWait::new(1, 1).observe(&pending, Duration::ZERO),
        Err("CSV writer reported failure or data loss")
    );
    pending.error = None;
    pending.finished = true;
    assert_eq!(
        CsvFinishWait::new(1, 1).observe(&pending, Duration::ZERO),
        Err("CSV finished without all expected durable publications")
    );
    pending.finished = false;
    let mut absolute = CsvFinishWait::new(1, 1);
    assert_eq!(
        absolute.observe(&pending, absolute.total),
        Err("CSV absolute durability deadline expired")
    );
}

#[test]
fn protocol_csv_all_functions_is_lazy_and_restart_does_not_backfill() {
    let root = csv_dir();
    let mut app = AppService::new();
    let (send, b) = notify_binding(&mut app);
    let ids = app
        .bound_profile(b)
        .unwrap()
        .functions
        .iter()
        .map(|f| f.id)
        .collect::<Vec<_>>();
    app.start_named_protocol_csv(b, &root, &ids, "Bench")
        .unwrap();
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    send.send(multi(1, 3, 1, false)).unwrap();
    wait_rows(&mut app, b, 1);
    app.stop_protocol_csv(b).unwrap();
    let first = await_csv(&app, b, "restart-first", 1, 1);
    assert_eq!(first.synced, 1);
    assert_eq!(first.files.len(), 1);
    send.send(multi(1, 3, 2, false)).unwrap();
    wait_rows(&mut app, b, 2);
    assert!(app.protocol_csv_status(b).unwrap().finished);
    app.start_named_protocol_csv(b, &root, &ids, "Bench")
        .unwrap();
    send.send(multi(1, 3, 3, false)).unwrap();
    wait_rows(&mut app, b, 3);
    app.stop_protocol_csv(b).unwrap();
    let second = await_csv(&app, b, "restart-second", 1, 1);
    assert_eq!(second.synced, 1);
    assert_eq!(second.files.len(), 1);
    assert_ne!(first.files, second.files);
    for (segment, frame) in [(first, "1"), (second, "3")] {
        let file = &segment.files[0];
        let text = std::fs::read_to_string(file).unwrap();
        assert_eq!(text.lines().last().unwrap().split(',').nth(1), Some(frame));
        std::fs::remove_file(file).unwrap();
    }
    app.disconnect(b.device_id).unwrap();
    std::fs::remove_dir(root.join("HR")).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn protocol_csv_real_files_per_session_function_and_layout_without_a_plot() {
    let root = csv_dir();
    let mut app = AppService::new();
    let (send, a) = notify_binding(&mut app);
    let (other, b) = notify_binding(&mut app);
    assert!(app.start_protocol_csv(a, &root, &[249]).is_err());
    app.start_named_protocol_csv(a, &root, &[1, 2], "GH3220_Nordic")
        .unwrap();
    app.start_named_protocol_csv(b, &root, &[1], "Test_B")
        .unwrap();
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    assert!(app.unbind_protocol(a).is_err());
    assert!(app.bind_protocol(a, "plain-text", 1, None).is_err());
    assert!(app.clear_plot(a.device_id).is_err());
    send.send(
        [
            multi(1, 3, 255, true),
            multi(2, 5, 7, false),
            multi(1, 3, 0, false),
            multi(1, 5, 2, false),
            multi(1, 3, 3, false),
            multi(4, 3, 3, false),
        ]
        .concat(),
    )
    .unwrap();
    other.send(multi(1, 3, 9, false)).unwrap();
    wait_rows(&mut app, a, 6);
    wait_rows(&mut app, b, 1);
    app.stop_protocol_csv(a).unwrap();
    app.disconnect(b.device_id).unwrap();
    let deadline = Instant::now() + WAIT;
    while app.is_connected(b.device_id) {
        assert!(Instant::now() < deadline);
        app.pump();
        thread::yield_now();
    }
    let sa = await_csv(&app, a, "session-A", 5, 5);
    let sb = await_csv(&app, b, "session-B", 1, 1);
    assert_eq!((sa.error, sb.error), (None, None));
    assert_eq!(
        (sa.queued, sa.written, sa.synced, sa.files.len()),
        (5, 5, 5, 5)
    );
    assert_eq!(
        (sb.queued, sb.written, sb.synced, sb.files.len()),
        (1, 1, 1, 1)
    );
    assert_eq!(sa.by_function[&1], 4);
    assert_eq!(sa.by_function[&2], 1);
    assert!(
        sb.files[0]
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("HR-Test_B-GH-uProtocol-")
    );
    let mut frames = vec![];
    for path in &sa.files {
        assert!(
            path.file_name()
                .unwrap()
                .to_str()
                .unwrap()
                .contains("-GH3220_Nordic-GH-uProtocol-")
        );
        assert!(!sb.files.contains(path));
        let data = std::fs::read_to_string(path).unwrap();
        let mut lines = data.lines();
        assert_eq!(lines.next(), Some("Version: GH3220"));
        let heads = lines.next().unwrap().split(',').collect::<Vec<_>>();
        assert_eq!(heads.len(), 136);
        assert_eq!(heads[1], "FRAME_ID");
        for line in lines {
            let cells = line.split(',').collect::<Vec<_>>();
            assert_eq!(cells.len(), 136);
            assert!(cells.iter().all(|c| !c.is_empty()));
            assert_eq!(cells[0], "0");
            if cells[1] == "0" {
                assert_eq!(cells[6], "0");
                assert_eq!(cells[2], "0");
            }
            if cells[1] == "255" {
                assert_eq!(cells[2], "4");
            }
            frames.push(cells[1].parse::<u8>().unwrap());
        }
    }
    frames.sort();
    assert_eq!(frames, [0, 2, 3, 7, 255]);
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 2);
    assert_eq!(std::fs::read_dir(root.join("HR")).unwrap().count(), 5);
    assert_eq!(std::fs::read_dir(root.join("HRV")).unwrap().count(), 1);
    let raw = app.unbind_protocol(a).unwrap();
    assert!(app.start_protocol_csv(a, &root, &[1]).is_err());
    assert_eq!(raw.protocol.id, "raw");
    for path in sa.files.into_iter().chain(sb.files) {
        std::fs::remove_file(path).unwrap()
    }
    std::fs::remove_dir(root.join("HR")).unwrap();
    std::fs::remove_dir(root.join("HRV")).unwrap();
    std::fs::remove_dir(root).unwrap();
    app.disconnect(a.device_id).unwrap();
}

#[test]
fn spo2_sparse_result_tags_reach_live_columns_at_their_own_frame() {
    // Old SDK gh_uprotocol.c/gh_zip.c: only updated results appear as
    // (0x80 | result_index, little-endian signed value). Gaps aren't zero.
    let mut app = AppService::new();
    let (send, binding) = notify_binding(&mut app);
    let frame = |id: u8, results: &[(u8, i32)]| {
        let mut body = vec![id, 0, 1, 0, 2, 0, 3, 0, 0, 0, 4, 0, 0, 0, 5];
        body.push((results.len() * 5) as u8);
        for &(index, value) in results {
            body.push(0x80 | index);
            body.extend(value.to_le_bytes());
        }
        let mut payload = vec![6, 3, 0, 0, 0, 3, 0, body.len() as u8];
        payload.extend(body);
        janus_protocols::gh3220::encode_command(11, &payload).unwrap()
    };
    send.send(frame(1, &[])).unwrap();
    wait_rows(&mut app, binding, 1);
    let initial = app.gh_groups(binding).unwrap().remove(0);
    assert_eq!(initial.fields.len(), 5); // 2 raw + 3 acceleration
    let values = [(0, 98), (1, 700), (2, 85), (3, -1), (4, 72), (5, 0)];
    let packet = frame(2, &values);
    send.send(packet[..20].to_vec()).unwrap();
    send.send([packet[20..].to_vec(), frame(3, &[])].concat())
        .unwrap();
    wait_rows(&mut app, binding, 3);
    let updated = app.gh_groups(binding).unwrap().remove(0);
    assert_eq!(updated.revision, initial.revision);
    let rows = app.gh_records(&initial, 1).unwrap().records;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].gh.unwrap().frame_id, 2);
    for (index, value) in values {
        let key = format!("f6.algo[{index}]");
        assert!(updated.fields.contains(&key));
        assert!(rows[0].fields.contains(&(key.clone(), f64::from(value))));
        assert!(!rows[1].fields.iter().any(|(k, _)| k == &key));
    }
    app.disconnect(binding.device_id).unwrap();
}
