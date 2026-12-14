use janus_transports::mqtt::tls_session;
use janus_transports::mqtt::{Mqtt311Client, Publication};
use janus_transports::session::{Event, SendRequest, Transport};
use std::time::SystemTime;
use std::{
    io::{ErrorKind, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    thread::{self, JoinHandle},
    time::Duration,
};

const WAIT: Duration = Duration::from_secs(3);
fn expect(s: &mut TcpStream, want: &[u8]) {
    let mut bytes = vec![0; want.len()];
    s.read_exact(&mut bytes).unwrap();
    assert_eq!(bytes, want);
}
fn fixture(
    times: usize,
    broker: impl Fn(&mut TcpStream, usize) + Send + 'static,
) -> (SocketAddr, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    (
        addr,
        thread::spawn(move || {
            for i in 0..times {
                let (mut s, peer) = listener.accept().unwrap();
                assert!(peer.ip().is_loopback());
                s.set_read_timeout(Some(WAIT)).unwrap();
                s.set_write_timeout(Some(WAIT)).unwrap();
                expect(&mut s, b"\x10\x0e\0\x04MQTT\x04\x02\0\0\0\x02j1");
                broker(&mut s, i);
            }
        }),
    )
}
const ACK: &[u8] = &[0x20, 2, 0, 0];
const SUB: &[u8] = &[0x82, 6, 0, 1, 0, 1, b'a', 0];

#[test]
#[ignore = "connects to public broker.emqx.io; run explicitly to test real TLS MQTT"]
fn emqx_native_tls_session_roundtrip() {
    let ca = std::path::PathBuf::from(
        std::env::var_os("JANUS_EMQX_CA").expect("set JANUS_EMQX_CA to the trusted PEM file"),
    );
    assert!(
        ca.is_file(),
        "trusted CA bundle not found: {}",
        ca.display()
    );
    let nonce = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let topic = format!("janus/tls/{nonce:x}");
    let id = format!("j{:x}", nonce as u64);
    let id = &id[..id.len().min(23)];
    let mut session = tls_session("broker.emqx.io", 8883, id, &ca, Duration::from_secs(15));
    let events = session.take_events().unwrap();
    session.open().unwrap();
    let until = std::time::Instant::now() + Duration::from_secs(30);
    let mut sub = None;
    let mut subscribed = false;
    while std::time::Instant::now() < until {
        match events.recv_timeout(Duration::from_secs(10)).unwrap() {
            Event::Opened => {
                sub = Some(
                    session
                        .execute(janus_transports::session::Control::Subscribe(topic.clone()))
                        .unwrap(),
                )
            }
            Event::CommandCompleted { request_id, result } if Some(request_id) == sub => {
                result.unwrap();
                subscribed = true;
                break;
            }
            Event::Error(e) => panic!("TLS session failed: {e}"),
            _ => (),
        }
    }
    assert!(subscribed);
    let payload = nonce.to_be_bytes();
    session
        .send(SendRequest::topic(topic.clone(), payload.to_vec()))
        .unwrap();
    let mut got = false;
    while std::time::Instant::now() < until {
        match events.recv_timeout(Duration::from_secs(10)).unwrap() {
            Event::Data {
                packet,
                request_id: None,
            } if packet.direction == janus_core::Direction::Rx
                && packet.route == janus_transports::session::Route::Topic(topic.clone()) =>
            {
                assert_eq!(&*packet.payload, payload);
                assert!(!packet.retain);
                got = true;
                break;
            }
            Event::Error(e) => panic!("TLS session failed: {e}"),
            _ => (),
        }
    }
    assert!(got, "broker did not echo the unique-topic publication");
    session.close().unwrap();
}

#[test]
fn mqtt_clean_reconnect_and_binary_exchange() {
    let (addr, server) = fixture(2, |s, i| {
        s.write_all(ACK).unwrap();
        expect(s, SUB);
        s.write_all(&[0x31, 4, 0, 1, b'a', 42, 0x90, 3, 0, 1, 0])
            .unwrap();
        let mut packet = vec![0x30, 131, 1, 0, 1, b'a'];
        packet.extend([0xff; 128]);
        expect(s, &packet);
        for chunk in packet.chunks(3) {
            s.write_all(chunk).unwrap()
        }
        if i == 1 {
            expect(s, &[0xe0, 0])
        }
    });
    let mut c = Mqtt311Client::connect(addr, "j1", WAIT).unwrap();
    for i in 0..2 {
        if i == 1 {
            c.reconnect().unwrap()
        }
        assert!(c.subscribe("a/#").is_err());
        assert!(c.publish("a\0", &[], false).is_err());
        assert!(c.publish("a", &vec![0; 1024 * 1024], false).is_err());
        c.subscribe("a").unwrap();
        assert_eq!(
            c.receive().unwrap(),
            Some(Publication {
                topic: "a".into(),
                payload: vec![42],
                retain: true
            })
        );
        c.publish("a", &[0xff; 128], false).unwrap();
        assert_eq!(
            c.receive().unwrap(),
            Some(Publication {
                topic: "a".into(),
                payload: vec![0xff; 128],
                retain: false
            })
        );
        if i == 0 {
            assert_eq!(c.receive().unwrap_err().kind(), ErrorKind::UnexpectedEof)
        }
    }
    c.disconnect().unwrap();
    c.disconnect().unwrap();
    server.join().unwrap();
}

#[test]
fn mqtt_invalid_connack_and_suback() {
    for bad in [[0x20, 2, 1, 0], [0x21, 2, 0, 0], [0x20, 2, 0, 5]] {
        let (addr, server) = fixture(1, move |s, _| s.write_all(&bad).unwrap());
        assert!(Mqtt311Client::connect(addr, "j1", WAIT).is_err());
        server.join().unwrap();
    }
    for bad in [[0x90, 3, 0, 2, 0], [0x90, 3, 0, 1, 1], [0x91, 3, 0, 1, 0]] {
        let (addr, server) = fixture(1, move |s, _| {
            s.write_all(ACK).unwrap();
            expect(s, SUB);
            s.write_all(&bad).unwrap();
        });
        let mut c = Mqtt311Client::connect(addr, "j1", WAIT).unwrap();
        assert!(c.subscribe("a").is_err());
        assert_eq!(c.receive().unwrap_err().kind(), ErrorKind::NotConnected);
        server.join().unwrap();
    }
}

#[test]
fn mqtt_rejects_malformed_frames_before_desync() {
    for bad in [
        &[0x30, 0x81, 0x80, 0x40][..],
        &[0x30, 0x80, 0x80, 0x80],
        &[0x30, 0x83, 0],
        &[0x30, 3, 0, 1, 0xff],
        &[0x30, 3, 0, 1, 0],
        &[0x30, 3, 0, 1, b'+'],
        &[0x38, 3, 0, 1, b'a'],
        &[0x32, 3, 0, 1, b'a'],
    ] {
        let (addr, server) = fixture(1, move |s, _| {
            s.write_all(ACK).unwrap();
            s.write_all(bad).unwrap();
        });
        let mut c = Mqtt311Client::connect(addr, "j1", WAIT).unwrap();
        assert_eq!(c.receive().unwrap_err().kind(), ErrorKind::InvalidData);
        assert_eq!(c.receive().unwrap_err().kind(), ErrorKind::NotConnected);
        server.join().unwrap();
    }
}

#[test]
fn mqtt_idle_then_partial_timeout_is_fatal() {
    let (addr, server) = fixture(1, |s, _| {
        s.write_all(ACK).unwrap();
        expect(s, &[0x30, 3, 0, 1, b'a']);
        s.write_all(&[0x30, 3, 0]).unwrap();
        assert_eq!(s.read(&mut [0]).unwrap(), 0);
    });
    let mut c = Mqtt311Client::connect(addr, "j1", Duration::from_millis(300)).unwrap();
    assert_eq!(c.receive().unwrap(), None);
    c.publish("a", &[], false).unwrap();
    assert!(matches!(
        c.receive().unwrap_err().kind(),
        ErrorKind::WouldBlock | ErrorKind::TimedOut
    ));
    assert_eq!(c.receive().unwrap_err().kind(), ErrorKind::NotConnected);
    server.join().unwrap();
}

#[test]
fn mqtt_denied_topic_keeps_previous_subscription_and_queue() {
    let (addr, server) = fixture(1, |s, _| {
        s.write_all(ACK).unwrap();
        expect(s, SUB);
        s.write_all(&[0x90, 3, 0, 1, 0]).unwrap();
        expect(s, &[0x82, 6, 0, 1, 0, 1, b'b', 0]);
        s.write_all(&[0x30, 4, 0, 1, b'a', 1, 0x90, 3, 0, 1, 0x80])
            .unwrap();
        expect(s, &[0x30, 4, 0, 1, b'a', 2]);
        s.write_all(&[0x30, 4, 0, 1, b'a', 2]).unwrap();
        expect(s, &[0xe0, 0]);
    });
    let mut c = Mqtt311Client::connect(addr, "j1", WAIT).unwrap();
    c.subscribe("a").unwrap();
    assert_eq!(
        c.subscribe("b").unwrap_err().kind(),
        ErrorKind::PermissionDenied
    );
    let queued = c.receive().unwrap().unwrap();
    assert_eq!((queued.topic.as_str(), queued.payload), ("a", vec![1]));
    c.publish("a", &[2], false).unwrap();
    let next = c.receive().unwrap().unwrap();
    assert_eq!((next.topic.as_str(), next.payload), ("a", vec![2]));
    c.disconnect().unwrap();
    server.join().unwrap();
}
