//! Prepare network sessions away from the GPUI event loop. No connection is
//! made until the caller explicitly opens a target.
use super::*;
use crate::{SessionKey, device_manager::DeviceHandle};
use janus_transports::{TcpTransport, session::Session as TransportSession};
use std::{
    io,
    net::{SocketAddr, TcpListener},
    path::PathBuf,
};

pub enum NetworkTarget {
    Tcp(SocketAddr),
    TcpHost {
        host: String,
        port: u16,
    },
    Rfc2217 {
        host: String,
        port: u16,
        serial: ConnectParams,
    },
    LocalEcho,
    MqttTcp {
        host: String,
        port: u16,
        client_id: String,
    },
    MqttTls {
        host: String,
        port: u16,
        client_id: String,
        ca: PathBuf,
    },
}

pub struct PreparedNetwork {
    handle: DeviceHandle,
    kind: TransportType,
    started: Instant,
    pub endpoint: String,
    pub peer_endpoint: Option<SocketAddr>,
    identity: Option<crate::automation_plans::DeviceIdentity>,
}

impl NetworkTarget {
    /// Blocking handshake, for use on a background executor.
    pub fn open(self) -> io::Result<PreparedNetwork> {
        let started = Instant::now();
        use crate::automation_plans::DeviceIdentity;
        let mqtt = match &self {
            Self::MqttTcp {
                host,
                port,
                client_id,
            }
            | Self::MqttTls {
                host,
                port,
                client_id,
                ..
            } => Some(DeviceIdentity::Mqtt {
                endpoint: format!("{host}:{port}"),
                client_id: client_id.clone(),
                tls: matches!(&self, Self::MqttTls { .. }),
            }),
            _ => None,
        };
        let mut echo = None;
        let mut rfc_probe = None;
        let mut peer_probe = None;
        let rfc = matches!(&self, Self::Rfc2217 { .. });
        let (session, kind, endpoint) = match self {
            Self::MqttTcp {
                host,
                port,
                client_id,
            } => (
                janus_transports::mqtt::tcp_session(
                    &host,
                    port,
                    &client_id,
                    Duration::from_secs(10),
                ),
                TransportType::Mqtt,
                format!("{host}:{port}"),
            ),
            Self::MqttTls {
                host,
                port,
                client_id,
                ca,
            } => {
                let session = janus_transports::mqtt::tls_session(
                    &host,
                    port,
                    &client_id,
                    &ca,
                    Duration::from_secs(10),
                );
                (session, TransportType::Mqtt, format!("{host}:{port}"))
            }
            Self::Rfc2217 { host, port, serial } => {
                use std::net::ToSocketAddrs;
                // Same syntax checks as raw clients, without opening a raw session.
                let probe = TcpTransport::with_host(&host, port).map_err(io::Error::other)?;
                let literal = host
                    .strip_prefix('[')
                    .and_then(|s| s.strip_suffix(']'))
                    .unwrap_or(&host);
                let client = janus_transports::rfc2217::Rfc2217Client::with_addresses(
                    (literal, port).to_socket_addrs()?,
                    serial,
                )
                .map_err(io::Error::other)?;
                let (session, connected_peer) = client.into_session_with_peer();
                rfc_probe = Some(connected_peer);
                (session, TransportType::Tcp, probe.endpoint())
            }
            target => {
                let tcp = match target {
                    Self::Tcp(addr) => TcpTransport::new(addr),
                    Self::TcpHost { host, port } => TcpTransport::with_host(&host, port),
                    Self::LocalEcho => {
                        let listener = TcpListener::bind("127.0.0.1:0")?;
                        let addr = listener.local_addr()?;
                        echo = Some(listener);
                        TcpTransport::new(addr)
                    }
                    _ => unreachable!(),
                }
                .map_err(io::Error::other)?;
                let endpoint = tcp.endpoint();
                let (session, probe) = tcp.into_session_with_peer();
                peer_probe = Some(probe);
                (session, TransportType::Tcp, endpoint)
            }
        };
        let handle = DeviceHandle::open(session)?;
        let peer_endpoint = rfc_probe
            .and_then(|probe| probe.get().copied())
            .or_else(|| peer_probe.and_then(|probe| probe.get().copied()));
        let identity = if echo.is_some() || rfc {
            None
        } else {
            mqtt.or_else(|| {
                Some(DeviceIdentity::Tcp {
                    endpoint: endpoint.clone(),
                })
            })
        };
        if let Some(listener) = echo {
            listener.set_nonblocking(true)?;
            let (mut stream, _) = listener.accept()?;
            stream.set_nonblocking(false)?;
            stream.set_write_timeout(Some(Duration::from_secs(2)))?;
            thread::Builder::new()
                .name("janus-local-echo".into())
                .spawn(move || {
                    use std::io::{Read, Write};
                    let mut buf = [0; 8192];
                    while let Ok(n) = stream.read(&mut buf) {
                        if n == 0 || stream.write_all(&buf[..n]).is_err() {
                            break;
                        }
                    }
                })?;
        }
        Ok(PreparedNetwork {
            handle,
            kind,
            started,
            endpoint,
            peer_endpoint,
            identity,
        })
    }
}

impl AppService {
    pub fn attach_network(&mut self, ready: PreparedNetwork) -> Result<SessionKey, Error> {
        if self.mode != ServiceMode::Hardware {
            return Err(Error::InvalidConfiguration("requires hardware mode".into()));
        }
        let key = SessionKey {
            session_id: self.next_device_id,
            epoch: 1,
        };
        self.next_device_id += 1;
        let mqtt = ready.kind == TransportType::Mqtt;
        self.devices.register_opened(key, ready.handle);
        self.connections.insert(
            key.session_id,
            Connection::Hardware {
                generation: Arc::new(AtomicU64::new(0)),
                stream: PlainStream::new(if mqtt { "mqtt" } else { "tcp" }, ready.started),
            },
        );
        if let Some(identity) = ready.identity {
            self.automation_devices.insert(key.session_id, identity);
        }
        self.publish_connected(key.session_id, ready.kind);
        Ok(key)
    }

    pub fn request_disconnect(&mut self, key: SessionKey) -> Result<(), Error> {
        if self.devices.key(key.session_id) != Some(key) {
            return Err(Error::Disconnected(key.session_id));
        }
        self.devices.disconnect(key.session_id)
    }
}

/// The listener is not a stream. Send and recording target a concrete accepted peer.
pub const TCP_LISTENER_MAX_PEERS: usize = 8;
const TCP_LISTENER_MAX: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TcpAcceptedPeer {
    pub session: SessionKey,
    pub endpoint: SocketAddr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TcpListenerStatus {
    pub id: u64,
    pub endpoint: SocketAddr,
    pub peers: Vec<TcpAcceptedPeer>,
}

struct Listener {
    socket: TcpListener,
    status: TcpListenerStatus,
}

#[derive(Default)]
pub(super) struct TcpListeners {
    next: u64,
    listeners: std::collections::BTreeMap<u64, Listener>,
}

fn listener_missing() -> Error {
    Error::InvalidConfiguration("unknown TCP listener".into())
}

fn listener_io(e: io::Error) -> Error {
    Error::Operation(format!("TCP listener: {e}"))
}

impl AppService {
    pub fn start_tcp_listener(&mut self, addr: SocketAddr) -> Result<TcpListenerStatus, Error> {
        if self.mode != ServiceMode::Hardware {
            return Err(Error::InvalidConfiguration("requires hardware mode".into()));
        }
        let ip = addr.ip().to_canonical();
        if ip.is_unspecified() || ip.is_multicast() || ip == std::net::Ipv4Addr::BROADCAST {
            return Err(Error::InvalidConfiguration(
                "TCP listener needs a concrete unicast address".into(),
            ));
        }
        if self.tcp_listeners.listeners.len() >= TCP_LISTENER_MAX {
            return Err(Error::InvalidConfiguration(
                "TCP listener limit reached".into(),
            ));
        }
        let socket = TcpListener::bind(addr).map_err(listener_io)?;
        socket.set_nonblocking(true).map_err(listener_io)?;
        let endpoint = socket.local_addr().map_err(listener_io)?;
        let id = self
            .tcp_listeners
            .next
            .checked_add(1)
            .ok_or_else(listener_missing)?;
        self.tcp_listeners.next = id;
        let status = TcpListenerStatus {
            id,
            endpoint,
            peers: vec![],
        };
        self.tcp_listeners.listeners.insert(
            id,
            Listener {
                socket,
                status: status.clone(),
            },
        );
        Ok(status)
    }

    pub fn tcp_listener_status(&self, id: u64) -> Option<TcpListenerStatus> {
        let mut status = self.tcp_listeners.listeners.get(&id)?.status.clone();
        status.peers.retain(|peer| {
            self.live_session(peer.session)
                .is_some_and(|s| s.state == crate::TransportState::Open)
        });
        Some(status)
    }

    /// Nonblocking accept; keep the existing per-session transport limits and a
    /// per-poll budget, including excess clients rejected at the peer cap.
    pub fn poll_tcp_listener(&mut self, id: u64) -> Result<Vec<TcpAcceptedPeer>, Error> {
        let mut listener = self
            .tcp_listeners
            .listeners
            .remove(&id)
            .ok_or_else(listener_missing)?;
        let result = self.accept_tcp_peers(&mut listener);
        self.tcp_listeners.listeners.insert(id, listener);
        result
    }

    fn accept_tcp_peers(&mut self, listener: &mut Listener) -> Result<Vec<TcpAcceptedPeer>, Error> {
        // Keep closing peer IDs until the service drains them, so Stop can
        // still close its own complete tail rather than orphaning it.
        listener
            .status
            .peers
            .retain(|peer| self.session_key(peer.session.session_id) == Some(peer.session));
        let mut accepted = Vec::new();
        for _ in 0..TCP_LISTENER_MAX_PEERS {
            let (stream, endpoint) = match listener.socket.accept() {
                Ok(pair) => pair,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionAborted | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                Err(e) if accepted.is_empty() => return Err(listener_io(e)),
                Err(_) => break,
            };
            if listener.status.peers.len() >= TCP_LISTENER_MAX_PEERS {
                continue;
            }
            let ready = TcpTransport::adopt(stream)
                .and_then(|tcp| DeviceHandle::open(TransportSession::from(tcp)));
            let Ok(handle) = ready else { continue };
            let session = self.attach_network(PreparedNetwork {
                handle,
                kind: TransportType::Tcp,
                started: Instant::now(),
                endpoint: endpoint.to_string(),
                peer_endpoint: Some(endpoint),
                // Ephemeral remote ports cannot identify a durable automation target.
                identity: None,
            })?;
            let peer = TcpAcceptedPeer { session, endpoint };
            listener.status.peers.push(peer);
            accepted.push(peer);
        }
        Ok(accepted)
    }

    pub fn stop_tcp_listener(&mut self, id: u64) -> Result<(), Error> {
        let Listener { socket, status } = self
            .tcp_listeners
            .listeners
            .remove(&id)
            .ok_or_else(listener_missing)?;
        drop(socket);
        let mut error = None;
        for peer in status.peers {
            if self.session_key(peer.session.session_id) == Some(peer.session)
                && let Err(e) = self.request_disconnect(peer.session)
            {
                error.get_or_insert(e);
            }
        }
        error.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod rfc2217_target_tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn rfc2217_target_refuses_raw_tcp_without_fallback() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let peer = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            // TELNET DONT COM-PORT-OPTION: not a negotiated RFC 2217 session.
            socket.write_all(&[255, 254, 44]).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let _ = io::copy(&mut socket, &mut io::sink());
        });
        let bad = NetworkTarget::Rfc2217 {
            host: addr.ip().to_string(),
            port: addr.port(),
            serial: ConnectParams::default(),
        }
        .open();
        assert!(bad.is_err());
        peer.join().unwrap();
    }

    #[test]
    fn raw_dns_keeps_configured_endpoint_and_reports_connected_peer() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let ready = NetworkTarget::TcpHost {
            host: "localhost".into(),
            port: addr.port(),
        }
        .open()
        .unwrap();
        assert_eq!(ready.endpoint, format!("localhost:{}", addr.port()));
        assert_eq!(ready.peer_endpoint, Some(addr));
        let (peer, _) = listener.accept().unwrap();
        drop(peer);
    }
}
