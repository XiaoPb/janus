//! MQTT clients over explicit TCP, TLS, WS or WSS. The legacy and blocking APIs are 3.1.1.
//! Legacy constructors use clean sessions without keepalive or authentication; typed live options can opt in.
//! Live subscriptions accept topic filters; publications use concrete topics.
//! The default API uses QoS 0. MQTT 3.1.1 recovery is opt-in and remains in process.
//! Will QoS is independently configurable.
//! MQTT 5 constructors explicitly select Clean Start with zero session expiry; no downgrade, replay,
//! topic aliases, enhanced authentication, or broker redirection. This does not change legacy defaults.
//! Maximum Remaining Length: 1 MiB; the blocking client buffers up to eight messages before SUBACK.
//! Wire rules: <https://docs.oasis-open.org/mqtt/mqtt/v3.1.1/os/mqtt-v3.1.1-os.html>
//! A QoS 0 publish reports local flush; QoS 1/2 completion requires the final broker acknowledgement.
use std::{
    collections::VecDeque,
    io::{self, Error, ErrorKind, Read, Write},
    net::{SocketAddr, TcpStream},
    time::{Duration, Instant},
};

mod lease;
mod live;
use lease::ClientIdLease;
mod qos;
mod websocket;
pub use live::{
    session, tcp_session, tcp_session_v5, tcp_session_with_options, tls_session, tls_session_v5,
    tls_session_with_options, ws_session_v5, ws_session_with_options, wss_session_v5,
    wss_session_with_options,
};
pub use qos::MqttQos;
mod options;
mod v5;
pub use options::{
    CleartextCredentials, Mqtt311Options, MqttConnAck, MqttReady, MqttWill, MqttWillQos,
};
pub use v5::{Mqtt5RetainHandling, Mqtt5SubscribeOptions};

fn packet(header: u8, body: &[u8]) -> Vec<u8> {
    let mut p = vec![header];
    let mut n = body.len();
    loop {
        let b = (n % 128) as u8;
        n /= 128;
        p.push(if n > 0 { b | 128 } else { b });
        if n == 0 {
            break;
        }
    }
    p.extend_from_slice(body);
    p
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

struct Connected {
    // Close the socket before allowing a replacement CONNECT.
    socket: TcpStream,
    _lease: ClientIdLease,
}

pub struct Mqtt311Client {
    addr: SocketAddr,
    timeout: Duration,
    hello: Vec<u8>,
    stream: Option<Connected>,
    client_id: String,
    pending: VecDeque<Publication>,
}

impl Mqtt311Client {
    pub fn connect(addr: SocketAddr, id: &str, timeout: Duration) -> io::Result<Self> {
        if addr.port() == 0 || timeout.is_zero() || timeout > Duration::from_secs(300) {
            return Err(Error::new(
                INPUT,
                "expected a nonzero port and timeout up to 300s",
            ));
        }
        let mut hello = b"\x00\x04MQTT\x04\x02\x00\x00".to_vec();
        hello.extend_from_slice(&client_field(id)?);
        let mut client = Self {
            addr,
            timeout,
            hello,
            stream: None,
            client_id: id.to_owned(),
            pending: VecDeque::new(),
        };
        client.reconnect()?;
        Ok(client)
    }

    /// Starts a fresh session; call subscribe again after reconnecting.
    pub fn reconnect(&mut self) -> io::Result<()> {
        self.stream = None;
        self.pending.clear();
        let lease = ClientIdLease::acquire(&self.client_id, false)?;
        let mut socket = TcpStream::connect_timeout(&self.addr, self.timeout)?;
        send(&mut socket, 0x10, &self.hello, self.timeout)?;
        match frame(&mut socket, Instant::now() + self.timeout)? {
            None => Err(ErrorKind::TimedOut.into()),
            Some((0x20, body)) if body == [0, 0] => {
                self.stream = Some(Connected {
                    socket,
                    _lease: lease,
                });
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
        let mut connected = self.stream.take().ok_or(ErrorKind::NotConnected)?;
        let result = op(&mut connected.socket, &mut self.pending)?;
        self.stream = Some(connected);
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
        if let Some(mut connected) = self.stream.take() {
            send(&mut connected.socket, 0xe0, &[], self.timeout)?
        }
        Ok(())
    }
}

#[test]
fn client_identifiers_are_not_topic_names() {
    let id = "设备-alpha_12345678901234567890+#";
    assert_eq!(&client_field(id).unwrap()[2..], id.as_bytes());
    assert!(!valid_topic(id));
    assert!(client_field("").is_err());
    assert!(client_field("x\0y").is_err());
    assert!(client_field(&"a".repeat(65536)).is_err());
}
/// An MQTT 3.1.1 topic filter. No trimming or normalization; empty levels
/// (e.g. a leading slash or double slash) have protocol meaning.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MqttTopicFilter(String);

impl MqttTopicFilter {
    pub fn parse(filter: impl Into<String>) -> io::Result<Self> {
        let filter = filter.into();
        if !valid_filter(&filter) {
            return Err(Error::new(INPUT, "invalid MQTT topic filter"));
        }
        Ok(Self(filter))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    pub(crate) fn into_string(self) -> String {
        self.0
    }
}

/// Wildcards must occupy the entire level; a multi-level wildcard is final.
/// The broker evaluates matches, including the dollar-prefixed root rule:
/// wildcard-root filters do not match dollar-prefixed topics like $SYS.
pub fn valid_filter(filter: &str) -> bool {
    if filter.is_empty() || filter.len() > u16::MAX as usize || filter.contains('\0') {
        return false;
    }
    let mut levels = filter.split('/').peekable();
    while let Some(level) = levels.next() {
        if level == "#" {
            return levels.peek().is_none();
        }
        if level != "+" && level.contains(['#', '+']) {
            return false;
        }
    }
    true
}

pub(crate) fn valid_topic(s: &str) -> bool {
    !s.is_empty() && s.len() <= u16::MAX as usize && !s.contains(['\0', '#', '+'])
}
fn field(s: &str) -> io::Result<Vec<u8>> {
    if !valid_topic(s) {
        return Err(Error::new(INPUT, "invalid exact topic"));
    }
    client_field(s)
}

fn client_field(s: &str) -> io::Result<Vec<u8>> {
    if s.is_empty() || s.len() > u16::MAX as usize || s.contains('\0') {
        return Err(Error::new(INPUT, "invalid MQTT client ID"));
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
    let packet = packet(header, body);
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
// The bridge test connects the client to loopback; this is not the native Rust TLS test.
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
