use janus_services::{
    AppEvent, AppService, ConnectParams, DeviceId, Direction, EventFilter, RecordingStatus,
};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(e) = fs::remove_dir_all(&self.0) {
            eprintln!("fixture cleanup failed: {e}");
        }
    }
}

fn check_segment(path: &Path, id: DeviceId, tag: &str, expected: &[u8]) {
    let raw = fs::read(path.join("capture.bin")).unwrap();
    assert_eq!(raw, expected);
    let index = fs::read_to_string(path.join("capture.idx")).unwrap();
    assert!(index.ends_with('\n'));
    let mut rows = index.lines();
    let header = rows.next().unwrap().split('\t').collect::<Vec<_>>();
    assert_eq!(header.len(), 4);
    assert_eq!(&header[..2], ["JANUS-IDX", "1"]);
    assert_eq!(header[2].parse::<u64>().unwrap(), id);
    assert!(header[3].parse::<u64>().unwrap() > 0);
    // RX chunk boundaries depend on the OS. Require complete, ordered coverage,
    // not a one-to-one correspondence between sends and reads.
    let (mut offset, mut last) = (0usize, 0u64);
    for row in rows {
        let fields = row.split('\t').collect::<Vec<_>>();
        assert_eq!(fields.len(), 4);
        let ms = fields[0].parse::<u64>().unwrap();
        assert!(ms >= last);
        last = ms;
        assert_eq!(fields[1], tag);
        assert_eq!(fields[2].parse::<usize>().unwrap(), offset);
        let size = fields[3].parse::<usize>().unwrap();
        assert!(size > 0);
        offset += size;
    }
    assert_eq!(offset, raw.len());
    let text = fs::read_to_string(path.join("capture.txt")).unwrap();
    let lines = text
        .lines()
        .map(|line| {
            let mut fields = line.splitn(3, '\t');
            fields.next().unwrap().parse::<u64>().unwrap();
            assert_eq!(fields.next(), Some(tag));
            fields.next().unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(lines, ["janus-\u{4e2d}", "\0\u{fffd}A"]);
}

#[test]
#[ignore = "requires JANUS_TEST_PAIR=COM9:COM10 and exclusive access"]
fn uart_recording_pair() {
    assert_eq!(
        std::env::var("JANUS_TEST_PAIR").as_deref(),
        Ok("COM9:COM10")
    );
    let path = std::env::temp_dir().join(format!(
        "janus-record-pair-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&path).unwrap();
    let fixture = Fixture(path);
    let tx = fixture.0.join("tx");
    let rx = fixture.0.join("rx");
    let mut app = AppService::new();
    let events = app.subscribe(EventFilter::all());
    let params = |port: &str| ConnectParams {
        port_name: port.into(),
        ..Default::default()
    };
    let a = app.connect(params("COM9")).unwrap();
    let b = app.connect(params("COM10")).unwrap();
    app.start_recording(a, &tx, true, true).unwrap();
    app.start_recording(b, &rx, true, true).unwrap();
    let message = "janus-\u{4e2d}\r\n".as_bytes();
    let binary = b"\x00\xffA\n";
    let expected = [message, binary].concat();
    app.send(a, message).unwrap();
    app.send(a, binary).unwrap();
    let mut sent = Vec::new();
    let mut received = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        app.pump();
        for event in events.try_iter() {
            match event {
                AppEvent::FrameReceived { device_id, frame } => {
                    match (device_id, frame.direction) {
                        (id, Direction::Tx) if id == a => sent.extend(frame.raw),
                        (id, Direction::Rx) if id == b => received.extend(frame.raw),
                        other => panic!("unexpected frame: {other:?}"),
                    }
                }
                AppEvent::Error { error, .. } => panic!("{error:?}"),
                _ => {}
            }
        }
        if sent.len() >= expected.len() && received.len() >= expected.len() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    app.stop_recording(a).unwrap();
    app.disconnect(b).unwrap();
    app.disconnect(a).unwrap();
    assert_eq!(sent, expected);
    assert_eq!(received, expected);
    let deadline = Instant::now() + Duration::from_secs(5);
    for id in [a, b] {
        loop {
            match app.recording_status(id).unwrap() {
                RecordingStatus::Finished => break,
                RecordingStatus::Draining if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5))
                }
                status => panic!("device {id}: {status:?}"),
            }
        }
    }
    check_segment(&tx, a, "TX", &expected);
    check_segment(&rx, b, "RX", &expected);
    drop(app);
    let root = fixture.0.clone();
    drop(fixture);
    assert!(!root.exists());
}
