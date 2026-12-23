//! Real loopback datagrams through the production service; no external network.
use janus_services::{
    AppEvent, AppEventKind, AppService, Boundary, Direction, EventFilter, NetworkTarget,
    ProtocolConfig, RecordingStatus, Route, SendRequest, SessionKey, TransportEvent, TransportType,
    UdpConfig,
};
use std::{
    net::{SocketAddr, UdpSocket},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

fn open(app: &mut AppService, peer: Option<SocketAddr>, fixed: bool) -> (SessionKey, SocketAddr) {
    let prepared = NetworkTarget::Udp(UdpConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        peer,
        receive_from_peer_only: fixed,
    })
    .open()
    .unwrap();
    let local: SocketAddr = prepared.endpoint.parse().unwrap();
    assert_eq!(prepared.peer_endpoint, peer);
    assert_ne!(local.port(), 0);
    let key = app.attach_network(prepared).unwrap();
    app.dispatch_ready();
    assert_eq!(
        app.stream_binding(key.session_id).unwrap().transport,
        TransportType::Udp
    );
    assert_eq!(
        app.live_session(key).unwrap().capabilities.boundary,
        Boundary::Datagram
    );
    assert!(
        app.live_device_identity(key).is_none(),
        "UDP must not become a legacy agent profile"
    );
    (key, local)
}

fn pump_until(app: &mut AppService, mut predicate: impl FnMut(&AppService) -> bool) {
    let wake = app.wakeups();
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        app.dispatch_ready();
        if predicate(app) {
            break;
        }
        assert!(Instant::now() < until, "fixture timed out");
        let _ = wake.recv_deadline(until);
    }
}

fn wave() -> ProtocolConfig {
    ProtocolConfig {
        id: "wave-text".into(),
        version: 1,
        line: None,
    }
}

#[test]
fn multi_peer_datagrams_do_not_share_decoder_state_or_agent_identity() {
    let preview = janus_services::preview_udp_protocol(wave(), b"1,2").unwrap();
    assert_eq!(preview.records.len(), 1);
    assert_eq!(
        preview.records[0]
            .fields
            .iter()
            .map(|(_, v)| *v)
            .collect::<Vec<_>>(),
        vec![1., 2.]
    );
    assert!(
        janus_services::preview_udp_protocol(
            ProtocolConfig {
                id: "gh-rpc".into(),
                version: 1,
                line: None
            },
            b"123"
        )
        .is_err()
    );

    let mut app = AppService::new();
    let a = UdpSocket::bind("127.0.0.1:0").unwrap();
    let b = UdpSocket::bind("127.0.0.1:0").unwrap();
    let (key, local) = open(&mut app, None, false);
    let initial = app.stream_binding(key.session_id).unwrap();
    assert!(app.bind_protocol(initial, "gh-rpc", 1, None).is_err());
    assert_eq!(app.stream_binding(key.session_id).unwrap(), initial);
    let binding = app.bind_protocol_config(initial, wave()).unwrap();
    assert!(
        app.send_request(key, SendRequest::bytes(b"not allowed".to_vec()))
            .is_err()
    );
    let seen = app.subscribe(EventFilter::all().event_kind(AppEventKind::Transport));
    // Send without newline; each packet is its own final boundary, even if the
    // next packet comes from another peer. Record each sender separately.
    a.send_to(b"1,2", local).unwrap();
    pump_until(&mut app, |s| {
        s.protocol_summary(binding).unwrap().records == 1
    });
    b.send_to(b"3,4", local).unwrap();
    pump_until(&mut app, |s| {
        s.protocol_summary(binding).unwrap().records == 2
    });
    a.send_to(b"", local).unwrap();
    let wake = app.wakeups();
    let until = Instant::now() + Duration::from_secs(3);
    let mut packets = Vec::new();
    while packets.len() < 3 {
        app.dispatch_ready();
        packets.extend(seen.try_iter().filter_map(|e| match e {
            AppEvent::Transport {
                session,
                event: TransportEvent::Data { packet, .. },
                ..
            } if session == key => Some(packet),
            _ => None,
        }));
        assert!(Instant::now() < until);
        if packets.len() < 3 {
            let _ = wake.recv_deadline(until);
        }
    }
    assert_eq!(packets.len(), 3);
    assert_eq!(packets[2].payload.len(), 0);
    assert_eq!(packets[0].route, Route::UdpPeer(a.local_addr().unwrap()));
    assert_eq!(packets[1].route, Route::UdpPeer(b.local_addr().unwrap()));
    assert!(
        packets
            .iter()
            .all(|p| p.boundary == Boundary::Datagram && p.direction == Direction::Rx)
    );
    let summary = app.protocol_snapshot(binding, 0).unwrap();
    assert_eq!(summary.records.len(), 2);
    assert_ne!(summary.records[0].route, summary.records[1].route);
    let first = &summary.records[0].fields;
    let second = &summary.records[1].fields;
    assert_eq!(
        first.iter().map(|(_, v)| *v).collect::<Vec<_>>(),
        vec![1., 2.]
    );
    assert_eq!(
        second.iter().map(|(_, v)| *v).collect::<Vec<_>>(),
        vec![3., 4.]
    );
    assert!(
        first
            .iter()
            .all(|(k, _)| !second.iter().any(|(j, _)| j == k)),
        "multi-source plots must not merge fields"
    );
    app.request_disconnect(key).unwrap();
    pump_until(&mut app, |s| s.live_session(key).is_none());
}

#[test]
fn fixed_udp_tx_ignores_new_sender_and_captures_empty_datagram_once() {
    let mut app = AppService::new();
    let a = UdpSocket::bind("127.0.0.1:0").unwrap();
    let b = UdpSocket::bind("127.0.0.1:0").unwrap();
    a.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let (key, local) = open(&mut app, Some(a.local_addr().unwrap()), false);
    let root = std::env::temp_dir().join(format!(
        "janus-udp-capture-{}-{}",
        std::process::id(),
        key.session_id
    ));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("packets.jcap");
    struct Fixture(std::path::PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(self.0.join("packets.jcap"));
            let _ = std::fs::remove_file(self.0.join("packets.jcap.partial"));
            let _ = std::fs::remove_dir(&self.0);
        }
    }
    let _fixture = Fixture(root);
    assert!(
        app.start_recording(key.session_id, &path, true, true)
            .is_err(),
        "legacy stream recording cannot preserve datagrams"
    );
    app.start_capture_v2(key.session_id, &path).unwrap();
    let seen = app.subscribe(EventFilter::all().event_kind(AppEventKind::Transport));
    b.send_to(b"\x00\xff", local).unwrap();
    let wake = app.wakeups();
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        app.dispatch_ready();
        if seen.try_iter().any(|e| matches!(e,AppEvent::Transport{session,event:TransportEvent::Data{packet,..},..} if session==key && packet.payload.as_ref()==b"\x00\xff")){break;}
        assert!(Instant::now() < until);
        let _ = wake.recv_deadline(until);
    }
    assert!(
        app.send_request(
            key,
            SendRequest {
                route: Route::UdpPeer(b.local_addr().unwrap()),
                ..SendRequest::bytes(vec![1])
            }
        )
        .is_err()
    );
    app.send_request(key, SendRequest::bytes(Vec::new()))
        .unwrap();
    let mut buf = [0u8; 1];
    assert_eq!(a.recv_from(&mut buf).unwrap(), (0, local));
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        app.dispatch_ready();
        if seen.try_iter().any(|e| matches!(e,AppEvent::Transport{session,event:TransportEvent::Data{packet,..},..} if session==key && packet.direction==Direction::Tx && packet.payload.is_empty())){break;}
        assert!(Instant::now() < until);
        let _ = wake.recv_deadline(until);
    }
    app.stop_recording(key.session_id).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        match app.recording_status(key.session_id).unwrap() {
            RecordingStatus::Finished => break,
            RecordingStatus::Failed(e) => panic!("{e}"),
            _ => {}
        }
        assert!(Instant::now() < until);
        std::thread::yield_now();
    }
    let mut reader =
        janus_services::capture_v2::Reader::open(&path, &AtomicBool::new(false)).unwrap();
    assert_eq!(reader.header().transport, TransportType::Udp);
    let rx = reader.next_record().unwrap().unwrap();
    let tx = reader.next_record().unwrap().unwrap();
    assert_eq!(rx.route, Route::UdpPeer(b.local_addr().unwrap()));
    assert_eq!(rx.bytes.as_ref(), b"\x00\xff");
    assert_eq!(tx.route, Route::UdpPeer(a.local_addr().unwrap()));
    assert!(tx.bytes.is_empty());
    assert_eq!(
        (rx.boundary, tx.boundary),
        (Boundary::Datagram, Boundary::Datagram)
    );
    assert!(reader.next_record().unwrap().is_none());
    app.request_disconnect(key).unwrap();
    pump_until(&mut app, |s| s.live_session(key).is_none());
}
