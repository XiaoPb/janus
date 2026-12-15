use janus_transports::{
    TransportError, mqtt,
    session::{Boundary, Control, Event, Route, SendRequest, Transport as _},
};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    thread::{self, JoinHandle},
    time::Duration,
};

const WAIT: Duration = Duration::from_secs(3);
const CONNACK: &[u8] = &[0x20, 2, 0, 0];
const CONNECT: &[u8] = b"\x10\x0e\0\x04MQTT\x04\x02\0\0\0\x02j1";

fn read_exact(stream: &mut TcpStream, expected: &[u8]) {
    let mut got = vec![0; expected.len()];
    stream.read_exact(&mut got).unwrap();
    assert_eq!(got, expected);
}

fn broker(work: impl FnOnce(&mut TcpStream) + Send + 'static) -> (SocketAddr, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let thread = thread::spawn(move || {
        let (mut stream, peer) = listener.accept().unwrap();
        assert!(peer.ip().is_loopback());
        stream.set_read_timeout(Some(WAIT)).unwrap();
        stream.set_write_timeout(Some(WAIT)).unwrap();
        read_exact(&mut stream, CONNECT);
        stream.write_all(CONNACK).unwrap();
        work(&mut stream);
    });
    (addr, thread)
}

fn opened(events: &flume::Receiver<Event>) {
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);
}

#[test]
fn mqtt_session_pushes_while_idle_and_accepts_commands() {
    let (addr, server) = broker(|stream| {
        // The publication arrives without a receive command from the client.
        thread::sleep(Duration::from_millis(80));
        stream.write_all(&[0x31, 4, 0, 1, b'a', 7]).unwrap();
        read_exact(stream, &[0x30, 4, 0, 1, b'a', 8]);
        read_exact(stream, &[0xe0, 0]);
    });
    let mut session = mqtt::session(addr, "j1", WAIT);
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    let event = events.recv_timeout(WAIT).unwrap();
    assert!(matches!(event, Event::Data { packet, request_id: None }
        if packet.direction == janus_core::Direction::Rx
        && packet.route == Route::Topic("a".into())
        && packet.boundary == Boundary::Message
        && packet.payload.as_ref() == [7]
        && packet.retain));
    let id = session.send(SendRequest::topic("a", [8])).unwrap();
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(), Event::Data { packet, request_id: Some(got) }
        if got == id && packet.direction == janus_core::Direction::Tx && packet.payload.as_ref() == [8])
    );
    session.close().unwrap();
    assert!(matches!(events.recv_timeout(WAIT).unwrap(), Event::Closing));
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Closed { .. }
    ));
    server.join().unwrap();
}

#[test]
fn mqtt_session_delivers_publish_before_suback_and_reports_denial() {
    let (addr, server) = broker(|stream| {
        read_exact(stream, &[0x82, 6, 0, 1, 0, 1, b'a', 0]);
        stream
            .write_all(&[0x30, 4, 0, 1, b'a', 1, 0x90, 3, 0, 1, 0])
            .unwrap();
        read_exact(stream, &[0x82, 6, 0, 1, 0, 1, b'b', 0]);
        stream.write_all(&[0x90, 3, 0, 1, 0x80]).unwrap();
        read_exact(stream, &[0xe0, 0]);
    });
    let mut session = mqtt::session(addr, "j1", WAIT);
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    let first = session.execute(Control::Subscribe("a".into())).unwrap();
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(), Event::Data { packet, request_id: None }
        if packet.route == Route::Topic("a".into()) && packet.payload.as_ref() == [1])
    );
    assert_eq!(
        events.recv_timeout(WAIT).unwrap(),
        Event::CommandCompleted {
            request_id: first,
            result: Ok(())
        }
    );
    let denied = session.execute(Control::Subscribe("b".into())).unwrap();
    assert!(
        matches!(events.recv_timeout(WAIT).unwrap(), Event::CommandCompleted { request_id, result: Err(_) } if request_id == denied)
    );
    session.close().unwrap();
    let _ = events.recv_timeout(WAIT).unwrap();
    let _ = events.recv_timeout(WAIT).unwrap();
    server.join().unwrap();
}

#[test]
fn mqtt_session_suback_deadline_is_not_extended_by_incoming_publications() {
    let (addr, server) = broker(|stream| {
        read_exact(stream, &[0x82, 6, 0, 1, 0, 1, b'a', 0]);
        let packet = [0x30, 4, 0, 1, b'a', 1];
        loop {
            if stream.write_all(&packet).is_err() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
    });
    let mut session = mqtt::session(addr, "j1", Duration::from_millis(250));
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    session.execute(Control::Subscribe("a".into())).unwrap();
    let mut saw_timeout = false;
    loop {
        match events.recv_timeout(WAIT).unwrap() {
            Event::Data { .. } => {}
            Event::Error(TransportError::Io(std::io::ErrorKind::TimedOut, _)) => saw_timeout = true,
            Event::Closed { .. } => break,
            _ => {}
        }
    }
    assert!(
        saw_timeout,
        "PUBLISH traffic must not keep a missing SUBACK alive"
    );
    server.join().unwrap();
}

#[test]
fn mqtt_session_partial_frame_timeout_closes_the_session() {
    let (addr, server) = broker(|stream| {
        stream.write_all(&[0x30, 3, 0]).unwrap();
        let mut byte = [0];
        let _ = stream.read(&mut byte);
    });
    let mut session = mqtt::session(addr, "j1", Duration::from_millis(180));
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    let mut timed_out = false;
    loop {
        match events.recv_timeout(WAIT).unwrap() {
            Event::Error(TransportError::Io(std::io::ErrorKind::TimedOut, _)) => timed_out = true,
            Event::Closed { .. } => break,
            _ => {}
        }
    }
    assert!(
        timed_out,
        "an incomplete MQTT frame must fail after its deadline"
    );
    server.join().unwrap();
}

#[test]
fn mqtt_session_can_open_a_fresh_connection_after_close() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, peer) = listener.accept().unwrap();
            assert!(peer.ip().is_loopback());
            stream.set_read_timeout(Some(WAIT)).unwrap();
            stream.set_write_timeout(Some(WAIT)).unwrap();
            read_exact(&mut stream, CONNECT);
            stream.write_all(CONNACK).unwrap();
            read_exact(&mut stream, &[0xe0, 0]);
        }
    });
    let mut session = mqtt::session(addr, "j1", WAIT);
    let events = session.take_events().unwrap();
    for _ in 0..2 {
        session.open().unwrap();
        opened(&events);
        session.close().unwrap();
        assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Closing);
        assert!(matches!(
            events.recv_timeout(WAIT).unwrap(),
            Event::Closed { .. }
        ));
    }
    server.join().unwrap();
}

#[test]
fn explicit_tcp_sends_retained_publish_and_clear() {
    let (addr, server) = broker(|stream| {
        read_exact(stream, &[0x31, 4, 0, 1, b'a', 8]);
        read_exact(stream, &[0x31, 3, 0, 1, b'a']);
        read_exact(stream, &[0xe0, 0]);
    });
    let mut session = mqtt::tcp_session("127.0.0.1", addr.port(), "j1", WAIT);
    let events = session.take_events().unwrap();
    session.open().unwrap();
    opened(&events);
    for bytes in [vec![8], vec![]] {
        let mut req = SendRequest::topic("a", bytes);
        req.retain = true;
        session.send(req).unwrap();
        assert!(
            matches!(events.recv_timeout(WAIT).unwrap(),Event::Data{packet,..} if packet.retain)
        );
    }
    session.close().unwrap();
    server.join().unwrap();
}
