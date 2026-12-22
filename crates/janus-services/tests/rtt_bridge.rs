//! Software-only coverage of the production RTT bridge service, not a J-Link test.
use janus_services::{
    AppEvent, AppEventKind, AppService, Boundary, Direction, EventFilter, NetworkTarget, Route,
    SendRequest, TransportEvent, TransportType,
};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, Shutdown, TcpListener},
    time::{Duration, Instant},
};

#[test]
fn bridge_preserves_binary_stream_and_reports_rtt_identity_and_eof() {
    const UP: &[u8] = b"boot\0\xff\r";
    const DOWN: &[u8] = b"\x00\xff\r\n";
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let peer = std::thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket.write_all(&UP[..2]).unwrap();
        socket.write_all(&UP[2..]).unwrap();
        let mut raw = [0; DOWN.len()];
        socket.read_exact(&mut raw).unwrap();
        // The first bytes on the wire must be the user payload, not a negotiation.
        assert_eq!(&raw, DOWN);
        socket.shutdown(Shutdown::Write).unwrap();
        assert_eq!(socket.read(&mut [0; 1]).unwrap(), 0);
    });

    let mut app = AppService::new();
    let app_events = app.subscribe(EventFilter::all());
    let events = app.subscribe(EventFilter::all().event_kind(AppEventKind::Transport));
    let key = app
        .attach_network(NetworkTarget::RttBridge(addr).open().unwrap())
        .unwrap();
    assert!(app_events.try_iter().any(|event| matches!(
        event,
        AppEvent::Connected { device_id, transport: TransportType::Rtt }
        if device_id == key.session_id
    )));
    let state = app.live_session(key).unwrap();
    assert_eq!(state.capabilities.boundary, Boundary::Stream);
    assert!(!state.capabilities.topics);
    let app = app.into_background().unwrap();
    let deadline = Instant::now() + Duration::from_secs(8);
    let next = || {
        let AppEvent::Transport { session, event, .. } = events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
        else {
            panic!("expected RTT transport event");
        };
        assert_eq!(session, key);
        event
    };
    assert_eq!(next(), TransportEvent::Opening);
    assert_eq!(next(), TransportEvent::Opened);
    let mut received = Vec::new();
    while received.len() < UP.len() {
        let TransportEvent::Data { packet, request_id } = next() else {
            panic!("expected RTT inbound data");
        };
        assert_eq!(packet.route, Route::Default);
        assert_eq!(packet.direction, Direction::Rx);
        assert_eq!(request_id, None);
        received.extend_from_slice(&packet.payload);
    }
    assert_eq!(received, UP);

    let tx = app
        .lock()
        .unwrap()
        .send_request(key, SendRequest::bytes(DOWN.to_vec()))
        .unwrap();
    let TransportEvent::Data { packet, request_id } = next() else {
        panic!("expected RTT outbound data");
    };
    assert_eq!(packet.route, Route::Default);
    assert_eq!(packet.direction, Direction::Tx);
    assert_eq!(packet.payload.as_ref(), DOWN);
    assert_eq!(request_id, Some(tx));
    loop {
        match next() {
            TransportEvent::Closing => {}
            TransportEvent::Closed { .. } => break,
            event => panic!("unexpected RTT event after payload: {event:?}"),
        }
    }
    assert!(app.lock().unwrap().live_session(key).is_none());
    peer.join().unwrap();
}

#[test]
fn bridge_rejects_non_loopback_and_zero_port_before_dialing() {
    for addr in [
        "192.0.2.1:19021",
        "0.0.0.0:19021",
        "[::]:19021",
        "127.0.0.1:0",
        "[::1]:0",
    ] {
        let error = NetworkTarget::RttBridge(addr.parse().unwrap())
            .open()
            .err()
            .expect("invalid RTT address was accepted");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{addr}: {error}");
    }
}

#[test]
fn independent_bridge_ports_keep_sources_separate() {
    let make_peer = |sample| {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let peer = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            socket.write_all(&[sample]).unwrap();
            let mut reply = [0];
            socket.read_exact(&mut reply).unwrap();
            assert_eq!(reply, [sample + 10]);
        });
        (addr, peer)
    };
    let mut app = AppService::new();
    let events = app.subscribe(EventFilter::all().event_kind(AppEventKind::Transport));
    let fixtures = [1, 2].map(|sample| {
        let (addr, peer) = make_peer(sample);
        let key = app
            .attach_network(NetworkTarget::RttBridge(addr).open().unwrap())
            .unwrap();
        (key, sample, peer)
    });
    assert_ne!(fixtures[0].0, fixtures[1].0);
    let app = app.into_background().unwrap();
    let deadline = Instant::now() + Duration::from_secs(7);
    let mut seen = std::collections::HashSet::new();
    while seen.len() < fixtures.len() {
        if let AppEvent::Transport {
            session,
            event: TransportEvent::Data { packet, .. },
            ..
        } = events
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .unwrap()
            && packet.direction == Direction::Rx
        {
            let (_, sample, _) = fixtures.iter().find(|(key, _, _)| *key == session).unwrap();
            assert_eq!(packet.payload.as_ref(), &[*sample]);
            assert!(seen.insert(session));
            app.lock()
                .unwrap()
                .send_request(session, SendRequest::bytes(vec![*sample + 10]))
                .unwrap();
        }
    }
    for (_, _, peer) in fixtures {
        peer.join().unwrap();
    }
}

#[test]
fn rtt_bridge_feeds_the_standard_waveform_binding() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut app = AppService::new();
    let ready = NetworkTarget::RttBridge(listener.local_addr().unwrap())
        .open()
        .unwrap();
    let key = app.attach_network(ready).unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    let route = app
        .bind_protocol(
            app.stream_binding(key.session_id).unwrap(),
            "wave-text",
            1,
            None,
        )
        .unwrap();
    peer.write_all(b"a:2,b:").unwrap();
    peer.write_all(b"3\rb:4\r\n").unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while app.protocol_summary(route).unwrap().records < 2 {
        assert!(Instant::now() < deadline);
        app.pump();
        std::thread::sleep(Duration::from_millis(2));
    }
    let snapshot = app.protocol_snapshot(route, 0).unwrap();
    assert_eq!(
        snapshot.records[0].fields,
        [("a".into(), 2.), ("b".into(), 3.)]
    );
    assert_eq!(snapshot.records[1].fields, [("b".into(), 4.)]);
    app.disconnect(key.session_id).unwrap();
}
