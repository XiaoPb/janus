use janus_services::{
    AppEvent, AppEventKind, AppService, Control, Direction, EventFilter, Route, SendRequest,
    TransportEvent,
};
use std::{
    io::{Read, Write},
    net::TcpListener,
    time::Duration,
};

const WAIT: Duration = Duration::from_secs(4);

#[test]
fn headless_tcp_dispatches_without_manual_pump() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let app = AppService::new();
    let raw = app.subscribe(EventFilter::all().event_kind(AppEventKind::Transport));
    let lines = app.subscribe(EventFilter::all().event_kind(AppEventKind::TextLine));
    let service = app.into_background().unwrap();
    let id = service
        .lock()
        .unwrap()
        .connect_tcp(listener.local_addr().unwrap())
        .unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    peer.write_all(b"hello\ntail").unwrap();
    drop(peer);
    let mut seq = 0;
    let mut bytes = vec![];
    loop {
        let AppEvent::Transport {
            session,
            sequence,
            event,
        } = raw.recv_timeout(WAIT).unwrap()
        else {
            panic!()
        };
        assert_eq!(session.session_id, id);
        seq += 1;
        assert_eq!(seq, sequence);
        match event {
            TransportEvent::Opening => assert_eq!(seq, 1),
            TransportEvent::Opened => assert_eq!(seq, 2),
            TransportEvent::Data { packet, .. } => bytes.extend_from_slice(&packet.payload),
            TransportEvent::Closed { .. } => break,
            TransportEvent::Error(e) => panic!("{e}"),
            _ => {}
        }
    }
    assert_eq!(bytes, b"hello\ntail");
    for expected in ["hello", "tail"] {
        assert!(
            matches!(lines.recv_timeout(WAIT).unwrap(), AppEvent::TextLine {line, ..} if line == expected)
        );
    }
    assert!(!service.lock().unwrap().is_connected(id));
}

#[test]
fn flat_terminal_tcp_preserves_bytes_utf8_and_replay_across_disconnect() {
    use janus_services::{RecordingStatus, raw_replay::RawReplay, recording::terminal_directory};
    for name in ["uart", "ble", "tcp", "mqtt"] {
        assert_eq!(
            terminal_directory(name).unwrap(),
            std::env::current_exe()
                .unwrap()
                .parent()
                .unwrap()
                .join("log")
                .join(name)
        );
    }
    assert!(terminal_directory("../data").is_none());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut app = AppService::new();
    let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    let dir = std::env::temp_dir().join(format!(
        "janus-terminal-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let base = dir.join("tcp-test");
    assert!(
        app.start_terminal_recording(id, std::path::Path::new("relative"), true, true)
            .is_err()
    );
    app.start_terminal_recording(id, &base, true, true).unwrap();
    let bytes = b"start\nend\x00\xff";
    peer.write_all(bytes).unwrap();
    drop(peer);
    let deadline = std::time::Instant::now() + WAIT;
    while app.recording_status(id) != Some(RecordingStatus::Finished) {
        app.pump();
        assert!(
            std::time::Instant::now() < deadline,
            "{:?}",
            app.recording_status(id)
        );
        std::thread::yield_now();
    }
    let mut replay = RawReplay::open(&base.with_extension("dat")).unwrap();
    let mut data = Vec::new();
    while let Some(frame) = replay.next_frame().unwrap() {
        assert_eq!(frame.direction, Direction::Rx);
        data.extend(frame.bytes);
    }
    drop(replay);
    assert_eq!(data, bytes);
    assert!(
        std::fs::read_to_string(base.with_extension("log"))
            .unwrap()
            .contains("start")
    );
    for ext in ["dat", "idx", "log"] {
        std::fs::remove_file(base.with_extension(ext)).unwrap();
    }
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn mqtt_push_preserves_route_and_message_boundaries_in_bus_plot_and_capture() {
    mqtt_capture(false);
}
#[test]
fn flat_terminal_mqtt_retains_topic_boundaries() {
    mqtt_capture(true);
}
fn mqtt_capture(flat: bool) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let broker = std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        s.set_read_timeout(Some(WAIT)).unwrap();
        let mut hello = [0; 16];
        s.read_exact(&mut hello).unwrap();
        s.write_all(&[32, 2, 0, 0]).unwrap();
        let mut sub = [0; 8];
        s.read_exact(&mut sub).unwrap();
        assert_eq!(sub, [0x82, 6, 0, 1, 0, 1, b'a', 0]);
        s.write_all(b"\x90\x03\0\x01\0\x31\x05\0\x01ax=\x30\x04\0\x01a2\x30\x06\0\x01ax=3")
            .unwrap();
        let mut publish = [0; 6];
        s.read_exact(&mut publish).unwrap();
        assert_eq!(&publish, b"\x30\x04\0\x01a!");
        let mut end = [0; 2];
        s.read_exact(&mut end).unwrap();
        assert_eq!(end, [0xe0, 0]);
    });
    let mut app = AppService::new();
    let raw = app.subscribe(EventFilter::all().event_kind(AppEventKind::Transport));
    let plot = app.subscribe(EventFilter::all().event_kind(AppEventKind::PlotPoint));
    let key = app
        .connect_mqtt(addr, "j1", Duration::from_secs(2))
        .unwrap();
    let path = std::env::temp_dir().join(format!(
        "janus-mqtt.fixture_{}-{}-{}",
        addr.port(),
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    if flat {
        app.start_terminal_recording(key.session_id, &path, true, true)
            .unwrap();
    } else {
        app.start_recording(key.session_id, &path, true, true)
            .unwrap();
    }
    let app = app.into_background().unwrap();
    app.lock()
        .unwrap()
        .execute(key, Control::Subscribe("a".into()))
        .unwrap();
    let AppEvent::PlotPoint { value, .. } = plot.recv_timeout(WAIT).unwrap() else {
        panic!()
    };
    assert_eq!(value, 3.);
    let id = app
        .lock()
        .unwrap()
        .send_request(key, SendRequest::topic("a", vec![b'!']))
        .unwrap();
    let mut count = 0;
    loop {
        if let AppEvent::Transport {
            event: TransportEvent::Data { packet, request_id },
            ..
        } = raw.recv_timeout(WAIT).unwrap()
        {
            assert_eq!(packet.route, Route::Topic("a".into()));
            if packet.direction == Direction::Tx {
                assert_eq!(request_id, Some(id));
                break;
            }
            assert_eq!(packet.retain, count == 0);
            count += 1;
        }
    }
    assert_eq!(count, 3);
    app.lock().unwrap().disconnect_mqtt(key).unwrap();
    broker.join().unwrap();
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        match app
            .lock()
            .unwrap()
            .recording_status(key.session_id)
            .unwrap()
        {
            janus_services::RecordingStatus::Finished => break,
            janus_services::RecordingStatus::Failed(reason) => panic!("{reason}"),
            _ => assert!(std::time::Instant::now() < deadline),
        }
        std::thread::yield_now();
    }
    drop(app);
    if flat {
        let name = path.file_name().unwrap().to_str().unwrap();
        let file = |ext| path.with_file_name(format!("{name}.{ext}"));
        assert_eq!(std::fs::read(file("dat")).unwrap(), b"x=2x=3!");
        let routes = std::fs::read_to_string(file("mqtt.tsv")).unwrap();
        assert_eq!(routes.lines().count(), 5);
        assert!(routes.contains("\tRx\t2\ttrue\ta"));
        assert!(
            std::fs::read_to_string(file("log"))
                .unwrap()
                .contains("[a] x=3")
        );
        for ext in ["dat", "idx", "log", "mqtt.tsv"] {
            std::fs::remove_file(file(ext)).unwrap();
        }
        return;
    }
    assert_eq!(std::fs::read(path.join("capture.bin")).unwrap(), b"x=2x=3!");
    let records = std::fs::read_to_string(path.join("mqtt.tsv")).unwrap();
    assert_eq!(records.lines().count(), 5);
    assert!(records.contains("\tRx\t2\ttrue\ta"));
    for file in ["capture.bin", "capture.idx", "capture.txt", "mqtt.tsv"] {
        std::fs::remove_file(path.join(file)).unwrap();
    }
    std::fs::remove_dir(path).unwrap();
}
