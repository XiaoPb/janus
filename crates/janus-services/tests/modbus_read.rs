//! Production service against independent localhost Modbus TCP peers. No physical I/O.
use janus_services::{
    AppService, Control, ModbusMode, ModbusPhase, ModbusReadFunction, ModbusReadRequest,
    ModbusReply, SendRequest, SessionKey,
};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    time::{Duration, Instant},
};

fn peer(app: &mut AppService) -> (SessionKey, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
    let (stream, _) = listener.accept().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let k = app.session_key(id).unwrap();
    app.dispatch_ready();
    (k, stream)
}
fn request() -> ModbusReadRequest {
    ModbusReadRequest {
        unit: 1,
        function: ModbusReadFunction::HoldingRegisters,
        address: 5,
        quantity: 1,
    }
}
fn wait_for(app: &mut AppService, k: SessionKey, phase: ModbusPhase) {
    let until = Instant::now() + Duration::from_secs(3);
    let wake = app.wakeups();
    loop {
        app.dispatch_ready();
        if app.modbus_status(k).is_some_and(|s| s.phase == phase) {
            break;
        }
        assert!(
            Instant::now() < until,
            "wanted {phase:?}, got {:?}",
            app.modbus_status(k)
        );
        let _ = wake.recv_timeout(Duration::from_millis(10));
    }
}
fn take_request(stream: &mut TcpStream) -> u16 {
    let mut wire = [0; 12];
    stream.read_exact(&mut wire).unwrap();
    assert_eq!(&wire[2..], &[0, 0, 0, 6, 1, 3, 0, 5, 0, 1]);
    u16::from_be_bytes([wire[0], wire[1]])
}
fn response(tid: u16, word: u16) -> Vec<u8> {
    let [a, b] = tid.to_be_bytes();
    let [hi, lo] = word.to_be_bytes();
    vec![a, b, 0, 0, 0, 5, 1, 3, 2, hi, lo]
}

#[test]
fn real_tcp_read_claim_matches_exact_tid_and_blocks_only_that_session() {
    let mut app = AppService::new();
    let (key, mut server) = peer(&mut app);
    let (other, mut other_peer) = peer(&mut app);
    let target = app
        .modbus_targets()
        .into_iter()
        .find(|t| t.key == key)
        .unwrap();
    assert_eq!(target.mode, ModbusMode::Tcp);
    assert!(!target.raw && !target.claimed);
    assert!(app.modbus_read(key, request(), 1000).is_err());
    app.modbus_use_raw(key).unwrap();
    assert!(app.modbus_targets().iter().any(|t| t.key == key && t.raw));
    let invalid = ModbusReadRequest {
        address: u16::MAX,
        quantity: 2,
        ..request()
    };
    assert!(app.modbus_read(key, invalid, 1000).is_err());
    let id = app.modbus_read(key, request(), 1000).unwrap();
    let tid = take_request(&mut server);
    wait_for(&mut app, key, ModbusPhase::Transmitted);
    assert_ne!(tid, 0);
    assert_eq!(app.modbus_status(key).unwrap().request_id, Some(id));
    assert!(app.send(key.session_id, b"raw").is_err());
    assert!(
        app.send_request(key, SendRequest::bytes(b"raw".as_slice()))
            .is_err()
    );
    assert!(app.execute(key, Control::ReadSerialLines).is_err());
    assert!(app.execute_manual(key, Control::ReadSerialLines).is_err());
    assert!(
        app.automation_send_once(key, SendRequest::bytes(b"agent".as_slice()), Instant::now())
            .is_err()
    );
    assert!(app.modbus_release(key).is_err());
    assert!(app.modbus_read(key, request(), 1000).is_err());
    let binding = app.stream_binding(key.session_id).unwrap();
    assert!(app.bind_protocol(binding, "plain-text", 1, None).is_err());
    app.send(other.session_id, b"other").unwrap();
    let mut other_bytes = [0; 5];
    other_peer.read_exact(&mut other_bytes).unwrap();
    assert_eq!(&other_bytes, b"other");
    let reply = response(tid, 0xbeef);
    server.write_all(&reply[..5]).unwrap();
    server.write_all(&reply[5..]).unwrap();
    wait_for(&mut app, key, ModbusPhase::Matched);
    assert_eq!(
        app.modbus_status(key).unwrap().reply,
        Some(ModbusReply::Registers(vec![0xbeef]))
    );
    assert!(
        app.send_request(key, SendRequest::bytes(b"claimed-after-reply".as_slice()))
            .is_err()
    );
    // A healthy next read uses the next TID; exception is a reply, not raw TX success.
    app.modbus_read(key, request(), 1000).unwrap();
    let tid2 = take_request(&mut server);
    assert_ne!(tid, tid2);
    wait_for(&mut app, key, ModbusPhase::Transmitted);
    // A valid prior TID may be discarded, but a future TID must not.
    server.write_all(&response(tid, 0x1111)).unwrap();
    let [a, b] = tid2.to_be_bytes();
    server.write_all(&[a, b, 0, 0, 0, 3, 1, 0x83, 2]).unwrap();
    wait_for(&mut app, key, ModbusPhase::Exception);
    assert_eq!(
        app.modbus_status(key).unwrap().reply,
        Some(ModbusReply::Exception(2))
    );
    app.modbus_release(key).unwrap();
    assert!(
        !app.modbus_targets()
            .iter()
            .find(|t| t.key == key)
            .unwrap()
            .claimed
    );
    assert!(
        app.modbus_read(key, request(), 1000).is_err(),
        "fresh session needed after releasing a used claim"
    );
    app.send(key.session_id, b"raw").unwrap();
    let mut raw = [0; 3];
    server.read_exact(&mut raw).unwrap();
    assert_eq!(&raw, b"raw");
}

#[test]
fn timeout_stale_epoch_and_previous_unconfirmed_raw_write_fail_closed() {
    let mut app = AppService::new();
    let (key, mut server) = peer(&mut app);
    app.modbus_use_raw(key).unwrap();
    app.modbus_read(key, request(), 100).unwrap();
    let tid = take_request(&mut server);
    wait_for(&mut app, key, ModbusPhase::TimedOut);
    assert!(app.modbus_status(key).unwrap().reconnect_required);
    server.write_all(&response(tid, 0x1234)).unwrap();
    app.dispatch_ready();
    assert!(app.modbus_status(key).unwrap().reply.is_none());
    assert!(app.modbus_release(key).is_err());
    assert!(app.modbus_read(key, request(), 1000).is_err());
    assert!(app.send(key.session_id, b"blocked").is_err());
    let stale = SessionKey {
        epoch: key.epoch + 1,
        ..key
    };
    assert!(app.modbus_use_raw(stale).is_err());
    assert!(app.modbus_read(stale, request(), 1000).is_err());
    app.request_disconnect(key).unwrap();
    assert!(app.modbus_read(key, request(), 1000).is_err());
    let (new, mut server) = peer(&mut app);
    app.modbus_use_raw(new).unwrap();
    // Even an already admitted raw write, before its corresponding TX event is
    // dispatched, is not eligible to become a pristine Modbus session.
    app.send_request(new, SendRequest::bytes(b"x".as_slice()))
        .unwrap();
    assert!(app.modbus_read(new, request(), 1000).is_err());
    let mut raw = [0; 1];
    server.read_exact(&mut raw).unwrap();
    assert_eq!(&raw, b"x");
    assert!(app.modbus_read(new, request(), 1000).is_err());
}

#[test]
fn non_tcp_listener_peers_and_udp_are_not_modbus_targets() {
    let mut app = AppService::new();
    let listener = app
        .start_tcp_listener("127.0.0.1:0".parse().unwrap())
        .unwrap();
    let _client = TcpStream::connect(listener.endpoint).unwrap();
    let until = Instant::now() + Duration::from_secs(3);
    let accepted = loop {
        let a = app.poll_tcp_listener(listener.id).unwrap();
        if let Some(peer) = a.first() {
            break peer.session;
        }
        assert!(Instant::now() < until);
        std::thread::yield_now();
    };
    let udp = app
        .attach_network(
            janus_services::NetworkTarget::Udp(janus_services::UdpConfig {
                bind: "127.0.0.1:0".parse().unwrap(),
                peer: None,
                receive_from_peer_only: false,
            })
            .open()
            .unwrap(),
        )
        .unwrap();
    for key in [accepted, udp] {
        assert!(app.modbus_targets().iter().all(|t| t.key != key));
        assert!(app.modbus_use_raw(key).is_err());
        assert!(app.modbus_read(key, request(), 1000).is_err());
    }
}

// Explicit opt-in Windows acceptance only, after confirming these names are
// the previously authorized virtual null-modem pair. Never run in ordinary CI.
#[cfg(windows)]
#[test]
#[ignore = "requires confirmed, idle virtual COM9/COM10 pair only"]
fn rtu_virtual_com9_com10_read_and_release() {
    let mut app = AppService::new();
    let events = app.subscribe(janus_services::EventFilter::all());
    let p = janus_services::ConnectParams {
        port_name: "COM9".into(),
        baud_rate: 9600,
        stop_bits: 2,
        ..Default::default()
    };
    let a = app
        .connect(p.clone())
        .expect("virtual COM9 unavailable; do not substitute another port");
    let b = app
        .connect(janus_services::ConnectParams {
            port_name: "COM10".into(),
            ..p
        })
        .expect("virtual COM10 unavailable; do not substitute another port");
    let ka = app.session_key(a).unwrap();
    let kb = app.session_key(b).unwrap();
    app.modbus_use_raw(ka).unwrap();
    app.modbus_use_raw(kb).unwrap();
    std::thread::sleep(Duration::from_millis(10));
    app.modbus_read(ka, request(), 1000).unwrap();
    wait_for(&mut app, ka, ModbusPhase::Transmitted);
    // Verify exact bytes on the independent receiving side, including CRC.
    let mut wire = Vec::new();
    let until = Instant::now() + Duration::from_secs(3);
    while wire.len() < 8 {
        app.dispatch_ready();
        while let Ok(e) = events.try_recv() {
            if let janus_services::AppEvent::Transport {
                session,
                event: janus_services::TransportEvent::Data { packet, .. },
                ..
            } = e
                && session == kb
                && packet.direction == janus_services::Direction::Rx
            {
                wire.extend_from_slice(&packet.payload);
            }
        }
        assert!(Instant::now() < until);
        std::thread::yield_now();
    }
    assert_eq!(wire, [1, 3, 0, 5, 0, 1, 0x94, 0x0b]);
    // Virtual peer explicitly emits one synthetic read response (never writes
    // any physical register). Only its own local raw send is used.
    app.send_request(kb, SendRequest::bytes([1, 3, 2, 0x12, 0x34, 0xb5, 0x33]))
        .unwrap();
    wait_for(&mut app, ka, ModbusPhase::Matched);
    assert_eq!(
        app.modbus_status(ka).unwrap().reply,
        Some(ModbusReply::Registers(vec![0x1234]))
    );
    app.modbus_release(ka).unwrap();
    app.disconnect(a).unwrap();
    app.disconnect(b).unwrap();
    assert!(app.session_key(a).is_none() && app.session_key(b).is_none());
}

#[test]
fn future_or_zero_tid_requires_reconnect_without_matched_reply() {
    for bad_tid in [0, 2] {
        let mut app = AppService::new();
        let (key, mut server) = peer(&mut app);
        app.modbus_use_raw(key).unwrap();
        app.modbus_read(key, request(), 1000).unwrap();
        let tid = take_request(&mut server);
        assert_eq!(tid, 1);
        wait_for(&mut app, key, ModbusPhase::Transmitted);
        let mut bad = response(bad_tid, 0x9999);
        bad.extend(response(tid, 0x1234));
        server.write_all(&bad).unwrap();
        wait_for(&mut app, key, ModbusPhase::Failed);
        let status = app.modbus_status(key).unwrap();
        assert!(status.reconnect_required && status.reply.is_none());
        assert_eq!(
            status.error.as_deref(),
            Some("Unexpected Modbus transaction identifier")
        );
        assert!(app.modbus_release(key).is_err());
        assert!(app.modbus_read(key, request(), 1000).is_err());
        assert!(app.send(key.session_id, b"blocked").is_err());
    }
}
