//! Actual localhost write preview/confirmation regression. No real device writes.
use janus_services::{
    AppService, ModbusPhase, ModbusReadFunction, ModbusReadRequest, ModbusReply, ModbusWriteAck,
    ModbusWriteRequest, ModbusWriteValues, SessionKey,
};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    time::{Duration, Instant},
};

fn peer(app: &mut AppService) -> (SessionKey, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let device = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
    let (socket, _) = listener.accept().unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let key = app.session_key(device).unwrap();
    app.dispatch_ready();
    app.modbus_use_raw(key).unwrap();
    (key, socket)
}
fn write_request(value: u16) -> ModbusWriteRequest {
    ModbusWriteRequest {
        unit: 1,
        address: 5,
        values: ModbusWriteValues::SingleRegister(value),
    }
}
fn nothing(socket: &mut TcpStream) {
    socket.set_nonblocking(true).unwrap();
    let mut byte = [0];
    assert_eq!(
        socket.read(&mut byte).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    socket.set_nonblocking(false).unwrap();
}
fn until(app: &mut AppService, key: SessionKey, phase: ModbusPhase) {
    let end = Instant::now() + Duration::from_secs(3);
    let wake = app.wakeups();
    loop {
        app.dispatch_ready();
        if app.modbus_status(key).is_some_and(|s| s.phase == phase) {
            return;
        }
        assert!(
            Instant::now() < end,
            "wanted {phase:?}: {:?}",
            app.modbus_status(key)
        );
        let _ = wake.recv_timeout(Duration::from_millis(10));
    }
}
#[test]
fn preview_no_wire_replacement_exact_confirm_only_once_and_ack() {
    let mut app = AppService::new();
    let (key, mut socket) = peer(&mut app);
    let initial = app
        .modbus_prepare_write(key, write_request(0x1111), 1000)
        .unwrap();
    assert_eq!(initial.key, key);
    assert_eq!(initial.request, write_request(0x1111));
    assert!(app.modbus_status(key).is_none());
    nothing(&mut socket);
    let latest = app
        .modbus_prepare_write(key, write_request(0x1234), 1000)
        .unwrap();
    assert_ne!(initial.id, latest.id);
    assert!(app.modbus_confirm_write(key, initial.id).is_err());
    assert_eq!(app.modbus_pending_write().unwrap().id, latest.id);
    nothing(&mut socket);
    let request_id = app.modbus_confirm_write(key, latest.id).unwrap();
    assert!(app.modbus_pending_write().is_none());
    assert!(app.modbus_confirm_write(key, latest.id).is_err());
    assert!(app.send(key.session_id, b"competing").is_err());
    let mut sent = [0; 12];
    socket.read_exact(&mut sent).unwrap();
    assert_eq!(sent, [0, 1, 0, 0, 0, 6, 1, 6, 0, 5, 0x12, 0x34]);
    until(&mut app, key, ModbusPhase::Transmitted);
    socket.write_all(&sent).unwrap();
    until(&mut app, key, ModbusPhase::Matched);
    let status = app.modbus_status(key).unwrap();
    assert_eq!(status.request_id, Some(request_id));
    assert_eq!(
        status.reply,
        Some(ModbusReply::WriteAck(ModbusWriteAck {
            function: 6,
            address: 5,
            echo: 0x1234
        }))
    );
    nothing(&mut socket);
    app.modbus_release(key).unwrap();
}
#[test]
fn target_change_cancel_or_intervening_raw_or_read_cannot_submit_old_ticket() {
    let mut app = AppService::new();
    let (a, mut a_peer) = peer(&mut app);
    let (b, mut b_peer) = peer(&mut app);
    let old = app.modbus_prepare_write(a, write_request(1), 1000).unwrap();
    assert!(app.modbus_confirm_write(b, old.id).is_err());
    assert!(app.modbus_confirm_write(a, old.id).is_err());
    nothing(&mut a_peer);
    nothing(&mut b_peer);
    let cancel = app.modbus_prepare_write(a, write_request(1), 1000).unwrap();
    assert!(app.modbus_cancel_write(cancel.id));
    assert!(!app.modbus_cancel_write(cancel.id));
    assert!(app.modbus_confirm_write(a, cancel.id).is_err());
    let old = app.modbus_prepare_write(a, write_request(1), 1000).unwrap();
    app.modbus_read(
        a,
        ModbusReadRequest {
            unit: 1,
            function: ModbusReadFunction::HoldingRegisters,
            address: 5,
            quantity: 1,
        },
        1000,
    )
    .unwrap();
    let mut read = [0; 12];
    a_peer.read_exact(&mut read).unwrap();
    assert_eq!(read[7], 3);
    until(&mut app, a, ModbusPhase::Transmitted);
    a_peer
        .write_all(&[0, 1, 0, 0, 0, 5, 1, 3, 2, 0, 7])
        .unwrap();
    until(&mut app, a, ModbusPhase::Matched);
    assert!(app.modbus_confirm_write(a, old.id).is_err());
    nothing(&mut a_peer);
    let raw = app
        .modbus_prepare_write(b, write_request(0x1234), 1000)
        .unwrap();
    app.send(b.session_id, b"raw").unwrap();
    assert!(
        app.modbus_pending_write().is_none(),
        "admitted raw send invalidates immediately"
    );
    let mut bytes = [0; 3];
    b_peer.read_exact(&mut bytes).unwrap();
    assert_eq!(&bytes, b"raw");
    assert!(app.modbus_confirm_write(b, raw.id).is_err());
    nothing(&mut b_peer);
}
#[test]
fn wrong_write_echo_blocks_release_and_future_raw_without_retry() {
    let mut app = AppService::new();
    let (key, mut socket) = peer(&mut app);
    let preview = app
        .modbus_prepare_write(key, write_request(0x9001), 1000)
        .unwrap();
    app.modbus_confirm_write(key, preview.id).unwrap();
    let mut sent = [0; 12];
    socket.read_exact(&mut sent).unwrap();
    until(&mut app, key, ModbusPhase::Transmitted);
    sent[11] ^= 1;
    socket.write_all(&sent).unwrap();
    until(&mut app, key, ModbusPhase::Failed);
    let status = app.modbus_status(key).unwrap();
    assert!(status.reconnect_required && status.reply.is_none());
    assert!(app.modbus_release(key).is_err());
    assert!(
        app.modbus_prepare_write(key, write_request(0x9001), 1000)
            .is_err()
    );
    assert!(app.send(key.session_id, b"raw").is_err());
    nothing(&mut socket);
}

// Explicit opt-in only. Confirmed virtual drivers, never physical or production devices.
#[cfg(windows)]
#[test]
#[ignore = "requires confirmed idle virtual COM9/COM10 and explicit JANUS_MODBUS_VIRTUAL_WRITE_PAIR=COM9:COM10"]
fn rtu_virtual_write_echo_and_control_mutation_expiry() {
    assert_eq!(
        std::env::var("JANUS_MODBUS_VIRTUAL_WRITE_PAIR").as_deref(),
        Ok("COM9:COM10")
    );
    use janus_services::{
        AppEvent, Control, Direction, EventFilter, SendRequest, SerialLineControl, TransportEvent,
    };
    let mut app = AppService::new();
    let events = app.subscribe(EventFilter::all());
    let p = janus_services::ConnectParams {
        port_name: "COM9".into(),
        baud_rate: 9600,
        stop_bits: 2,
        ..Default::default()
    };
    let a = app
        .connect(p.clone())
        .expect("virtual COM9 unavailable; do not substitute");
    let b = app
        .connect(janus_services::ConnectParams {
            port_name: "COM10".into(),
            ..p
        })
        .expect("virtual COM10 unavailable; do not substitute");
    let ka = app.session_key(a).unwrap();
    let kb = app.session_key(b).unwrap();
    app.modbus_use_raw(ka).unwrap();
    app.modbus_use_raw(kb).unwrap();
    let settle_control = |app: &mut AppService, key: SessionKey, id: u64| {
        let end = Instant::now() + Duration::from_secs(3);
        loop {
            app.dispatch_ready();
            while let Ok(e) = events.try_recv() {
                if let AppEvent::Transport {
                    session,
                    event: TransportEvent::CommandCompleted { request_id, result },
                    ..
                } = e
                    && session == key
                    && request_id == id
                {
                    assert!(result.is_ok(), "virtual line driver: {result:?}");
                    return;
                }
            }
            assert!(Instant::now() < end, "control completion missing");
            std::thread::yield_now();
        }
    };
    let preview = app
        .modbus_prepare_write(ka, write_request(0x1234), 1000)
        .unwrap();
    let query = app.execute(ka, Control::ReadSerialLines).unwrap();
    assert_eq!(app.modbus_pending_write().unwrap().id, preview.id);
    settle_control(&mut app, ka, query);
    let mutation = app
        .execute(ka, Control::SetSerialLine(SerialLineControl::Dtr(true)))
        .unwrap();
    assert!(app.modbus_pending_write().is_none());
    assert!(app.modbus_confirm_write(ka, preview.id).is_err());
    settle_control(&mut app, ka, mutation);
    std::thread::sleep(Duration::from_millis(10));
    let preview = app
        .modbus_prepare_write(ka, write_request(0x1234), 1000)
        .unwrap();
    app.modbus_confirm_write(ka, preview.id).unwrap();
    until(&mut app, ka, ModbusPhase::Transmitted);
    let mut wire = Vec::new();
    let end = Instant::now() + Duration::from_secs(3);
    while wire.len() < 8 {
        app.dispatch_ready();
        while let Ok(e) = events.try_recv() {
            if let AppEvent::Transport {
                session,
                event: TransportEvent::Data { packet, .. },
                ..
            } = e
                && session == kb
                && packet.direction == Direction::Rx
            {
                wire.extend_from_slice(&packet.payload);
            }
        }
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
    assert_eq!(wire, [1, 6, 0, 5, 0x12, 0x34, 0x94, 0xbc]);
    // The authorized virtual counterpart explicitly echoes the request;
    // no physical register is written and this is not physical read-back.
    app.send_request(kb, SendRequest::bytes(wire)).unwrap();
    until(&mut app, ka, ModbusPhase::Matched);
    assert_eq!(
        app.modbus_status(ka).unwrap().reply,
        Some(ModbusReply::WriteAck(ModbusWriteAck {
            function: 6,
            address: 5,
            echo: 0x1234
        }))
    );
    app.modbus_release(ka).unwrap();
    app.disconnect(a).unwrap();
    app.disconnect(b).unwrap();
    assert!(app.session_key(a).is_none() && app.session_key(b).is_none());
}
