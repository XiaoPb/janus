use janus_services::{
    AppService, LuaConnections, LuaProfile, NetworkTarget, Route, SendRequest,
    automation::ExternalHost,
    mqtt::{Mqtt311Options, MqttQos, MqttVersion},
};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::{Arc, atomic::AtomicBool},
    thread,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(5);
const TOPIC: &str = "janus/lua/authorized";
const TX: &str = "janus/lua/output";

struct Wire {
    socket: TcpStream,
    v5: bool,
}

impl Wire {
    fn link(listener: TcpListener, v5: bool) -> Self {
        let (socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(WAIT)).unwrap();
        socket.set_write_timeout(Some(WAIT)).unwrap();
        let mut wire = Self { socket, v5 };
        let connect = wire.frame(0x10);
        assert_eq!(connect[6], if v5 { 5 } else { 4 });
        assert_ne!(connect[7] & 2, 0);
        wire.socket
            .write_all(if v5 {
                &[0x20, 3, 0, 0, 0]
            } else {
                &[0x20, 2, 0, 0]
            })
            .unwrap();
        wire
    }

    fn frame(&mut self, header: u8) -> Vec<u8> {
        let mut prefix = [0; 2];
        self.socket.read_exact(&mut prefix).unwrap();
        assert_eq!(prefix[0], header);
        assert!(prefix[1] < 128);
        let mut body = vec![0; prefix[1] as usize];
        self.socket.read_exact(&mut body).unwrap();
        body
    }

    fn control(&mut self, subscribe: Option<u8>) -> [u8; 2] {
        let body = self.frame(if subscribe.is_some() { 0x82 } else { 0xa2 });
        let id = [body[0], body[1]];
        assert_ne!(id, [0, 0]);
        let mut field = &body[2..];
        if self.v5 {
            assert_eq!(field[0], 0);
            field = &field[1..];
        }
        assert_eq!(&field[..2], &(TOPIC.len() as u16).to_be_bytes());
        assert_eq!(&field[2..2 + TOPIC.len()], TOPIC.as_bytes());
        assert_eq!(&field[2 + TOPIC.len()..], subscribe.as_slice());
        id
    }

    fn sub(&self, id: [u8; 2], code: u8) -> Vec<u8> {
        if self.v5 {
            vec![0x90, 4, id[0], id[1], 0, code]
        } else {
            vec![0x90, 3, id[0], id[1], code]
        }
    }

    fn unsub(&self, id: [u8; 2], code: u8) -> Vec<u8> {
        if self.v5 {
            vec![0xb0, 4, id[0], id[1], 0, code]
        } else {
            vec![0xb0, 2, id[0], id[1]]
        }
    }

    fn publication(&self, retained: bool, value: &[u8]) -> Vec<u8> {
        let mut body = (TOPIC.len() as u16).to_be_bytes().to_vec();
        body.extend_from_slice(TOPIC.as_bytes());
        if self.v5 {
            body.push(0);
        }
        body.extend_from_slice(value);
        [
            vec![if retained { 0x31 } else { 0x30 }, body.len() as u8],
            body,
        ]
        .concat()
    }

    fn wait_for_close(&mut self) {
        let mut first = [0];
        match self.socket.read(&mut first) {
            Ok(0) => {}
            Ok(1) => {
                assert_eq!(first, [0xe0]);
                self.socket.read_exact(&mut first).unwrap();
                assert_eq!(first, [0]);
            }
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
            other => panic!("expected Janus to close before broker teardown: {other:?}"),
        }
    }

    fn initial_subscribe(&mut self) {
        let id = self.control(Some(0));
        self.socket.write_all(&self.sub(id, 0)).unwrap();
    }
}

fn drive<T>(app: &mut AppService, mut poll: impl FnMut(&mut AppService) -> Option<T>) -> T {
    let deadline = Instant::now() + WAIT;
    loop {
        app.pump();
        app.automation_tick_non_timers(Instant::now());
        if let Some(value) = poll(app) {
            return value;
        }
        assert!(
            Instant::now() < deadline,
            "MQTT dynamic control fixture timed out"
        );
        thread::sleep(Duration::from_millis(2));
    }
}

fn setup(
    listener: &TcpListener,
    v5: bool,
) -> (
    AppService,
    LuaConnections,
    janus_services::SessionKey,
    ExternalHost,
) {
    let host = Ipv4Addr::LOCALHOST.to_string();
    let port = listener.local_addr().unwrap().port();
    let options = Mqtt311Options::new("janus-lua-control").unwrap();
    let target = if v5 {
        NetworkTarget::Mqtt5TcpConfigured {
            host,
            port,
            options,
        }
    } else {
        NetworkTarget::MqttTcpConfigured {
            host,
            port,
            options,
        }
    };
    let mut app = AppService::new();
    let mut connections = LuaConnections::new(
        vec![("model".into(), LuaProfile::network(target).unwrap())],
        Arc::new(AtomicBool::new(false)),
        Instant::now() + Duration::from_secs(12),
    )
    .unwrap();
    connections.begin(&app, "model").unwrap();
    let key = drive(&mut app, |app| connections.poll(app, "model").unwrap());
    assert_eq!(
        app.mqtt_version(key),
        Some(if v5 {
            MqttVersion::V5
        } else {
            MqttVersion::V311
        })
    );
    let rx = Route::Topic(TOPIC.into());
    let mut sub = app
        .begin_lua_mqtt_rx(key, &rx, MqttQos::AtMostOnce, Instant::now() + WAIT)
        .unwrap();
    drive(&mut app, |_| sub.try_complete().unwrap());
    let mut host = app
        .automation_external_batch(
            vec![(key, SendRequest::topic(TX, Vec::new()), rx)],
            Instant::now(),
        )
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(
        host.mqtt_unsubscribe(TOPIC, 100),
        Err("permission_denied".into())
    );
    assert!(
        connections
            .authorize_mqtt_control(&mut app, "model", TX, &mut host)
            .is_err()
    );
    connections
        .authorize_mqtt_control(&mut app, "model", TOPIC, &mut host)
        .unwrap();
    (app, connections, key, host)
}

fn retained_cycle(v5: bool) {
    let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let server = socket.try_clone().unwrap();
    let (ready, authorized) = std::sync::mpsc::channel();
    let broker = thread::spawn(move || {
        let mut wire = Wire::link(server, v5);
        wire.initial_subscribe();
        authorized.recv_timeout(WAIT).unwrap();
        wire.socket
            .write_all(&wire.publication(false, b"first\nstale\npartial"))
            .unwrap();
        if v5 {
            let denied = wire.control(None);
            wire.socket.write_all(&wire.unsub(denied, 0x87)).unwrap();
        }
        let id = wire.control(None);
        let mut unset = wire.unsub(id, if v5 { 0x11 } else { 0 });
        unset.extend(wire.publication(false, b"old"));
        wire.socket.write_all(&unset).unwrap();

        let denied = wire.control(Some(1));
        wire.socket
            .write_all(&wire.sub(denied, if v5 { 0x87 } else { 0x80 }))
            .unwrap();
        let fresh = wire.control(Some(1));
        let mut ack = wire.sub(fresh, 0);
        ack.extend(wire.publication(true, &[0x00, 0xff]));
        ack.extend(wire.publication(false, b"fresh\n"));
        wire.socket.write_all(&ack).unwrap();
        assert_eq!(wire.frame(0xe0), Vec::<u8>::new());
    });
    let (mut app, _connections, key, mut host) = setup(&socket, v5);
    ready.send(()).unwrap();
    let worker = thread::spawn(move || {
        host.set_deadline(Instant::now() + WAIT);
        let schema = host
            .protocol("bind", serde_json::json!({"protocol_id":"plain-text"}))
            .unwrap();
        let next_frame = serde_json::json!({"handle":schema["handle"],"opts":{"timeout_ms":200}});
        assert_eq!(
            host.protocol("next_frame", next_frame.clone()).unwrap()["text"],
            "first"
        );
        assert_eq!(
            host.mqtt_subscribe(TX, MqttQos::AtMostOnce, 250),
            Err("permission_denied".into())
        );
        assert_eq!(
            host.mqtt_unsubscribe("janus/#", 250),
            Err("permission_denied".into())
        );
        assert_eq!(
            host.mqtt_subscribe(TOPIC, MqttQos::AtMostOnce, 500),
            Err("already_subscribed".into())
        );
        if v5 {
            assert_eq!(
                host.mqtt_unsubscribe(TOPIC, 500),
                Err("subscription_rejected".into())
            );
            assert_eq!(
                host.mqtt_subscribe(TOPIC, MqttQos::AtMostOnce, 500),
                Err("already_subscribed".into())
            );
        }
        assert_eq!(host.mqtt_unsubscribe(TOPIC, 500), Ok(()));
        assert_eq!(
            host.mqtt_unsubscribe(TOPIC, 500),
            Err("not_subscribed".into())
        );
        assert_eq!(host.next_message(50), Ok(None));
        assert_eq!(
            host.protocol("next_frame", next_frame.clone()),
            Err("timeout".into())
        );
        assert_eq!(
            host.mqtt_subscribe(TOPIC, MqttQos::AtLeastOnce, 500),
            Err("subscription_rejected".into())
        );
        assert_eq!(
            host.mqtt_subscribe(TOPIC, MqttQos::AtLeastOnce, 500),
            Ok(MqttQos::AtMostOnce)
        );
        let fresh = host.next_message(500).unwrap().unwrap();
        assert!(fresh.retain);
        assert_eq!(&*fresh.payload, &[0, 255]);
        assert_eq!(
            host.protocol("next_frame", next_frame).unwrap()["text"],
            "fresh"
        );
        host.finish(Ok(()));
    });
    drive(&mut app, |_| worker.is_finished().then_some(()));
    worker.join().unwrap();
    app.request_disconnect(key).unwrap();
    broker.join().unwrap();
}

#[test]
fn mqtt311_exact_sub_unsub_reject_retry_and_retained_order() {
    retained_cycle(false);
}

#[test]
fn mqtt5_denied_and_no_subscription_unsuback_are_distinct() {
    retained_cycle(true);
}

fn unknown_unsuback(wrong_id: bool) {
    let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let server = socket.try_clone().unwrap();
    let (received, wire_progress) = std::sync::mpsc::channel();
    let broker = thread::spawn(move || {
        let mut wire = Wire::link(server, false);
        wire.initial_subscribe();
        let id = wire.control(None);
        received.send(()).unwrap();
        if wrong_id {
            let other = (u16::from_be_bytes(id) ^ 0x0100).to_be_bytes();
            wire.socket.write_all(&wire.unsub(other, 0)).unwrap();
            wire.wait_for_close();
        } else {
            // The broker saw the exact command but withheld the response.
            // Require Janus to retire it before producing the late ACK.
            assert_eq!(wire.frame(0xe0), Vec::<u8>::new());
            let _ = wire.socket.write_all(&wire.unsub(id, 0));
        }
    });
    let (mut app, _connections, key, mut host) = setup(&socket, false);
    let worker = thread::spawn(move || {
        host.set_deadline(Instant::now() + WAIT);
        assert!(host.mqtt_unsubscribe(TOPIC, 100).is_err());
    });
    drive(&mut app, |app| {
        (worker.is_finished() && app.live_session(key).is_none()).then_some(())
    });
    worker.join().unwrap();
    assert_eq!(wire_progress.try_recv(), Ok(()));
    broker.join().unwrap();
}

#[test]
fn mqtt5_duplicate_unsuback_cannot_complete_new_subscribe() {
    let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let server = socket.try_clone().unwrap();
    let broker = thread::spawn(move || {
        let mut wire = Wire::link(server, true);
        wire.initial_subscribe();
        let first = wire.control(None);
        wire.socket.write_all(&wire.unsub(first, 0)).unwrap();
        let second = wire.control(Some(0));
        assert_ne!(first, second);
        wire.socket.write_all(&wire.unsub(first, 0)).unwrap();
        wire.wait_for_close();
    });
    let (mut app, _connections, key, mut host) = setup(&socket, true);
    let worker = thread::spawn(move || {
        host.set_deadline(Instant::now() + WAIT);
        assert_eq!(host.mqtt_unsubscribe(TOPIC, 500), Ok(()));
        assert!(
            host.mqtt_subscribe(TOPIC, MqttQos::AtMostOnce, 500)
                .is_err()
        );
    });
    drive(&mut app, |app| {
        (worker.is_finished() && app.live_session(key).is_none()).then_some(())
    });
    worker.join().unwrap();
    broker.join().unwrap();
}

#[test]
fn mqtt311_wrong_or_late_wire_ack_does_not_confirm() {
    unknown_unsuback(true);
    unknown_unsuback(false);
}
