use janus_core::{ConnectParams, SerialFlowControl};
use janus_transports::rfc2217::Rfc2217Client;
use janus_transports::session::{Control, Event, SendRequest, Session, Transport as _};
use janus_transports::{SerialLineControl, SerialLineStatus, Transport};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, TcpListener, TcpStream},
    thread,
    time::Duration,
};

const DEADLINE: Duration = Duration::from_secs(5);
const IAC: u8 = 255;
const SB: u8 = 250;
const SE: u8 = 240;
const COM: u8 = 44;

fn byte(socket: &mut TcpStream) -> u8 {
    let mut b = [0];
    socket.read_exact(&mut b).unwrap();
    b[0]
}

fn next_setting(socket: &mut TcpStream) -> Vec<u8> {
    loop {
        assert_eq!(byte(socket), IAC);
        match byte(socket) {
            SB => {
                assert_eq!(byte(socket), COM);
                let mut body = Vec::new();
                loop {
                    let b = byte(socket);
                    if b == IAC {
                        match byte(socket) {
                            SE => break,
                            IAC => body.push(IAC),
                            other => panic!("bad subnegotiation escape 0x{other:02x}"),
                        }
                    } else {
                        body.push(b);
                    }
                }
                return body;
            }
            verb @ 251..=254 => {
                let option = byte(socket);
                let reply = match verb {
                    251 if matches!(option, 0 | 3 | COM) => 253,
                    253 if matches!(option, 0 | 3 | COM) => 251,
                    251 => 254,
                    253 => 252,
                    _ => continue,
                };
                socket.write_all(&[IAC, reply, option]).unwrap();
            }
            other => panic!("unexpected Telnet control 0x{other:02x}"),
        }
    }
}

fn ack(socket: &mut TcpStream, command: &[u8], mismatched: bool) {
    let mut answer = vec![IAC, SB, COM, command[0] + 100];
    for &value in &command[1..] {
        let value = if mismatched { value ^ 1 } else { value };
        answer.push(value);
        if value == IAC {
            answer.push(IAC);
        }
    }
    answer.extend_from_slice(&[IAC, SE]);
    // Exercise streaming assembly without assuming TCP packet boundaries.
    for b in answer {
        socket.write_all(&[b]).unwrap();
    }
}

fn verify_tuple(socket: &mut TcpStream, baud: u32, width: u8, early: bool) {
    verify_flow_tuple(socket, baud, width, early, 1)
}

fn verify_flow_tuple(socket: &mut TcpStream, baud: u32, width: u8, early: bool, flow: u8) {
    let mut seen = Vec::new();
    for i in 0..5 {
        let command = next_setting(socket);
        assert!(!seen.contains(&command[0]));
        match command[0] {
            1 => assert_eq!(&command[1..], &baud.to_be_bytes()),
            2 => assert_eq!(&command[1..], &[width]),
            3 | 4 => assert_eq!(&command[1..], &[1]),
            5 => assert_eq!(&command[1..], &[flow]),
            other => panic!("unexpected control {other}"),
        }
        seen.push(command[0]);
        // A late duplicate of a completed command is not this command's ACK.
        if i == 1 {
            let mut previous = vec![1];
            previous.extend_from_slice(&baud.to_be_bytes());
            ack(socket, &previous, false);
        }
        if early && i == 3 {
            socket.write_all(&[b'e', IAC, IAC]).unwrap();
        }
        ack(socket, &command, false);
    }
}

#[test]
fn client_negotiates_full_tuple_and_escapes_data_bidirectionally() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let peer = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(DEADLINE)).unwrap();
        verify_tuple(&mut socket, 115_200, 8, true);
        assert_eq!(
            [byte(&mut socket), byte(&mut socket), byte(&mut socket)],
            [b'a', IAC, IAC]
        );
        socket.write_all(&[b'b', IAC, IAC]).unwrap();
        verify_tuple(&mut socket, 9_600, 7, false);
    });
    let unavailable = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let earlier_address = unavailable.local_addr().unwrap();
    drop(unavailable);
    let (mut session, connected) =
        Rfc2217Client::with_addresses([earlier_address, address], ConnectParams::default())
            .unwrap()
            .into_session_with_peer();
    assert!(connected.get().is_none());
    let events = session.take_events().unwrap();
    session.open().unwrap();
    assert_eq!(events.recv_timeout(DEADLINE).unwrap(), Event::Opening);
    assert_eq!(events.recv_timeout(DEADLINE).unwrap(), Event::Opened);
    session.send(SendRequest::bytes(vec![b'a', IAC])).unwrap();
    assert_eq!(connected.get().copied(), Some(address));
    let mut rx = Vec::new();
    while rx.len() < 4 {
        if let Event::Data {
            packet,
            request_id: None,
        } = events.recv_timeout(DEADLINE).unwrap()
        {
            rx.extend_from_slice(&packet.payload);
        }
    }
    assert_eq!(rx, [b'e', IAC, b'b', IAC]);
    let request = session
        .execute(Control::ConfigureSerial(ConnectParams {
            baud_rate: 9_600,
            data_bits: 7,
            ..ConnectParams::default()
        }))
        .unwrap();
    assert_eq!(
        events.recv_timeout(DEADLINE).unwrap(),
        Event::CommandCompleted {
            request_id: request,
            result: Ok(())
        }
    );
    peer.join().unwrap();
}

#[test]
fn mismatched_remote_configuration_never_opens_or_falls_back_to_raw() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let peer = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(DEADLINE)).unwrap();
        let command = next_setting(&mut socket);
        socket.write_all(b"not-serial").unwrap();
        ack(&mut socket, &command, true);
    });
    let mut session = Session::from(Rfc2217Client::new(address, ConnectParams::default()).unwrap());
    let events = session.take_events().unwrap();
    session.open().unwrap();
    assert_eq!(events.recv_timeout(DEADLINE).unwrap(), Event::Opening);
    loop {
        match events.recv_timeout(DEADLINE).unwrap() {
            Event::Opened | Event::Data { .. } => panic!("failed negotiation exposed a stream"),
            Event::Closed { .. } => break,
            _ => {}
        }
    }
    peer.join().unwrap();
}

#[test]
fn refuses_raw_peer_without_exposing_early_data() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let peer = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(DEADLINE)).unwrap();
        // Reply to COM-PORT WILL with DONT after sending payload that must not escape.
        socket.write_all(&[b'x', IAC, 254, COM]).unwrap();
        let mut buf = [0; 64];
        while let Ok(n) = socket.read(&mut buf) {
            if n == 0 {
                break;
            }
        }
    });
    let untouched = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    untouched.set_nonblocking(true).unwrap();
    let (mut session, connected) = Rfc2217Client::with_addresses(
        [address, untouched.local_addr().unwrap()],
        ConnectParams::default(),
    )
    .unwrap()
    .into_session_with_peer();
    let events = session.take_events().unwrap();
    session.open().unwrap();
    assert_eq!(events.recv_timeout(DEADLINE).unwrap(), Event::Opening);
    loop {
        match events.recv_timeout(DEADLINE).unwrap() {
            Event::Opened | Event::Data { .. } => panic!("raw peer exposed a stream"),
            Event::Closed { .. } => break,
            _ => {}
        }
    }
    assert!(connected.get().is_none());
    assert!(matches!(untouched.accept(), Err(err) if err.kind() == std::io::ErrorKind::WouldBlock));
    peer.join().unwrap();
}

#[test]
fn pending_reconfigure_fails_when_peer_disconnects_without_ack() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let peer = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(DEADLINE)).unwrap();
        verify_tuple(&mut socket, 115_200, 8, false);
        assert_eq!(next_setting(&mut socket)[0], 1);
        socket.shutdown(std::net::Shutdown::Both).unwrap();
    });
    let mut session = Session::from(Rfc2217Client::new(address, ConnectParams::default()).unwrap());
    let events = session.take_events().unwrap();
    session.open().unwrap();
    assert_eq!(events.recv_timeout(DEADLINE).unwrap(), Event::Opening);
    assert_eq!(events.recv_timeout(DEADLINE).unwrap(), Event::Opened);
    let request = session
        .execute(Control::ConfigureSerial(ConnectParams {
            baud_rate: 9600,
            ..ConnectParams::default()
        }))
        .unwrap();
    let event = events.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(
        matches!(event, Event::CommandCompleted { request_id, result: Err(_) } if request_id == request)
    );
    peer.join().unwrap();
}

#[test]
fn full_flow_and_manual_controls_verify_actual_ack_and_poll_zero() {
    for (flow_control, value) in [
        (SerialFlowControl::None, 1),
        (SerialFlowControl::XonXoff, 2),
        (SerialFlowControl::RtsCts, 3),
    ] {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let peer = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(DEADLINE)).unwrap();
            verify_flow_tuple(&mut socket, 115_200, 8, false, value);
            // No automatic DTR/RTS on open. An unsolicited wrong family
            // reply cannot satisfy the pending DTR command.
            assert_eq!(next_setting(&mut socket), [5, 8]);
            ack(&mut socket, &[5, 11], false);
            ack(&mut socket, &[5, 8], false);
            if value != 3 {
                assert_eq!(next_setting(&mut socket), [5, 11]);
                ack(&mut socket, &[5, 11], false);
            }
            assert_eq!(next_setting(&mut socket), [7]);
            ack(&mut socket, &[7, 0], false);
            assert_eq!(next_setting(&mut socket), [5, 5]);
            ack(&mut socket, &[5, 5], false);
            // Closing an asserted Break must attempt to clear it without
            // waiting for an ACK from the peer.
            assert_eq!(next_setting(&mut socket), [5, 6]);
        });
        let mut client = Rfc2217Client::new(
            address,
            ConnectParams {
                flow_control,
                ..Default::default()
            },
        )
        .unwrap();
        client.open().unwrap();
        client
            .set_serial_line(SerialLineControl::Dtr(true))
            .unwrap();
        assert_eq!(
            client.set_serial_line(SerialLineControl::Rts(true)).is_ok(),
            value != 3
        );
        assert_eq!(
            client.serial_line_status().unwrap(),
            SerialLineStatus {
                cts: false,
                dsr: false,
                dcd: false,
                ri: false
            }
        );
        client
            .set_serial_line(SerialLineControl::Break(true))
            .unwrap();
        client.close().unwrap();
        peer.join().unwrap();
    }
}

#[test]
fn fifth_flow_refusal_or_silent_peer_does_not_open() {
    for silent in [false, true] {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let peer = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(DEADLINE)).unwrap();
            for _ in 0..4 {
                let cmd = next_setting(&mut socket);
                ack(&mut socket, &cmd, false);
            }
            assert_eq!(next_setting(&mut socket), [5, 3]);
            // A Break response is the same command code, but the wrong family.
            ack(&mut socket, &[5, 6], false);
            if !silent {
                ack(&mut socket, &[5, 1], false);
            }
            let mut buf = [0u8; 32];
            assert_eq!(socket.read(&mut buf).unwrap(), 0);
        });
        let mut client = Rfc2217Client::new(
            address,
            ConnectParams {
                flow_control: SerialFlowControl::RtsCts,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(client.open().is_err());
        peer.join().unwrap();
    }
}

#[test]
fn partial_telnet_eof_reports_error() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let peer = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(DEADLINE)).unwrap();
        verify_tuple(&mut socket, 115_200, 8, false);
        assert_eq!(byte(&mut socket), b'a');
        socket.write_all(&[IAC, SB, COM, 105]).unwrap();
    });
    let mut session = Session::from(Rfc2217Client::new(address, ConnectParams::default()).unwrap());
    let events = session.take_events().unwrap();
    session.open().unwrap();
    assert_eq!(events.recv_timeout(DEADLINE).unwrap(), Event::Opening);
    assert_eq!(events.recv_timeout(DEADLINE).unwrap(), Event::Opened);
    session.send(SendRequest::bytes(b"a".to_vec())).unwrap();
    let mut failed = false;
    loop {
        match events.recv_timeout(DEADLINE).unwrap() {
            Event::Error(_) => failed = true,
            Event::Closed { .. } => break,
            _ => {}
        }
    }
    assert!(failed, "incomplete Telnet frame must fail");
    peer.join().unwrap();
}

#[test]
fn lost_manual_break_ack_closes_epoch_and_retains_already_queued_data() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let peer = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(DEADLINE)).unwrap();
        verify_tuple(&mut socket, 115_200, 8, false);
        assert_eq!(next_setting(&mut socket), [5, 5]);
        socket.write_all(b"before-timeout").unwrap();
        // No matching ACK. The client closes this epoch but attempts a
        // clear for the possibly applied Break before dropping the socket.
        assert_eq!(next_setting(&mut socket), [5, 6]);
    });
    let mut session = Session::from(Rfc2217Client::new(address, ConnectParams::default()).unwrap());
    let events = session.take_events().unwrap();
    session.open().unwrap();
    assert_eq!(events.recv_timeout(DEADLINE).unwrap(), Event::Opening);
    assert_eq!(events.recv_timeout(DEADLINE).unwrap(), Event::Opened);
    let request = session
        .execute(Control::SetSerialLine(SerialLineControl::Break(true)))
        .unwrap();
    let mut rx = Vec::new();
    let mut failed = false;
    loop {
        match events.recv_timeout(DEADLINE).unwrap() {
            Event::Data {
                packet,
                request_id: None,
            } => rx.extend_from_slice(&packet.payload),
            Event::SerialLineSet { request_id, .. } if request_id == request => {
                panic!("unconfirmed Break reported success")
            }
            Event::CommandCompleted { request_id, result } if request_id == request => {
                assert!(result.is_err());
                failed = true;
            }
            Event::Closed { .. } => break,
            _ => {}
        }
    }
    assert!(failed);
    assert_eq!(rx, b"before-timeout");
    peer.join().unwrap();
}

#[test]
fn optional_modem_poll_timeout_keeps_standard_peer_connected() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let peer = thread::spawn(move || {
        let (mut socket, _) = listener.accept().unwrap();
        socket.set_read_timeout(Some(DEADLINE)).unwrap();
        verify_tuple(&mut socket, 115_200, 8, false);
        assert_eq!(next_setting(&mut socket), [7]);
        // A standard-only peer need not answer this optional pySerial poll.
        assert_eq!(byte(&mut socket), b'x');
        socket.write_all(b"y").unwrap();
        assert_eq!(next_setting(&mut socket), [5, 8]);
        // A genuinely observed unsolicited level can be cached even when
        // this extension is unsupported. It cannot complete a DTR mutation.
        ack(&mut socket, &[7, 0xa0], false);
        ack(&mut socket, &[5, 8], false);
        assert_eq!(byte(&mut socket), b'z');
    });
    let mut client = Rfc2217Client::new(address, ConnectParams::default()).unwrap();
    client.open().unwrap();
    let packets = client.subscribe();
    assert!(matches!(
        client.serial_line_status(),
        Err(janus_transports::TransportError::Unsupported)
    ));
    client.send(b"x").unwrap();
    loop {
        let packet = packets.recv_timeout(DEADLINE).unwrap();
        if packet.direction == janus_core::Direction::Rx {
            assert_eq!(packet.payload, b"y");
            break;
        }
    }
    client
        .set_serial_line(SerialLineControl::Dtr(true))
        .unwrap();
    assert_eq!(
        client.serial_line_status().unwrap(),
        SerialLineStatus {
            cts: false,
            dsr: true,
            dcd: true,
            ri: false,
        }
    );
    client.send(b"z").unwrap();
    peer.join().unwrap();
    client.close().unwrap();
}
