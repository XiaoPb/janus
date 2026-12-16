use janus_transports::mqtt::{Mqtt5RetainHandling, Mqtt5SubscribeOptions, MqttQos};

#[test]
fn advanced_options_reject_out_of_range_identifiers_and_invalid_utf8_fields() {
    for invalid in [0, 268_435_456, u32::MAX] {
        assert!(
            Mqtt5SubscribeOptions::new(
                MqttQos::AtMostOnce,
                Some(invalid),
                false,
                false,
                Mqtt5RetainHandling::Always,
                vec![]
            )
            .is_err()
        );
    }
    assert!(
        Mqtt5SubscribeOptions::new(
            MqttQos::AtMostOnce,
            None,
            false,
            false,
            Mqtt5RetainHandling::Always,
            vec![("bad\0key".into(), "value".into())]
        )
        .is_err()
    );
}

use janus_transports::{
    TransportError,
    mqtt::{self, Mqtt311Options},
    session::{Control, Event, SendRequest, Transport},
};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    thread,
    time::Duration,
};

const WAIT: Duration = Duration::from_secs(3);
const HELLO: &[u8] = b"\x10\x17\0\x04MQTT\x05\x02\0\0\x08\x21\0\x20\x27\0\x10\0\0\0\x02v5";
const ACK: &[u8] = &[0x20, 3, 0, 0, 0];

fn exact(stream: &mut TcpStream, bytes: &[u8]) {
    let mut buf = vec![0; bytes.len()];
    stream.read_exact(&mut buf).unwrap();
    assert_eq!(buf, bytes);
}

fn advanced() -> Mqtt5SubscribeOptions {
    Mqtt5SubscribeOptions::new(
        MqttQos::AtLeastOnce,
        Some(300),
        true,
        true,
        Mqtt5RetainHandling::Never,
        vec![("k".into(), "x".into()), ("k".into(), "y".into())],
    )
    .unwrap()
}

fn listener() -> TcpListener {
    TcpListener::bind("127.0.0.1:0").unwrap()
}

fn accept(listener: TcpListener) -> TcpStream {
    let (mut s, _) = listener.accept().unwrap();
    s.set_read_timeout(Some(WAIT)).unwrap();
    s.set_write_timeout(Some(WAIT)).unwrap();
    exact(&mut s, HELLO);
    s
}

fn connected(
    listener: &TcpListener,
) -> (janus_transports::session::Session, flume::Receiver<Event>) {
    let (mut session, meta) = mqtt::tcp_session_v5(
        "127.0.0.1",
        listener.local_addr().unwrap().port(),
        Mqtt311Options::new("v5").unwrap(),
        WAIT,
    )
    .unwrap();
    let events = session.take_events().unwrap();
    session.open().unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
    // Caller arranges for the already-created listener to serve CONNACK.
    assert!(meta.snapshot().is_none());
    (session, events)
}

#[test]
fn mqtt5_explicit_clean_start_off_accepts_fresh_ack_without_replaying() {
    let l = listener();
    let port = l.local_addr().unwrap().port();
    let (mut session, ready) = mqtt::tcp_session_v5(
        "127.0.0.1",
        port,
        Mqtt311Options::new("v5")
            .unwrap()
            .with_clean_session(false)
            .with_mqtt5_session(30, false)
            .unwrap(),
        WAIT,
    )
    .expect("an explicit MQTT 5 Clean Start=false must be sent to the broker");
    let events = session.take_events().unwrap();
    let peer = thread::spawn(move || {
        let mut socket = accept_session(&l, *b"v5", false, 30);
        socket.write_all(ACK).unwrap();
        exact(&mut socket, &[0xe0, 0]);
    });
    session.open().unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
    assert!(!ready.snapshot().unwrap().session_present);
    session.close().unwrap();
    peer.join().unwrap();
}

fn accept_session(l: &TcpListener, id: [u8; 2], clean: bool, expiry: u32) -> TcpStream {
    let (mut s, _) = l.accept().unwrap();
    s.set_read_timeout(Some(WAIT)).unwrap();
    s.set_write_timeout(Some(WAIT)).unwrap();
    let mut expected = HELLO.to_vec();
    expected[9] = if clean { 2 } else { 0 };
    let n = expected.len();
    expected[n - 2..].copy_from_slice(&id);
    if expiry != 0 {
        expected[1] += 5;
        expected[12] += 5;
        expected.splice(13..13, [0x11].into_iter().chain(expiry.to_be_bytes()));
    }
    exact(&mut s, &expected);
    s
}

fn persistent_session(
    l: &TcpListener,
    id: &str,
    clean: bool,
) -> (janus_transports::session::Session, mqtt::MqttReady) {
    mqtt::tcp_session_v5(
        "127.0.0.1",
        l.local_addr().unwrap().port(),
        Mqtt311Options::new(id)
            .unwrap()
            .with_clean_session(clean)
            .with_mqtt5_session(30, true)
            .unwrap(),
        WAIT,
    )
    .unwrap()
}

#[test]
fn mqtt5_resume_replays_only_inflight_qos1_qos2_and_correlates_receives() {
    let l = listener();
    let (mut session, ready) = persistent_session(&l, "r1", true);
    let events = session.take_events().unwrap();
    let fixture = thread::spawn(move || {
        let mut first = accept_session(&l, *b"r1", true, 30);
        // Server overrides the requested expiry to 15 seconds.
        first
            .write_all(&[0x20, 8, 0, 0, 5, 0x11, 0, 0, 0, 15])
            .unwrap();
        exact(&mut first, &[0x32, 7, 0, 1, b'a', 0, 1, 0, 7]);
        exact(&mut first, &[0x34, 7, 0, 1, b'a', 0, 2, 0, 8]);
        exact(&mut first, &[0x34, 7, 0, 1, b'a', 0, 3, 0, 9]);
        first
            .write_all(&[0x50, 2, 0, 2, 0x34, 7, 0, 1, b'r', 0, 8, 0, 11])
            .unwrap();
        exact(&mut first, &[0x62, 2, 0, 2, 0x50, 2, 0, 8]);
        drop(first);
        let mut resumed = accept_session(&l, *b"r1", false, 30);
        resumed.write_all(&[0x20, 3, 1, 0, 0]).unwrap();
        exact(
            &mut resumed,
            &[
                0x3a, 7, 0, 1, b'a', 0, 1, 0, 7, 0x3c, 7, 0, 1, b'a', 0, 3, 0, 9, 0x62, 2, 0, 2,
            ],
        );
        resumed
            .write_all(&[0x40, 2, 0, 1, 0x70, 2, 0, 2, 0x50, 2, 0, 3, 0x62, 2, 0, 8])
            .unwrap();
        exact(&mut resumed, &[0x62, 2, 0, 3, 0x70, 2, 0, 8]);
        resumed.write_all(&[0x70, 2, 0, 3]).unwrap();
        exact(&mut resumed, &[0xe0, 0]);
    });
    session.open().unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
    assert_eq!(ready.mqtt5_session_expiry(), Some(15));
    let sent: Vec<_> = [
        MqttQos::AtLeastOnce,
        MqttQos::ExactlyOnce,
        MqttQos::ExactlyOnce,
    ]
    .into_iter()
    .enumerate()
    .map(|(index, qos)| {
        session
            .execute(Control::MqttPublish(
                SendRequest::topic("a", [index as u8 + 7]),
                qos,
            ))
            .unwrap()
    })
    .collect();
    let mut got = Vec::new();
    let mut received = 0;
    for _ in 0..4 {
        match events.recv_timeout(WAIT).unwrap() {
            Event::Data {
                request_id: Some(id),
                ..
            } => got.push(id),
            Event::Data {
                request_id: None,
                packet,
            } if packet.payload.as_ref() == [11] => received += 1,
            other => panic!("not a recovered completion: {other:?}"),
        }
    }
    assert_eq!(got, sent);
    assert_eq!(received, 1);
    assert!(ready.snapshot().unwrap().session_present);
    session.close().unwrap();
    fixture.join().unwrap();
}

#[test]
fn mqtt5_missing_or_unowned_session_never_sends_application_packets() {
    for existing in [true, false] {
        let l = listener();
        let (mut session, ready) = persistent_session(&l, "r2", false);
        let events = session.take_events().unwrap();
        let fixture = thread::spawn(move || {
            let mut first = accept_session(&l, *b"r2", false, 30);
            if existing {
                first.write_all(&[0x20, 3, 1, 0, 0]).unwrap();
                exact(&mut first, &[0xe0, 0]); // No expiry override.
                assert_eq!(first.read(&mut [0]).unwrap(), 0);
            } else {
                first.write_all(ACK).unwrap();
                exact(&mut first, &[0x32, 7, 0, 1, b'a', 0, 1, 0, 7]);
                drop(first);
                let mut resumed = accept_session(&l, *b"r2", false, 30);
                resumed.write_all(ACK).unwrap(); // Expired/absent session.
                exact(&mut resumed, &[0xe0, 0]); // No publication/replay before departure.
                assert_eq!(resumed.read(&mut [0]).unwrap(), 0);
            }
        });
        session.open().unwrap();
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
        if !existing {
            assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
            session
                .execute(Control::MqttPublish(
                    SendRequest::topic("a", [7]),
                    MqttQos::AtLeastOnce,
                ))
                .unwrap();
        }
        let event = loop {
            let next = events.recv_timeout(WAIT).unwrap();
            if !matches!(next, Event::Closing | Event::SendFailed { .. }) {
                break next;
            }
        };
        assert!(
            matches!(event, Event::Error(ref error) if error.to_string().contains("state mismatch")),
            "{event:?}"
        );
        assert_eq!(ready.snapshot(), None);
        fixture.join().unwrap();
    }
}

#[test]
fn mqtt5_reconnect_preflights_all_packets_before_any_replay() {
    let l = listener();
    let (mut session, _) = persistent_session(&l, "r3", true);
    let events = session.take_events().unwrap();
    let peer = thread::spawn(move || {
        let mut first = accept_session(&l, *b"r3", true, 30);
        first.write_all(ACK).unwrap();
        exact(&mut first, &[0x32, 7, 0, 1, b'a', 0, 1, 0, 7]);
        exact(&mut first, &[0x32, 10, 0, 1, b'a', 0, 2, 0, 7, 8, 9, 10]);
        drop(first);
        let mut second = accept_session(&l, *b"r3", false, 30);
        second
            .write_all(&[0x20, 8, 1, 0, 5, 0x27, 0, 0, 0, 10])
            .unwrap();
        // First queued resend fits but second does not. Neither goes out.
        exact(&mut second, &[0xe0, 0]);
        assert_eq!(second.read(&mut [0]).unwrap(), 0);
    });
    session.open().unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
    session
        .execute(Control::MqttPublish(
            SendRequest::topic("a", [7]),
            MqttQos::AtLeastOnce,
        ))
        .unwrap();
    session
        .execute(Control::MqttPublish(
            SendRequest::topic("a", [7, 8, 9, 10]),
            MqttQos::AtLeastOnce,
        ))
        .unwrap();
    loop {
        let event = events.recv_timeout(WAIT).unwrap();
        if let Event::Error(err) = event {
            assert!(err.to_string().contains("packet"), "{err:?}");
            break;
        }
        assert!(
            matches!(event, Event::Closing | Event::SendFailed { .. }),
            "{event:?}"
        );
    }
    peer.join().unwrap();
}

#[test]
fn mqtt5_zero_effective_expiry_does_not_attempt_recovery() {
    let l = listener();
    let (mut session, ready) = persistent_session(&l, "r4", true);
    let events = session.take_events().unwrap();
    let (done, hold) = std::sync::mpsc::sync_channel(0);
    let peer = thread::spawn(move || {
        let mut first = accept_session(&l, *b"r4", true, 30);
        first
            .write_all(&[0x20, 8, 0, 0, 5, 0x11, 0, 0, 0, 0])
            .unwrap();
        hold.recv_timeout(WAIT).unwrap();
        drop(first);
        l
    });
    session.open().unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
    assert_eq!(ready.mqtt5_session_expiry(), Some(0));
    done.send(()).unwrap();
    loop {
        let event = events.recv_timeout(WAIT).unwrap();
        if let Event::Error(err) = event {
            assert!(err.to_string().contains("expiry is zero"), "{err:?}");
            break;
        }
        assert_eq!(event, Event::Closing);
    }
    let l = peer.join().unwrap();
    l.set_nonblocking(true).unwrap();
    assert!(matches!(l.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
}

#[test]
fn mqtt5_clean_start_off_with_zero_expiry_rejects_before_dial() {
    let l = listener();
    l.set_nonblocking(true).unwrap();
    let result = mqtt::tcp_session_v5(
        "127.0.0.1",
        l.local_addr().unwrap().port(),
        Mqtt311Options::new("v5").unwrap().with_clean_session(false),
        WAIT,
    );
    assert!(matches!(result, Err(error) if error.kind() == std::io::ErrorKind::InvalidInput));
    assert!(matches!(l.accept(), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock));
}

#[test]
fn mqtt5_unowned_session_with_will_exits_via_normal_disconnect() {
    let l = listener();
    let (mut session, _) = mqtt::tcp_session_v5(
        "127.0.0.1",
        l.local_addr().unwrap().port(),
        Mqtt311Options::new("r5")
            .unwrap()
            .with_clean_session(false)
            .with_mqtt5_session(30, false)
            .unwrap()
            .with_will(
                mqtt::MqttWill::new("wit", b"x".to_vec(), mqtt::MqttWillQos::AtMostOnce, false)
                    .unwrap(),
            ),
        WAIT,
    )
    .unwrap();
    let events = session.take_events().unwrap();
    let peer = thread::spawn(move || {
        let (mut socket, _) = l.accept().unwrap();
        socket.set_read_timeout(Some(WAIT)).unwrap();
        let mut expected = HELLO.to_vec();
        expected[1] += 14;
        expected[9] = 4; // Will, QoS0, Clean Start off.
        expected[12] += 5;
        expected.splice(13..13, [0x11, 0, 0, 0, 30]);
        let n = expected.len();
        expected[n - 2..].copy_from_slice(b"r5");
        expected.extend_from_slice(b"\0\0\x03wit\0\x01x");
        exact(&mut socket, &expected);
        socket.write_all(&[0x20, 3, 1, 0, 0]).unwrap();
        exact(&mut socket, &[0xe0, 0]);
        assert_eq!(socket.read(&mut [0]).unwrap(), 0);
    });
    session.open().unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
    let event = loop {
        let next = events.recv_timeout(WAIT).unwrap();
        if next != Event::Closing {
            break next;
        }
    };
    assert!(matches!(event, Event::Error(err) if err.to_string().contains("state mismatch")));
    peer.join().unwrap();
}

#[test]
fn mqtt5_real_subscribe_sends_all_options_and_waits_for_correlated_grant() {
    let l = listener();
    let (session, events) = connected(&l);
    let fixture = thread::spawn(move || {
        let mut s = accept(l);
        s.write_all(ACK).unwrap();
        exact(
            &mut s,
            b"\x82\x1a\0\x01\x11\x0b\xac\x02\x26\0\x01k\0\x01x\x26\0\x01k\0\x01y\0\x03a/+\x2d",
        );
        // Forward a retained publication with the corresponding subscription ID
        // before the ACK. It is data, not subscription success.
        s.write_all(&[
            0x31, 14, 0, 3, b'a', b'/', b'x', 7, 0x0b, 0xac, 2, 0x03, 0, 1, b't', 0x7f,
        ])
        .unwrap();
        s.write_all(&[0x90, 4, 0, 1, 0, 0]).unwrap();
        exact(&mut s, b"\xa2\x08\0\x02\0\0\x03a/+");
        s.write_all(&[0xb0, 4, 0, 2, 0, 0x11]).unwrap(); // no subscription existed
        exact(&mut s, b"\xe0\0");
    });
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
    assert!(matches!(
        session.execute(Control::Mqtt5Subscribe(
            "$share/group/a/+".into(),
            advanced()
        )),
        Err(TransportError::InvalidConfiguration(_))
    ));
    let id = session
        .execute(Control::Mqtt5Subscribe("a/+".into(), advanced()))
        .unwrap();
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(), Event::Data { request_id: None, packet } if packet.payload.as_ref()==[0x7f] && packet.retain)
    );
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(), Event::MqttSubscriptionGranted { request_id, qos: MqttQos::AtMostOnce } if request_id == id)
    );
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::CommandCompleted {
            request_id: id,
            result: Ok(())
        }
    );
    let id = session.execute(Control::Unsubscribe("a/+".into())).unwrap();
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::CommandCompleted {
            request_id: id,
            result: Ok(())
        }
    );
    session.close().unwrap();
    fixture.join().unwrap();
}

#[test]
fn mqtt5_denied_suback_is_terminal_and_does_not_open_or_retry_another_session() {
    let l = listener();
    let (session, events) = connected(&l);
    let fixture = thread::spawn(move || {
        let mut s = accept(l);
        s.write_all(ACK).unwrap();
        exact(&mut s, b"\x82\x07\0\x01\0\0\x01x\0");
        s.write_all(&[0x90, 4, 0, 1, 0, 0x87]).unwrap();
        exact(&mut s, b"\xe0\0");
    });
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
    let id = session.execute(Control::Subscribe("x".into())).unwrap();
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(), Event::CommandCompleted { request_id, result: Err(_) } if request_id == id)
    );
    session.close().unwrap();
    fixture.join().unwrap();
}

#[test]
fn mqtt5_rejects_wrong_suback_without_a_grant() {
    let l = listener();
    let (session, events) = connected(&l);
    let fixture = thread::spawn(move || {
        let mut s = accept(l);
        s.write_all(ACK).unwrap();
        exact(&mut s, b"\x82\x07\0\x01\0\0\x01x\0");
        s.write_all(&[0x90, 4, 0, 2, 0, 0]).unwrap();
        assert_eq!(s.read(&mut [0]).unwrap(), 0);
    });
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
    let id = session.execute(Control::Subscribe("x".into())).unwrap();
    let mut failed = false;
    let mut protocol_error = false;
    loop {
        match events.recv_timeout(WAIT).unwrap() {
            Event::Closed { .. } => break,
            Event::Closing => {}
            Event::Error(TransportError::Io(std::io::ErrorKind::InvalidData, _)) => {
                protocol_error = true
            }
            Event::CommandCompleted {
                request_id,
                result: Err(_),
            } if request_id == id => failed = true,
            other => panic!("{other:?}"),
        }
    }
    assert!(failed && protocol_error);
    fixture.join().unwrap();
}

#[test]
fn v3_advanced_subscribe_is_rejected_before_any_wire_command() {
    let l = listener();
    let mut session = mqtt::session(l.local_addr().unwrap(), "v3", WAIT);
    let events = session.take_events().unwrap();
    let fixture = thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        s.set_read_timeout(Some(WAIT)).unwrap();
        exact(&mut s, b"\x10\x0e\0\x04MQTT\x04\x02\0\0\0\x02v3");
        s.write_all(&[0x20, 2, 0, 0]).unwrap();
        exact(&mut s, b"\xe0\0");
    });
    session.open().unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
    assert!(matches!(
        session.execute(Control::Mqtt5Subscribe("a/+".into(), advanced())),
        Err(TransportError::Unsupported)
    ));
    session.close().unwrap();
    fixture.join().unwrap();
}

#[test]
fn mqtt5_publication_qos2_rejection_does_not_release_or_report_a_send() {
    let l = listener();
    let (session, events) = connected(&l);
    let fixture = thread::spawn(move || {
        let mut s = accept(l);
        s.write_all(ACK).unwrap();
        exact(&mut s, b"\x34\x07\0\x01a\0\x01\0\x07");
        s.write_all(&[0x50, 3, 0, 1, 0x87]).unwrap();
        exact(&mut s, b"\x32\x07\0\x01a\0\x02\0\x08");
        s.write_all(&[0x40, 2, 0, 2]).unwrap();
        exact(&mut s, b"\xe0\0");
    });
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
    let denied = session
        .execute(Control::MqttPublish(
            SendRequest::topic("a", [7]),
            MqttQos::ExactlyOnce,
        ))
        .unwrap();
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(), Event::SendFailed { request_id, .. } if request_id == denied)
    );
    let delivered = session
        .execute(Control::MqttPublish(
            SendRequest::topic("a", [8]),
            MqttQos::AtLeastOnce,
        ))
        .unwrap();
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(), Event::Data { request_id: Some(id), packet } if id == delivered && packet.payload.as_ref() == [8])
    );
    session.close().unwrap();
    fixture.join().unwrap();
}

#[test]
fn mqtt5_broker_limits_reject_unsupported_command_without_sending_wire_bytes() {
    let l = listener();
    let (session, events) = connected(&l);
    let (allow_puback, wait_for_puback) = flume::bounded(1);
    let fixture = thread::spawn(move || {
        let mut s = accept(l);
        // Maximum QoS 1, Retain unavailable, Subscription Identifiers unavailable,
        // Receive Maximum 1, and a Maximum Packet Size of 18 total bytes.
        s.write_all(&[
            0x20, 17, 0, 0, 14, 0x24, 1, 0x25, 0, 0x29, 0, 0x21, 0, 1, 0x27, 0, 0, 0, 18,
        ])
        .unwrap();
        exact(&mut s, b"\x32\x07\0\x01a\0\x02\0\x07");
        wait_for_puback.recv_timeout(WAIT).unwrap();
        s.write_all(&[0x40, 2, 0, 2]).unwrap();
        exact(&mut s, b"\xe0\0");
    });
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
    let advanced_id = session
        .execute(Control::Mqtt5Subscribe("a/+".into(), advanced()))
        .unwrap();
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(), Event::CommandCompleted { request_id, result: Err(TransportError::Unsupported) } if request_id == advanced_id)
    );
    let oversized = session.send(SendRequest::topic("a", [0; 24])).unwrap();
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(), Event::SendFailed { request_id, .. } if request_id == oversized)
    );
    let qos2 = session
        .execute(Control::MqttPublish(
            SendRequest::topic("a", [6]),
            MqttQos::ExactlyOnce,
        ))
        .unwrap();
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(), Event::SendFailed { request_id, .. } if request_id == qos2)
    );
    let qos1 = session
        .execute(Control::MqttPublish(
            SendRequest::topic("a", [7]),
            MqttQos::AtLeastOnce,
        ))
        .unwrap();
    let extra = session
        .execute(Control::MqttPublish(
            SendRequest::topic("a", [8]),
            MqttQos::AtLeastOnce,
        ))
        .unwrap();
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(), Event::SendFailed { request_id, .. } if request_id == extra)
    );
    allow_puback.send(()).unwrap();
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(), Event::Data { request_id: Some(id), .. } if id == qos1)
    );
    session.close().unwrap();
    fixture.join().unwrap();
}

#[test]
fn mqtt5_v3_connack_and_duplicate_properties_never_open_or_downgrade() {
    for reply in [&[0x20, 2, 0, 0][..], &[0x20, 7, 0, 0, 4, 0x29, 0, 0x29, 1]] {
        let l = listener();
        let (_session, events) = connected(&l);
        let fixture = thread::spawn(move || {
            let mut s = accept(l);
            s.write_all(reply).unwrap();
            match s.read(&mut [0]) {
                Ok(0) => {}
                Err(err) if err.kind() == std::io::ErrorKind::ConnectionReset => {}
                other => panic!("unexpected wire response: {other:?}"),
            }
        });
        let mut error = false;
        loop {
            match events.recv_timeout(WAIT).unwrap() {
                Event::Closing => {}
                Event::Closed { .. } => break,
                Event::Error(TransportError::Io(std::io::ErrorKind::InvalidData, _)) => {
                    error = true
                }
                other => panic!("{other:?}"),
            }
        }
        assert!(error);
        fixture.join().unwrap();
    }
}

#[test]
#[ignore = "requires Python cryptography; private loopback TLS only"]
fn mqtt5_tls_validates_ca_and_preserves_protocol_level() {
    use std::{
        io::{BufRead, BufReader},
        path::Path,
        process::{Child, Command, Stdio},
    };
    struct Fixture(Child, std::path::PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
            for path in ["ca.pem", "untrusted/ca.pem"] {
                let _ = std::fs::remove_file(self.1.join(path));
            }
            let _ = std::fs::remove_dir(self.1.join("untrusted"));
            let _ = std::fs::remove_dir(&self.1);
        }
    }

    let path = std::env::temp_dir().join(format!("janus-mqtt5-tls-{}", std::process::id()));
    std::fs::create_dir(&path).unwrap();
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/tests/mqtt_tls_loopback.py");
    let code = r#"
import asyncio, runpy, sys
from pathlib import Path
make_tls = runpy.run_path(sys.argv[1])["server_context"]
async def main():
    path = Path(sys.argv[2])
    other = path / "untrusted"
    other.mkdir()
    make_tls(other)
    done = asyncio.Event()
    async def handle(rx, tx):
        try:
            hello = await asyncio.wait_for(rx.readexactly(25), 3)
            assert hello == bytes.fromhex("101700044d5154540502000008210020270010000000027635")
            tx.write(bytes.fromhex("2003000000"))
            await tx.drain()
            assert await asyncio.wait_for(rx.readexactly(2), 3) == bytes.fromhex("e000")
            print("mqtt5 close verified", flush=True)
        finally:
            tx.close()
            done.set()
    async with await asyncio.start_server(handle, "127.0.0.1", 0, ssl=make_tls(path), ssl_handshake_timeout=3) as server:
        print(server.sockets[0].getsockname()[1], flush=True)
        await asyncio.wait_for(done.wait(), 10)
asyncio.run(main())
"#;
    let child = Command::new("python")
        .arg("-c")
        .arg(code)
        .arg(source)
        .arg(&path)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut fixture = Fixture(child, path);
    let mut stdout = BufReader::new(fixture.0.stdout.take().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).unwrap();
    let port = line.trim().parse().unwrap();
    for trusted in [false, true] {
        let ca = fixture.1.join(if trusted {
            "ca.pem"
        } else {
            "untrusted/ca.pem"
        });
        let (mut session, ready) = mqtt::tls_session_v5(
            "127.0.0.1",
            port,
            &ca,
            Mqtt311Options::new("v5").unwrap(),
            WAIT,
        )
        .unwrap();
        let events = session.take_events().unwrap();
        session.open().unwrap();
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
        if trusted {
            assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
            assert_eq!(
                ready.snapshot(),
                Some(mqtt::MqttConnAck {
                    session_present: false
                })
            );
            session.close().unwrap();
            line.clear();
            stdout.read_line(&mut line).unwrap();
            assert_eq!(line.trim(), "mqtt5 close verified");
        } else {
            assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Closing);
            assert!(matches!(
                events.recv_timeout(WAIT).unwrap(),
                Event::Error(_)
            ));
            assert!(matches!(
                events.recv_timeout(WAIT).unwrap(),
                Event::Closed { .. }
            ));
            assert!(ready.snapshot().is_none());
        }
    }
}
