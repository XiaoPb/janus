use janus_services::mqtt::*;
use std::{
    io::{self, ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    thread,
    time::Duration,
};

const WAIT: Duration = Duration::from_secs(2);
fn expect(s: &mut TcpStream, want: &[u8]) {
    let mut got = vec![0; want.len()];
    s.read_exact(&mut got).unwrap();
    assert_eq!(got, want);
}
#[test]
fn mqtt_clean_reconnect_and_retained_metadata() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    for (id, timeout) in [
        ("bad\0id", WAIT),
        ("j1", Duration::ZERO),
        ("j1", Duration::from_secs(3)),
    ] {
        assert!(
            matches!(Session::connect(addr,id,timeout),Err(e) if e.kind()==ErrorKind::InvalidInput)
        );
    }
    let broker = thread::spawn(move || {
        for i in 0..2 {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(WAIT)).unwrap();
            s.set_write_timeout(Some(WAIT)).unwrap();
            expect(&mut s, b"\x10\x0e\0\x04MQTT\x04\x02\0\0\0\x02j1");
            s.write_all(&[32, 2, 0, 0]).unwrap();
            if i == 0 {
                expect(&mut s, &[0x82, 6, 0, 1, 0, 1, b'a', 0]);
                s.write_all(&[0x31, 5, 0, 1, b'a', 0, 255, 0x90, 3, 0, 1, 0])
                    .unwrap();
            } else {
                expect(&mut s, &[0x31, 5, 0, 1, b'b', 0, 255]);
                expect(&mut s, &[0xe0, 0]);
            }
        }
    });
    let mut session = Session::connect(addr, "j1", WAIT).unwrap();
    let run = |req| {
        session
            .submit(req)
            .unwrap()
            .recv_timeout(WAIT)
            .unwrap()
            .unwrap()
    };
    assert_eq!(run(Request::Subscribe("a".into())), Reply::Complete);
    let msg = |topic: &str| Publication {
        topic: topic.into(),
        retain: true,
        payload: vec![0, 255],
    };
    assert_eq!(run(Request::Receive), Reply::Received(Some(msg("a"))));
    assert_eq!(run(Request::Reconnect), Reply::Complete);
    assert_eq!(run(Request::Publish(msg("b"))), Reply::Complete);
    session.stop().unwrap();
    session.stop().unwrap();
    assert_eq!(
        session.submit(Request::Receive).unwrap_err().kind(),
        ErrorKind::NotConnected
    );
    broker.join().unwrap();
}

struct Gate(mpsc::Sender<()>, mpsc::Receiver<()>, mpsc::Sender<()>);
impl Provider for Gate {
    fn execute(&mut self, _: Request) -> io::Result<Reply> {
        self.0.send(()).unwrap();
        self.1.recv_timeout(WAIT).unwrap();
        Ok(Reply::Complete)
    }
    fn disconnect(&mut self) -> io::Result<()> {
        self.2.send(()).unwrap();
        Ok(())
    }
}
#[test]
fn mqtt_bounded_and_drop() {
    let (started, ready) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let (done, closed) = mpsc::channel();
    let session = Session::start(Gate(started, wait, done)).unwrap();
    for req in [
        Request::Subscribe("+".into()),
        Request::Publish(Publication {
            topic: "x".into(),
            payload: vec![0; 1024 * 1024],
            retain: false,
        }),
    ] {
        assert_eq!(
            session.submit(req).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
    let first = session.submit(Request::Receive).unwrap();
    ready.recv_timeout(WAIT).unwrap();
    let tickets: Vec<_> = (0..8)
        .map(|_| session.submit(Request::Receive).unwrap())
        .collect();
    assert_eq!(
        session.submit(Request::Reconnect).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    for _ in 0..9 {
        release.send(()).unwrap();
    }
    for ticket in std::iter::once(first).chain(tickets) {
        assert_eq!(ticket.recv_timeout(WAIT).unwrap().unwrap(), Reply::Complete);
    }
    drop(session);
    closed.try_recv().unwrap();
}

use janus_services::{AppService, ServiceMode, SessionKey};
fn poll(service: &mut AppService, key: SessionKey) -> Event {
    let deadline = std::time::Instant::now() + WAIT + WAIT;
    loop {
        if let Some(event) = service.mqtt_poll(key).unwrap() {
            assert_eq!(event.session, key);
            assert_eq!(event.client_id, "j1");
            return event;
        }
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn facade_keeps_topics_separate_and_retires_epochs() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let mut mock = AppService::with_mode(ServiceMode::Mock);
    assert_eq!(
        mock.connect_mqtt(addr, "j1", WAIT).unwrap_err().kind(),
        ErrorKind::Unsupported
    );
    let broker = thread::spawn(move || {
        for i in 0..3 {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(WAIT + WAIT)).unwrap();
            s.set_write_timeout(Some(WAIT)).unwrap();
            expect(&mut s, b"\x10\x0e\0\x04MQTT\x04\x02\0\0\0\x02j1");
            if i == 1 {
                s.write_all(&[32, 2, 0, 5]).unwrap();
                continue;
            }
            s.write_all(&[32, 2, 0, 0]).unwrap();
            if i == 0 {
                let mut previous_id = None;
                for topic in b"ab" {
                    expect(&mut s, &[0x82, 6]);
                    let mut id_bytes = [0; 2];
                    s.read_exact(&mut id_bytes).unwrap();
                    let id = u16::from_be_bytes(id_bytes);
                    assert_ne!(id, 0);
                    assert_ne!(previous_id.replace(id), Some(id));
                    expect(&mut s, &[0, 1, *topic, 0]);
                    s.write_all(&[0x90, 3, id_bytes[0], id_bytes[1], 0])
                        .unwrap();
                }
                s.write_all(b"\x31\x05\0\x01ax=\x30\x05\0\x01b2\n\x30\x05\0\x01a1\n")
                    .unwrap();
            } else {
                expect(&mut s, &[0xe0, 0]);
            }
        }
    });
    let mut app = AppService::new();
    let key = app.connect_mqtt(addr, "j1", WAIT).unwrap();
    assert_eq!(
        app.connect_mqtt(addr, "j1", WAIT).unwrap_err().kind(),
        ErrorKind::AlreadyExists
    );
    for topic in ["a", "b"] {
        app.mqtt_submit(key, Request::Subscribe(topic.into()))
            .unwrap();
        assert_eq!(
            app.mqtt_submit(key, Request::Receive).unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
        assert_eq!(poll(&mut app, key).result.unwrap(), Reply::Complete);
    }
    for (topic, payload, retain) in [("a", "x=", true), ("b", "2\n", false), ("a", "1\n", false)] {
        app.mqtt_submit(key, Request::Receive).unwrap();
        let event = poll(&mut app, key);
        assert_eq!(event.endpoint, addr);
        assert_eq!(
            event.result.unwrap(),
            Reply::Received(Some(Publication {
                topic: topic.into(),
                payload: payload.as_bytes().to_vec(),
                retain
            }))
        );
    }
    app.mqtt_submit(key, Request::Receive).unwrap();
    assert_eq!(
        poll(&mut app, key).result.unwrap_err().kind(),
        ErrorKind::UnexpectedEof
    );
    assert_eq!(
        app.mqtt_submit(key, Request::Receive).unwrap_err().kind(),
        ErrorKind::NotConnected
    );
    let denied = app.mqtt_submit(key, Request::Reconnect).unwrap();
    assert_eq!(
        app.disconnect_mqtt(key).unwrap_err().kind(),
        ErrorKind::NotConnected
    );
    assert_eq!(
        poll(&mut app, denied).result.unwrap_err().kind(),
        ErrorKind::ConnectionRefused
    );
    assert_eq!(
        app.mqtt_submit(denied, Request::Receive)
            .unwrap_err()
            .kind(),
        ErrorKind::NotConnected
    );
    let fresh = app.mqtt_submit(denied, Request::Reconnect).unwrap();
    assert_eq!(fresh.epoch, key.epoch + 2);
    assert!(app.live_session(key).is_none());
    assert!(app.live_session(denied).is_none());
    assert!(app.request_disconnect(key).is_err());
    let current = app.live_session(fresh).unwrap();
    assert!(current.capabilities.topics);
    assert_eq!(
        current.capabilities.boundary,
        janus_services::Boundary::Message
    );
    assert_eq!((current.rx_bytes, current.tx_bytes), (0, 0));
    assert_eq!(poll(&mut app, fresh).result.unwrap(), Reply::Complete);
    app.mqtt_submit(fresh, Request::Receive).unwrap();
    assert!(app.disconnect_mqtt(fresh).unwrap());
    assert_eq!(
        app.mqtt_poll(fresh).unwrap_err().kind(),
        ErrorKind::NotConnected
    );
    assert_eq!(
        app.mqtt_submit(fresh, Request::Reconnect)
            .unwrap_err()
            .kind(),
        ErrorKind::NotConnected
    );
    broker.join().unwrap();
}

#[test]
fn live_mqtt_view_observes_ack_and_independent_publications() {
    use janus_services::{AppService, Control, Direction, SendRequest};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let broker = thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        s.set_read_timeout(Some(WAIT + WAIT)).unwrap();
        expect(&mut s, b"\x10\x0e\0\x04MQTT\x04\x02\0\0\0\x02j1");
        s.write_all(&[32, 2, 0, 0]).unwrap();
        expect(&mut s, &[0x82, 6, 0, 1, 0, 1, b'a', 0]);
        s.write_all(&[0x90, 3, 0, 1, 0]).unwrap();
        expect(&mut s, b"\x30\x05\0\x01a\0\xff");
        s.write_all(b"\x31\x05\0\x01a\0\xff").unwrap();
        expect(&mut s, &[0xe0, 0]);
    });
    let mut app = AppService::new();
    let key = app.connect_mqtt(addr, "j1", WAIT).unwrap();
    assert_eq!(app.mqtt_version(key), Some(MqttVersion::V311));
    let advanced = Mqtt5SubscribeOptions::new(
        MqttQos::AtMostOnce,
        Some(10),
        false,
        false,
        Mqtt5RetainHandling::Always,
        vec![],
    )
    .unwrap();
    assert!(
        app.execute(key, Control::Mqtt5Subscribe("a".into(), advanced))
            .is_err()
    );
    app.execute(key, Control::Subscribe("a".into())).unwrap();
    // Neither rejection may enqueue a SUBSCRIBE: the broker expects PUBLISH next.
    assert!(app.execute(key, Control::Subscribe("a".into())).is_err());
    assert!(
        app.execute(key, Control::Subscribe("x".repeat(65536)))
            .is_err()
    );
    let queued = app.mqtt_snapshot(key).unwrap();
    assert_eq!(queued.pending, ["a"]);
    assert!(queued.subscriptions.is_empty());
    let start = std::time::Instant::now();
    loop {
        app.pump();
        if !app.mqtt_snapshot(key).unwrap().subscriptions.is_empty() {
            break;
        }
        assert!(start.elapsed() < WAIT + WAIT);
        thread::sleep(std::time::Duration::from_millis(3));
    }
    app.send_request(key, SendRequest::topic("a", vec![0, 255]))
        .unwrap();
    loop {
        app.pump();
        if app.mqtt_snapshot(key).unwrap().messages.len() == 2 {
            break;
        }
        assert!(start.elapsed() < WAIT + WAIT);
        thread::sleep(std::time::Duration::from_millis(3));
    }
    let view = app.mqtt_snapshot(key).unwrap();
    assert!(view.pending.is_empty());
    assert_eq!(view.subscriptions, ["a"]);
    assert_eq!(view.messages[0].direction, Direction::Tx);
    assert_eq!(view.messages[1].direction, Direction::Rx);
    assert!(view.messages[1].retain);
    assert_eq!(&*view.messages[1].payload, &[0, 255]);
    assert_eq!(
        app.mqtt_snapshot_since(key, view.messages[0].sequence)
            .unwrap()
            .messages
            .len(),
        1
    );
    assert!(
        app.mqtt_snapshot(janus_services::SessionKey {
            epoch: key.epoch + 1,
            ..key
        })
        .is_none()
    );
    app.disconnect_mqtt(key).unwrap();
    assert!(app.mqtt_snapshot(key).is_none());
    broker.join().unwrap();
}

#[test]
fn wildcard_filter_and_unsubscribe_commit_only_after_matching_ack() {
    use janus_services::{AppService, Control, Direction, SendRequest};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (release, gate) = mpsc::sync_channel(1);
    let broker = thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        s.set_read_timeout(Some(WAIT + WAIT)).unwrap();
        expect(&mut s, b"\x10\x0e\0\x04MQTT\x04\x02\0\0\0\x02j1");
        s.write_all(b"\x20\x02\0\0").unwrap();
        expect(&mut s, b"\x82\x08\0\x01\0\x03a/+\0");
        s.write_all(b"\x90\x03\0\x01\0").unwrap();
        expect(&mut s, b"\xa2\x07\0\x02\0\x03a/+");
        s.write_all(b"\x30\x06\0\x03a/b\x5a").unwrap();
        gate.recv_timeout(WAIT).unwrap();
        s.write_all(b"\xb0\x02\0\x02").unwrap();
        // A declined second subscription cannot pollute the local list.
        expect(&mut s, b"\x82\x06\0\x03\0\x01#\0");
        s.write_all(b"\x90\x03\0\x03\x80").unwrap();
        expect(&mut s, b"\xe0\0");
    });
    let mut app = AppService::new();
    let key = app.connect_mqtt(addr, "j1", WAIT).unwrap();
    let pump_until = |app: &mut AppService,
                      until: &dyn Fn(&janus_services::MqttSnapshot) -> bool| {
        let deadline = std::time::Instant::now() + WAIT;
        loop {
            app.pump();
            if until(&app.mqtt_snapshot(key).unwrap()) {
                break;
            }
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(2));
        }
    };
    assert!(
        app.execute(key, Control::Subscribe("a/#/b".into()))
            .is_err()
    );
    assert!(
        app.send_request(key, SendRequest::topic("a/+", vec![0]))
            .is_err()
    );
    app.execute(key, Control::Subscribe("a/+".into())).unwrap();
    pump_until(&mut app, &|s| s.subscriptions == ["a/+"]);
    app.execute(key, Control::Unsubscribe("a/+".into()))
        .unwrap();
    assert!(
        app.execute(key, Control::Unsubscribe("a/+".into()))
            .is_err()
    );
    assert!(app.execute(key, Control::Subscribe("a/+".into())).is_err());
    let pending = app.mqtt_snapshot(key).unwrap();
    assert_eq!(pending.subscriptions, ["a/+"]);
    assert_eq!(pending.pending_unsubscribes, ["a/+"]);
    assert!(pending.pending.is_empty());
    pump_until(&mut app, &|s| {
        s.messages
            .iter()
            .any(|m| m.direction == Direction::Rx && m.topic == "a/b" && m.payload.as_ref() == b"Z")
    });
    assert_eq!(app.mqtt_snapshot(key).unwrap().subscriptions, ["a/+"]);
    release.send(()).unwrap();
    pump_until(&mut app, &|s| {
        s.subscriptions.is_empty() && s.pending_unsubscribes.is_empty()
    });
    app.execute(key, Control::Subscribe("#".into())).unwrap();
    pump_until(&mut app, &|s| s.pending.is_empty());
    assert!(app.mqtt_snapshot(key).unwrap().subscriptions.is_empty());
    app.disconnect_mqtt(key).unwrap();
    assert!(app.mqtt_snapshot(key).is_none());
    broker.join().unwrap();
}

#[test]
fn live_qos_records_real_broker_grant_and_only_acknowledged_tx() {
    use janus_services::{AppService, Control, Direction, SendRequest};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let (release, gate) = mpsc::sync_channel(1);
    let (submitted, wrote) = mpsc::sync_channel(1);
    let broker = thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        s.set_read_timeout(Some(WAIT + WAIT)).unwrap();
        expect(&mut s, b"\x10\x0e\0\x04MQTT\x04\x02\0\0\0\x02j1");
        s.write_all(b"\x20\x02\0\0").unwrap();
        expect(&mut s, b"\x82\x06\0\x01\0\x01#\x02");
        // QoS downgrade is legitimate; grant differs from requested.
        s.write_all(b"\x90\x03\0\x01\x01").unwrap();
        s.write_all(b"\x33\x06\0\x01a\0\x09R").unwrap();
        expect(&mut s, b"\x40\x02\0\x09");
        expect(&mut s, b"\x32\x06\0\x01a\0\x02T");
        submitted.send(()).unwrap();
        gate.recv_timeout(WAIT).unwrap();
        s.write_all(b"\x40\x02\0\x02").unwrap();
        expect(&mut s, b"\xe0\0");
    });
    let mut app = AppService::new();
    let key = app.connect_mqtt(addr, "j1", WAIT).unwrap();
    app.execute(
        key,
        Control::MqttSubscribe("#".into(), MqttQos::ExactlyOnce),
    )
    .unwrap();
    assert_eq!(app.mqtt_snapshot(key).unwrap().pending, ["#"]);
    let started = std::time::Instant::now();
    loop {
        app.pump();
        let snapshot = app.mqtt_snapshot(key).unwrap();
        if let Some(message) = snapshot.messages.first() {
            assert_eq!(snapshot.granted_qos.get("#"), Some(&MqttQos::AtLeastOnce));
            assert_eq!(snapshot.subscriptions, ["#"]);
            assert_eq!(message.direction, Direction::Rx);
            assert!(message.retain);
            assert_eq!(message.mqtt_qos, Some(MqttQos::AtLeastOnce));
            break;
        }
        assert!(started.elapsed() < WAIT);
        thread::yield_now();
    }
    app.execute(
        key,
        Control::MqttPublish(SendRequest::topic("a", b"T".to_vec()), MqttQos::AtLeastOnce),
    )
    .unwrap();
    wrote.recv_timeout(WAIT).unwrap();
    app.pump();
    assert_eq!(app.mqtt_snapshot(key).unwrap().messages.len(), 1);
    release.send(()).unwrap();
    let started = std::time::Instant::now();
    loop {
        app.pump();
        let snapshot = app.mqtt_snapshot(key).unwrap();
        if let Some(tx) = snapshot.messages.get(1) {
            assert_eq!(tx.direction, Direction::Tx);
            assert_eq!(tx.mqtt_qos, Some(MqttQos::AtLeastOnce));
            assert_eq!(tx.payload.as_ref(), b"T");
            break;
        }
        assert!(started.elapsed() < WAIT);
        thread::yield_now();
    }
    app.disconnect_mqtt(key).unwrap();
    broker.join().unwrap();
}

#[test]
fn live_recovery_refreshes_connack_without_replacing_the_app_session() {
    use janus_services::{AppService, Control, Direction, NetworkTarget, SendRequest, SessionKey};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (drop_first, stop_first) = mpsc::sync_channel(1);
    let (second_started, second_ready) = mpsc::sync_channel(1);
    let (second_ack, allow_ack) = mpsc::sync_channel(1);
    let broker = thread::spawn(move || {
        let (mut first, _) = listener.accept().unwrap();
        first.set_read_timeout(Some(WAIT)).unwrap();
        expect(&mut first, b"\x10\x0e\0\x04MQTT\x04\0\0\0\0\x02r1");
        first.write_all(b"\x20\x02\0\0").unwrap();
        expect(&mut first, b"\x82\x06\0\x01\0\x01a\0");
        first.write_all(b"\x90\x03\0\x01\0").unwrap();
        expect(&mut first, b"\x32\x06\0\x01a\0\x02T");
        stop_first.recv_timeout(WAIT).unwrap();
        drop(first);
        let (mut second, _) = listener.accept().unwrap();
        second.set_read_timeout(Some(WAIT)).unwrap();
        expect(&mut second, b"\x10\x0e\0\x04MQTT\x04\0\0\0\0\x02r1");
        second_started.send(()).unwrap();
        allow_ack.recv_timeout(WAIT).unwrap();
        second.write_all(b"\x20\x02\x01\0").unwrap();
        // Only the original QoS1 in-flight packet is retried, with DUP and the same ID.
        expect(&mut second, b"\x3a\x06\0\x01a\0\x02T");
        second.write_all(b"\x40\x02\0\x02").unwrap();
        // No automatic SUBSCRIBE or fresh PUBLISH occurs.
        expect(&mut second, b"\xe0\0");
    });
    let target = NetworkTarget::MqttTcpConfigured {
        host: "127.0.0.1".into(),
        port,
        options: Mqtt311Options::new("r1")
            .unwrap()
            .with_clean_session(false)
            .with_in_process_recovery()
            .unwrap(),
    };
    let mut app = AppService::new();
    let key = app.attach_network(target.open().unwrap()).unwrap();
    assert!(!app.mqtt_connack(key).unwrap().session_present);
    app.execute(key, Control::Subscribe("a".into())).unwrap();
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        app.pump();
        if app.mqtt_snapshot(key).unwrap().subscriptions == ["a"] {
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(2));
    }
    app.execute(
        key,
        Control::MqttPublish(SendRequest::topic("a", b"T".to_vec()), MqttQos::AtLeastOnce),
    )
    .unwrap();
    drop_first.send(()).unwrap();
    second_ready.recv_timeout(WAIT).unwrap();
    assert!(app.mqtt_connack(key).is_none());
    assert_eq!(app.mqtt_snapshot(key).unwrap().subscriptions, ["a"]);
    assert!(app.execute(key, Control::Subscribe("b".into())).is_err());
    assert!(app.mqtt_snapshot(key).unwrap().messages.is_empty());
    second_ack.send(()).unwrap();
    let deadline = std::time::Instant::now() + WAIT;
    while !app.mqtt_connack(key).is_some_and(|ack| ack.session_present) {
        app.pump();
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(app.session_key(key.session_id), Some(key));
    assert_eq!(app.mqtt_snapshot(key).unwrap().subscriptions, ["a"]);
    let deadline = std::time::Instant::now() + WAIT;
    let messages = loop {
        app.pump();
        let messages = app.mqtt_snapshot(key).unwrap().messages;
        if !messages.is_empty() {
            break messages;
        }
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(2));
    };
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].direction, Direction::Tx);
    assert_eq!(messages[0].mqtt_qos, Some(MqttQos::AtLeastOnce));
    assert_eq!(messages[0].payload.as_ref(), b"T");
    let stale = SessionKey {
        epoch: key.epoch + 1,
        ..key
    };
    assert!(app.mqtt_connack(stale).is_none());
    app.disconnect(key.session_id).unwrap();
    assert!(app.mqtt_connack(key).is_none());
    broker.join().unwrap();
}

#[test]
fn mqtt5_service_tracks_exact_live_version_and_confirmed_suback() {
    use janus_services::{AppService, Control, NetworkTarget, SessionKey};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (ack, gate) = mpsc::sync_channel(1);
    let broker = thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        s.set_read_timeout(Some(WAIT)).unwrap();
        expect(
            &mut s,
            b"\x10\x17\0\x04MQTT\x05\x02\0\0\x08\x21\0\x20\x27\0\x10\0\0\0\x02v5",
        );
        s.write_all(b"\x20\x03\0\0\0").unwrap();
        expect(
            &mut s,
            b"\x82\x1a\0\x01\x11\x0b\xac\x02\x26\0\x01k\0\x01x\x26\0\x01k\0\x01y\0\x03a/+\x2d",
        );
        s.write_all(b"\x31\x07\0\x03a/x\0R").unwrap();
        gate.recv_timeout(WAIT).unwrap();
        s.write_all(b"\x90\x04\0\x01\0\0").unwrap();
        expect(&mut s, b"\x82\x07\0\x02\0\0\x01b\0");
        s.write_all(b"\x90\x04\0\x02\0\x87").unwrap();
        expect(&mut s, b"\xe0\0");
    });
    let target = NetworkTarget::Mqtt5TcpConfigured {
        host: "127.0.0.1".into(),
        port,
        options: Mqtt311Options::new("v5").unwrap(),
    };
    let mut app = AppService::new();
    let key = app.attach_network(target.open().unwrap()).unwrap();
    assert_eq!(app.mqtt_version(key), Some(MqttVersion::V5));
    assert!(!app.mqtt_connack(key).unwrap().session_present);
    let opts = || {
        Mqtt5SubscribeOptions::new(
            MqttQos::AtLeastOnce,
            Some(300),
            true,
            true,
            Mqtt5RetainHandling::Never,
            vec![("k".into(), "x".into()), ("k".into(), "y".into())],
        )
        .unwrap()
    };
    let stale = SessionKey {
        epoch: key.epoch + 1,
        ..key
    };
    assert!(
        app.execute(stale, Control::Mqtt5Subscribe("a/+".into(), opts()))
            .is_err()
    );
    assert!(app.mqtt_version(stale).is_none());
    app.execute(key, Control::Mqtt5Subscribe("a/+".into(), opts()))
        .unwrap();
    let pump_until = |app: &mut AppService,
                      ready: &dyn Fn(&janus_services::MqttSnapshot) -> bool| {
        let end = std::time::Instant::now() + WAIT;
        loop {
            app.pump();
            if ready(&app.mqtt_snapshot(key).unwrap()) {
                break;
            }
            assert!(std::time::Instant::now() < end);
            thread::yield_now();
        }
    };
    pump_until(&mut app, &|v| !v.messages.is_empty());
    let before = app.mqtt_snapshot(key).unwrap();
    assert_eq!(before.pending, ["a/+"]);
    assert!(before.subscriptions.is_empty());
    assert_eq!(before.messages[0].topic, "a/x");
    assert_eq!(before.messages[0].payload.as_ref(), b"R");
    assert!(before.messages[0].retain);
    assert_eq!(before.messages[0].mqtt_qos, Some(MqttQos::AtMostOnce));
    ack.send(()).unwrap();
    pump_until(&mut app, &|v| {
        v.granted_qos.get("a/+") == Some(&MqttQos::AtMostOnce)
    });
    app.execute(
        key,
        Control::Mqtt5Subscribe(
            "b".into(),
            Mqtt5SubscribeOptions::new(
                MqttQos::AtMostOnce,
                None,
                false,
                false,
                Mqtt5RetainHandling::Always,
                vec![],
            )
            .unwrap(),
        ),
    )
    .unwrap();
    pump_until(&mut app, &|v| v.pending.is_empty());
    assert_eq!(app.mqtt_snapshot(key).unwrap().subscriptions, ["a/+"]);
    app.disconnect(key.session_id).unwrap();
    assert!(app.mqtt_version(key).is_none());
    broker.join().unwrap();
}
