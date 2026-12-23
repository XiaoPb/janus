//! Real UDP loopback datagrams, no external endpoints or physical devices.
use janus_core::Direction;
use janus_transports::{
    SessionTransport, TransportError, UdpConfig, UdpTransport,
    session::{Boundary, Control, Event, Route, SendRequest, Session, State},
};
use std::{
    net::{SocketAddr, UdpSocket},
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(3);

fn v4() -> SocketAddr {
    "127.0.0.1:0".parse().unwrap()
}

fn listener(bind: SocketAddr, peer: Option<SocketAddr>, only: bool) -> (SocketAddr, Session) {
    let transport = UdpTransport::bind(UdpConfig {
        bind,
        peer,
        receive_from_peer_only: only,
    })
    .unwrap();
    let addr = transport.local_addr();
    assert_ne!(addr.port(), 0);
    (addr, transport.into_session())
}

fn open(session: &mut Session, rx: &flume::Receiver<Event>) {
    session.open().unwrap();
    assert_eq!(rx.recv_timeout(WAIT).unwrap(), Event::Opening);
    assert_eq!(rx.recv_timeout(WAIT).unwrap(), Event::Opened);
    assert_eq!(session.state(), State::Open);
}

fn close(session: &Session, rx: &flume::Receiver<Event>) {
    let start = Instant::now();
    session.close().unwrap();
    loop {
        let remaining = WAIT
            .checked_sub(start.elapsed())
            .expect("UDP close exceeded bound");
        match rx.recv_timeout(remaining).unwrap() {
            Event::Closed { .. } => break,
            Event::Error(error) => panic!("unexpected UDP error: {error}"),
            _ => {}
        }
    }
    assert_eq!(session.state(), State::Closed);
}

fn received(rx: &flume::Receiver<Event>, source: SocketAddr, bytes: &[u8]) {
    let Event::Data {
        packet,
        request_id: None,
    } = rx.recv_timeout(WAIT).unwrap()
    else {
        panic!("expected exact received UDP packet")
    };
    assert_eq!(packet.direction, Direction::Rx);
    assert_eq!(packet.route, Route::UdpPeer(source));
    assert_eq!(packet.boundary, Boundary::Datagram);
    assert_eq!(&*packet.payload, bytes);
    assert!(!packet.retain);
    assert!(packet.mqtt_qos.is_none());
}

#[test]
fn listener_two_sources_and_empty_binary_datagrams_no_implicit_send() {
    let a = UdpSocket::bind(v4()).unwrap();
    let b = UdpSocket::bind(v4()).unwrap();
    let (local, mut session) = listener(v4(), None, false);
    assert_eq!(session.capabilities().boundary, Boundary::Datagram);
    assert_eq!(session.capabilities().rx, Route::Default);
    assert_eq!(session.capabilities().tx, Route::Default);
    let events = session.take_events().unwrap();
    open(&mut session, &events);
    for (source, bytes) in [
        (&a, &[0, 0xff, 0x11, 0x13][..]),
        (&b, &[][..]),
        (&a, &[0x42][..]),
    ] {
        source.send_to(bytes, local).unwrap();
        received(&events, source.local_addr().unwrap(), bytes);
    }
    assert!(session.send(SendRequest::bytes([1])).is_err());
    assert!(
        session
            .send(SendRequest {
                route: Route::UdpPeer(a.local_addr().unwrap()),
                ..SendRequest::bytes([1])
            })
            .is_err()
    );
    assert_eq!(session.stats(), (5, 0));
    assert_eq!(
        session.execute(Control::ConfigureSerial(
            janus_core::ConnectParams::default()
        )),
        Err(TransportError::Unsupported)
    );
    close(&session, &events);
    let _rebind = UdpSocket::bind(local).expect("the UDP socket must be released at close");
}

#[test]
fn fixed_peer_filters_input_and_never_learns_last_sender() {
    let peer = UdpSocket::bind(v4()).unwrap();
    peer.set_read_timeout(Some(WAIT)).unwrap();
    let other = UdpSocket::bind(v4()).unwrap();
    other
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let peer_addr = peer.local_addr().unwrap();
    let (local, mut session) = listener(v4(), Some(peer_addr), true);
    assert_eq!(session.capabilities().rx, Route::UdpPeer(peer_addr));
    assert_eq!(session.capabilities().tx, Route::UdpPeer(peer_addr));
    let events = session.take_events().unwrap();
    open(&mut session, &events);
    other.send_to(b"wrong", local).unwrap();
    peer.send_to(b"right", local).unwrap();
    received(&events, peer_addr, b"right");
    assert!(
        session
            .send(SendRequest {
                route: Route::UdpPeer(other.local_addr().unwrap()),
                ..SendRequest::bytes([1])
            })
            .is_err()
    );
    assert!(session.send(SendRequest::bytes(vec![0; 65508])).is_err());
    assert!(
        session
            .send(SendRequest {
                retain: true,
                ..SendRequest::bytes([1])
            })
            .is_err()
    );
    for bytes in [&[0, 0xff][..], &[][..]] {
        let id = session.send(SendRequest::bytes(bytes)).unwrap();
        let mut buf = [0u8; 10];
        let (n, source) = peer.recv_from(&mut buf).unwrap();
        assert_eq!(source, local);
        assert_eq!(&buf[..n], bytes);
        let Event::Data {
            packet,
            request_id: Some(got),
        } = events.recv_timeout(WAIT).unwrap()
        else {
            panic!("expected local datagram completion")
        };
        assert_eq!(got, id);
        assert_eq!(packet.route, Route::UdpPeer(peer_addr));
        assert_eq!(packet.direction, Direction::Tx);
        assert_eq!(packet.boundary, Boundary::Datagram);
        assert_eq!(&*packet.payload, bytes);
    }
    let mut buf = [0u8; 1];
    assert!(other.recv_from(&mut buf).is_err());
    close(&session, &events);
    open(&mut session, &events);
    peer.send_to(b"fresh", local).unwrap();
    received(&events, peer_addr, b"fresh");
    close(&session, &events);
}

#[test]
fn listener_with_explicit_transmit_peer_keeps_multi_sender_receive() {
    let peer = UdpSocket::bind(v4()).unwrap();
    peer.set_read_timeout(Some(WAIT)).unwrap();
    let other = UdpSocket::bind(v4()).unwrap();
    let addr = peer.local_addr().unwrap();
    let (local, mut session) = listener(v4(), Some(addr), false);
    let events = session.take_events().unwrap();
    open(&mut session, &events);
    other.send_to(b"other", local).unwrap();
    received(&events, other.local_addr().unwrap(), b"other");
    let id = session
        .send(SendRequest {
            route: Route::UdpPeer(addr),
            ..SendRequest::bytes([0x77])
        })
        .unwrap();
    let mut buf = [0; 4];
    assert_eq!(peer.recv_from(&mut buf).unwrap(), (1, local));
    assert_eq!(buf[0], 0x77);
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(), Event::Data { request_id: Some(n), .. } if n==id)
    );
    close(&session, &events);
}

#[test]
fn invalid_destinations_rejected_before_bind() {
    for peer in [
        "0.0.0.0:1000",
        "127.0.0.1:0",
        "224.0.0.1:1000",
        "255.255.255.255:1000",
        "[::1]:1000",
    ] {
        assert!(
            UdpTransport::bind(UdpConfig {
                bind: v4(),
                peer: Some(peer.parse().unwrap()),
                receive_from_peer_only: false,
            })
            .is_err(),
            "{peer}"
        );
    }
    assert!(
        UdpTransport::bind(UdpConfig {
            bind: v4(),
            peer: None,
            receive_from_peer_only: true,
        })
        .is_err()
    );
    let reserved = UdpSocket::bind(v4()).unwrap();
    assert!(
        UdpTransport::bind(UdpConfig {
            bind: reserved.local_addr().unwrap(),
            peer: None,
            receive_from_peer_only: false
        })
        .is_err()
    );
}

// Keep the actual fallback assertions type-checked on all test targets;
// on non-Darwin systems no error can enter the fallback path.
fn native_macos_message_limit(error: &std::io::Error) -> bool {
    #[cfg(target_os = "macos")]
    {
        error.raw_os_error() == Some(libc::EMSGSIZE)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = error;
        false
    }
}

#[test]
fn ipv6_loopback_when_available_and_large_datagram_not_truncated() {
    let bind: SocketAddr = "[::1]:0".parse().unwrap();
    let peer = match UdpSocket::bind(bind) {
        Ok(peer) => peer,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::AddrNotAvailable | std::io::ErrorKind::Unsupported
            ) =>
        {
            return;
        }
        Err(e) => panic!("unexpected IPv6 bind error: {e}"),
    };
    let peer_addr = peer.local_addr().unwrap();
    let (local, mut session) = listener(bind, Some(peer_addr), true);
    let events = session.take_events().unwrap();
    open(&mut session, &events);
    let maximum = vec![0xA5; 65_507];
    let bytes = match peer.send_to(&maximum, local) {
        Ok(n) => {
            assert_eq!(n, maximum.len());
            maximum
        }
        // On Darwin a configured socket buffer or route can reject a legal
        // UDP payload before the receiver sees any bytes. Do not change sysctl
        // or split packets to manufacture a successful test. Only the exact
        // native EMSGSIZE response permits this platform-specific branch.
        Err(error) if native_macos_message_limit(&error) => {
            eprintln!("native IPv6 loopback 65507-byte send rejected: {error}");
            assert_eq!(session.stats(), (0, 0));
            assert!(events.try_recv().is_err());
            let id = session.send(SendRequest::bytes(maximum)).unwrap();
            assert_eq!(
                events.recv_timeout(WAIT).unwrap(),
                Event::SendFailed {
                    request_id: id,
                    error: TransportError::Io(error.kind(), error.to_string()),
                }
            );
            assert_eq!(session.stats(), (0, 0), "failed TX is not counted");
            assert_eq!(session.state(), State::Open);
            peer.set_read_timeout(Some(Duration::from_millis(100)))
                .unwrap();
            let mut no_packet = [0u8; 1];
            let no_packet = peer.recv_from(&mut no_packet).unwrap_err();
            assert!(matches!(
                no_packet.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ));
            assert!(
                events.try_recv().is_err(),
                "no duplicate completion or automatic retry"
            );
            let smaller = vec![0x5A; 8_192];
            assert_eq!(peer.send_to(&smaller, local).unwrap(), smaller.len());
            smaller
        }
        Err(error) => panic!("unexpected IPv6 maximum datagram send error: {error}"),
    };
    received(&events, peer_addr, &bytes);
    // Verify the full payload in both directions, not just RX. The same
    // native buffer limits apply to Janus as to the independent socket.
    peer.set_read_timeout(Some(WAIT)).unwrap();
    let id = session.send(SendRequest::bytes(bytes.as_slice())).unwrap();
    let mut reply = vec![0u8; 65_535];
    let (n, source) = peer.recv_from(&mut reply).unwrap();
    assert_eq!(source, local);
    assert_eq!(&reply[..n], bytes.as_slice());
    let Event::Data {
        packet,
        request_id: Some(got),
    } = events.recv_timeout(WAIT).unwrap()
    else {
        panic!("expected one successful local datagram completion")
    };
    assert_eq!(got, id);
    assert_eq!(packet.route, Route::UdpPeer(peer_addr));
    assert_eq!(packet.direction, Direction::Tx);
    assert_eq!(packet.boundary, Boundary::Datagram);
    assert_eq!(&*packet.payload, bytes.as_slice());
    assert_eq!(session.stats(), (bytes.len() as u64, bytes.len() as u64));
    assert!(events.try_recv().is_err(), "one completion per send");
    close(&session, &events);
}

#[test]
fn one_thousand_ordered_loopback_datagrams_request_response() {
    let peer = UdpSocket::bind(v4()).unwrap();
    let peer_addr = peer.local_addr().unwrap();
    let (local, mut session) = listener(v4(), Some(peer_addr), false);
    let events = session.take_events().unwrap();
    open(&mut session, &events);
    for n in 0u32..1000 {
        let payload = n.to_le_bytes();
        assert_eq!(peer.send_to(&payload, local).unwrap(), payload.len());
        received(&events, peer_addr, &payload);
    }
    assert_eq!(session.stats(), (4000, 0));
    close(&session, &events);
}
