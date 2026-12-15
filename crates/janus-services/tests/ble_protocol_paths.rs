#![cfg(feature = "ble-native")]
use futures_util::{Stream, StreamExt, stream};
use janus_services::{AppEvent, AppService, EventFilter, ProtocolCommand, ProtocolConfig, ble::*};
use janus_transports::TransportError;
use std::{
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
#[derive(Clone)]
struct NotifyOnly(
    flume::Receiver<Vec<u8>>,
    flume::Receiver<Vec<u8>>,
    flume::Sender<Path>,
);
const ALT_RX: Path = Path {
    service: 3,
    characteristic: 9,
};
const ALT_TX: Path = Path {
    service: 4,
    characteristic: 9,
};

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
        Ok([RX, TX, ALT_RX, ALT_TX]
            .map(|path| Channel {
                path,
                notify: path == RX || path == ALT_RX,
                write: path == TX || path == ALT_TX,
                write_without_response: false,
            })
            .to_vec())
    }
    async fn subscribe(&self, rx: Path) -> R<impl Stream<Item = R<Vec<u8>>> + '_> {
        let stream = if rx == RX {
            &self.0
        } else {
            assert_eq!(rx, ALT_RX);
            &self.1
        };
        Ok(stream.stream().map(Ok))
    }
    async fn write(&self, tx: Path, _: &[u8], _: bool) -> R<()> {
        self.2.send(tx).unwrap();
        Ok(())
    }
    async fn disconnect(self) -> R<()> {
        Ok(())
    }
}

#[test]
fn protocol_uses_selected_service_even_for_identical_characteristic_uuids() {
    let (a, rx) = flume::bounded(4);
    let (b, rx2) = flume::bounded(4);
    let (write, sent) = flume::bounded(4);
    let wait = Duration::from_secs(4);
    let mut app = AppService::new();
    let ready = app
        .begin_ble(NotifyOnly(rx, rx2, write), config())
        .unwrap()
        .recv_timeout(wait)
        .unwrap()
        .unwrap();
    let id = app.attach_ble(ready).unwrap();
    let initial = app.stream_binding(id).unwrap();
    let config = || ProtocolConfig {
        id: "plain-text".into(),
        version: 1,
        line: None,
    };
    assert!(
        app.bind_ble_protocol(initial, [TX, RX], config(), None, None)
            .is_err()
    );
    assert_eq!(app.protocol_ble_paths(initial), Some([RX, TX]));
    let pending = app.subscribe(EventFilter::all());
    b.send(b"previous".to_vec()).unwrap();
    let deadline = Instant::now() + wait;
    loop {
        app.pump();
        if pending
            .try_iter()
            .any(|e| matches!(e, AppEvent::FrameReceived { .. }))
        {
            break;
        }
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    let binding = app
        .bind_ble_protocol(initial, [ALT_RX, ALT_TX], config(), None, None)
        .unwrap();
    assert_eq!(app.protocol_ble_paths(initial), None);
    let events = app.subscribe(EventFilter::all());
    a.send(b"ignore=8\n".to_vec()).unwrap();
    b.send(b"tail=99\ntemp=45\n".to_vec()).unwrap();
    let end = Instant::now() + wait;
    let mut lines = Vec::new();
    let mut raw = 0;
    while raw < 2 {
        assert!(Instant::now() < end);
        app.pump();
        raw += events
            .try_iter()
            .inspect(|e| {
                if let AppEvent::TextLine { line, .. } = e {
                    lines.push(line.clone())
                }
            })
            .filter(|e| matches!(e, AppEvent::FrameReceived { .. }))
            .count();
        thread::yield_now()
    }
    assert_eq!(lines, ["temp=45"]);
    let snapshot = app.protocol_snapshot(binding, 0).unwrap();
    assert_eq!(snapshot.records.len(), 1);
    assert_eq!(
        snapshot.records[0].route,
        format!(
            "ble/{:032x}/{:032x}/rx",
            ALT_RX.service, ALT_RX.characteristic
        )
    );
    let cmd = app
        .preview_command(binding, ProtocolCommand::Line("read".into()))
        .unwrap();
    app.send_command(cmd).unwrap();
    assert_eq!(sent.recv_timeout(wait).unwrap(), ALT_TX);
    drop(b);
    let deadline = Instant::now() + wait;
    while app
        .ble_channels(app.session_key(id).unwrap())
        .iter()
        .any(|c| c.path == ALT_RX && c.notify)
    {
        app.pump();
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    let cmd = app
        .preview_command(binding, ProtocolCommand::Line("read".into()))
        .unwrap();
    assert!(
        app.send_command(cmd)
            .unwrap_err()
            .to_string()
            .contains("rebind")
    );
    assert!(sent.is_empty());
    app.disconnect(id).unwrap();
}
