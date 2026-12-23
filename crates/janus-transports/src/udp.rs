//! Connectionless UDP sessions. A fixed destination is immutable: incoming
//! source addresses are observations, never send authorization.
use crate::{
    TransportError,
    session::{Boundary, Capabilities, Command, Output, Route, SendRequest, Session},
};
use std::{
    io,
    net::{IpAddr, SocketAddr, UdpSocket},
    time::Duration,
};

/// Conservative cross-family UDP application payload limit (IPv4 headers
/// excluded). Datagram delivery, ordering and duplication are not guaranteed.
pub const MAX_UDP_PAYLOAD: usize = 65_507;
// Larger than the maximum supported IPv4/IPv6 non-jumbo datagram.
const RECEIVE_BYTES: usize = 65_535;
const IDLE_WAIT: Duration = Duration::from_millis(10);
const WRITE_WAIT: Duration = Duration::from_millis(100);
const COMMAND_BUDGET: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UdpConfig {
    /// Numeric local address; port zero requests an OS-assigned local port.
    pub bind: SocketAddr,
    /// Optional explicit unicast TX destination. Never inferred from RX.
    pub peer: Option<SocketAddr>,
    /// If set, receive only datagrams from the configured exact peer.
    pub receive_from_peer_only: bool,
}

fn usable_address(ip: IpAddr, allow_unspecified: bool) -> bool {
    // Mapped IPv6 addresses can use an underlying IPv4 socket route; reject
    // them as configured endpoints rather than silently crossing families.
    if ip.to_canonical() != ip {
        return false;
    }
    if ip.is_unspecified() {
        return allow_unspecified;
    }
    if ip.is_multicast() {
        return false;
    }
    match ip {
        IpAddr::V4(ip) => !ip.is_broadcast(),
        IpAddr::V6(_) => true,
    }
}

impl UdpConfig {
    pub fn validate(&self) -> Result<(), TransportError> {
        if !usable_address(self.bind.ip(), true) {
            return Err(TransportError::InvalidConfiguration(
                "UDP bind requires a numeric unicast or wildcard local address".into(),
            ));
        }
        if self.receive_from_peer_only && self.peer.is_none() {
            return Err(TransportError::InvalidConfiguration(
                "UDP peer-only receive requires an explicit peer".into(),
            ));
        }
        if let Some(peer) = self.peer
            && (peer.port() == 0
                || !usable_address(peer.ip(), false)
                || peer.is_ipv4() != self.bind.is_ipv4())
        {
            return Err(TransportError::InvalidConfiguration(
                "UDP peer must be unicast with a nonzero port in the local address family".into(),
            ));
        }
        Ok(())
    }
}

fn io_error(err: io::Error) -> TransportError {
    TransportError::Io(err.kind(), err.to_string())
}

fn bind_socket(addr: SocketAddr) -> Result<UdpSocket, TransportError> {
    let socket = UdpSocket::bind(addr).map_err(|err| {
        TransportError::diagnosed_io(
            janus_core::diagnostic::Domain::Udp,
            janus_core::diagnostic::Operation::Bind,
            &err,
            format!("open failed: {err}"),
        )
    })?;
    // IPv6 has no broadcast; SO_BROADCAST is an IPv4-specific option
    // on some platforms. Never opt into broadcast transmission.
    if addr.is_ipv4() {
        socket.set_broadcast(false).map_err(io_error)?;
    }
    socket.set_read_timeout(Some(IDLE_WAIT)).map_err(io_error)?;
    socket
        .set_write_timeout(Some(WRITE_WAIT))
        .map_err(io_error)?;
    Ok(socket)
}

/// Holds the reserved local endpoint before Session admission. A Session's
/// first open consumes this socket; further open cycles rebind the same
/// resolved local address and port, never an old remote sender.
pub struct UdpTransport {
    socket: UdpSocket,
    local: SocketAddr,
    config: UdpConfig,
}

impl UdpTransport {
    pub fn bind(config: UdpConfig) -> Result<Self, TransportError> {
        config.validate()?;
        let socket = bind_socket(config.bind)?;
        let local = socket.local_addr().map_err(io_error)?;
        Ok(Self {
            socket,
            local,
            config,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local
    }

    pub fn into_session(self) -> Session {
        let Self {
            socket,
            local,
            config,
        } = self;
        let mut first = Some(socket);
        let peer_route = config.peer.map_or(Route::Default, Route::UdpPeer);
        let capabilities = Capabilities {
            boundary: Boundary::Datagram,
            rx: if config.receive_from_peer_only {
                peer_route.clone()
            } else {
                Route::Default
            },
            tx: peer_route,
            topics: false,
        };
        Session::new(capabilities, move |commands, out| {
            let socket = match first.take() {
                Some(socket) => socket,
                None => bind_socket(local)?,
            };
            run(socket, &config, commands, out)
        })
    }
}

fn send(
    socket: &UdpSocket,
    peer: Option<SocketAddr>,
    request: &SendRequest,
) -> Result<(), TransportError> {
    // Defensive driver-side validation matches admission; only one OS call,
    // never replay a failed/short datagram and never infer its destination.
    let Some(peer) = peer else {
        return Err(TransportError::Unsupported);
    };
    if request.route != Route::UdpPeer(peer) || request.retain {
        return Err(TransportError::Unsupported);
    }
    if request.payload.len() > MAX_UDP_PAYLOAD {
        return Err(TransportError::InvalidConfiguration(
            "UDP payload exceeds 65507 bytes".into(),
        ));
    }
    let sent = socket.send_to(&request.payload, peer).map_err(io_error)?;
    if sent != request.payload.len() {
        return Err(TransportError::Operation(
            "incomplete UDP datagram send".into(),
        ));
    }
    Ok(())
}

fn run(
    socket: UdpSocket,
    config: &UdpConfig,
    commands: flume::Receiver<Command>,
    out: Output,
) -> Result<(), TransportError> {
    // The receive buffer covers any ordinary UDP datagram, not just the
    // conservative TX limit. Empty messages are valid and forwarded.
    let mut buffer = vec![0u8; RECEIVE_BYTES];
    out.opened();
    loop {
        if out.is_closing() {
            return Ok(());
        }
        // Bound command bursts so RX receives a fair turn; check close state
        // for each command, not only at an idle socket timeout.
        for _ in 0..COMMAND_BUDGET {
            if out.is_closing() {
                return Ok(());
            }
            match commands.try_recv() {
                Ok(Command::Close) | Err(flume::TryRecvError::Disconnected) => return Ok(()),
                Ok(Command::Send(id, request)) => {
                    let result = send(&socket, config.peer, &request);
                    out.sent(id, request, result);
                }
                Err(flume::TryRecvError::Empty) => break,
                // Session rejects unsupported controls before admission.
                // If the invariant ever changes, fail rather than lose an ACK.
                Ok(_) => return Err(TransportError::Unsupported),
            }
        }
        if out.is_closing() {
            return Ok(());
        }
        match socket.recv_from(&mut buffer) {
            Ok((n, source)) => {
                if !config.receive_from_peer_only || config.peer == Some(source) {
                    out.rx(Route::UdpPeer(source), buffer[..n].to_vec(), false);
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::Interrupted
                ) => {}
            // Some OSes report a prior datagram's ICMP port unreachable as
            // a recv error (e.g. WSAECONNRESET). It is not a connection loss
            // and cannot be correlated with an admitted request. UDP local
            // completion is not confirmation of delivery.
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionRefused
                ) => {}
            Err(err) => return Err(io_error(err)),
        }
    }
}
