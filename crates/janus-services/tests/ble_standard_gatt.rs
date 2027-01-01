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

const CUSTOM_RX: Path = Path {
    service: 1,
    characteristic: 2,
};
const CUSTOM_TX: Path = Path {
    service: 1,
    characteristic: 3,
};
#[derive(Clone)]
struct HybridFixture {
    raw: flume::Receiver<Vec<u8>>,
    hr: flume::Receiver<Vec<u8>>,
    reads: flume::Sender<Path>,
    writes: flume::Sender<Vec<u8>>,
}
impl BleBackend for HybridFixture {
    type Id = u8;
    type Connection = Self;
    async fn advertisements(&self) -> R<impl Stream<Item = Advertisement<u8>> + '_> {
        Ok(stream::empty())
    }
    async fn connect(&self, _: &u8) -> R<Self> {
        Ok(self.clone())
    }
}
impl Gatt for HybridFixture {
    async fn discover(&mut self) -> R<Vec<Channel>> {
        Ok(vec![CUSTOM_RX, CUSTOM_TX, HR, BAS]
            .into_iter()
            .map(|path| Channel {
                path,
                notify: path == CUSTOM_RX || path == HR,
                write: path == CUSTOM_TX,
                write_without_response: false,
            })
            .collect())
    }
    fn readable(&self, path: Path) -> bool {
        path == BAS || path == CUSTOM_TX
    }
    async fn read(&self, path: Path) -> R<Vec<u8>> {
        assert_eq!(path, BAS);
        self.reads.send(path).unwrap();
        Ok(vec![88])
    }
    async fn subscribe(&self, path: Path) -> R<impl Stream<Item = R<Vec<u8>>> + '_> {
        assert!(path == CUSTOM_RX || path == HR);
        Ok((if path == CUSTOM_RX {
            &self.raw
        } else {
            &self.hr
        })
        .stream()
        .map(Ok))
    }
    async fn write(&self, path: Path, bytes: &[u8], _: bool) -> R<()> {
        assert_eq!(path, CUSTOM_TX);
        self.writes.send(bytes.to_vec()).unwrap();
        Ok(())
    }
    async fn disconnect(self) -> R<()> {
        Ok(())
    }
}
fn pump_until(app: &mut AppService, mut predicate: impl FnMut(&AppService) -> bool) {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        app.pump();
        if predicate(app) {
            return;
        }
        assert!(Instant::now() < until, "expected event not received");
        thread::yield_now();
    }
}
#[test]
fn hybrid_source_keeps_gatt_binding_during_custom_rebind_and_independent_csv() {
    let (raw_tx, raw) = flume::bounded(8);
    let (hr_tx, hr) = flume::bounded(8);
    let (reads, read_seen) = flume::bounded(8);
    let (writes, write_seen) = flume::bounded(8);
    let mut app = AppService::new();
    let ready = app
        .begin_ble(
            HybridFixture {
                raw,
                hr,
                reads,
                writes,
            },
            BleConfig {
                id: 1,
                rx: CUSTOM_RX,
                tx: CUSTOM_TX,
                without_response: false,
            },
        )
        .unwrap()
        .recv_timeout(Duration::from_secs(4))
        .unwrap()
        .unwrap();
    let id = app.attach_ble(ready).unwrap();
    let key = app.session_key(id).unwrap();
    let raw_binding = app.stream_binding(id).unwrap();
    let gatt = app.standard_gatt_binding(id).unwrap();
    assert_eq!(gatt.device_id, raw_binding.device_id);
    assert!(!app.is_ble_monitor(key));
    assert_eq!(app.protocol_route(gatt).unwrap(), "ble/gatt/rx");
    assert_eq!(app.standard_gatt_readable_paths(key), vec![BAS]);
    assert_eq!(read_seen.recv_timeout(Duration::from_secs(4)).unwrap(), BAS);
    assert!(write_seen.is_empty());
    assert!(app.read_standard_gatt(key, CUSTOM_TX).is_err());
    assert!(app.read_standard_gatt(key, HR).is_err());
    pump_until(&mut app, |a| a.protocol_summary(gatt).unwrap().records == 1);
    let before = app.protocol_snapshot(gatt, 0).unwrap();
    let plain = || ProtocolConfig {
        id: "plain-text".into(),
        version: 1,
        line: None,
    };
    let custom = app.bind_protocol_config(raw_binding, plain()).unwrap();
    assert_eq!(app.standard_gatt_binding(id), Some(gatt));
    let after = app.protocol_snapshot(gatt, 0).unwrap();
    assert_eq!(after.records.len(), before.records.len());
    for (actual, expected) in after.records.iter().zip(&before.records) {
        assert_eq!(actual.seq, expected.seq);
        assert_eq!(actual.route, expected.route);
        assert_eq!(actual.fields, expected.fields);
    }
    assert!(app.bind_protocol_config(gatt, plain()).is_err());
    assert!(app.unbind_protocol(gatt).is_err());
    assert!(app.protocol_bindings().contains(&custom));
    assert!(app.protocol_bindings().contains(&gatt));
    let capture = std::env::temp_dir().join(format!(
        "janus-hybrid-gatt-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&capture).unwrap();
    app.start_simple_protocol_csv(gatt, &capture, "HybridFixture")
        .unwrap();
    app.start_simple_protocol_csv(custom, &capture, "HybridFixture")
        .unwrap();
    hr_tx.send(vec![0, 72]).unwrap();
    raw_tx.send(b"temp=45\n".to_vec()).unwrap();
    app.read_standard_gatt(key, BAS).unwrap();
    assert_eq!(read_seen.recv_timeout(Duration::from_secs(4)).unwrap(), BAS);
    pump_until(&mut app, |a| {
        a.protocol_summary(gatt).unwrap().records == 3
            && a.protocol_summary(custom).unwrap().records == 1
    });
    assert!(read_seen.is_empty(), "initial read and explicit read only");
    let mut feed = Feed::attach(&app, gatt).unwrap();
    let ghr = Group::Gatt {
        service: 0x180d,
        characteristic: 0x2a37,
    };
    assert_eq!(
        feed.points(ghr, Field::Signal("gatt.180d.2a37.heart_rate_bpm"))
            .map(|p| p.value)
            .collect::<Vec<_>>(),
        vec![Some(Value::Number(72.0))]
    );
    app.stop_protocol_csv(custom).unwrap();
    pump_until(&mut app, |a| {
        a.protocol_csv_status(custom).unwrap().finished
    });
    let custom_status = app.protocol_csv_status(custom).unwrap();
    assert!(custom_status.error.is_none());
    assert_eq!(custom_status.files.len(), 1);
    let custom_csv = std::fs::read_to_string(&custom_status.files[0]).unwrap();
    assert!(custom_csv.contains(",temp,45,"));
    assert!(!custom_csv.contains("gatt."));
    let next = app.unbind_protocol(custom).unwrap();
    assert_eq!(app.standard_gatt_binding(id), Some(gatt));
    assert!(app.binding_is_current(gatt));
    assert!(!app.binding_is_current(custom));
    assert_eq!(next.protocol.id, "raw");
    assert!(feed.refresh(&app));
    hr_tx.send(vec![0, 74]).unwrap();
    pump_until(&mut app, |a| a.protocol_summary(gatt).unwrap().records == 4);
    assert!(feed.refresh(&app));
    app.stop_protocol_csv(gatt).unwrap();
    pump_until(&mut app, |a| a.protocol_csv_status(gatt).unwrap().finished);
    let status = app.protocol_csv_status(gatt).unwrap();
    assert!(status.error.is_none());
    assert_eq!(status.files.len(), 1);
    let csv = std::fs::read_to_string(&status.files[0]).unwrap();
    assert!(csv.contains("gatt.180d.2a37.heart_rate_bpm,72,"));
    assert!(csv.contains("gatt.180d.2a37.heart_rate_bpm,74,"));
    assert!(csv.contains("gatt.180f.2a19.battery_level_percent,88,"));
    assert!(!csv.contains(",temp,45,"));
    app.send_request(key, SendRequest::bytes(vec![6])).unwrap();
    assert_eq!(
        write_seen.recv_timeout(Duration::from_secs(4)).unwrap(),
        vec![6]
    );
    app.disconnect(id).unwrap();
    pump_until(&mut app, |a| !a.is_connected(id));
    assert!(app.read_standard_gatt(key, BAS).is_err());
    assert!(!app.binding_is_current(gatt));
    assert!(app.protocol_snapshot(gatt, 0).is_err());
    for file in [&custom_status.files[0], &status.files[0]] {
        std::fs::remove_file(file).unwrap();
    }
    let mut parents = vec![
        custom_status.files[0].parent().unwrap(),
        status.files[0].parent().unwrap(),
    ];
    parents.sort();
    parents.dedup();
    for parent in parents {
        if parent != capture {
            std::fs::remove_dir(parent).unwrap();
        }
    }
    std::fs::remove_dir(capture).unwrap();
}
