use janus_services::mqtt::*;
use std::{
    io::{self, ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    thread,
    time::Duration,
};

const WAIT: Duration = Duration::from_secs(2);
fn expect(s: &mut TcpStream, want: &[u8]) {
    let mut got = vec![0; want.len()];
    s.read_exact(&mut got).unwrap();
    assert_eq!(got, want);
}
#[test]
fn mqtt_clean_reconnect_and_retained_metadata() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    for (id, timeout) in [
        ("bad!", WAIT),
        ("j1", Duration::ZERO),
        ("j1", Duration::from_secs(3)),
    ] {
        assert!(
            matches!(Session::connect(addr,id,timeout),Err(e) if e.kind()==ErrorKind::InvalidInput)
        );
    }
    let broker = thread::spawn(move || {
        for i in 0..2 {
            let (mut s, _) = listener.accept().unwrap();
            s.set_read_timeout(Some(WAIT)).unwrap();
            s.set_write_timeout(Some(WAIT)).unwrap();
            expect(&mut s, b"\x10\x0e\0\x04MQTT\x04\x02\0\0\0\x02j1");
            s.write_all(&[32, 2, 0, 0]).unwrap();
            if i == 0 {
                expect(&mut s, &[0x82, 6, 0, 1, 0, 1, b'a', 0]);
                s.write_all(&[0x31, 5, 0, 1, b'a', 0, 255, 0x90, 3, 0, 1, 0])
                    .unwrap();
            } else {
                expect(&mut s, &[0x31, 5, 0, 1, b'b', 0, 255]);
                expect(&mut s, &[0xe0, 0]);
            }
        }
    });
    let mut session = Session::connect(addr, "j1", WAIT).unwrap();
    let run = |req| {
        session
            .submit(req)
            .unwrap()
            .recv_timeout(WAIT)
            .unwrap()
            .unwrap()
    };
    assert_eq!(run(Request::Subscribe("a".into())), Reply::Complete);
    let msg = |topic: &str| Publication {
        topic: topic.into(),
        retain: true,
        payload: vec![0, 255],
    };
    assert_eq!(run(Request::Receive), Reply::Received(Some(msg("a"))));
    assert_eq!(run(Request::Reconnect), Reply::Complete);
    assert_eq!(run(Request::Publish(msg("b"))), Reply::Complete);
    session.stop().unwrap();
    session.stop().unwrap();
    assert_eq!(
        session.submit(Request::Receive).unwrap_err().kind(),
        ErrorKind::NotConnected
    );
    broker.join().unwrap();
}

struct Gate(mpsc::Sender<()>, mpsc::Receiver<()>, mpsc::Sender<()>);
impl Provider for Gate {
    fn execute(&mut self, _: Request) -> io::Result<Reply> {
        self.0.send(()).unwrap();
        self.1.recv_timeout(WAIT).unwrap();
        Ok(Reply::Complete)
    }
    fn disconnect(&mut self) -> io::Result<()> {
        self.2.send(()).unwrap();
        Ok(())
    }
}
#[test]
fn mqtt_bounded_and_drop() {
    let (started, ready) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let (done, closed) = mpsc::channel();
    let session = Session::start(Gate(started, wait, done)).unwrap();
    for req in [
        Request::Subscribe("+".into()),
        Request::Publish(Publication {
            topic: "x".into(),
            payload: vec![0; 1024 * 1024],
            retain: false,
        }),
    ] {
        assert_eq!(
            session.submit(req).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
    let first = session.submit(Request::Receive).unwrap();
    ready.recv_timeout(WAIT).unwrap();
    let tickets: Vec<_> = (0..8)
        .map(|_| session.submit(Request::Receive).unwrap())
        .collect();
    assert_eq!(
        session.submit(Request::Reconnect).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    for _ in 0..9 {
        release.send(()).unwrap();
    }
    for ticket in std::iter::once(first).chain(tickets) {
        assert_eq!(ticket.recv_timeout(WAIT).unwrap().unwrap(), Reply::Complete);
    }
    drop(session);
    closed.try_recv().unwrap();
}
