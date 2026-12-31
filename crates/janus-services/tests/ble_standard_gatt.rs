#![cfg(feature = "ble-native")]
use futures_util::{Stream, StreamExt, stream};
use janus_services::dashboard::{Feed, Field, Group, Value};
use janus_services::{
    AppEvent, AppService, EventFilter, ProtocolConfig, SendRequest, ble::*, ble_gatt::uuid16,
};
use janus_transports::TransportError;
use std::{
    thread,
    time::{Duration, Instant},
};

type R<T> = Result<T, TransportError>;
const HR: Path = Path {
    service: uuid16(0x180d),
    characteristic: uuid16(0x2a37),
};
const BAS: Path = Path {
    service: uuid16(0x180f),
    characteristic: uuid16(0x2a19),
};
#[derive(Clone)]
struct MonitorFixture {
    notifications: flume::Receiver<Vec<u8>>,
    reads: flume::Sender<Path>,
}
impl BleBackend for MonitorFixture {
    type Id = u8;
    type Connection = Self;
    async fn advertisements(&self) -> R<impl Stream<Item = Advertisement<u8>> + '_> {
        Err::<stream::Empty<_>, _>(TransportError::Operation("unexpected scan".into()))
    }
    async fn connect(&self, _: &u8) -> R<Self> {
        Ok(self.clone())
    }
}
impl Gatt for MonitorFixture {
    async fn discover(&mut self) -> R<Vec<Channel>> {
        Ok(vec![
            Channel {
                path: HR,
                notify: true,
                write: true,
                write_without_response: true,
            },
            Channel {
                path: BAS,
                notify: false,
                write: true,
                write_without_response: true,
            },
        ])
    }
    fn readable(&self, path: Path) -> bool {
        path == BAS
    }
    async fn read(&self, path: Path) -> R<Vec<u8>> {
        assert_eq!(path, BAS);
        self.reads.send(path).unwrap();
        Ok(vec![87])
    }
    async fn subscribe(&self, path: Path) -> R<impl Stream<Item = R<Vec<u8>>> + '_> {
        assert_eq!(path, HR);
        Ok(self.notifications.stream().map(Ok))
    }
    async fn write(&self, _path: Path, _data: &[u8], _without: bool) -> R<()> {
        panic!("a monitor may never write")
    }
    async fn disconnect(self) -> R<()> {
        Ok(())
    }
}
#[test]
fn standard_gatt_monitor_routes_reads_and_notifications_without_double_publish() {
    let (tx, notifications) = flume::bounded(8);
    let (reads, read_seen) = flume::bounded(8);
    let mut app = AppService::new();
    let ready = app
        .begin_ble_monitor(
            MonitorFixture {
                notifications,
                reads,
            },
            BleMonitorConfig {
                id: 1,
                notify: vec![HR],
                read: vec![BAS],
            },
        )
        .unwrap()
        .recv_timeout(Duration::from_secs(4))
        .unwrap()
        .unwrap();
    let id = app.attach_ble(ready).unwrap();
    let key = app.session_key(id).unwrap();
    let binding = app.stream_binding(id).unwrap();
    assert_eq!(binding.protocol.id, "ble-gatt");
    assert_eq!(app.protocol_route(binding).unwrap(), "ble/gatt/rx");
    assert_eq!(app.protocol_ble_paths(binding), None);
    assert!(app.is_ble_monitor(key));
    assert_eq!(app.ble_monitor_readable_paths(key), vec![BAS]);
    assert!(read_seen.is_empty(), "no automatic read on connect");
    assert!(app.send_request(key, SendRequest::bytes(vec![1])).is_err());
    assert!(app.read_ble_monitor(key, HR).is_err());
    assert!(
        app.bind_protocol_config(
            binding,
            ProtocolConfig {
                id: "plain-text".into(),
                version: 1,
                line: None
            }
        )
        .is_err()
    );
    assert!(app.unbind_protocol(binding).is_err());
    let capture = std::env::temp_dir().join(format!(
        "janus-standard-gatt-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&capture).unwrap();
    app.start_simple_protocol_csv(binding, &capture, "MonitorFixture")
        .unwrap();
    let events = app.subscribe(EventFilter::all());
    tx.send(vec![0, 72]).unwrap();
    tx.send(vec![0]).unwrap(); // malformed value, not a cross-packet partial
    tx.send(vec![0, 76]).unwrap();
    let _request = app.read_ble_monitor(key, BAS).unwrap();
    assert_eq!(read_seen.recv_timeout(Duration::from_secs(4)).unwrap(), BAS);
    let until = Instant::now() + Duration::from_secs(4);
    loop {
        app.pump();
        if app.protocol_summary(binding).unwrap().records == 4 {
            break;
        }
        assert!(Instant::now() < until);
        thread::yield_now();
    }
    let snapshot = app.protocol_snapshot(binding, 0).unwrap();
    assert_eq!(snapshot.records.len(), 4);
    assert_eq!(snapshot.errors, 1);
    let feed = Feed::attach(&app, binding).unwrap();
    let heart = "gatt.180d.2a37.heart_rate_bpm";

    let ghr = Group::Gatt {
        service: 0x180d,
        characteristic: 0x2a37,
    };
    let gbat = Group::Gatt {
        service: 0x180f,
        characteristic: 0x2a19,
    };
    let vals: Vec<_> = feed
        .points(ghr, Field::Signal(heart))
        .map(|p| p.value)
        .collect();
    assert_eq!(
        vals,
        [Some(Value::Number(72.0)), None, Some(Value::Number(76.0))]
    );
    assert_eq!(app.protocol_field_unit(binding, heart), Some("bpm"));
    // The decoder's canonical battery key is stable; use the exact published key.
    let batt = snapshot
        .records
        .iter()
        .find(|r| janus_services::dashboard::group(r) == gbat)
        .unwrap();
    assert_eq!(batt.fields.len(), 1);
    assert_eq!(batt.fields[0].1, 87.0);
    assert_eq!(
        feed.points(gbat, Field::Signal(&batt.fields[0].0)).count(),
        1
    );
    assert_eq!(feed.points(gbat, Field::Signal(heart)).count(), 1);
    assert!(
        feed.points(ghr, Field::Signal(&batt.fields[0].0))
            .all(|p| p.value.is_none())
    );

    let raw = events
        .try_iter()
        .filter(|e| matches!(e, AppEvent::FrameReceived { .. }))
        .count();
    assert_eq!(
        raw, 4,
        "all raw values retained without duplicate protocol records"
    );
    assert_eq!(app.live_session(key).unwrap().tx_bytes, 0);
    app.stop_protocol_csv(binding).unwrap();
    let until = Instant::now() + Duration::from_secs(4);
    loop {
        app.pump();
        if app.protocol_csv_status(binding).unwrap().finished {
            break;
        }
        assert!(Instant::now() < until);
        thread::sleep(Duration::from_millis(5));
    }
    let status = app.protocol_csv_status(binding).unwrap();
    assert!(status.error.is_none(), "{status:?}");
    assert_eq!(status.files.len(), 1);
    let file = &status.files[0];
    assert_eq!(file.parent().unwrap(), capture.join("Gatt"));
    let csv = std::fs::read_to_string(file).unwrap();
    assert!(csv.starts_with("TimeMs,Field,Value,Text\r\n"));
    assert!(csv.contains("gatt.180d.2a37.heart_rate_bpm,72,"));
    assert!(csv.contains("gatt.180d.2a37.heart_rate_bpm,76,"));
    assert!(csv.contains("gatt.180f.2a19.battery_level_percent,87,"));
    assert!(csv.contains("gatt.180d.2a37.decode_error,"));
    assert_eq!(
        csv.matches("gatt.180d.2a37.sensor_contact_supported,0,")
            .count(),
        2
    );
    assert_eq!(csv.lines().count(), 7);
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(capture.join("Gatt")).unwrap();
    std::fs::remove_dir(capture).unwrap();
}
