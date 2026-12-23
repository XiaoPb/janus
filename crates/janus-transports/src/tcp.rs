use std::{
    io::{self, Read, Write},
    net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs},
    sync::{Arc, OnceLock, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use janus_core::Direction;
use parking_lot::Mutex;

use crate::{DataPacket, Subscribers, Transport, TransportError, TransportEvent};
use crate::{
    driver,
    session::{Boundary, Capabilities, Route, Session},
};

const IO_TIMEOUT: Duration = Duration::from_secs(2);
// Short idle wake for accepted peers: stopping a listener drains up to eight.
const SERVER_READ_TIMEOUT: Duration = Duration::from_millis(100);

#[derive(Default)]
struct State {
    writer: Option<TcpStream>,
    events: Option<mpsc::Sender<TransportEvent>>,
    packets: Subscribers<DataPacket>,
    rx: u64,
    tx: u64,
    session: Option<flume::Sender<driver::Notice>>,
}

impl State {
    fn emit(&self, event: TransportEvent) {
        if let Some(sender) = &self.events {
            let _ = sender.send(event);
        }
    }

    fn disconnect(&mut self, reason: &str, error: Option<TransportError>) {
        if let Some(stream) = self.writer.take() {
            let _ = stream.shutdown(Shutdown::Both);
            if let Some(err) = error {
                self.emit(TransportEvent::Error(err));
            }
            self.emit(TransportEvent::Disconnected {
                reason: reason.into(),
            });
        }
    }

    fn packet(&mut self, direction: Direction, bytes: &[u8]) {
        match direction {
            Direction::Rx => self.rx += bytes.len() as u64,
            Direction::Tx => self.tx += bytes.len() as u64,
        }
        self.packets.publish(&DataPacket {
            direction,
            timestamp: Instant::now(),
            payload: bytes.to_vec(),
        });
    }
}

enum Endpoint {
    Address(SocketAddr),
    Host { host: String, port: u16 },
}

impl std::fmt::Display for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Address(addr) => write!(f, "{addr}"),
            Self::Host { host, port } => write!(f, "{host}:{port}"),
        }
    }
}

fn valid_peer(addr: SocketAddr) -> bool {
    addr.port() != 0 && !addr.ip().is_unspecified() && !addr.ip().is_multicast()
}

/// TCP client. RX boundaries are arbitrary stream chunks,
/// not messages. An idle socket remains connected until EOF, failure or close.
pub struct TcpTransport {
    endpoint: Endpoint,
    state: Arc<Mutex<State>>,
    reader: Option<JoinHandle<()>>,
    incoming: Option<TcpStream>,
    server_peer: bool,
    rtt_tx_after: Option<Instant>,
    rtt_bridge: bool,
    dial_scope: Option<crate::DialScope>,
}

impl TcpTransport {
    pub fn new(addr: SocketAddr) -> Result<Self, TransportError> {
        if !valid_peer(addr) {
            return Err(TransportError::InvalidConfiguration(
                "TCP requires a unicast peer address and a nonzero port".into(),
            ));
        }
        Ok(Self::for_endpoint(Endpoint::Address(addr)))
    }

    /// Open the existing J-Link RTT TCP bridge on numeric loopback only.
    pub fn jlink_rtt_bridge(addr: SocketAddr) -> Result<Self, TransportError> {
        if !addr.ip().to_canonical().is_loopback() {
            return Err(TransportError::InvalidConfiguration(
                "J-Link RTT bridge requires a numeric loopback address".into(),
            ));
        }
        let mut transport = Self::new(addr)?;
        transport.rtt_bridge = true;
        Ok(transport)
    }

    /// Accept an IPv4/IPv6 address or DNS host. DNS and I/O are deferred to open.
    pub fn with_host(host: &str, port: u16) -> Result<Self, TransportError> {
        let host = host.trim();
        let literal = host
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(host);
        if let Ok(ip) = literal.parse::<std::net::IpAddr>() {
            return Self::new(SocketAddr::new(ip, port));
        }
        if port == 0
            || host.is_empty()
            || host.len() > 253
            || host.chars().any(|c| {
                c.is_control()
                    || c.is_whitespace()
                    || matches!(c, ':' | '/' | '\\' | '@' | '[' | ']')
            })
        {
            return Err(TransportError::InvalidConfiguration(
                "TCP requires a host name or IP address and a nonzero port".into(),
            ));
        }
        Ok(Self::for_endpoint(Endpoint::Host {
            host: host.into(),
            port,
        }))
    }

    /// Resolve inside the existing TCP driver, and dial only a permitted result.
    pub fn with_host_scoped(
        host: &str,
        port: u16,
        scope: crate::DialScope,
    ) -> Result<Self, TransportError> {
        let mut transport = Self::with_host(host, port)?;
        transport.dial_scope = Some(scope);
        Ok(transport)
    }

    fn for_endpoint(endpoint: Endpoint) -> Self {
        Self {
            endpoint,
            state: Arc::default(),
            reader: None,
            incoming: None,
            server_peer: false,
            rtt_tx_after: None,
            rtt_bridge: false,
            dial_scope: None,
        }
    }

    /// Adopt a connected socket exactly once; never dial this inbound peer on reopen.
    pub fn adopt(stream: TcpStream) -> io::Result<Self> {
        let addr = stream.peer_addr()?;
        stream.set_nonblocking(false)?;
        let mut transport = Self::for_endpoint(Endpoint::Address(addr));
        transport.incoming = Some(stream);
        transport.server_peer = true;
        Ok(transport)
    }

    fn connect_peer(&self) -> io::Result<TcpStream> {
        let (host, port) = match &self.endpoint {
            Endpoint::Address(addr) => {
                if self
                    .dial_scope
                    .is_some_and(|scope| !scope.allows(addr.ip()))
                {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                return TcpStream::connect_timeout(addr, IO_TIMEOUT);
            }

            Endpoint::Host { host, port } => (host, *port),
        };
        let addresses = (host.as_str(), port)
            .to_socket_addrs()?
            .take(if self.dial_scope.is_some() {
                32
            } else {
                usize::MAX
            })
            .filter(|addr| {
                valid_peer(*addr) && self.dial_scope.is_none_or(|scope| scope.allows(addr.ip()))
            })
            .collect::<Vec<_>>();
        let start = Instant::now();
        let mut last = io::Error::new(io::ErrorKind::AddrNotAvailable, "no usable TCP address");
        for (index, addr) in addresses.iter().enumerate() {
            // Leave time for later addresses (often a different IP family).
            let remaining = IO_TIMEOUT.saturating_sub(start.elapsed());
            let attempt = remaining / (addresses.len() - index) as u32;
            if attempt.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match TcpStream::connect_timeout(addr, attempt) {
                Ok(stream) => return Ok(stream),
                Err(error) => last = error,
            }
        }
        Err(last)
    }

    pub fn endpoint(&self) -> String {
        self.endpoint.to_string()
    }

    pub fn is_open(&self) -> bool {
        self.state.lock().writer.is_some()
    }

    /// Cumulative RX and TX bytes, including previous connections.
    pub fn stats(&self) -> (u64, u64) {
        let state = self.state.lock();
        (state.rx, state.tx)
    }

    fn read_loop(mut stream: TcpStream, shared: Arc<Mutex<State>>) {
        let mut buf = [0; 4096];
        loop {
            match stream.read(&mut buf) {
                Ok(0) => {
                    let session = {
                        let mut state = shared.lock();
                        let session = state.session.clone();
                        state.disconnect("TCP peer closed", None);
                        session
                    };
                    if let Some(session) = session {
                        let _ = session.send(driver::Notice::End(Ok(())));
                    }
                    return;
                }
                Ok(n) => {
                    let mut state = shared.lock();
                    if state.writer.is_none() {
                        return;
                    }
                    state.packet(Direction::Rx, &buf[..n]);
                    let session = state.session.clone();
                    drop(state);
                    if let Some(session) = session {
                        let _ = session.send(driver::Notice::Rx(buf[..n].to_vec()));
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::Interrupted
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                    ) =>
                {
                    if shared.lock().writer.is_none() {
                        return;
                    }
                }
                Err(e) => {
                    let reason = format!("TCP read failed: {e}");
                    let error = TransportError::diagnosed_io(
                        janus_core::diagnostic::Domain::Other,
                        janus_core::diagnostic::Operation::Receive,
                        &e,
                        format!("operation failed: {reason}"),
                    );
                    let session = {
                        let mut state = shared.lock();
                        let session = state.session.clone();
                        state.disconnect(&reason, Some(error.clone()));
                        session
                    };
                    if let Some(session) = session {
                        let _ = session.send(driver::Notice::End(Err(error)));
                    }
                    return;
                }
            }
        }
    }
}

impl TcpTransport {
    fn open_with_peer(&mut self) -> Result<SocketAddr, TransportError> {
        if self.is_open() {
            return Err(TransportError::AlreadyOpen);
        }
        self.close()?; // Join a prior EOF reader before publishing a new session.
        let domain = if self.rtt_bridge {
            janus_core::diagnostic::Domain::RttBridge
        } else {
            janus_core::diagnostic::Domain::Tcp
        };
        let fail = |e: io::Error| {
            TransportError::diagnosed_io(
                domain,
                janus_core::diagnostic::Operation::Open,
                &e,
                format!("open failed: TCP {}: {e}", self.endpoint),
            )
        };
        let writer = if self.server_peer {
            self.incoming.take().ok_or_else(|| {
                fail(io::Error::new(
                    io::ErrorKind::NotConnected,
                    "accepted socket already consumed",
                ))
            })?
        } else {
            self.connect_peer().map_err(fail)?
        };
        // Keep application bytes outside SEGGER’s initial configuration window.
        self.rtt_tx_after = self
            .rtt_bridge
            .then(|| Instant::now() + Duration::from_millis(125));
        writer.set_nodelay(true).map_err(fail)?;
        writer.set_write_timeout(Some(IO_TIMEOUT)).map_err(fail)?;
        writer
            .set_read_timeout(Some(if self.server_peer {
                SERVER_READ_TIMEOUT
            } else {
                IO_TIMEOUT
            }))
            .map_err(fail)?;
        let address = writer.peer_addr().map_err(fail)?;
        let reader = writer.try_clone().map_err(fail)?;
        let shared = self.state.clone();
        // Serialize Open before any RX or immediate peer EOF.
        let mut state = self.state.lock();
        self.reader = Some(
            thread::Builder::new()
                .name("janus-tcp-rx".into())
                .spawn(move || Self::read_loop(reader, shared))
                .map_err(fail)?,
        );
        state.writer = Some(writer);
        state.emit(TransportEvent::Open);
        Ok(address)
    }
}

impl Transport for TcpTransport {
    fn open(&mut self) -> Result<(), TransportError> {
        self.open_with_peer().map(drop)
    }

    fn send(&mut self, data: &[u8]) -> Result<(), TransportError> {
        if !data.is_empty()
            && let Some(deadline) = self.rtt_tx_after.take()
        {
            thread::sleep(deadline.saturating_duration_since(Instant::now()));
        }
        let mut state = self.state.lock();
        let writer = state.writer.as_mut().ok_or(TransportError::NotOpen)?;
        if data.is_empty() {
            return Ok(());
        }
        if let Err(e) = writer.write_all(data) {
            let reason = format!("TCP write failed: {e}");
            let err = TransportError::diagnosed_io(
                janus_core::diagnostic::Domain::Other,
                janus_core::diagnostic::Operation::Send,
                &e,
                format!("operation failed: {reason}"),
            );
            state.disconnect(&reason, Some(err.clone()));
            return Err(err);
        }
        state.packet(Direction::Tx, data);
        Ok(())
    }

    fn close(&mut self) -> Result<(), TransportError> {
        self.state.lock().disconnect("TCP closed locally", None);
        if let Some(reader) = self.reader.take() {
            reader
                .join()
                .map_err(|_| TransportError::Operation("TCP reader panicked".into()))?;
        }
        Ok(())
    }

    fn subscribe(&self) -> mpsc::Receiver<DataPacket> {
        self.state.lock().packets.subscribe()
    }

    fn subscribe_events(&self) -> mpsc::Receiver<TransportEvent> {
        let (tx, rx) = mpsc::channel();
        self.state.lock().events = Some(tx);
        rx
    }
}

impl Drop for TcpTransport {
    fn drop(&mut self) {
        let _ = self.close();
    }
}

/// Read-only record of the actual peer selected by a TCP session handshake.
#[derive(Clone, Default)]
pub struct TcpConnectedPeer(Arc<OnceLock<SocketAddr>>);

impl TcpConnectedPeer {
    /// Set only after a successful socket open, before the session emits Opened.
    pub fn get(&self) -> Option<&SocketAddr> {
        self.0.get()
    }
}

impl TcpTransport {
    /// Build the normal push session and an observer for the connected peer.
    /// Hostnames resolve only through the original connect path.
    pub fn into_session_with_peer(mut self) -> (Session, TcpConnectedPeer) {
        let endpoint = self.endpoint.to_string();
        let peer = TcpConnectedPeer::default();
        let record = peer.clone();
        let session = Session::new(
            Capabilities {
                boundary: Boundary::Stream,
                rx: Route::Default,
                tx: Route::Default,
                topics: false,
            },
            move |commands, out| {
                let (notice_tx, notice_rx) = driver::notice_channel();
                self.state.lock().session = Some(notice_tx);
                let address = self.open_with_peer()?;
                let _ = record.0.set(address);
                out.opened();
                driver::run(&mut self, commands, notice_rx, out, Route::Default).map_err(|e| {
                    TransportError::Diagnosed {
                        incident: e.diagnostic(
                            janus_core::diagnostic::Domain::Other,
                            janus_core::diagnostic::Operation::Unknown,
                        ),
                        message: format!("operation failed: TCP session {endpoint}: {e}"),
                    }
                })
            },
        );
        (session, peer)
    }
}

impl From<TcpTransport> for Session {
    fn from(transport: TcpTransport) -> Self {
        transport.into_session_with_peer().0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, TcpListener};

    fn listener() -> Option<TcpListener> {
        match TcpListener::bind((Ipv4Addr::LOCALHOST, 0)) {
            Ok(server) => Some(server),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::PermissionDenied
                        | io::ErrorKind::AddrNotAvailable
                        | io::ErrorKind::Unsupported
                ) =>
            {
                eprintln!("loopback unavailable: {e}");
                None
            }
            Err(e) => panic!("loopback bind failed: {e}"),
        }
    }

    #[test]
    fn hostname_session_reports_only_the_connected_peer() {
        use crate::session::Transport as _;
        let Some(server) = listener() else { return };
        let address = server.local_addr().unwrap();
        let (mut session, peer) = TcpTransport::with_host("localhost", address.port())
            .unwrap()
            .into_session_with_peer();
        assert!(peer.get().is_none());
        let events = session.take_events().unwrap();
        session.open().unwrap();
        assert_eq!(
            events.recv_timeout(IO_TIMEOUT).unwrap(),
            crate::session::Event::Opening
        );
        assert_eq!(
            events.recv_timeout(IO_TIMEOUT).unwrap(),
            crate::session::Event::Opened
        );
        assert_eq!(peer.get().copied(), Some(address));
    }

    #[test]
    fn allow_user_selected_peers_and_reject_invalid_destinations_without_connecting() {
        for addr in ["192.0.2.1:7000", "127.0.0.2:1234", "[2001:db8::1]:7000"] {
            assert!(TcpTransport::new(addr.parse().unwrap()).is_ok());
        }
        assert!(TcpTransport::with_host("janus.example.invalid", 1234).is_ok());
        for host in ["", "http://host", "user@host", "host:7000"] {
            assert!(TcpTransport::with_host(host, 1234).is_err());
        }
        for addr in [
            "0.0.0.0:80",
            "[::]:80",
            "239.0.0.1:80",
            "[ff02::1]:80",
            "[::1]:0",
            "127.0.0.1:0",
        ] {
            assert!(matches!(
                TcpTransport::new(addr.parse().unwrap()),
                Err(TransportError::InvalidConfiguration(_))
            ));
        }
        let mut tcp = TcpTransport::new("[::1]:5000".parse().unwrap()).unwrap();
        assert_eq!(tcp.send(b"x"), Err(TransportError::NotOpen));
        tcp.close().unwrap();
    }

    #[test]
    fn stream_fanout_idle_timeout_eof_and_reopen() {
        let Some(server) = listener() else { return };
        let mut tcp = TcpTransport::new(server.local_addr().unwrap()).unwrap();
        let old = tcp.subscribe_events();
        let events = tcp.subscribe_events();
        assert_eq!(old.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        let listeners = [tcp.subscribe(), tcp.subscribe()];
        drop(tcp.subscribe());
        tcp.open().unwrap();
        assert_eq!(tcp.open(), Err(TransportError::AlreadyOpen));
        let (mut peer, _) = server.accept().unwrap();
        peer.set_read_timeout(Some(IO_TIMEOUT)).unwrap();
        assert_eq!(
            events.recv_timeout(IO_TIMEOUT).unwrap(),
            TransportEvent::Open
        );
        // Idle past one OS read timeout; an idle stream is not EOF.
        assert_eq!(
            events.recv_timeout(IO_TIMEOUT + Duration::from_millis(250)),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        tcp.send(&[0, 255, 42]).unwrap();
        let mut bytes = [0; 3];
        peer.read_exact(&mut bytes).unwrap();
        assert_eq!(bytes, [0, 255, 42]);
        let data = (0..=255).cycle().take(9091).collect::<Vec<u8>>();
        peer.write_all(&data).unwrap();
        peer.shutdown(Shutdown::Write).unwrap();
        assert!(matches!(
            events.recv_timeout(IO_TIMEOUT),
            Ok(TransportEvent::Disconnected { .. })
        ));
        assert!(!tcp.is_open());
        assert_eq!(tcp.stats(), (9091, 3));
        for rx in listeners {
            let sent = rx.try_recv().unwrap();
            assert_eq!(sent.direction, Direction::Tx);
            assert_eq!(sent.payload, bytes);
            let received = rx
                .try_iter()
                .flat_map(|p| {
                    assert_eq!(p.direction, Direction::Rx);
                    p.payload
                })
                .collect::<Vec<_>>();
            assert_eq!(received, data);
        }
        assert_eq!(tcp.send(b"x"), Err(TransportError::NotOpen));
        tcp.open().unwrap();
        let (mut peer, _) = server.accept().unwrap();
        peer.set_read_timeout(Some(IO_TIMEOUT)).unwrap();
        assert_eq!(
            events.recv_timeout(IO_TIMEOUT).unwrap(),
            TransportEvent::Open
        );
        tcp.close().unwrap();
        tcp.close().unwrap();
        assert_eq!(peer.read(&mut bytes).unwrap(), 0);
        assert!(matches!(
            events.try_recv(),
            Ok(TransportEvent::Disconnected { .. })
        ));
        assert_eq!(events.try_recv(), Err(mpsc::TryRecvError::Empty));
    }

    #[test]
    fn drop_releases_idle_connection() {
        let Some(server) = listener() else { return };
        let mut tcp = TcpTransport::new(server.local_addr().unwrap()).unwrap();
        tcp.open().unwrap();
        let (mut peer, _) = server.accept().unwrap();
        peer.set_read_timeout(Some(IO_TIMEOUT)).unwrap();
        drop(tcp);
        assert_eq!(peer.read(&mut [0]).unwrap(), 0);
    }
}
