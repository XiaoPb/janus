use janus_transports::{
    TcpTransport,
    session::{Event, SendRequest, Session, Transport as _},
};
use std::{
    io::{Read, Write},
    net::{Ipv4Addr, Shutdown, TcpListener},
    thread,
    time::Duration,
};

const WAIT: Duration = Duration::from_secs(3);

#[test]
fn tcp_session_pushes_bytes_and_closes_after_tail_rx() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let peer = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut outgoing = [0; 3];
        stream.read_exact(&mut outgoing).unwrap();
        assert_eq!(&outgoing, b"tx!");
        stream.write_all(b"tail").unwrap();
        stream.shutdown(Shutdown::Write).unwrap();
    });

    let transport = TcpTransport::new(address).unwrap();
    let mut session = Session::from(transport);
    let events = session.take_events().unwrap();
    session.open().unwrap();
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opening);
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Opened);

    session.send(SendRequest::bytes(b"tx!".to_vec())).unwrap();
    let tx = events.recv_timeout(WAIT).unwrap();
    assert!(
        matches!(tx, Event::Data { packet, request_id: Some(_)} if packet.payload.as_ref() == b"tx!")
    );

    let rx = events.recv_timeout(WAIT).unwrap();
    assert!(
        matches!(rx, Event::Data { packet, request_id: None } if packet.payload.as_ref() == b"tail")
    );
    assert_eq!(events.recv_timeout(WAIT).unwrap(), Event::Closing);
    assert!(matches!(
        events.recv_timeout(WAIT).unwrap(),
        Event::Closed { .. }
    ));
    peer.join().unwrap();
}
