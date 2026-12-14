//! Loopback MQTT 3.1.1. Use [`session`] for push I/O or [`Mqtt311Client`] on a blocking worker.
//! Clean sessions, exact topics, QoS 0, no keepalive, authentication or TLS.
//! No automatic retries. Explicit reconnect drops pending messages and subscriptions.
//! Maximum Remaining Length: 1 MiB; the blocking client buffers up to eight messages before SUBACK.
//! Wire rules: <https://docs.oasis-open.org/mqtt/mqtt/v3.1.1/os/mqtt-v3.1.1-os.html>
//! A successful publish means written to TCP, not acknowledged by the broker.
use std::{
    collections::VecDeque,
    io::{self, Error, ErrorKind, Read, Write},
    net::{SocketAddr, TcpStream},
    time::{Duration, Instant},
};

use crate::session::{Boundary, Capabilities, Command, Output, Route, Session};

/// Creates a loopback-only MQTT 3.1.1 session. The session worker owns the
/// socket while a dedicated reader keeps inbound publications flowing during
/// idle periods and while commands are being processed.
pub fn session(addr: SocketAddr, id: &str, timeout: Duration) -> Session {
    let id = id.to_owned();
    Session::new(
        Capabilities {
            boundary: Boundary::Message,
            rx: Route::Default,
            tx: Route::Default,
            topics: true,
        },
        move |commands: flume::Receiver<Command>, out: Output| {
            session_worker(addr, &id, timeout, commands, out)
        },
    )
}

#[derive(Debug)]
enum WorkerEvent {
    Packet(u8, Vec<u8>),
    ReaderClosed(io::Error),
    CommandsClosed,
}

fn operation(error: impl std::fmt::Display) -> crate::TransportError {
    crate::TransportError::Operation(error.to_string())
}
fn io_error(error: io::Error) -> crate::TransportError {
    io_error_parts(error.kind(), error.to_string())
}
fn io_error_parts(kind: ErrorKind, message: impl Into<String>) -> crate::TransportError {
    crate::TransportError::Io(kind, message.into())
}

fn session_worker(
    addr: SocketAddr,
    id: &str,
    timeout: Duration,
    commands: flume::Receiver<Command>,
    out: Output,
) -> Result<(), crate::TransportError> {
    let mut socket = Mqtt311Client::connect(addr, id, timeout)
        .map_err(io_error)?
        .stream
        .ok_or(crate::TransportError::NotOpen)?;
    let reader = socket.try_clone().map_err(io_error)?;
    let (reader_tx, reader_rx) = flume::bounded::<WorkerEvent>(16);
    let reader_thread = std::thread::Builder::new()
        .name("janus-mqtt-rx".into())
        .spawn(move || reader_loop(reader, timeout, reader_tx))
        .map_err(io_error)?;
    out.opened();

    let mut subscriptions =
        std::collections::HashMap::<u16, (crate::session::RequestId, Instant)>::new();
    let mut result = Ok(());
    loop {
        let nearest_deadline = subscriptions.values().map(|(_, deadline)| *deadline).min();
        if nearest_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            result = Err(io_error_parts(
                ErrorKind::TimedOut,
                "SUBACK deadline exceeded",
            ));
            break;
        }
        let selector = flume::Selector::new()
            .recv(&commands, |command| match command {
                Ok(command) => Selected::Command(command),
                Err(_) => Selected::Event(WorkerEvent::CommandsClosed),
            })
            .recv(&reader_rx, |event| match event {
                Ok(event) => Selected::Event(event),
                Err(_) => Selected::Event(WorkerEvent::ReaderClosed(Error::new(
                    ErrorKind::UnexpectedEof,
                    "reader stopped",
                ))),
            });
        let selected = match nearest_deadline {
            Some(deadline) => {
                match selector.wait_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(selected) => selected,
                    Err(_) => {
                        result = Err(crate::TransportError::Io(
                            ErrorKind::TimedOut,
                            "SUBACK deadline exceeded".into(),
                        ));
                        break;
                    }
                }
            }
            None => selector.wait(),
        };
        match selected {
            Selected::Command(Command::Close) => {
                result = send(&mut socket, 0xe0, &[], timeout).map_err(io_error);
                break;
            }
            Selected::Command(Command::Send(id, request)) => {
                let sent = match &request.route {
                    Route::Topic(topic) => publish_packet(
                        &mut socket,
                        topic,
                        &request.payload,
                        request.retain,
                        timeout,
                    ),
                    _ => Err(Error::new(INPUT, "MQTT publish requires a topic route")),
                };
                let fatal = sent
                    .as_ref()
                    .err()
                    .filter(|e| e.kind() != ErrorKind::InvalidInput)
                    .map(|e| io_error_parts(e.kind(), e.to_string()));
                out.sent(id, request, sent.map_err(io_error));
                if let Some(error) = fatal {
                    result = Err(error);
                    break;
                }
            }
            Selected::Command(Command::Subscribe(id, topic)) => {
                let packet_id =
                    (1..=u16::MAX).find(|candidate| !subscriptions.contains_key(candidate));
                let Some(packet_id) = packet_id else {
                    out.completed(id, Err(operation("all MQTT packet identifiers are busy")));
                    continue;
                };
                let mut body = packet_id.to_be_bytes().to_vec();
                match field(&topic) {
                    Ok(topic_field) => {
                        body.extend_from_slice(&topic_field);
                        body.push(0);
                        if let Err(e) = send(&mut socket, 0x82, &body, timeout) {
                            result = Err(io_error(e));
                            break;
                        }
                        subscriptions.insert(packet_id, (id, Instant::now() + timeout));
                    }
                    Err(e) => out.completed(id, Err(io_error(e))),
                }
            }
            Selected::Event(WorkerEvent::CommandsClosed) => break,
            Selected::Event(WorkerEvent::Packet(0x90, body)) => {
                if body.len() != 3 {
                    result = Err(io_error_parts(ErrorKind::InvalidData, "malformed SUBACK"));
                    break;
                }
                let packet_id = u16::from_be_bytes([body[0], body[1]]);
                if let Some((id, _deadline)) = subscriptions.remove(&packet_id) {
                    let completion = match body[2] {
                        0 => Ok(()),
                        0x80 => Err(io_error_parts(
                            ErrorKind::PermissionDenied,
                            "subscription denied",
                        )),
                        _ => {
                            result = Err(io_error_parts(
                                ErrorKind::InvalidData,
                                "unsupported SUBACK QoS",
                            ));
                            break;
                        }
                    };
                    out.completed(id, completion);
                } else {
                    result = Err(io_error_parts(
                        ErrorKind::InvalidData,
                        "unexpected SUBACK packet identifier",
                    ));
                    break;
                }
            }
            Selected::Event(WorkerEvent::Packet(header, body)) => match decode(header, body) {
                Ok(publication) => out.rx(
                    Route::Topic(publication.topic),
                    publication.payload,
                    publication.retain,
                ),
                Err(e) => {
                    result = Err(io_error(e));
                    break;
                }
            },
            Selected::Event(WorkerEvent::ReaderClosed(error)) => {
                result = Err(io_error(error));
                break;
            }
        }
    }
    let _ = socket.shutdown(std::net::Shutdown::Both);
    // The reader can be blocked on a full queue. Drain complete publications
    // before joining it, including the tail racing a local disconnect.
    for event in reader_rx {
        if let WorkerEvent::Packet(header @ (0x30 | 0x31), body) = event {
            match decode(header, body) {
                Ok(p) => out.rx(Route::Topic(p.topic), p.payload, p.retain),
                Err(e) => result = result.and(Err(io_error(e))),
            }
        }
    }
    reader_thread
        .join()
        .map_err(|_| operation("MQTT reader panicked"))?;
    result
}

enum Selected {
    Command(Command),
    Event(WorkerEvent),
}

fn publish_packet(
    socket: &mut TcpStream,
    topic: &str,
    payload: &[u8],
    retain: bool,
    timeout: Duration,
) -> io::Result<()> {
    let mut body = field(topic)?;
    if payload.len() > LIMIT - body.len() {
        return Err(Error::new(INPUT, "MQTT packet too large"));
    }
    body.extend_from_slice(payload);
    send(socket, 0x30 | u8::from(retain), &body, timeout)
}

fn reader_loop(mut socket: TcpStream, timeout: Duration, tx: flume::Sender<WorkerEvent>) {
    loop {
        match read_packet_blocking(&mut socket, timeout) {
            Ok((header, body)) => {
                if tx.send(WorkerEvent::Packet(header, body)).is_err() {
                    return;
                }
            }
            Err(error) => {
                let _ = tx.send(WorkerEvent::ReaderClosed(error));
                return;
            }
        }
    }
}

fn read_packet_blocking(socket: &mut TcpStream, timeout: Duration) -> io::Result<(u8, Vec<u8>)> {
    // CONNACK parsing may leave a timeout on the cloned socket; restore an
    // unbounded idle read for the next packet's first byte.
    socket.set_read_timeout(None)?;
    let mut header = [0u8; 1];
    socket.read_exact(&mut header)?;
    Ok((header[0], read_body(socket, Instant::now() + timeout)?))
}

pub(crate) const LIMIT: usize = 1024 * 1024;
const INVALID: ErrorKind = ErrorKind::InvalidData;
const INPUT: ErrorKind = ErrorKind::InvalidInput;

#[derive(Debug, PartialEq, Eq)]
pub struct Publication {
    pub topic: String,
    pub payload: Vec<u8>,
    pub retain: bool,
}

pub struct Mqtt311Client {
    addr: SocketAddr,
    timeout: Duration,
    hello: Vec<u8>,
    stream: Option<TcpStream>,
    pending: VecDeque<Publication>,
}

impl Mqtt311Client {
    pub fn connect(addr: SocketAddr, id: &str, timeout: Duration) -> io::Result<Self> {
        if !addr.ip().is_loopback()
            || addr.port() == 0
            || timeout.is_zero()
            || timeout > Duration::from_secs(300)
            || !(1..=23).contains(&id.len())
            || !id.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return Err(Error::new(
                INPUT,
                "expected loopback, timeout up to 300s and 1-23 ASCII alphanumeric client ID",
            ));
        }
        let mut hello = b"\x00\x04MQTT\x04\x02\x00\x00".to_vec();
        hello.extend_from_slice(&field(id)?);
        let mut client = Self {
            addr,
            timeout,
            hello,
            stream: None,
            pending: VecDeque::new(),
        };
        client.reconnect()?;
        Ok(client)
    }

    /// Starts a fresh session; call subscribe again after reconnecting.
    pub fn reconnect(&mut self) -> io::Result<()> {
        self.stream = None;
        self.pending.clear();
        let mut socket = TcpStream::connect_timeout(&self.addr, self.timeout)?;
        send(&mut socket, 0x10, &self.hello, self.timeout)?;
        match frame(&mut socket, Instant::now() + self.timeout)? {
            None => Err(ErrorKind::TimedOut.into()),
            Some((0x20, body)) if body == [0, 0] => {
                self.stream = Some(socket);
                Ok(())
            }
            Some((0x20, body)) if matches!(body.as_slice(), [0, 1..=5]) => Err(Error::new(
                ErrorKind::ConnectionRefused,
                "broker refused CONNECT",
            )),
            _ => Err(Error::new(
                INVALID,
                "expected successful clean-session CONNACK",
            )),
        }
    }

    fn exchange<T>(
        &mut self,
        op: impl FnOnce(&mut TcpStream, &mut VecDeque<Publication>) -> io::Result<T>,
    ) -> io::Result<T> {
        let mut socket = self.stream.take().ok_or(ErrorKind::NotConnected)?;
        let result = op(&mut socket, &mut self.pending)?;
        self.stream = Some(socket);
        Ok(result)
    }

    pub fn subscribe(&mut self, topic: &str) -> io::Result<()> {
        // Only one request in flight; identifier 1 is reusable after SUBACK.
        let mut body = vec![0, 1];
        body.extend_from_slice(&field(topic)?);
        body.push(0);
        let timeout = self.timeout;
        let accepted = self.exchange(|socket, pending| {
            send(socket, 0x82, &body, timeout)?;
            let deadline = Instant::now() + timeout;
            loop {
                let (header, bytes) = frame(socket, deadline)?.ok_or(ErrorKind::TimedOut)?;
                if header == 0x90 {
                    return match bytes.as_slice() {
                        [0, 1, 0] => Ok(true),
                        [0, 1, 128] => Ok(false),
                        _ => Err(Error::new(INVALID, "unexpected SUBACK")),
                    };
                }
                // A broker may send retained PUBLISH before SUBACK.
                if pending.len() >= 8 {
                    return Err(Error::new(INVALID, "pre-SUBACK queue full"));
                }
                pending.push_back(decode(header, bytes)?);
            }
        })?;
        // A negative SUBACK completes the exchange without ending the session.
        if !accepted {
            return Err(Error::new(
                ErrorKind::PermissionDenied,
                "subscription denied",
            ));
        }
        Ok(())
    }

    pub fn publish(&mut self, topic: &str, payload: &[u8], retain: bool) -> io::Result<()> {
        let mut body = field(topic)?;
        if payload.len() > LIMIT - body.len() {
            return Err(INPUT.into());
        }
        body.extend_from_slice(payload);
        let timeout = self.timeout;
        self.exchange(|socket, _| send(socket, 0x30 | u8::from(retain), &body, timeout))
    }

    /// None means idle. A partial frame timeout or wire error closes the session.
    pub fn receive(&mut self) -> io::Result<Option<Publication>> {
        let timeout = self.timeout;
        self.exchange(|socket, pending| {
            if let Some(item) = pending.pop_front() {
                return Ok(Some(item));
            }
            frame(socket, Instant::now() + timeout)?
                .map(|(h, b)| decode(h, b))
                .transpose()
        })
    }

    pub fn disconnect(&mut self) -> io::Result<()> {
        self.pending.clear();
        if let Some(mut socket) = self.stream.take() {
            send(&mut socket, 0xe0, &[], self.timeout)?
        }
        Ok(())
    }
}

pub(crate) fn valid_topic(s: &str) -> bool {
    !s.is_empty() && s.len() <= u16::MAX as usize && !s.contains(['\0', '#', '+'])
}
fn field(s: &str) -> io::Result<Vec<u8>> {
    if !valid_topic(s) {
        return Err(Error::new(INPUT, "invalid exact topic"));
    }
    let mut buf = (s.len() as u16).to_be_bytes().to_vec();
    buf.extend_from_slice(s.as_bytes());
    Ok(buf)
}

fn decode(header: u8, body: Vec<u8>) -> io::Result<Publication> {
    if !matches!(header, 0x30 | 0x31) || body.len() < 2 {
        return Err(INVALID.into());
    }
    let end = 2 + usize::from(u16::from_be_bytes([body[0], body[1]]));
    let topic = body
        .get(2..end)
        .and_then(|b| std::str::from_utf8(b).ok())
        .filter(|s| valid_topic(s))
        .ok_or(INVALID)?;
    Ok(Publication {
        topic: topic.to_owned(),
        payload: body[end..].to_vec(),
        retain: header == 0x31,
    })
}

fn send(socket: &mut TcpStream, header: u8, body: &[u8], timeout: Duration) -> io::Result<()> {
    let mut packet = vec![header];
    let mut n = body.len();
    loop {
        let part = (n % 128) as u8;
        n /= 128;
        packet.push(if n > 0 { part | 128 } else { part });
        if n == 0 {
            break;
        }
    }
    packet.extend_from_slice(body);
    let deadline = Instant::now() + timeout;
    let mut rest = packet.as_slice();
    while !rest.is_empty() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        socket.set_write_timeout(Some(left))?;
        match socket.write(rest) {
            Ok(0) => return Err(ErrorKind::WriteZero.into()),
            Ok(n) => rest = &rest[n..],
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn read(socket: &mut TcpStream, deadline: Instant, mut dst: &mut [u8]) -> io::Result<()> {
    while !dst.is_empty() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        socket.set_read_timeout(Some(left))?;
        match socket.read(dst) {
            Ok(0) => return Err(ErrorKind::UnexpectedEof.into()),
            Ok(n) => dst = &mut dst[n..],
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn frame(socket: &mut TcpStream, deadline: Instant) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut header = [0];
    match read(socket, deadline, &mut header) {
        Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
            return Ok(None);
        }
        other => other?,
    }
    Ok(Some((header[0], read_body(socket, deadline)?)))
}

fn read_body(socket: &mut TcpStream, deadline: Instant) -> io::Result<Vec<u8>> {
    let mut size = 0;
    for shift in [0, 7, 14] {
        let mut byte = [0];
        read(socket, deadline, &mut byte)?;
        size |= usize::from(byte[0] & 127) << shift;
        if size > LIMIT || (shift != 0 && byte[0] == 0) {
            return Err(INVALID.into());
        }
        if byte[0] < 128 {
            let mut body = vec![0; size];
            read(socket, deadline, &mut body)?;
            return Ok(body);
        }
    }
    Err(INVALID.into())
}

// Python's standard library supplies only the TLS transport in this test.
// The Janus client still connects exclusively to loopback; not native Rust TLS.
// PowerShell: $env:JANUS_TEST_EMQX="1"; $env:JANUS_EMQX_CA="path\to\trusted-ca.pem"; cargo test -p janus-transports --lib emqx_tls_roundtrip -- --ignored --nocapture
#[cfg(test)]
#[test]
#[ignore = "public EMQX TLS; explicitly set JANUS_EMQX_CA to a trusted CA PEM path"]
fn emqx_tls_roundtrip() -> io::Result<()> {
    use std::{
        hash::{BuildHasher, RandomState},
        io::{BufRead, BufReader},
        process::{Command, Stdio},
    };
    assert_eq!(std::env::var("JANUS_TEST_EMQX").as_deref(), Ok("1"));
    let ca = std::env::var_os("JANUS_EMQX_CA").expect("set JANUS_EMQX_CA");
    let mut relay = Command::new("python")
        .args(["-I", "-c", include_str!("../tests/emqx_tls.py")])
        .arg(ca)
        .stdout(Stdio::piped())
        .spawn()?;
    let mut line = String::new();
    BufReader::new(relay.stdout.take().unwrap()).read_line(&mut line)?;
    let port = line
        .trim()
        .parse::<u16>()
        .map_err(|_| Error::new(INVALID, "TLS relay startup failed"))?;
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let nonce = RandomState::new().hash_one("janus");
    let topic = format!("janus/test/{nonce:016x}");
    let payload = nonce.to_be_bytes();
    let connect = |role: char| {
        Mqtt311Client::connect(
            addr,
            &format!("j{role}{nonce:016x}"),
            Duration::from_secs(5),
        )
    };
    let result = (|| -> io::Result<()> {
        let mut sender = connect('s')?;
        let mut peer = match connect('p') {
            Ok(c) => c,
            Err(e) => {
                let _ = sender.disconnect();
                return Err(e);
            }
        };
        let roundtrip = (|| -> io::Result<()> {
            for client in [&mut sender, &mut peer] {
                client.subscribe(&topic)?;
                eprintln!("CONNACK + SUBACK QoS 0");
            }
            sender.publish(&topic, &payload, false)?;
            for client in [&mut sender, &mut peer] {
                let msg = client.receive()?.ok_or(ErrorKind::TimedOut)?;
                if msg.topic != topic || msg.payload != payload || msg.retain {
                    return Err(Error::new(INVALID, "publication mismatch"));
                }
                eprintln!("matched exact topic and 8 bytes, retain=false");
            }
            Ok(())
        })();
        let a = sender.disconnect();
        let b = peer.disconnect();
        roundtrip.and(a).and(b)
    })();
    if result.is_err() {
        let _ = relay.kill();
    }
    let status = relay.wait()?;
    result?;
    assert!(status.success());
    Ok(())
}
