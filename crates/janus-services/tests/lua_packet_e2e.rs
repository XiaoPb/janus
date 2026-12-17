use janus_services::{
    AppService, Boundary, Direction, NetworkTarget, Route, SendRequest, TransportState,
    automation::AutomationState, mqtt::MqttQos,
};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(5);
const TOPIC: &str = "janus/lua/packets";
const TX_TOPIC: &str = "janus/lua/output";

fn read_frame(socket: &mut TcpStream, header: u8) -> Vec<u8> {
    let mut prefix = [0; 2];
    socket.read_exact(&mut prefix).unwrap();
    assert_eq!(prefix[0], header);
    assert!(prefix[1] < 128);
    let mut body = vec![0; prefix[1] as usize];
    socket.read_exact(&mut body).unwrap();
    body
}

fn publication(socket: &mut TcpStream, topic: &str, retained_id: Option<u16>, payload: &[u8]) {
    let mut body = (topic.len() as u16).to_be_bytes().to_vec();
    body.extend_from_slice(topic.as_bytes());
    if let Some(id) = retained_id {
        body.extend_from_slice(&id.to_be_bytes());
    }
    body.extend_from_slice(payload);
    assert!(body.len() < 128);
    socket
        .write_all(&[
            if retained_id.is_some() { 0x33 } else { 0x30 },
            body.len() as u8,
        ])
        .unwrap();
    socket.write_all(&body).unwrap();
}

fn drive(app: &mut AppService, mut ready: impl FnMut(&AppService) -> bool) {
    let deadline = Instant::now() + WAIT;
    while !ready(app) {
        app.pump();
        app.automation_tick(Instant::now());
        assert!(
            Instant::now() < deadline,
            "automation packet fixture timed out"
        );
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn native_mqtt_automation_packet_reads_and_publishes_are_exact() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (ready, wait_until_reserved) = mpsc::channel::<()>();
    let (write_seen, wait_for_write) = mpsc::channel::<()>();
    let (allow_ack, wait_for_ack) = mpsc::channel::<()>();
    let (published, publish_completed) = mpsc::channel::<u64>();
    let broker = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(WAIT)).unwrap();
        socket.set_write_timeout(Some(WAIT)).unwrap();
        let hello = read_frame(&mut socket, 0x10);
        assert_eq!(&hello[12..], b"janus-lua-client");
        socket.write_all(&[0x20, 2, 0, 0]).unwrap();
        let sub = read_frame(&mut socket, 0x82);
        assert_eq!(&sub[4..4 + TOPIC.len()], TOPIC.as_bytes());
        assert_eq!(sub[4 + TOPIC.len()], 2);
        socket.write_all(&[0x90, 3, sub[0], sub[1], 1]).unwrap();
        wait_until_reserved.recv_timeout(WAIT).unwrap();

        publication(&mut socket, "janus/lua/unrelated", None, b"unrelated");
        publication(&mut socket, TOPIC, Some(42), &[]);
        publication(&mut socket, TOPIC, None, &[0, 255]);
        assert_eq!(read_frame(&mut socket, 0x40), [0, 42]);

        // Nonzero packet ID, QoS1 and explicit retain, zero-length payload.
        let publish = read_frame(&mut socket, 0x33);
        let topic_end = 2 + TX_TOPIC.len();
        assert_eq!(&publish[..2], &(TX_TOPIC.len() as u16).to_be_bytes());
        assert_eq!(&publish[2..topic_end], TX_TOPIC.as_bytes());
        assert_eq!(publish.len(), topic_end + 2);
        let id = &publish[topic_end..];
        assert_ne!(id, [0, 0]);
        write_seen.send(()).unwrap();
        wait_for_ack.recv_timeout(WAIT).unwrap();
        socket.write_all(&[0x40, 2, id[0], id[1]]).unwrap();

        // QoS2 completes only after PUBCOMP, not after sending PUBREL.
        let publish = read_frame(&mut socket, 0x34);
        assert_eq!(&publish[2..topic_end], TX_TOPIC.as_bytes());
        assert_eq!(&publish[topic_end + 2..], b"qos2");
        let id = &publish[topic_end..topic_end + 2];
        assert_ne!(id, [0, 0]);
        socket.write_all(&[0x50, 2, id[0], id[1]]).unwrap();
        assert_eq!(read_frame(&mut socket, 0x62), id);
        write_seen.send(()).unwrap();
        wait_for_ack.recv_timeout(WAIT).unwrap();
        socket.write_all(&[0x70, 2, id[0], id[1]]).unwrap();

        // The completing typed publish must not change legacy send flags.
        let raw = read_frame(&mut socket, 0x30);
        assert_eq!(&raw[2..topic_end], TX_TOPIC.as_bytes());
        assert_eq!(&raw[topic_end..], b"raw");
        assert!(read_frame(&mut socket, 0xe0).is_empty());
    });

    let mut app = AppService::new();
    let ready_session = NetworkTarget::MqttTcp {
        host: Ipv4Addr::LOCALHOST.to_string(),
        port,
        client_id: "janus-lua-client".into(),
    }
    .open()
    .unwrap();
    let key = app.attach_network(ready_session).unwrap();
    drive(&mut app, |app| {
        app.live_session(key)
            .is_some_and(|session| session.state == TransportState::Open)
    });
    let sub_deadline = Instant::now() + WAIT;
    for unauthorized in [
        Route::Topic("janus/#".into()),
        Route::Topic("$share/team/janus/lua/packets".into()),
        Route::Default,
    ] {
        assert!(
            app.begin_lua_mqtt_rx(key, &unauthorized, MqttQos::ExactlyOnce, sub_deadline)
                .is_err()
        );
    }
    let route = Route::Topic(TOPIC.into());
    let mut sub = app
        .begin_lua_mqtt_rx(key, &route, MqttQos::ExactlyOnce, sub_deadline)
        .unwrap();
    drive(&mut app, |_| sub.try_complete().unwrap().is_some());
    assert_eq!(sub.try_complete(), Ok(Some(MqttQos::AtLeastOnce)));
    assert!(
        app.mqtt_snapshot_since(key, u64::MAX)
            .is_some_and(|snapshot| snapshot.subscriptions.iter().any(|topic| topic == TOPIC))
    );
    let mut host = app
        .automation_external_batch(
            vec![(key, SendRequest::topic(TX_TOPIC, Vec::new()), route.clone())],
            Instant::now(),
        )
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(
        host.mqtt_unsubscribe(TOPIC, 250),
        Err("permission_denied".into())
    );
    ready.send(()).unwrap();

    let script = thread::spawn(move || {
        host.set_deadline(Instant::now() + WAIT);
        let first = host.next_message(2500).unwrap().unwrap();
        let next = host.next_message(2500).unwrap().unwrap();
        assert_eq!(first.route, route);
        assert_eq!(next.route, route);
        assert_eq!(first.boundary, Boundary::Message);
        assert_eq!(next.boundary, Boundary::Message);
        assert_eq!(first.direction, Direction::Rx);
        assert_eq!(next.direction, Direction::Rx);
        assert!(first.retain);
        assert!(!next.retain);
        assert_eq!(first.mqtt_qos, Some(MqttQos::AtLeastOnce));
        assert_eq!(next.mqtt_qos, Some(MqttQos::AtMostOnce));
        assert!(first.payload.is_empty());
        assert_eq!(&*next.payload, &[0, 255]);
        assert_eq!(host.next_message(1), Ok(None));
        assert!(
            host.publish_mqtt(TOPIC, b"wrong", MqttQos::AtLeastOnce, true)
                .is_err()
        );
        let id = host
            .publish_mqtt(TX_TOPIC, b"", MqttQos::AtLeastOnce, true)
            .unwrap();
        published.send(id).unwrap();
        let qos2_id = host
            .publish_mqtt(TX_TOPIC, b"qos2", MqttQos::ExactlyOnce, false)
            .unwrap();
        published.send(qos2_id).unwrap();
        assert_ne!(id, qos2_id);
        assert_ne!(host.send(b"raw").unwrap(), qos2_id);
        host.finish(Ok(()));
    });
    drive(&mut app, |_| wait_for_write.try_recv().is_ok());
    let pending = app.automation_snapshot(key).unwrap();
    assert_eq!((pending.submitted, pending.written), (1, 0));
    assert!(matches!(
        publish_completed.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    let exact_id = pending.pending.unwrap().0;
    allow_ack.send(()).unwrap();

    drive(&mut app, |_| wait_for_write.try_recv().is_ok());
    let pending = app.automation_snapshot(key).unwrap();
    assert_eq!((pending.submitted, pending.written), (2, 1));
    assert_eq!(publish_completed.try_recv().unwrap(), exact_id);
    assert!(matches!(
        publish_completed.try_recv(),
        Err(mpsc::TryRecvError::Empty)
    ));
    let exact_qos2_id = pending.pending.unwrap().0;
    allow_ack.send(()).unwrap();

    drive(&mut app, |app| {
        app.automation_snapshot(key)
            .is_some_and(|snapshot| !snapshot.active())
    });
    script.join().unwrap();
    assert_eq!(publish_completed.try_recv().unwrap(), exact_qos2_id);
    assert_eq!(app.automation_snapshot(key).unwrap().written, 3);
    assert_eq!(
        app.automation_snapshot(key).unwrap().state,
        AutomationState::Completed
    );
    app.request_disconnect(key).unwrap();
    broker.join().unwrap();
}
