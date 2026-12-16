use janus_core::ConnectParams;
use janus_transports::rfc2217::Rfc2217Client;
use janus_transports::session::{Control, Event, SendRequest, Session, Transport as _};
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
    let mut seen = Vec::new();
    for i in 0..4 {
        let command = next_setting(socket);
        assert!(!seen.contains(&command[0]));
        match command[0] {
            1 => assert_eq!(&command[1..], &baud.to_be_bytes()),
            2 => assert_eq!(&command[1..], &[width]),
            3 | 4 => assert_eq!(&command[1..], &[1]),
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
