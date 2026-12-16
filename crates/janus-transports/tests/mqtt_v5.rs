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
