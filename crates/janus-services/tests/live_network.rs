use janus_services::{
    AppEvent, AppEventKind, AppService, Control, Direction, EventFilter, NetworkTarget, Route,
    SendRequest, TransportEvent,
};
use std::{
    hash::{BuildHasher, RandomState},
    time::{Duration, Instant},
};

fn roundtrip(target: NetworkTarget, topic: Option<String>) {
    let mut service = AppService::new();
    let raw = service.subscribe(EventFilter::all().event_kind(AppEventKind::Transport));
    let ready = target.open().expect("network handshake");
    let key = service.attach_network(ready).unwrap();
    let service = service.into_background().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let next = || {
        let AppEvent::Transport { event, session, .. } = raw
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
        else {
            unreachable!()
        };
        assert_eq!(session, key);
        if let TransportEvent::Error(e) = &event {
            panic!("{e}");
        }
        event
    };
    assert_eq!(next(), TransportEvent::Opening);
    assert_eq!(next(), TransportEvent::Opened);
    let payload = RandomState::new().hash_one("janus").to_le_bytes();
    let request = if let Some(name) = topic {
        let id = service
            .lock()
            .unwrap()
            .execute(key, Control::Subscribe(name.clone()))
            .unwrap();
        assert_eq!(
            next(),
            TransportEvent::MqttSubscriptionGranted {
                request_id: id,
                qos: janus_services::mqtt::MqttQos::AtMostOnce,
            }
        );
        assert_eq!(
            next(),
            TransportEvent::CommandCompleted {
                request_id: id,
                result: Ok(())
            }
        );
        SendRequest::topic(name, payload.to_vec())
    } else {
        SendRequest::bytes(payload.to_vec())
    };
    let route = request.route.clone();
    let id = service.lock().unwrap().send_request(key, request).unwrap();
    let mut received = Vec::new();
    let mut sent = false;
    while !sent || received.len() < payload.len() {
        let TransportEvent::Data { packet, request_id } = next() else {
            panic!("expected data")
        };
        assert_eq!(packet.route, route);
        assert!(!packet.retain);
        match packet.direction {
            Direction::Tx => {
                assert_eq!(request_id, Some(id));
                assert_eq!(&*packet.payload, payload);
                sent = true;
            }
            Direction::Rx => {
                assert!(request_id.is_none());
                received.extend_from_slice(&packet.payload);
            }
        }
    }
    assert_eq!(received, payload);
    assert_eq!(
        service.lock().unwrap().devices_stats(key.session_id),
        Some((8, 8))
    );
    {
        let mut app = service.lock().unwrap();
        let live = app.live_session(key).unwrap();
        assert_eq!((live.rx_bytes, live.tx_bytes), (8, 8));
        assert_eq!(live.state, janus_services::TransportState::Open);
        assert_eq!(live.capabilities.topics, matches!(route, Route::Topic(_)));
        if !live.capabilities.topics {
            assert_eq!(live.capabilities.boundary, janus_services::Boundary::Stream);
            assert!(
                app.send_request(key, SendRequest::topic("x", vec![1]))
                    .is_err()
            );
            assert!(app.execute(key, Control::Subscribe("x".into())).is_err());
        }
        app.request_disconnect(key).unwrap();
        assert_ne!(
            app.live_session(key).unwrap().state,
            janus_services::TransportState::Open
        );
        assert!(
            app.send_request(
                key,
                SendRequest {
                    route: route.clone(),
                    payload: vec![1].into(),
                    retain: false
                }
            )
            .is_err()
        );
    }
    assert_eq!(next(), TransportEvent::Closing);
    assert!(matches!(next(), TransportEvent::Closed { .. }));
    assert!(service.lock().unwrap().live_session(key).is_none());
    println!(
        "{}: independent TX + matching RX, 8 bytes, closed",
        if matches!(route, Route::Topic(_)) {
            "MQTT"
        } else {
            "TCP"
        }
    );
}

fn real_tcp_host(bind: &str, host: &str) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind((bind, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let peer = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let mut bytes = [0; 8];
        socket.read_exact(&mut bytes).unwrap();
        socket.write_all(&bytes).unwrap();
        let _ = socket.read(&mut bytes);
    });
    roundtrip(
        NetworkTarget::TcpHost {
            host: host.into(),
            port,
        },
        None,
    );
    peer.join().unwrap();
}

#[test]
fn real_tcp_host_roundtrip() {
    real_tcp_host("127.0.0.1", "localhost");
}

#[test]
#[ignore = "requires an explicitly selected IP belonging to this computer"]
fn real_tcp_non_loopback_roundtrip() {
    let address: std::net::IpAddr = std::env::var("JANUS_TEST_TCP_LOCAL_IP")
        .unwrap()
        .parse()
        .unwrap();
    assert!(!address.is_loopback() && !address.is_unspecified());
    let addr = address.to_string();
    real_tcp_host(&addr, &addr);
}

fn real_mqtt_tcp(bind: &str) {
    use std::io::{Read, Write};
    const ID: &str = "janus-client_设备-00123456789";
    let listener = std::net::TcpListener::bind((bind, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let peer = std::thread::spawn(move || {
        fn read_frame(socket: &mut std::net::TcpStream, header: u8) -> Vec<u8> {
            let mut prefix = [0; 2];
            socket.read_exact(&mut prefix).unwrap();
            assert_eq!(prefix[0], header);
            assert!(prefix[1] < 128);
            let mut body = vec![0; prefix[1] as usize];
            socket.read_exact(&mut body).unwrap();
            body
        }
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(4)))
            .unwrap();
        let hello = read_frame(&mut socket, 0x10);
        assert_eq!(&hello[12..], ID.as_bytes());
        socket.write_all(&[0x20, 2, 0, 0]).unwrap();
        let subscribe = read_frame(&mut socket, 0x82);
        socket
            .write_all(&[0x90, 3, subscribe[0], subscribe[1], 0])
            .unwrap();
        let message = read_frame(&mut socket, 0x30);
        let reply = [vec![0x30, message.len() as u8], message].concat();
        socket.write_all(&reply).unwrap();
        assert!(read_frame(&mut socket, 0xe0).is_empty());
    });
    roundtrip(
        NetworkTarget::MqttTcp {
            host: bind.into(),
            port,
            client_id: ID.into(),
        },
        Some("janus/validation".into()),
    );
    peer.join().unwrap();
}

#[test]
fn real_mqtt_tcp_roundtrip() {
    real_mqtt_tcp("127.0.0.1");
}

#[test]
#[ignore = "requires an explicitly selected IP belonging to this computer"]
fn real_mqtt_non_loopback_roundtrip() {
    let address: std::net::IpAddr = std::env::var("JANUS_TEST_TCP_LOCAL_IP")
        .unwrap()
        .parse()
        .unwrap();
    assert!(!address.is_loopback() && !address.is_unspecified());
    real_mqtt_tcp(&address.to_string());
}

#[test]
fn real_local_echo() {
    roundtrip(NetworkTarget::LocalEcho, None);
}

#[test]
#[ignore = "public broker.emqx.io:8883, requires JANUS_EMQX_CA"]
fn emqx_app_session() {
    let id = format!("j{:016x}", RandomState::new().hash_one("session"));
    let topic = format!("janus/{id}/check");
    roundtrip(
        NetworkTarget::MqttTls {
            host: "broker.emqx.io".into(),
            port: 8883,
            client_id: id,
            ca: std::env::var_os("JANUS_EMQX_CA").unwrap().into(),
        },
        Some(topic),
    );
}

// A completed TcpStream::connect does not guarantee that the very next
// nonblocking accept poll sees the socket (observed on macOS). Accumulate
// exact arrivals, never reconnect or silently drop unexpected/duplicate peers.
fn wait_for_exact_tcp_peers(
    expected: &[std::net::SocketAddr],
    mut poll: impl FnMut() -> Vec<janus_services::TcpAcceptedPeer>,
) -> Vec<janus_services::TcpAcceptedPeer> {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut accepted: Vec<janus_services::TcpAcceptedPeer> = Vec::new();
    loop {
        for peer in poll() {
            assert!(
                expected.contains(&peer.endpoint),
                "unexpected accepted peer: {:?}",
                peer.endpoint
            );
            assert!(
                !accepted
                    .iter()
                    .any(|p| p.endpoint == peer.endpoint || p.session == peer.session),
                "duplicate accepted peer: {:?}",
                peer
            );
            accepted.push(peer);
        }
        if accepted.len() == expected.len() {
            return accepted;
        }
        assert!(
            Instant::now() < deadline,
            "accepted only {:?}; expected {:?}",
            accepted,
            expected
        );
        std::thread::yield_now();
    }
}

#[test]
fn tcp_listener_exact_arrival_fixture_handles_empty_and_partial_polls() {
    use janus_services::{SessionKey, TcpAcceptedPeer};
    let first = TcpAcceptedPeer {
        session: SessionKey {
            session_id: 4,
            epoch: 1,
        },
        endpoint: "127.0.0.1:31001".parse().unwrap(),
    };
    let second = TcpAcceptedPeer {
        session: SessionKey {
            session_id: 5,
            epoch: 1,
        },
        endpoint: "127.0.0.1:31002".parse().unwrap(),
    };
    let mut polls = [vec![], vec![first], vec![], vec![second]].into_iter();
    let accepted = wait_for_exact_tcp_peers(&[first.endpoint, second.endpoint], || {
        polls
            .next()
            .expect("bounded scripted accept polls exhausted")
    });
    assert_eq!(accepted, [first, second]);
    assert!(polls.next().is_none());
}

#[test]
fn tcp_listener_routes_two_peers_and_releases_the_port() {
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
    };
    let mut app = AppService::new();
    let events = app.subscribe(EventFilter::all().event_kind(AppEventKind::Transport));
    let listener = app
        .start_tcp_listener("127.0.0.1:0".parse().unwrap())
        .unwrap();
    let mut first = TcpStream::connect(listener.endpoint).unwrap();
    let mut second = TcpStream::connect(listener.endpoint).unwrap();
    for stream in [&first, &second] {
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
    }
    let peers = wait_for_exact_tcp_peers(
        &[first.local_addr().unwrap(), second.local_addr().unwrap()],
        || app.poll_tcp_listener(listener.id).unwrap(),
    );
    assert_eq!(peers.len(), 2);
    let find = |stream: &TcpStream| {
        peers
            .iter()
            .find(|p| p.endpoint == stream.local_addr().unwrap())
            .unwrap()
            .session
    };
    let one = find(&first);
    let two = find(&second);
    assert_ne!(one, two);
    first.write_all(b"first").unwrap();
    second.write_all(b"other").unwrap();
    app.send_request(one, SendRequest::bytes(b"1".to_vec()))
        .unwrap();
    app.send_request(two, SendRequest::bytes(b"2".to_vec()))
        .unwrap();
    let mut buf = [0];
    first.read_exact(&mut buf).unwrap();
    assert_eq!(buf, *b"1");
    second.read_exact(&mut buf).unwrap();
    assert_eq!(buf, *b"2");
    let start = Instant::now();
    let mut rx_one = Vec::new();
    let mut rx_two = Vec::new();
    while rx_one.len() < 5 || rx_two.len() < 5 {
        assert!(start.elapsed() < Duration::from_secs(2));
        app.pump();
        for event in events.try_iter() {
            if let AppEvent::Transport {
                session,
                event: TransportEvent::Data { packet, .. },
                ..
            } = event
                && packet.direction == Direction::Rx
            {
                if session == one {
                    rx_one.extend_from_slice(&packet.payload);
                } else if session == two {
                    rx_two.extend_from_slice(&packet.payload);
                }
            }
        }
        std::thread::yield_now();
    }
    assert_eq!(rx_one, b"first");
    assert_eq!(rx_two, b"other");
    assert!(app.start_tcp_listener(listener.endpoint).is_err());
    assert!(
        app.start_tcp_listener("0.0.0.0:0".parse().unwrap())
            .is_err()
    );
    drop(first);
    let start = Instant::now();
    while app.tcp_listener_status(listener.id).unwrap().peers.len() != 1 {
        assert!(start.elapsed() < Duration::from_secs(2));
        app.pump();
        std::thread::yield_now();
    }
    assert_eq!(
        app.tcp_listener_status(listener.id).unwrap().peers[0].session,
        two
    );
    let third = TcpStream::connect(listener.endpoint).unwrap();
    let replacement = wait_for_exact_tcp_peers(&[third.local_addr().unwrap()], || {
        app.poll_tcp_listener(listener.id).unwrap()
    })
    .pop()
    .expect("exact replacement peer");
    assert_eq!(replacement.endpoint, third.local_addr().unwrap());
    assert_ne!(replacement.session, one);
    assert_ne!(replacement.session, two);
    app.stop_tcp_listener(listener.id).unwrap();
    assert!(app.tcp_listener_status(listener.id).is_none());
    assert!(app.send_request(one, SendRequest::bytes(vec![0])).is_err());
    assert!(TcpListener::bind(listener.endpoint).is_ok());
    let start = Instant::now();
    while [two, replacement.session]
        .iter()
        .any(|key| app.session_key(key.session_id).is_some())
    {
        assert!(start.elapsed() < Duration::from_secs(2));
        app.pump();
        std::thread::yield_now();
    }
}

#[test]
fn tcp_listener_rejects_excess_connections_without_reassigning_peers() {
    use std::{
        io::{ErrorKind, Read},
        net::TcpStream,
    };
    let mut app = AppService::new();
    let listener = app
        .start_tcp_listener("127.0.0.1:0".parse().unwrap())
        .unwrap();
    let existing: Vec<_> = (0..8)
        .map(|_| TcpStream::connect(listener.endpoint).unwrap())
        .collect();

    // A completed client connect does not make the listener's first
    // nonblocking poll observe that socket on every platform.
    let mut peers = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(2);
    while peers.len() < existing.len() {
        peers.extend(app.poll_tcp_listener(listener.id).unwrap());
        assert!(peers.len() <= existing.len(), "accepted unexpected peers");
        if peers.len() == existing.len() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "accepted only {} of {} peers",
            peers.len(),
            existing.len()
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    for stream in &existing {
        let endpoint = stream.local_addr().unwrap();
        assert_eq!(
            peers
                .iter()
                .filter(|peer| peer.endpoint == endpoint)
                .count(),
            1
        );
    }

    let mut excess = TcpStream::connect(listener.endpoint).unwrap();
    excess.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut byte = [0];
    loop {
        assert!(app.poll_tcp_listener(listener.id).unwrap().is_empty());
        assert_eq!(app.tcp_listener_status(listener.id).unwrap().peers, peers);
        match excess.read(&mut byte) {
            Ok(0) => break,
            Err(err) if err.kind() == ErrorKind::ConnectionReset => break,
            Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) => {}
            other => panic!("excess socket should close without sending data, got {other:?}"),
        }
        assert!(
            Instant::now() < deadline,
            "excess socket did not close while polling the listener"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    app.stop_tcp_listener(listener.id).unwrap();
}

#[test]
fn mqtt_configured_connect_reports_actual_connack_for_the_exact_session() {
    use janus_transports::mqtt::{CleartextCredentials, Mqtt311Options, MqttWill, MqttWillQos};
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let client = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut fixed = [0u8; 2];
        socket.read_exact(&mut fixed).unwrap();
        assert_eq!(fixed[0], 0x10);
        assert_eq!(fixed[1] & 0x80, 0);
        let mut body = vec![0; fixed[1] as usize];
        socket.read_exact(&mut body).unwrap();
        assert_eq!(&body[..7], &[0, 4, b'M', b'Q', b'T', b'T', 4]);
        // Username, password, Will flag, Will QoS 1, and retain; clean=false.
        assert_eq!(body[7], 0xec);
        assert_eq!(&body[8..10], &[0, 20]);
        assert_eq!(&body[10..], b"\0\x04test\0\x04will\0\x01*\0\x01u\0\x01p");
        socket.write_all(&[0x20, 2, 1, 0]).unwrap();
        socket.read_exact(&mut fixed).unwrap();
        assert_eq!(fixed, [0xe0, 0]);
    });
    let options = Mqtt311Options::new("test")
        .unwrap()
        .with_clean_session(false)
        .with_keep_alive(Duration::from_secs(20))
        .unwrap()
        .with_credentials("u", Some("p".into()), CleartextCredentials::Allow)
        .unwrap()
        .with_will(MqttWill::new("will", vec![b'*'], MqttWillQos::AtLeastOnce, true).unwrap());
    let target = NetworkTarget::MqttTcpConfigured {
        host: "127.0.0.1".into(),
        port,
        options,
    };
    let mut app = AppService::new();
    let key = app.attach_network(target.open().unwrap()).unwrap();
    assert!(app.mqtt_connack(key).unwrap().session_present);
    assert!(
        app.mqtt_connack(janus_services::SessionKey {
            epoch: key.epoch + 1,
            ..key
        })
        .is_none()
    );
    app.disconnect(key.session_id).unwrap();
    app.pump();
    assert!(app.mqtt_connack(key).is_none());
    client.join().unwrap();
}

#[test]
fn mqtt_websocket_requires_path_and_does_not_downgrade_bad_wss_ca() {
    use janus_services::mqtt::{Mqtt311Options, MqttVersion};
    let target = |path: &str, ca| NetworkTarget::MqttWebSocketConfigured {
        host: "[::1]".into(),
        port: 1,
        path: path.into(),
        ca,
        options: Mqtt311Options::new("fixture").unwrap(),
        version: MqttVersion::V311,
    };
    for bad in ["", "mqtt", "//mqtt", "/mqtt?token=secret", "/mqtt#bad"] {
        assert!(
            matches!(target(bad,None).open(),Err(e) if e.kind()==std::io::ErrorKind::InvalidInput)
        );
    }
    let ca = std::env::temp_dir().join(format!("janus-test-missing-ca-{}.pem", std::process::id()));
    assert!(!ca.exists());
    let too_long = NetworkTarget::MqttWebSocketConfigured {
        host: format!(
            "{}.{}.{}.{}",
            "a".repeat(63),
            "b".repeat(63),
            "c".repeat(63),
            "d".repeat(61)
        ),
        port: 65535,
        path: format!("/{}", "p".repeat(759)),
        ca: Some(ca.clone()), // Cannot dial, even if the endpoint check regresses.
        options: Mqtt311Options::new("fixture").unwrap(),
        version: MqttVersion::V311,
    };
    assert!(matches!(too_long.open(), Err(e) if e.kind() == std::io::ErrorKind::InvalidInput));

    assert!(
        matches!(target("/mqtt",Some(ca)).open(),Err(e) if e.kind()==std::io::ErrorKind::NotFound)
    );
}

#[test]
#[ignore = "requires Python websockets; isolated localhost only"]
fn websocket_target_routes_exact_version_endpoint_and_automation_identity() {
    use janus_services::{
        automation_plans::DeviceIdentity,
        mqtt::{Mqtt311Options, MqttVersion},
    };
    use std::{
        io::{BufRead, BufReader},
        process::{Child, Command, Stdio},
    };
    struct Fixture(Child);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let code = r#"
import asyncio
from websockets.asyncio.server import serve
async def main():
    seen=[]
    done=asyncio.Event()
    async def handle(ws):
        assert ws.subprotocol=="mqtt"
        msg=await asyncio.wait_for(ws.recv(),2)
        version=msg[8]
        assert (version,ws.request.path) in [(4,"/mqtt/a"),(5,"/mqtt/b")]
        if version==5:
            assert msg[9] & 2 and msg[13:18]==bytes.fromhex("110000001e")
        await ws.send(bytes.fromhex("20020000" if version==4 else "2008000005110000000f"))
        assert await asyncio.wait_for(ws.recv(),2)==bytes.fromhex("e000")
        await asyncio.wait_for(ws.wait_closed(),2)
        assert ws.close_code in (1000,1005)
        seen.append(version)
        if seen==[4,5]:
            print("both closed",flush=True)
            done.set()
    async with serve(handle,"127.0.0.1",0,subprotocols=["mqtt"]) as server:
        print(server.sockets[0].getsockname()[1],flush=True)
        await asyncio.wait_for(done.wait(),12)
asyncio.run(main())
"#;
    let mut fixture = Fixture(
        Command::new("python")
            .args(["-B", "-c", code])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut out = BufReader::new(fixture.0.stdout.take().unwrap());
    let mut line = String::new();
    out.read_line(&mut line).unwrap();
    let port = line.trim().parse().unwrap();
    let mut app = AppService::new();
    let mut keys = Vec::new();
    for (version, path) in [(MqttVersion::V311, "/mqtt/a"), (MqttVersion::V5, "/mqtt/b")] {
        let target = NetworkTarget::MqttWebSocketConfigured {
            host: "127.0.0.1".into(),
            port,
            path: path.into(),
            ca: None,
            options: if version == MqttVersion::V5 {
                Mqtt311Options::new("fixture")
                    .unwrap()
                    .with_mqtt5_session(30, false)
                    .unwrap()
            } else {
                Mqtt311Options::new("fixture").unwrap()
            },
            version,
        };
        let ready = target.open().unwrap();
        let endpoint = format!("ws://127.0.0.1:{port}{path}");
        assert_eq!(ready.endpoint, endpoint);
        let key = app.attach_network(ready).unwrap();
        assert_eq!(
            app.live_device_identity(key),
            Some(&DeviceIdentity::Mqtt {
                endpoint,
                client_id: "fixture".into(),
                tls: false
            })
        );
        assert_ne!(
            app.live_device_identity(key),
            Some(&DeviceIdentity::Mqtt {
                endpoint: format!("127.0.0.1:{port}"),
                client_id: "fixture".into(),
                tls: false
            })
        );
        assert_eq!(app.mqtt_version(key), Some(version));
        assert_eq!(
            app.mqtt5_session_expiry(key),
            (version == MqttVersion::V5).then_some(15)
        );
        keys.push(key);
        assert!(app.request_disconnect(key).is_ok());
        let deadline = Instant::now() + Duration::from_secs(2);
        while app.is_connected(key.session_id) {
            app.pump();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    assert_ne!(keys[0], keys[1]);
    line.clear();
    out.read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "both closed");
    assert!(fixture.0.wait().unwrap().success());
}

// Real local MQTT transport: only an explicit, confirmed exact topic can
// produce a dashboard source; no subscriber is created by binding.
#[test]
fn mqtt_dashboard_exact_topic_publish_receipts_and_stale_binding() {
    use janus_services::{
        ProtocolConfig,
        mqtt::{Mqtt311Options, MqttQos},
    };
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let broker = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let read = |socket: &mut std::net::TcpStream| {
            let mut fixed = [0; 2];
            socket.read_exact(&mut fixed).unwrap();
            let mut body = vec![0; fixed[1] as usize];
            socket.read_exact(&mut body).unwrap();
            (fixed[0], body)
        };
        assert_eq!(read(&mut socket).0, 0x10);
        socket.write_all(&[0x20, 2, 0, 0]).unwrap();
        let (header, body) = read(&mut socket);
        assert_eq!(header, 0x82);
        assert_eq!(&body[2..], b"\0\x01a\0");
        socket.write_all(&[0x90, 3, body[0], body[1], 0]).unwrap();
        let (header, body) = read(&mut socket);
        assert_eq!(header, 0x32, "QoS1 and retain=false");
        assert_eq!(&body[..3], b"\0\x01q");
        assert_eq!(&body[5..], b"hello");
        // Include unrelated exact topic to ensure no cross-topic contamination.
        socket
            .write_all(b"\x30\x06\0\x01bx=9\x30\x06\0\x01ax=3")
            .unwrap();
        socket.write_all(&[0x40, 2, body[3], body[4]]).unwrap();
        let (header, body) = read(&mut socket);
        assert_eq!(header, 0x30, "QoS0 and retain=false");
        assert_eq!(&body, b"\0\x01qgo");
        socket.write_all(b"\x30\x06\0\x01ax=4").unwrap();
        assert_eq!(read(&mut socket).0, 0xe0, "no implicit subscribe/publish");
    });
    let mut app = AppService::new();
    let key = app
        .attach_network(
            NetworkTarget::MqttTcpConfigured {
                host: "127.0.0.1".into(),
                port,
                options: Mqtt311Options::new("dash-fixture").unwrap(),
            }
            .open()
            .unwrap(),
        )
        .unwrap();
    let config = || ProtocolConfig {
        id: "wave-text".into(),
        version: 1,
        line: None,
    };
    assert!(app.bind_mqtt_dashboard(key, "a", config()).is_err());
    assert!(app.bind_mqtt_dashboard(key, "#", config()).is_err());
    let sub = app.execute(key, Control::Subscribe("a".into())).unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    while !app.mqtt_dashboard_topics(key).contains(&"a".to_string()) {
        assert!(Instant::now() < deadline, "subscription {sub} not granted");
        app.pump();
        std::thread::sleep(Duration::from_millis(5));
    }
    let binding = app.bind_mqtt_dashboard(key, "a", config()).unwrap();
    assert_eq!(app.protocol_route(binding).unwrap(), "a");
    assert!(app.protocol_bindings().contains(&binding));
    assert!(
        app.acquisition_mqtt_publish(key, binding, "q/#", vec![1], MqttQos::AtMostOnce)
            .is_err()
    );
    let receipt = app
        .acquisition_mqtt_publish(key, binding, "q", b"hello".to_vec(), MqttQos::AtLeastOnce)
        .unwrap();
    assert_eq!(app.mqtt_acquisition_status(key, receipt), None);
    let deadline = Instant::now() + Duration::from_secs(4);
    while app.mqtt_acquisition_status(key, receipt).is_none() {
        assert!(Instant::now() < deadline, "publish not confirmed");
        app.pump();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(app.mqtt_acquisition_status(key, receipt), Some(Ok(())));
    let snapshot = app.protocol_snapshot(binding, 0).unwrap();
    assert_eq!(snapshot.records.len(), 1);
    assert_eq!(snapshot.records[0].route, "a");
    use janus_services::acquisition::{Action, Definition, Scheduler, Source, State};
    let mut scheduler = Scheduler::default();
    let start = Instant::now();
    assert!(scheduler.start(
        Definition {
            id: 1,
            slot: 1,
            interval_ms: 100,
            action: Action::MqttPublish {
                topic: "q".into(),
                qos: 0,
                hex: false,
                payload: "go".into(),
            },
        },
        Source {
            session: key,
            binding
        },
        start
    ));
    scheduler.tick(&mut app, start, |_, _| true);
    assert_eq!(scheduler.state(1), Some(State::Pending));
    // Stop while pending: the admitted publish may finish, never admit another.
    scheduler.stop(1);
    let deadline = Instant::now() + Duration::from_secs(3);
    while app.protocol_snapshot(binding, 0).unwrap().records.len() < 2 {
        assert!(Instant::now() < deadline);
        app.pump();
        scheduler.tick(&mut app, Instant::now(), |_, _| true);
        std::thread::sleep(Duration::from_millis(5));
    }
    scheduler.tick(&mut app, start + Duration::from_secs(2), |_, _| true);
    assert_eq!(scheduler.state(1), Some(State::Stopped));
    let binding2 = app.bind_mqtt_dashboard(key, "a", config()).unwrap();
    assert_ne!(binding2.generation, binding.generation);
    assert!(app.protocol_snapshot(binding, 0).is_err());
    assert!(
        app.acquisition_mqtt_publish(key, binding, "q", vec![1], MqttQos::AtMostOnce)
            .is_err()
    );
    assert!(
        app.protocol_snapshot(binding2, 0)
            .unwrap()
            .records
            .is_empty()
    );
    app.clear_mqtt_dashboard(binding2).unwrap();
    assert!(!app.protocol_bindings().contains(&binding2));
    app.disconnect(key.session_id).unwrap();
    broker.join().unwrap();
}
