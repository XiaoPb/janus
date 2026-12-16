use janus_transports::{
    TransportError, mqtt,
    session::{Boundary, Control, Event, Route, SendRequest, Transport as _},
};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    thread::{self, JoinHandle},
    time::Duration,
};

const WAIT: Duration = Duration::from_secs(3);
const CONNACK: &[u8] = &[0x20, 2, 0, 0];
const CONNECT: &[u8] = b"\x10\x0e\0\x04MQTT\x04\x02\0\0\0\x02j1";

fn read_exact(stream: &mut TcpStream, expected: &[u8]) {
    let mut got = vec![0; expected.len()];
    stream.read_exact(&mut got).unwrap();
    assert_eq!(got, expected);
}

fn broker(work: impl FnOnce(&mut TcpStream) + Send + 'static) -> (SocketAddr, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let thread = thread::spawn(move || {
        let (mut stream, peer) = listener.accept().unwrap();
        assert!(peer.ip().is_loopback());
        stream.set_read_timeout(Some(WAIT)).unwrap();
        stream.set_write_timeout(Some(WAIT)).unwrap();
        read_exact(&mut stream, CONNECT);
        stream.write_all(CONNACK).unwrap();
        work(&mut stream);
    });
    (addr, thread)
}

fn opened(events: &flume::Receiver<Event>) {
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
}

#[test]
fn mqtt_session_pushes_while_idle_and_accepts_commands() {
    let (addr, server) = broker(|stream| {
        // The publication arrives without a receive command from the client.
        thread::sleep(Duration::from_millis(80));
        stream.write_all(&[0x31, 4, 0, 1, b'a', 7]).unwrap();
        read_exact(stream, &[0x30, 4, 0, 1, b'a', 8]);
        read_exact(stream, &[0xe0, 0]);
    });
    let mut session = mqtt::session(addr, "j1", WAIT);
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    let event = events.recv_timeout(WAIT).unwrap();
    assert!(matches!(event, Event::Data { packet, request_id: None }
        if packet.direction == janus_core::Direction::Rx
        && packet.route == Route::Topic("a".into())
        && packet.boundary == Boundary::Message
        && packet.payload.as_ref() == [7]
        && packet.mqtt_qos == Some(mqtt::MqttQos::AtMostOnce)
        && packet.retain));
    let id = session.send(SendRequest::topic("a", [8])).unwrap();
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(), Event::Data { packet, request_id: Some(got) }
        if got == id && packet.direction == janus_core::Direction::Tx && packet.payload.as_ref() == [8]
            && packet.mqtt_qos==Some(mqtt::MqttQos::AtMostOnce))
    );
    session.close().unwrap();
    assert!(matches!(events.recv_timeout(WAIT).unwrap(), Event::Closing));
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Closed { .. }
    ));
    server.join().unwrap();
}

#[test]
fn mqtt_session_delivers_publish_before_suback_and_reports_denial() {
    let (addr, server) = broker(|stream| {
        read_exact(stream, &[0x82, 6, 0, 1, 0, 1, b'a', 0]);
        stream
            .write_all(&[0x30, 4, 0, 1, b'a', 1, 0x90, 3, 0, 1, 0])
            .unwrap();
        read_exact(stream, &[0x82, 6, 0, 2, 0, 1, b'b', 0]);
        stream.write_all(&[0x90, 3, 0, 2, 0x80]).unwrap();
        read_exact(stream, &[0xe0, 0]);
    });
    let mut session = mqtt::session(addr, "j1", WAIT);
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    let first = session.execute(Control::Subscribe("a".into())).unwrap();
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(), Event::Data { packet, request_id: None }
        if packet.route == Route::Topic("a".into()) && packet.payload.as_ref() == [1])
    );
    assert_grant(&events, first, mqtt::MqttQos::AtMostOnce);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::CommandCompleted {
            request_id: first,
            result: Ok(())
        }
    );
    let denied = session.execute(Control::Subscribe("b".into())).unwrap();
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(), Event::CommandCompleted { request_id, result: Err(_) } if request_id == denied)
    );
    session.close().unwrap();
    let _ = events.recv_timeout(WAIT).unwrap();
    let _ = events.recv_timeout(WAIT).unwrap();
    server.join().unwrap();
}

#[test]
fn mqtt_session_suback_deadline_is_not_extended_by_incoming_publications() {
    let (addr, server) = broker(|stream| {
        read_exact(stream, &[0x82, 6, 0, 1, 0, 1, b'a', 0]);
        let packet = [0x30, 4, 0, 1, b'a', 1];
        loop {
            if stream.write_all(&packet).is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
    });
    let mut session = mqtt::session(addr, "j1", Duration::from_millis(250));
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    session.execute(Control::Subscribe("a".into())).unwrap();
    let mut saw_timeout = false;
    loop {
        match events.recv_timeout(WAIT).unwrap() {
            Event::Data { .. } => {}
            Event::Error(TransportError::Io(std::io::ErrorKind::TimedOut, _)) => saw_timeout = true,
            Event::Closed { .. } => break,
            _ => {}
        }
    }
    assert!(
        saw_timeout,
        "PUBLISH traffic must not keep a missing SUBACK alive"
    );
    server.join().unwrap();
}

#[test]
fn mqtt_session_partial_frame_timeout_closes_the_session() {
    let (addr, server) = broker(|stream| {
        stream.write_all(&[0x30, 3, 0]).unwrap();
        let mut byte = [0];
        let _ = stream.read(&mut byte);
    });
    let mut session = mqtt::session(addr, "j1", Duration::from_millis(180));
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    let mut timed_out = false;
    loop {
        match events.recv_timeout(WAIT).unwrap() {
            Event::Error(TransportError::Io(std::io::ErrorKind::TimedOut, _)) => timed_out = true,
            Event::Closed { .. } => break,
            _ => {}
        }
    }
    assert!(
        timed_out,
        "an incomplete MQTT frame must fail after its deadline"
    );
    server.join().unwrap();
}

#[test]
fn mqtt_session_can_open_a_fresh_connection_after_close() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, peer) = listener.accept().unwrap();
            assert!(peer.ip().is_loopback());
            stream.set_read_timeout(Some(WAIT)).unwrap();
            stream.set_write_timeout(Some(WAIT)).unwrap();
            read_exact(&mut stream, CONNECT);
            stream.write_all(CONNACK).unwrap();
            read_exact(&mut stream, &[0xe0, 0]);
        }
    });
    let mut session = mqtt::session(addr, "j1", WAIT);
    let events = session.take_events().unwrap();
    for _ in 0..2 {
        session.open().unwrap();
        opened(&events);
        session.close().unwrap();
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Closing);
        assert!(matches!(
            events.recv_timeout(WAIT).unwrap(),
            Event::Closed { .. }
        ));
    }
    server.join().unwrap();
}

#[test]
fn explicit_tcp_sends_retained_publish_and_clear() {
    let (addr, server) = broker(|stream| {
        read_exact(stream, &[0x31, 4, 0, 1, b'a', 8]);
        read_exact(stream, &[0x31, 3, 0, 1, b'a']);
        read_exact(stream, &[0xe0, 0]);
    });
    let mut session = mqtt::tcp_session("127.0.0.1", addr.port(), "j1", WAIT);
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    for bytes in [vec![8], vec![]] {
        let mut req = SendRequest::topic("a", bytes);
        req.retain = true;
        session.send(req).unwrap();
        assert!(
            matches!(events.recv_timeout(WAIT).unwrap(),Event::Data{packet,..} if packet.retain)
        );
    }
    session.close().unwrap();
    server.join().unwrap();
}

#[test]
#[ignore = "requires Python cryptography; uses only an isolated TLS loopback broker"]
fn mqtt_live_tls_accepts_correct_ca_and_rejects_wrong_ca() {
    struct Fixture(std::process::Child);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let folder = std::env::temp_dir().join(format!("janus-mqtt-tls-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    struct Files(std::path::PathBuf);
    impl Drop for Files {
        fn drop(&mut self) {
            for item in ["ca.pem", "untrusted/ca.pem"] {
                let _ = std::fs::remove_file(self.0.join(item));
            }
            let _ = std::fs::remove_dir(self.0.join("untrusted"));
            let _ = std::fs::remove_dir(&self.0);
        }
    }
    let files = Files(folder);
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts/tests/mqtt_tls_loopback.py");
    let python = r#"
import asyncio, runpy, sys
from pathlib import Path
f = runpy.run_path(sys.argv[1])
async def main():
    folder = Path(sys.argv[2])
    other = folder / "untrusted"
    other.mkdir()
    f["server_context"](other)
    context = f["server_context"](folder)
    broker = f["Broker"]()
    async with await asyncio.start_server(broker.handle, "127.0.0.1", 0, ssl=context, ssl_handshake_timeout=3) as server:
        print(server.sockets[0].getsockname()[1], flush=True)
        await asyncio.sleep(12)
asyncio.run(main())
"#;
    let mut fixture = Fixture(
        std::process::Command::new("python")
            .arg("-c")
            .arg(python)
            .arg(fixture)
            .arg(&files.0)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut stdout = std::io::BufReader::new(fixture.0.stdout.take().unwrap());
    let mut line = String::new();
    std::io::BufRead::read_line(&mut stdout, &mut line).unwrap();
    let port: u16 = line.trim().parse().unwrap();

    let mut rejected = mqtt::tls_session(
        "127.0.0.1",
        port,
        "probe",
        &files.0.join("untrusted/ca.pem"),
        WAIT,
    );
    let events = rejected.take_events().unwrap();
    rejected.open().unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Closing);
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Error(_)
    ));
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Closed { .. }
    ));

    let (mut live, ready) = mqtt::tls_session_with_options(
        "127.0.0.1",
        port,
        &files.0.join("ca.pem"),
        mqtt::Mqtt311Options::new("verified").unwrap(),
        WAIT,
    )
    .unwrap();
    let events = live.take_events().unwrap();
    live.open().unwrap();
    opened(&events);
    assert_eq!(
        ready.snapshot(),
        Some(mqtt::MqttConnAck {
            session_present: false
        })
    );
    let sub = live
        .execute(Control::Subscribe("janus/parity".into()))
        .unwrap();
    assert_grant(&events, sub, mqtt::MqttQos::AtMostOnce);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::CommandCompleted {
            request_id: sub,
            result: Ok(())
        }
    );
    let tx = live
        .send(SendRequest::topic("janus/parity", [0, 255, 7]))
        .unwrap();
    for request in [Some(tx), None] {
        assert!(
            matches!(events.recv_timeout(WAIT).unwrap(),Event::Data {packet,request_id}
            if request_id==request && packet.payload.as_ref()==[0,255,7] && packet.route==Route::Topic("janus/parity".into()))
        );
    }
    live.close().unwrap();
}

#[test]
fn malformed_single_topic_suback_length_is_rejected_before_body_read() {
    let (addr, server) = broker(|stream| {
        read_exact(stream, &[0x82, 6, 0, 1, 0, 1, b'a', 0]);
        // No body follows. The length is already invalid and must not cause
        // allocation or wait for the remainder of the packet.
        stream.write_all(&[0x90, 0xff, 0xff, 0x3f]).unwrap();
        assert_eq!(stream.read(&mut [0; 1]).unwrap(), 0);
    });
    let mut session = mqtt::session(addr, "j1", WAIT);
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    session.execute(Control::Subscribe("a".into())).unwrap();
    let mut malformed = false;
    loop {
        match events.recv_timeout(WAIT).unwrap() {
            Event::Error(TransportError::Io(std::io::ErrorKind::InvalidData, _)) => {
                malformed = true
            }
            Event::Closed { .. } => break,
            _ => {}
        }
    }
    assert!(malformed);
    server.join().unwrap();
}

#[test]
fn configured_mqtt_clean_session_controls_connack_metadata() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        s.set_read_timeout(Some(WAIT)).unwrap();
        // Clean Session false; otherwise the legacy CONNECT is unchanged.
        read_exact(&mut s, b"\x10\x0e\0\x04MQTT\x04\x00\0\0\0\x02j1");
        s.write_all(&[0x20, 2, 1, 0]).unwrap();
        read_exact(&mut s, &[0xe0, 0]);
    });
    let options = mqtt::Mqtt311Options::new("j1")
        .unwrap()
        .with_clean_session(false);
    let (mut session, ready) =
        mqtt::tcp_session_with_options("127.0.0.1", addr.port(), options, WAIT).unwrap();
    let events = session.take_events().unwrap();
    assert_eq!(ready.snapshot(), None);
    session.open().unwrap();
    opened(&events);
    assert!(ready.snapshot().unwrap().session_present);
    session.close().unwrap();
    server.join().unwrap();
}

#[test]
fn configured_mqtt_credentials_require_explicit_cleartext_and_are_redacted() {
    let secret = || {
        mqtt::Mqtt311Options::new("j1")
            .unwrap()
            .with_credentials(
                "synthetic-user",
                Some("synthetic-pass".into()),
                mqtt::CleartextCredentials::Reject,
            )
            .unwrap()
    };
    let formatted = format!("{:?}", secret());
    assert!(!formatted.contains("synthetic-user") && !formatted.contains("synthetic-pass"));
    assert!(mqtt::tcp_session_with_options("127.0.0.1", 1, secret(), WAIT).is_err());
    let options = mqtt::Mqtt311Options::new("j1")
        .unwrap()
        .with_credentials("u", Some("p".into()), mqtt::CleartextCredentials::Allow)
        .unwrap()
        .with_will(
            mqtt::MqttWill::new("gone", [0, 255], mqtt::MqttWillQos::AtLeastOnce, true).unwrap(),
        );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        s.set_read_timeout(Some(WAIT)).unwrap();
        read_exact(
            &mut s,
            b"\x10\x1e\0\x04MQTT\x04\xee\0\0\0\x02j1\0\x04gone\0\x02\0\xff\0\x01u\0\x01p",
        );
        s.write_all(&[0x20, 2, 0, 5]).unwrap();
    });
    let (mut session, ready) =
        mqtt::tcp_session_with_options("127.0.0.1", addr.port(), options, WAIT).unwrap();
    let events = session.take_events().unwrap();
    session.open().unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Closing);
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Error(TransportError::Io(std::io::ErrorKind::ConnectionRefused, _))
    ));
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Closed { .. }
    ));
    assert_eq!(ready.snapshot(), None);
    server.join().unwrap();
}

#[test]
fn clean_session_rejects_session_present() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let fixture = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        read_exact(&mut stream, CONNECT);
        stream.write_all(&[0x20, 2, 1, 0]).unwrap();
    });
    let (mut session, ready) = mqtt::tcp_session_with_options(
        "127.0.0.1",
        port,
        mqtt::Mqtt311Options::new("j1").unwrap(),
        WAIT,
    )
    .unwrap();
    let events = session.take_events().unwrap();
    session.open().unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Closing);
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Error(TransportError::Io(std::io::ErrorKind::InvalidData, _))
    ));
    assert_eq!(ready.snapshot(), None);
    fixture.join().unwrap();
}

#[test]
fn configured_keepalive_is_real_and_requires_ping_response() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        s.set_read_timeout(Some(WAIT)).unwrap();
        read_exact(&mut s, b"\x10\x0e\0\x04MQTT\x04\x02\0\x01\0\x02j1");
        s.write_all(CONNACK).unwrap();
        read_exact(&mut s, &[0xc0, 0]);
        s.write_all(&[0xd0, 0]).unwrap();
        read_exact(&mut s, &[0xc0, 0]);
        // Ordinary traffic cannot satisfy the pending PINGREQ.
        s.write_all(&[0x30, 4, 0, 1, b'a', 7]).unwrap();
        assert_eq!(s.read(&mut [0; 1]).unwrap(), 0);
    });
    let options = mqtt::Mqtt311Options::new("j1")
        .unwrap()
        .with_keep_alive(Duration::from_secs(1))
        .unwrap();
    let (mut live, _) =
        mqtt::tcp_session_with_options("127.0.0.1", port, options, Duration::from_millis(250))
            .unwrap();
    let events = live.take_events().unwrap();
    live.open().unwrap();
    opened(&events);
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Data {
            request_id: None,
            ..
        }
    ));
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Closing);
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Error(TransportError::Io(std::io::ErrorKind::TimedOut, _))
    ));
    server.join().unwrap();
}

#[test]
fn delayed_connack_does_not_restart_keepalive_clock() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (ping_observed, ping_response_sent) = std::sync::mpsc::channel();
    let server = thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        s.set_read_timeout(Some(WAIT)).unwrap();
        read_exact(&mut s, b"\x10\x0e\0\x04MQTT\x04\x02\0\x01\0\x02j1");

        // The CONNECT-based deadline has already passed by CONNACK. An
        // implementation that starts over at CONNACK still owes a full second.
        thread::sleep(Duration::from_millis(1_250));
        s.set_read_timeout(Some(Duration::from_millis(800)))
            .unwrap();
        s.write_all(CONNACK).unwrap();
        let mut ping = [0; 2];
        s.read_exact(&mut ping)
            .expect("expected PINGREQ before a fresh post-CONNACK keepalive interval");
        assert_eq!(ping, [0xc0, 0], "expected PINGREQ before client disconnect");
        s.write_all(&[0xd0, 0]).unwrap();

        s.set_read_timeout(Some(WAIT)).unwrap();
        ping_observed.send(()).unwrap();
        let mut disconnect = [0; 2];
        s.read_exact(&mut disconnect).expect("expected DISCONNECT");
        assert_eq!(disconnect, [0xe0, 0]);
    });
    let opts = mqtt::Mqtt311Options::new("j1")
        .unwrap()
        .with_keep_alive(Duration::from_secs(1))
        .unwrap();
    let (mut live, _) = mqtt::tcp_session_with_options("127.0.0.1", port, opts, WAIT).unwrap();
    let events = live.take_events().unwrap();
    live.open().unwrap();
    opened(&events);
    if let Err(err) = ping_response_sent.recv_timeout(WAIT) {
        server.join().expect("broker failed before PINGRESP");
        panic!("broker did not report sending PINGRESP: {err}");
    }
    live.close().unwrap();
    server.join().unwrap();
}

#[test]
fn wildcard_subscription_and_unsubscribe_keep_wire_ids_and_concrete_rx() {
    let (addr, server) = broker(|s| {
        read_exact(
            s,
            &[
                0x82, 12, 0, 1, 0, 7, b'a', b'/', b'+', b'/', b'b', b'/', b'#', 0,
            ],
        );
        s.write_all(&[0x90, 3, 0, 1, 0]).unwrap();
        read_exact(
            s,
            &[
                0xa2, 11, 0, 2, 0, 7, b'a', b'/', b'+', b'/', b'b', b'/', b'#',
            ],
        );
        s.write_all(&[
            0x30, 9, 0, 6, b'a', b'/', b'x', b'/', b'b', b'/', 255, 0xb0, 2, 0, 2,
        ])
        .unwrap();
        read_exact(s, &[0xe0, 0]);
    });
    let mut session = mqtt::session(addr, "j1", WAIT);
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    let add = session
        .execute(Control::Subscribe("a/+/b/#".into()))
        .unwrap();
    assert_grant(&events, add, mqtt::MqttQos::AtMostOnce);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::CommandCompleted {
            request_id: add,
            result: Ok(())
        }
    );
    let rm = session
        .execute(Control::Unsubscribe("a/+/b/#".into()))
        .unwrap();
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(),Event::Data{packet,request_id:None} if packet.route==Route::Topic("a/x/b/".into())&&packet.payload.as_ref()==[255])
    );
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::CommandCompleted {
            request_id: rm,
            result: Ok(())
        }
    );
    session.close().unwrap();
    server.join().unwrap();
}

#[test]
fn topic_filter_validation_distinguishes_empty_levels_and_concrete_publish_topics() {
    for filter in ["#", "+", "/+/#", "$SYS/#", "a//b/", "/", "多/+/路/#"] {
        assert!(mqtt::valid_filter(filter), "{filter}");
        assert_eq!(
            mqtt::MqttTopicFilter::parse(filter).unwrap().as_str(),
            filter
        );
    }
    for invalid in ["", "a/#/b", "a/##", "#/", "a+/b", "a/+x", "a\0/b", "a/#/"] {
        assert!(!mqtt::valid_filter(invalid), "{invalid:?}");
    }
    assert!(mqtt::valid_filter(&"a".repeat(65535)));
    assert!(!mqtt::valid_filter(&"a".repeat(65536)));
    let (addr, server) = broker(|s| read_exact(s, &[0xe0, 0]));
    let mut session = mqtt::session(addr, "j1", WAIT);
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    assert!(session.send(SendRequest::topic("a/+", [1])).is_err());
    assert!(session.send(SendRequest::topic("a/#", [1])).is_err());
    assert!(session.execute(Control::Unsubscribe("#/a".into())).is_err());
    session.close().unwrap();
    server.join().unwrap();
}
#[test]
fn mixed_filter_changes_confirm_out_of_order_by_wire_id() {
    let (addr, server) = broker(|s| {
        read_exact(s, &[0x82, 8, 0, 1, 0, 3, b'a', b'/', b'#', 0]);
        read_exact(s, &[0xa2, 7, 0, 2, 0, 3, b'a', b'/', b'+']);
        s.write_all(&[0xb0, 2, 0, 2, 0x90, 3, 0, 1, 0]).unwrap();
        read_exact(s, &[0xe0, 0]);
    });
    let mut session = mqtt::session(addr, "j1", WAIT);
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    let add = session.execute(Control::Subscribe("a/#".into())).unwrap();
    let rm = session.execute(Control::Unsubscribe("a/+".into())).unwrap();
    for req in [rm, add] {
        if req == add {
            assert_grant(&events, req, mqtt::MqttQos::AtMostOnce);
        }
        assert_eq!(
            events.recv_timeout(WAIT).unwrap(),
            Event::CommandCompleted {
                request_id: req,
                result: Ok(())
            }
        );
    }
    session.close().unwrap();
    server.join().unwrap();
}
#[test]
fn wrong_kind_wrong_id_or_missing_unsuback_never_completes_successfully() {
    for wrong_ack in [
        Some(&[0x90, 3, 0, 1, 0][..]),
        Some(&[0xb0, 2, 0, 2][..]),
        None,
    ] {
        let (addr, server) = broker(move |s| {
            read_exact(s, &[0xa2, 7, 0, 1, 0, 3, b'a', b'/', b'+']);
            if let Some(ack) = wrong_ack {
                s.write_all(ack).unwrap();
            }
            assert_eq!(s.read(&mut [0; 1]).unwrap(), 0);
        });
        let mut session = mqtt::session(addr, "j1", Duration::from_millis(250));
        let events = session.take_events().unwrap();
        session.open().unwrap();
        opened(&events);
        let req = session.execute(Control::Unsubscribe("a/+".into())).unwrap();
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Closing);
        assert!(
            matches!(events.recv_timeout(WAIT).unwrap(), Event::CommandCompleted{request_id,result:Err(_)} if request_id==req)
        );
        let expected = if wrong_ack.is_some() {
            std::io::ErrorKind::InvalidData
        } else {
            std::io::ErrorKind::TimedOut
        };
        assert!(
            matches!(events.recv_timeout(WAIT).unwrap(), Event::Error(TransportError::Io(kind,_)) if kind==expected)
        );
        assert!(matches!(
            events.recv_timeout(WAIT).unwrap(),
            Event::Closed { .. }
        ));
        server.join().unwrap();
    }
}

#[test]
fn qos1_transmit_is_not_completed_until_puback() {
    use mqtt::MqttQos;
    let (addr, server) = broker(|s| {
        read_exact(s, &[0x32, 6, 0, 1, b'a', 0, 1, 7]);
        s.write_all(&[0x30, 4, 0, 1, b'a', 1, 0x40, 2, 0, 1])
            .unwrap();
        read_exact(s, &[0xe0, 0]);
    });
    let mut session = mqtt::session(addr, "j1", WAIT);
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    let id = session
        .execute(Control::MqttPublish(
            SendRequest::topic("a", [7]),
            MqttQos::AtLeastOnce,
        ))
        .unwrap();
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Data {
            request_id: None,
            ..
        }
    ));
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(),Event::Data{request_id:Some(got),packet} if got==id&&packet.payload.as_ref()==[7] && packet.mqtt_qos==Some(MqttQos::AtLeastOnce))
    );
    session.close().unwrap();
    server.join().unwrap();
}

#[test]
fn qos2_shares_wire_with_qos1_and_suppresses_duplicate_handshakes() {
    use mqtt::MqttQos;
    let (addr, server) = broker(|s| {
        // A simultaneous outgoing and incoming delivery may use the same ID.
        read_exact(s, &[0x34, 6, 0, 1, b'a', 0, 1, 7]);
        s.write_all(&[0x35, 6, 0, 1, b'a', 0, 1, 8, 0x50, 2, 0, 1])
            .unwrap();
        read_exact(s, &[0x50, 2, 0, 1, 0x62, 2, 0, 1]);
        s.write_all(&[0x3c, 6, 0, 1, b'a', 0, 1, 8, 0x50, 2, 0, 1])
            .unwrap();
        read_exact(s, &[0x50, 2, 0, 1, 0x62, 2, 0, 1]);
        // A QoS1 message acts as a visible marker before terminal ACKs.
        s.write_all(&[0x32, 6, 0, 1, b'a', 0, 2, 10]).unwrap();
        read_exact(s, &[0x40, 2, 0, 2]);
        s.write_all(&[0x62, 2, 0, 1, 0x70, 2, 0, 1, 0x62, 2, 0, 1])
            .unwrap();
        read_exact(s, &[0x70, 2, 0, 1, 0x70, 2, 0, 1]);
        // A PUBLISH using the same ID after PUBCOMP is a fresh publication,
        // even with DUP set. The old payload must not leak.
        s.write_all(&[0x3c, 6, 0, 1, b'a', 0, 1, 9]).unwrap();
        read_exact(s, &[0x50, 2, 0, 1]);
        s.write_all(&[0x62, 2, 0, 1]).unwrap();
        read_exact(s, &[0x70, 2, 0, 1, 0xe0, 0]);
    });
    let mut session = mqtt::session(addr, "j1", WAIT);
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    let tx = session
        .execute(Control::MqttPublish(
            SendRequest::topic("a", [7]),
            MqttQos::ExactlyOnce,
        ))
        .unwrap();
    for (id, value, qos, retain) in [
        (None, 10, MqttQos::AtLeastOnce, false),
        (None, 8, MqttQos::ExactlyOnce, true),
        (Some(tx), 7, MqttQos::ExactlyOnce, false),
        (None, 9, MqttQos::ExactlyOnce, false),
    ] {
        assert!(
            matches!(events.recv_timeout(WAIT).unwrap(),Event::Data{request_id,packet}
            if request_id==id && packet.payload.as_ref()==[value] && packet.mqtt_qos==Some(qos) && packet.retain==retain)
        );
    }
    assert!(events.try_recv().is_err());
    session.close().unwrap();
    server.join().unwrap();
}
#[test]
fn invalid_qos_grant_and_wrong_phase_ack_never_confirm() {
    use mqtt::MqttQos;
    for (command, wire, invalid) in [
        (
            Control::MqttSubscribe("a".into(), MqttQos::AtLeastOnce),
            [0x82, 6, 0, 1, 0, 1, b'a', 1].as_slice(),
            [0x90, 3, 0, 1, 2].as_slice(),
        ),
        (
            Control::MqttPublish(SendRequest::topic("a", [7]), MqttQos::ExactlyOnce),
            [0x34, 6, 0, 1, b'a', 0, 1, 7].as_slice(),
            [0x70, 2, 0, 1].as_slice(),
        ),
        (
            Control::MqttPublish(SendRequest::topic("a", [7]), MqttQos::AtLeastOnce),
            [0x32, 6, 0, 1, b'a', 0, 1, 7].as_slice(),
            [0x40, 2, 0, 2].as_slice(),
        ),
    ] {
        let (addr, server) = broker(move |s| {
            read_exact(s, wire);
            s.write_all(invalid).unwrap();
            assert_eq!(s.read(&mut [0; 1]).unwrap(), 0);
        });
        let mut session = mqtt::session(addr, "j1", WAIT);
        let events = session.take_events().unwrap();
        session.open().unwrap();
        opened(&events);
        let id = session.execute(command).unwrap();
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Closing);
        match events.recv_timeout(WAIT).unwrap() {
            Event::SendFailed { request_id, .. }
            | Event::CommandCompleted {
                request_id,
                result: Err(_),
            } => assert_eq!(request_id, id),
            other => panic!("expected request failure, got {other:?}"),
        }
        assert!(matches!(
            events.recv_timeout(WAIT).unwrap(),
            Event::Error(TransportError::Io(std::io::ErrorKind::InvalidData, _))
        ));
        server.join().unwrap();
    }
}

#[test]
fn legacy_clean_defaults_and_no_qos_replay_from_resumed_broker_session() {
    use mqtt::MqttQos;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        read_exact(&mut stream, b"\x10\x0e\0\x04MQTT\x04\x00\0\0\0\x02j1");
        stream.write_all(&[0x20, 2, 1, 0]).unwrap();
        read_exact(&mut stream, &[0xe0, 0]);
    });
    let options = mqtt::Mqtt311Options::new("j1")
        .unwrap()
        .with_clean_session(false);
    let (mut session, ready) =
        mqtt::tcp_session_with_options("127.0.0.1", addr.port(), options, WAIT).unwrap();
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    assert!(ready.snapshot().unwrap().session_present);
    let pub_id = session
        .execute(Control::MqttPublish(
            SendRequest::topic("a", [7]),
            MqttQos::ExactlyOnce,
        ))
        .unwrap();
    let sub_id = session
        .execute(Control::MqttSubscribe("a".into(), MqttQos::AtLeastOnce))
        .unwrap();
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(),Event::SendFailed{request_id,error:TransportError::Unsupported} if request_id==pub_id)
    );
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::CommandCompleted {
            request_id: sub_id,
            result: Err(TransportError::Unsupported)
        }
    );
    session.close().unwrap();
    server.join().unwrap();
}

#[test]
fn dropping_an_unacknowledged_qos2_send_does_not_replay_into_next_clean_connection() {
    use mqtt::MqttQos;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut first, _) = listener.accept().unwrap();
        first.set_read_timeout(Some(WAIT)).unwrap();
        read_exact(&mut first, CONNECT);
        first.write_all(CONNACK).unwrap();
        read_exact(&mut first, &[0x34, 6, 0, 1, b'a', 0, 1, 7]);
        first.write_all(&[0x50, 2, 0, 1]).unwrap();
        read_exact(&mut first, &[0x62, 2, 0, 1]);
        drop(first);
        let (mut second, _) = listener.accept().unwrap();
        second.set_read_timeout(Some(WAIT)).unwrap();
        read_exact(&mut second, CONNECT);
        second.write_all(CONNACK).unwrap();
        read_exact(&mut second, &[0x32, 6, 0, 1, b'a', 0, 1, 9]);
        second.write_all(&[0x40, 2, 0, 1]).unwrap();
        read_exact(&mut second, &[0xe0, 0]);
    });
    let mut session = mqtt::session(addr, "j1", WAIT);
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    let before = session
        .execute(Control::MqttPublish(
            SendRequest::topic("a", [7]),
            MqttQos::ExactlyOnce,
        ))
        .unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Closing);
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(),Event::SendFailed{request_id,..} if request_id==before)
    );
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Error(_)
    ));
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Closed { .. }
    ));
    session.open().unwrap();
    opened(&events);
    let after = session
        .execute(Control::MqttPublish(
            SendRequest::topic("a", [9]),
            MqttQos::AtLeastOnce,
        ))
        .unwrap();
    assert_ne!(before, after);
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(),Event::Data{request_id:Some(id),packet} if id==after&&packet.payload.as_ref()==[9])
    );
    session.close().unwrap();
    server.join().unwrap();
}

fn assert_grant(events: &flume::Receiver<Event>, request_id: u64, qos: mqtt::MqttQos) {
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::MqttSubscriptionGranted { request_id, qos }
    );
}

#[test]
fn broker_grant_metadata_reports_actual_qos_before_success() {
    use mqtt::MqttQos;
    let (addr, server) = broker(|s| {
        read_exact(s, &[0x82, 6, 0, 1, 0, 1, b'a', 2]);
        s.write_all(&[0x90, 3, 0, 1, 1]).unwrap();
        read_exact(s, &[0xe0, 0]);
    });
    let mut session = mqtt::session(addr, "j1", WAIT);
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    let id = session
        .execute(Control::MqttSubscribe("a".into(), MqttQos::ExactlyOnce))
        .unwrap();
    assert_grant(&events, id, MqttQos::AtLeastOnce);
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::CommandCompleted {
            request_id: id,
            result: Ok(())
        }
    );
    assert!(events.try_recv().is_err());
    session.close().unwrap();
    server.join().unwrap();
}

#[test]
fn opt_in_persistent_resume_replays_original_qos1_id_with_dup() {
    const ID: &str = "lease-resume-0";
    use mqtt::MqttQos;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let hello = &lease_connect(ID, false);
        let (mut a, _) = listener.accept().unwrap();
        a.set_read_timeout(Some(WAIT)).unwrap();
        read_exact(&mut a, hello);
        a.write_all(CONNACK).unwrap();
        read_exact(&mut a, &[0x32, 6, 0, 1, b'a', 0, 1, 7]);
        drop(a);
        let (mut b, _) = listener.accept().unwrap();
        b.set_read_timeout(Some(WAIT)).unwrap();
        read_exact(&mut b, hello);
        b.write_all(&[0x20, 2, 1, 0]).unwrap();
        read_exact(&mut b, &[0x3a, 6, 0, 1, b'a', 0, 1, 7]);
        b.write_all(&[0x40, 2, 0, 1]).unwrap();
        read_exact(&mut b, &[0xe0, 0]);
    });
    let options = mqtt::Mqtt311Options::new(ID)
        .unwrap()
        .with_clean_session(false)
        .with_in_process_recovery()
        .unwrap();
    let (mut session, ready) =
        mqtt::tcp_session_with_options("127.0.0.1", port, options, WAIT).unwrap();
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    let id = session
        .execute(Control::MqttPublish(
            SendRequest::topic("a", [7]),
            MqttQos::AtLeastOnce,
        ))
        .unwrap();
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(),Event::Data{request_id:Some(request),packet} if id==request && packet.payload.as_ref()==[7])
    );
    assert!(ready.snapshot().unwrap().session_present);
    assert!(events.try_recv().is_err());
    session.close().unwrap();
    server.join().unwrap();
}

#[test]
fn persistent_recovery_refuses_missing_or_unowned_broker_state_without_replay() {
    const ID: &str = "lease-resume-2";
    use mqtt::MqttQos;
    for initial_present in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let hello = &lease_connect(ID, false);
            let (mut a, _) = listener.accept().unwrap();
            a.set_read_timeout(Some(WAIT)).unwrap();
            read_exact(&mut a, hello);
            a.write_all(&[0x20, 2, u8::from(initial_present), 0])
                .unwrap();
            if initial_present {
                assert_eq!(a.read(&mut [0; 1]).unwrap(), 0);
                return;
            }
            read_exact(&mut a, &[0x32, 6, 0, 1, b'a', 0, 1, 7]);
            drop(a);
            let (mut b, _) = listener.accept().unwrap();
            b.set_read_timeout(Some(WAIT)).unwrap();
            read_exact(&mut b, hello);
            b.write_all(CONNACK).unwrap();
            assert_eq!(b.read(&mut [0; 1]).unwrap(), 0);
        });
        let options = mqtt::Mqtt311Options::new(ID)
            .unwrap()
            .with_clean_session(false)
            .with_in_process_recovery()
            .unwrap();
        let (mut session, ready) =
            mqtt::tcp_session_with_options("127.0.0.1", port, options, WAIT).unwrap();
        let events = session.take_events().unwrap();
        session.open().unwrap();
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
        let expected = if initial_present {
            None
        } else {
            assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
            Some(
                session
                    .execute(Control::MqttPublish(
                        SendRequest::topic("a", [7]),
                        MqttQos::AtLeastOnce,
                    ))
                    .unwrap(),
            )
        };
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Closing);
        if let Some(id) = expected {
            assert!(
                matches!(events.recv_timeout(WAIT).unwrap(),Event::SendFailed{request_id,error} if request_id==id && error.to_string().contains("outcome unknown"))
            );
        }
        assert!(
            matches!(events.recv_timeout(WAIT).unwrap(),Event::Error(error) if error.to_string().contains("state mismatch"))
        );
        assert!(matches!(
            events.recv_timeout(WAIT).unwrap(),
            Event::Closed { .. }
        ));
        assert!(events.try_recv().is_err());
        assert!(ready.snapshot().is_none());
        server.join().unwrap();
    }
}

#[test]
fn persistent_recovery_replays_qos2_release_and_does_not_repeat_app_delivery() {
    const ID: &str = "lease-resume-4";
    use mqtt::MqttQos;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let hello = &lease_connect(ID, false);
        let (mut a, _) = listener.accept().unwrap();
        a.set_read_timeout(Some(WAIT)).unwrap();
        read_exact(&mut a, hello);
        a.write_all(CONNACK).unwrap();
        read_exact(&mut a, &[0x34, 6, 0, 1, b'a', 0, 1, 7]);
        a.write_all(&[0x35, 6, 0, 1, b'a', 0, 1, 8, 0x50, 2, 0, 1])
            .unwrap();
        read_exact(&mut a, &[0x50, 2, 0, 1, 0x62, 2, 0, 1]);
        a.write_all(&[0x62, 2, 0, 1]).unwrap();
        read_exact(&mut a, &[0x70, 2, 0, 1]);
        drop(a);
        let (mut b, _) = listener.accept().unwrap();
        b.set_read_timeout(Some(WAIT)).unwrap();
        read_exact(&mut b, hello);
        b.write_all(&[0x20, 2, 1, 0]).unwrap();
        read_exact(&mut b, &[0x62, 2, 0, 1]);
        b.write_all(&[0x62, 2, 0, 1, 0x70, 2, 0, 1]).unwrap();
        read_exact(&mut b, &[0x70, 2, 0, 1, 0xe0, 0]);
    });
    let options = mqtt::Mqtt311Options::new(ID)
        .unwrap()
        .with_clean_session(false)
        .with_in_process_recovery()
        .unwrap();
    let (mut session, _) =
        mqtt::tcp_session_with_options("127.0.0.1", port, options, WAIT).unwrap();
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    let id = session
        .execute(Control::MqttPublish(
            SendRequest::topic("a", [7]),
            MqttQos::ExactlyOnce,
        ))
        .unwrap();
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(),Event::Data{request_id:None,packet} if packet.payload.as_ref()==[8]&&packet.retain)
    );
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(),Event::Data{request_id:Some(request),packet} if id==request&&packet.payload.as_ref()==[7])
    );
    assert!(events.try_recv().is_err());
    session.close().unwrap();
    server.join().unwrap();
}
#[test]
fn persistent_recovery_rejects_fresh_traffic_and_cancels_a_stalled_connack() {
    const ID: &str = "lease-resume-6";
    use mqtt::MqttQos;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (at_handshake, confirmed) = flume::bounded(1);
    let server = thread::spawn(move || {
        let hello = &lease_connect(ID, false);
        let (mut a, _) = listener.accept().unwrap();
        a.set_read_timeout(Some(WAIT)).unwrap();
        read_exact(&mut a, hello);
        a.write_all(CONNACK).unwrap();
        read_exact(&mut a, &[0x32, 6, 0, 1, b'a', 0, 1, 7]);
        drop(a);
        let (mut b, _) = listener.accept().unwrap();
        b.set_read_timeout(Some(WAIT)).unwrap();
        read_exact(&mut b, hello);
        at_handshake.send(()).unwrap();
        assert_eq!(b.read(&mut [0; 1]).unwrap(), 0);
    });
    let options = mqtt::Mqtt311Options::new(ID)
        .unwrap()
        .with_clean_session(false)
        .with_in_process_recovery()
        .unwrap();
    let (mut session, _) =
        mqtt::tcp_session_with_options("127.0.0.1", port, options, WAIT).unwrap();
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    let id = session
        .execute(Control::MqttPublish(
            SendRequest::topic("a", [7]),
            MqttQos::AtLeastOnce,
        ))
        .unwrap();
    confirmed.recv_timeout(WAIT).unwrap();
    let alternate = TcpListener::bind("127.0.0.1:0").unwrap();
    let alternate_addr = alternate.local_addr().unwrap();
    alternate.set_nonblocking(true).unwrap();
    lease_denied(recovery_at(alternate_addr, ID));
    lease_denied(mqtt::session(alternate_addr, ID, WAIT));
    assert!(matches!(
        mqtt::Mqtt311Client::connect(alternate_addr, ID, WAIT),
        Err(err) if err.kind() == std::io::ErrorKind::AddrInUse
    ));
    assert_eq!(
        alternate.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert!(matches!(
        session.send(SendRequest::topic("a", [42])),
        Err(TransportError::NotOpen)
    ));
    session.close().unwrap();
    let soon = Duration::from_millis(600);
    assert_eq!(events.recv_timeout(soon).unwrap(), Event::Closing);
    assert!(
        matches!(events.recv_timeout(soon).unwrap(),Event::SendFailed{request_id,..} if request_id==id)
    );
    assert!(matches!(
        events.recv_timeout(soon).unwrap(),
        Event::Closed { .. }
    ));
    assert!(events.try_recv().is_err());
    server.join().unwrap();
    // The original Session object remains alive; the logical worker released the ID.
    alternate.set_nonblocking(false).unwrap();
    let next = lease_broker(alternate, ID, false, CONNACK);
    let mut reuse = recovery_at(alternate_addr, ID);
    let events = reuse.take_events().unwrap();
    reuse.open().unwrap();
    opened(&events);
    reuse.close().unwrap();
    next.join().unwrap();
}

#[test]
fn persistent_recovery_never_reconnects_when_filter_outcome_is_ambiguous() {
    const ID: &str = "lease-resume-8";
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let (mut a, _) = listener.accept().unwrap();
        a.set_read_timeout(Some(WAIT)).unwrap();
        read_exact(&mut a, &lease_connect(ID, false));
        a.write_all(CONNACK).unwrap();
        read_exact(&mut a, &[0x82, 6, 0, 1, 0, 1, b'a', 0]);
        drop(a);
        thread::sleep(Duration::from_millis(200));
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    });
    let options = mqtt::Mqtt311Options::new(ID)
        .unwrap()
        .with_clean_session(false)
        .with_in_process_recovery()
        .unwrap();
    let (mut session, _) =
        mqtt::tcp_session_with_options("127.0.0.1", port, options, WAIT).unwrap();
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    let id = session.execute(Control::Subscribe("a".into())).unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Closing);
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(),Event::CommandCompleted{request_id,result:Err(_)} if request_id==id)
    );
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(),Event::Error(error) if error.to_string().contains("filter")||error.to_string().contains("subscription"))
    );
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Closed { .. }
    ));
    server.join().unwrap();
}

#[test]
fn close_queued_before_resume_connack_forbids_replay_bytes() {
    const ID: &str = "lease-resume-10";
    use mqtt::MqttQos;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (armed, at_handshake) = flume::bounded(1);
    let (allow_ack, queued) = flume::bounded(1);
    let server = thread::spawn(move || {
        let hello = &lease_connect(ID, false);
        let (mut a, _) = listener.accept().unwrap();
        a.set_read_timeout(Some(WAIT)).unwrap();
        read_exact(&mut a, hello);
        a.write_all(CONNACK).unwrap();
        read_exact(&mut a, &[0x32, 6, 0, 1, b'a', 0, 1, 7]);
        drop(a);
        let (mut b, _) = listener.accept().unwrap();
        b.set_read_timeout(Some(WAIT)).unwrap();
        read_exact(&mut b, hello);
        armed.send(()).unwrap();
        queued.recv_timeout(WAIT).unwrap();
        let _ = b.write_all(&[0x20, 2, 1, 0]);
        match b.read(&mut [0; 1]) {
            Ok(0) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::BrokenPipe
                ) => {}
            other => panic!("received data after close: {other:?}"),
        }
    });
    let options = mqtt::Mqtt311Options::new(ID)
        .unwrap()
        .with_clean_session(false)
        .with_in_process_recovery()
        .unwrap();
    let (mut session, ready) =
        mqtt::tcp_session_with_options("127.0.0.1", port, options, WAIT).unwrap();
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    let id = session
        .execute(Control::MqttPublish(
            SendRequest::topic("a", [7]),
            MqttQos::AtLeastOnce,
        ))
        .unwrap();
    at_handshake.recv_timeout(WAIT).unwrap();
    session.close().unwrap();
    allow_ack.send(()).unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Closing);
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(),Event::SendFailed{request_id,..} if request_id==id)
    );
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Closed { .. }
    ));
    assert!(ready.snapshot().is_none());
    server.join().unwrap();
}
fn lease_connect(id: &str, clean: bool) -> Vec<u8> {
    assert!(id.len() < 116);
    let mut bytes = vec![
        0x10,
        (12 + id.len()) as u8,
        0,
        4,
        b'M',
        b'Q',
        b'T',
        b'T',
        4,
        2 * u8::from(clean),
        0,
        0,
        0,
        id.len() as u8,
    ];
    bytes.extend_from_slice(id.as_bytes());
    bytes
}

fn recovery_at(addr: SocketAddr, id: &str) -> janus_transports::session::Session {
    let options = mqtt::Mqtt311Options::new(id)
        .unwrap()
        .with_clean_session(false)
        .with_in_process_recovery()
        .unwrap();
    mqtt::tcp_session_with_options("127.0.0.1", addr.port(), options, WAIT)
        .unwrap()
        .0
}

fn lease_denied(mut session: janus_transports::session::Session) {
    let events = session.take_events().unwrap();
    session.open().unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
    let mut denied = false;
    loop {
        match events.recv_timeout(WAIT).unwrap() {
            Event::Error(TransportError::Io(kind, _)) => {
                assert_eq!(kind, std::io::ErrorKind::AddrInUse);
                denied = true;
            }
            Event::Closed { .. } => break,
            other => assert!(matches!(other, Event::Closing), "{other:?}"),
        }
    }
    assert!(denied);
}

#[test]
fn client_id_lease_blocks_recovery_while_ordinary_socket_is_active() {
    const ID: &str = "lease-ordinary";
    let original = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = original.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut s, _) = original.accept().unwrap();
        s.set_read_timeout(Some(WAIT)).unwrap();
        read_exact(&mut s, &lease_connect(ID, true));
        s.write_all(CONNACK).unwrap();
        read_exact(&mut s, &[0xe0, 0]);
    });
    let mut ordinary = mqtt::session(addr, ID, WAIT);
    let events = ordinary.take_events().unwrap();
    ordinary.open().unwrap();
    opened(&events);
    let otherwise = TcpListener::bind("127.0.0.1:0").unwrap();
    otherwise.set_nonblocking(true).unwrap();
    lease_denied(recovery_at(otherwise.local_addr().unwrap(), ID));
    assert_eq!(
        otherwise.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    ordinary.close().unwrap();
    server.join().unwrap();
}

fn lease_broker(
    listener: TcpListener,
    id: &'static str,
    clean: bool,
    reply: &'static [u8],
) -> JoinHandle<()> {
    thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(WAIT)).unwrap();
        read_exact(&mut socket, &lease_connect(id, clean));
        socket.write_all(reply).unwrap();
        if reply == CONNACK {
            read_exact(&mut socket, &[0xe0, 0]);
        } else {
            assert_eq!(socket.read(&mut [0; 1]).unwrap(), 0);
        }
    })
}

#[test]
fn client_id_lease_preserves_ordinary_overlap_and_waits_for_last_owner() {
    const ID: &str = "lease-mixed";
    let a = TcpListener::bind("127.0.0.1:0").unwrap();
    let b = TcpListener::bind("127.0.0.1:0").unwrap();
    let blocked = TcpListener::bind("127.0.0.1:0").unwrap();
    let (addr_a, addr_b, blocked_addr) = (
        a.local_addr().unwrap(),
        b.local_addr().unwrap(),
        blocked.local_addr().unwrap(),
    );
    let server_a = lease_broker(a, ID, true, CONNACK);
    let server_b = lease_broker(b, ID, true, CONNACK);
    let mut blocking = mqtt::Mqtt311Client::connect(addr_a, ID, WAIT).unwrap();
    let mut live = mqtt::session(addr_b, ID, WAIT);
    let events = live.take_events().unwrap();
    live.open().unwrap();
    opened(&events);
    blocked.set_nonblocking(true).unwrap();
    lease_denied(recovery_at(blocked_addr, ID));
    live.close().unwrap();
    while !matches!(events.recv_timeout(WAIT).unwrap(), Event::Closed { .. }) {}
    lease_denied(recovery_at(blocked_addr, ID)); // Blocking owner survived.
    assert_eq!(
        blocked.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    blocking.disconnect().unwrap();
    server_a.join().unwrap();
    server_b.join().unwrap();

    blocked.set_nonblocking(false).unwrap();
    let server = lease_broker(blocked, ID, false, CONNACK);
    let mut recovery = recovery_at(blocked_addr, ID);
    let events = recovery.take_events().unwrap();
    recovery.open().unwrap();
    opened(&events);
    recovery.close().unwrap();
    server.join().unwrap();
}

#[test]
fn client_id_lease_releases_after_failed_initial_connect() {
    const ID: &str = "lease-refused";
    let rejected = TcpListener::bind("127.0.0.1:0").unwrap();
    let good = TcpListener::bind("127.0.0.1:0").unwrap();
    let (rejected_addr, good_addr) = (rejected.local_addr().unwrap(), good.local_addr().unwrap());
    let failing = lease_broker(rejected, ID, false, &[0x20, 2, 0, 5]);
    let mut failed = recovery_at(rejected_addr, ID);
    let events = failed.take_events().unwrap();
    failed.open().unwrap();
    let mut refused = false;
    loop {
        match events.recv_timeout(WAIT).unwrap() {
            Event::Error(TransportError::Io(std::io::ErrorKind::ConnectionRefused, _)) => {
                refused = true
            }
            Event::Closed { .. } => break,
            other => assert!(
                matches!(other, Event::Opening | Event::Closing),
                "{other:?}"
            ),
        }
    }
    assert!(refused);
    failing.join().unwrap();

    let server = lease_broker(good, ID, true, CONNACK);
    let mut blocking = mqtt::Mqtt311Client::connect(good_addr, ID, WAIT).unwrap();
    blocking.disconnect().unwrap();
    server.join().unwrap();
}
