use janus_services::{
    AppEvent, AppEventKind, AppService, Direction, EventFilter, RecordingStatus, TransportEvent,
    capture_v2::{Reader, Status},
};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::atomic::AtomicBool,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[test]
fn tcp_capture_v2_exactly_once_then_offline_read() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let echo = thread::spawn(move || {
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut bytes = [0; 8];
        peer.read_exact(&mut bytes).unwrap();
        peer.write_all(&bytes).unwrap();
        // Wait for the local app to finish its capture before closing TCP.
        let _ = peer.read(&mut [0u8; 1]);
    });
    let root = std::env::temp_dir().join(format!(
        "janus-capture-v2-loopback-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let path = root.join("loopback.jcap");
    let mut app = AppService::new();
    let id = app.connect_tcp(addr).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let key = app.session_key(id).unwrap();
    while !app
        .live_session(key)
        .is_some_and(|session| session.state == janus_services::TransportState::Open)
    {
        app.pump();
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(2));
    }
    let events = app.subscribe(EventFilter::all().event_kind(AppEventKind::Transport));
    app.start_capture_v2(id, &path).unwrap();
    assert!(app.start_capture_v2(id, &path).is_err());
    let bytes = [0, 255, 13, 10, 1, 2, 3, 4];
    app.send(id, &bytes).unwrap();
    let (mut observed_rx, mut observed_tx) = (0, 0);
    while observed_rx < 8 || observed_tx < 8 {
        app.pump();
        for event in events.try_iter() {
            if let AppEvent::Transport {
                session,
                event: TransportEvent::Data { packet, .. },
                ..
            } = event
            {
                assert_eq!(session, key);
                match packet.direction {
                    Direction::Rx => observed_rx += packet.payload.len(),
                    Direction::Tx => observed_tx += packet.payload.len(),
                }
            }
        }
        assert!(Instant::now() < deadline, "echo timeout");
        thread::sleep(Duration::from_millis(2));
    }
    app.stop_recording(id).unwrap();
    loop {
        match app.recording_status(id) {
            Some(RecordingStatus::Finished) => break,
            Some(RecordingStatus::Failed(e)) => panic!("{e}"),
            _ => {
                app.pump();
                assert!(Instant::now() < deadline, "capture timeout");
                thread::sleep(Duration::from_millis(2));
            }
        }
    }
    assert_eq!(app.terminal_recording_path(id), Some(path.as_path()));
    let _ = app.disconnect(id);
    drop(app);
    echo.join().unwrap();
    let mut reader = Reader::open(&path, &AtomicBool::new(false)).unwrap();
    assert_eq!(reader.header().session, key);
    assert_eq!(reader.status(), Status::Complete);
    let (mut rx, mut tx) = (Vec::new(), Vec::new());
    let mut previous = None;
    while let Some(record) = reader.next_record().unwrap() {
        assert!(previous.is_none_or(|seq| record.source_sequence > seq));
        previous = Some(record.source_sequence);
        match record.direction {
            Direction::Rx => rx.extend_from_slice(&record.bytes),
            Direction::Tx => tx.extend_from_slice(&record.bytes),
        }
    }
    assert_eq!(rx, bytes);
    assert_eq!(tx, bytes);
    drop(reader);
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(root).unwrap();
}
