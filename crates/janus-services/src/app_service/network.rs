//! Prepare network sessions away from the GPUI event loop. No connection is
//! made until the caller explicitly opens a target.
use super::*;
use crate::{SessionKey, device_manager::DeviceHandle, mqtt::MqttVersion};
use janus_transports::{
    TcpTransport,
    mqtt::{Mqtt311Options, MqttReady},
    session::Session as TransportSession,
};
use std::{
    io,
    net::{SocketAddr, TcpListener, TcpStream},
    path::PathBuf,
};

pub enum NetworkTarget {
    Tcp(SocketAddr),
    Udp(janus_transports::UdpConfig),
    /// Raw channel 0 of an already running, local J-Link RTT bridge.
    RttBridge(SocketAddr),
    RttUsb(janus_transports::rtt::Config),
    TcpScoped {
        host: String,
        port: u16,
        scope: janus_transports::DialScope,
    },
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
    MqttTcpConfigured {
        host: String,
        port: u16,
        options: Mqtt311Options,
    },
    MqttTlsConfigured {
        host: String,
        port: u16,
        ca: PathBuf,
        options: Mqtt311Options,
    },
    Mqtt5TcpConfigured {
        host: String,
        port: u16,
        options: Mqtt311Options,
    },
    Mqtt5TlsConfigured {
        host: String,
        port: u16,
        ca: PathBuf,
        options: Mqtt311Options,
    },
    MqttWebSocketConfigured {
        host: String,
        port: u16,
        path: String,
        ca: Option<PathBuf>,
        options: Mqtt311Options,
        version: MqttVersion,
    },
}

pub struct PreparedNetwork {
    handle: DeviceHandle,
    kind: TransportType,
    started: Instant,
    pub endpoint: String,
    pub peer_endpoint: Option<SocketAddr>,
    udp_local: Option<SocketAddr>,
    pub rtt_channels: Option<janus_transports::rtt::Catalog>,
    rtt_recording_id: Option<String>,
    identity: Option<crate::automation_plans::DeviceIdentity>,
    mqtt_ready: Option<MqttReady>,
    mqtt_version: MqttVersion,
    diagnostic_domain: janus_core::diagnostic::Domain,
}

impl PreparedNetwork {
    pub(super) fn discard_rtt_reconnect(self, active: Arc<AtomicBool>) {
        self.handle.discard_rtt_reconnect(active);
    }
    pub(super) fn seal_typed(&self, owner: &Arc<()>) -> Result<(), Error> {
        self.handle.seal_typed(owner)
    }
    pub(super) fn typed_udp_local(&self) -> Option<SocketAddr> {
        self.udp_local
    }
}

impl NetworkTarget {
    /// Preserve broker DNS name, CA and WS authority while limiting resolved addresses.
    pub fn with_mqtt_dial_scope(
        mut self,
        scope: janus_transports::DialScope,
    ) -> Result<Self, &'static str> {
        let options = match &mut self {
            Self::MqttTcpConfigured { options, .. }
            | Self::MqttTlsConfigured { options, .. }
            | Self::Mqtt5TcpConfigured { options, .. }
            | Self::Mqtt5TlsConfigured { options, .. }
            | Self::MqttWebSocketConfigured { options, .. } => options,
            _ => return Err("A configured MQTT transport is required"),
        };
        options.set_dial_scope(scope);
        Ok(self)
    }

    /// Blocking handshake, for use on a background executor.
    pub fn open(self) -> io::Result<PreparedNetwork> {
        use janus_core::diagnostic::Domain;
        let domain = match &self {
            Self::RttBridge(_) => Domain::RttBridge,
            Self::RttUsb(_) => Domain::Rtt,
            Self::Rfc2217 { .. } => Domain::Rfc2217,
            Self::Udp(_) => Domain::Udp,
            Self::Tcp(_) | Self::TcpScoped { .. } | Self::TcpHost { .. } | Self::LocalEcho => {
                Domain::Tcp
            }
            _ => Domain::Mqtt,
        };
        self.open_inner(domain, None)
            .map_err(|e| crate::device_manager::report_transport_io(domain, e))
    }

    pub(super) fn open_rtt_reconnect(
        config: janus_transports::rtt::Config,
        cancelled: Arc<AtomicBool>,
    ) -> io::Result<PreparedNetwork> {
        let domain = janus_core::diagnostic::Domain::Rtt;
        Self::RttUsb(config)
            .open_inner(domain, Some(cancelled))
            .map_err(|e| crate::device_manager::report_transport_io(domain, e))
    }

    fn open_inner(
        self,
        diagnostic_domain: janus_core::diagnostic::Domain,
        reconnect_cancel: Option<Arc<AtomicBool>>,
    ) -> io::Result<PreparedNetwork> {
        let started = Instant::now();
        use crate::automation_plans::DeviceIdentity;
        let mqtt_version = match &self {
            Self::Mqtt5TcpConfigured { .. } | Self::Mqtt5TlsConfigured { .. } => MqttVersion::V5,
            Self::MqttWebSocketConfigured { version, .. } => *version,
            _ => MqttVersion::V311,
        };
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
            Self::MqttTcpConfigured {
                host,
                port,
                options,
            }
            | Self::MqttTlsConfigured {
                host,
                port,
                options,
                ..
            }
            | Self::Mqtt5TcpConfigured {
                host,
                port,
                options,
            }
            | Self::Mqtt5TlsConfigured {
                host,
                port,
                options,
                ..
            } => Some(DeviceIdentity::Mqtt {
                endpoint: format!("{host}:{port}"),
                client_id: options.client_id().to_owned(),
                tls: matches!(
                    &self,
                    Self::MqttTlsConfigured { .. } | Self::Mqtt5TlsConfigured { .. }
                ),
            }),
            Self::MqttWebSocketConfigured {
                host,
                port,
                path,
                ca,
                options,
                ..
            } => Some(DeviceIdentity::Mqtt {
                endpoint: crate::MqttProfile::websocket_endpoint(host, *port, path, ca.is_some()),
                client_id: options.client_id().to_owned(),
                tls: ca.is_some(),
            }),
            _ => None,
        };
        let mut echo = None;
        let mut mqtt_ready = None;
        let mut rfc_probe = None;
        let mut peer_probe = None;
        let mut udp_peer = None;
        let mut udp_local = None;
        let rfc = matches!(&self, Self::Rfc2217 { .. });
        let mut rtt_catalog = None;
        let mut rtt_recording_id = None;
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
            Self::MqttTcpConfigured {
                host,
                port,
                options,
            } => {
                let (session, ready) = janus_transports::mqtt::tcp_session_with_options(
                    &host,
                    port,
                    options,
                    Duration::from_secs(10),
                )?;
                mqtt_ready = Some(ready);
                (session, TransportType::Mqtt, format!("{host}:{port}"))
            }
            Self::MqttTlsConfigured {
                host,
                port,
                ca,
                options,
            } => {
                let (session, ready) = janus_transports::mqtt::tls_session_with_options(
                    &host,
                    port,
                    &ca,
                    options,
                    Duration::from_secs(10),
                )?;
                mqtt_ready = Some(ready);
                (session, TransportType::Mqtt, format!("{host}:{port}"))
            }
            Self::Mqtt5TcpConfigured {
                host,
                port,
                options,
            } => {
                let (session, ready) = janus_transports::mqtt::tcp_session_v5(
                    &host,
                    port,
                    options,
                    Duration::from_secs(10),
                )?;
                mqtt_ready = Some(ready);
                (session, TransportType::Mqtt, format!("{host}:{port}"))
            }
            Self::Mqtt5TlsConfigured {
                host,
                port,
                ca,
                options,
            } => {
                let (session, ready) = janus_transports::mqtt::tls_session_v5(
                    &host,
                    port,
                    &ca,
                    options,
                    Duration::from_secs(10),
                )?;
                mqtt_ready = Some(ready);
                (session, TransportType::Mqtt, format!("{host}:{port}"))
            }
            Self::MqttWebSocketConfigured {
                host,
                port,
                path,
                ca,
                options,
                version,
            } => {
                let endpoint =
                    crate::MqttProfile::websocket_endpoint(&host, port, &path, ca.is_some());
                if !crate::MqttProfile::valid_websocket_endpoint(&host, port, &path, ca.is_some()) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "invalid MQTT WebSocket endpoint",
                    ));
                }
                let host = host
                    .strip_prefix('[')
                    .and_then(|s| s.strip_suffix(']'))
                    .unwrap_or(&host);
                let timeout = Duration::from_secs(10);
                let (session, ready) = match (version, ca.as_deref()) {
                    (MqttVersion::V311, None) => janus_transports::mqtt::ws_session_with_options(
                        host, port, &path, options, timeout,
                    ),
                    (MqttVersion::V311, Some(ca)) => {
                        janus_transports::mqtt::wss_session_with_options(
                            host, port, &path, ca, options, timeout,
                        )
                    }
                    (MqttVersion::V5, None) => {
                        janus_transports::mqtt::ws_session_v5(host, port, &path, options, timeout)
                    }
                    (MqttVersion::V5, Some(ca)) => janus_transports::mqtt::wss_session_v5(
                        host, port, &path, ca, options, timeout,
                    ),
                }?;
                mqtt_ready = Some(ready);
                (session, TransportType::Mqtt, endpoint)
            }
            Self::Udp(config) => {
                udp_peer = config.peer;
                let socket = janus_transports::UdpTransport::bind(config)
                    .map_err(crate::device_manager::transport_io)?;
                let local = socket.local_addr();
                udp_local = Some(local);
                let endpoint = local.to_string();
                (socket.into_session(), TransportType::Udp, endpoint)
            }
            Self::Rfc2217 { host, port, serial } => {
                use std::net::ToSocketAddrs;
                // Same syntax checks as raw clients, without opening a raw session.
                let probe = TcpTransport::with_host(&host, port)
                    .map_err(crate::device_manager::transport_io)?;
                let literal = host
                    .strip_prefix('[')
                    .and_then(|s| s.strip_suffix(']'))
                    .unwrap_or(&host);
                let client = janus_transports::rfc2217::Rfc2217Client::with_addresses(
                    (literal, port).to_socket_addrs()?,
                    serial,
                )
                .map_err(crate::device_manager::transport_io)?;
                let (session, connected_peer) = client.into_session_with_peer();
                rfc_probe = Some(connected_peer);
                (session, TransportType::Tcp, probe.endpoint())
            }
            Self::RttUsb(config) => {
                rtt_recording_id = config.probe.recording_serial().map(|serial| {
                    let up = config.up.map_or_else(|| "auto".into(), |v| v.to_string());
                    format!("RTT-{serial}-up{up}")
                });
                let endpoint = config.chip.trim().to_owned();
                let (session, catalog) = match reconnect_cancel {
                    Some(cancelled) => {
                        janus_transports::rtt::into_reconnect_session(config, cancelled)
                    }
                    None => janus_transports::rtt::into_session(config),
                };
                rtt_catalog = Some(catalog);
                (session, TransportType::Rtt, endpoint)
            }
            Self::RttBridge(addr) => {
                let bridge = TcpTransport::jlink_rtt_bridge(addr)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
                let (session, probe) = bridge.into_session_with_peer();
                peer_probe = Some(probe);
                (session, TransportType::Rtt, addr.to_string())
            }
            target => {
                let tcp = match target {
                    Self::Tcp(addr) => TcpTransport::new(addr),
                    Self::TcpHost { host, port } => TcpTransport::with_host(&host, port),
                    Self::TcpScoped { host, port, scope } => {
                        TcpTransport::with_host_scoped(&host, port, scope)
                    }
                    Self::LocalEcho => {
                        let listener = TcpListener::bind("127.0.0.1:0")?;
                        let addr = listener.local_addr()?;
                        echo = Some(listener);
                        TcpTransport::new(addr)
                    }
                    _ => unreachable!(),
                }
                .map_err(crate::device_manager::transport_io)?;
                let endpoint = tcp.endpoint();
                let (session, probe) = tcp.into_session_with_peer();
                peer_probe = Some(probe);
                (session, TransportType::Tcp, endpoint)
            }
        };
        let handle = DeviceHandle::open(session)?;
        let peer_endpoint = rfc_probe
            .and_then(|probe| probe.get().copied())
            .or_else(|| peer_probe.and_then(|probe| probe.get().copied()))
            .or(udp_peer);
        // Never turn a UDP bind or its optional peer into a legacy TCP agent
        // identity. UDP agent/automation provisioning requires its own scope.
        let identity =
            if echo.is_some() || rfc || matches!(kind, TransportType::Rtt | TransportType::Udp) {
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
            udp_local,
            rtt_channels: rtt_catalog.and_then(|catalog| catalog.get().cloned()),
            rtt_recording_id,
            identity,
            mqtt_ready,
            mqtt_version,
            diagnostic_domain,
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
        let stream_kind = match ready.kind {
            TransportType::Mqtt => "mqtt",
            TransportType::Rtt => "rtt",
            TransportType::Udp => "udp",
            _ => "tcp",
        };
        let typed = ready.handle.is_typed_sealed();
        self.devices.register_opened(key, ready.handle);
        let mut stream = PlainStream::new(stream_kind, ready.started);
        use crate::protocol_csv::naming::{compact_recording_id, endpoint_recording_id};
        stream.csv_connection_id = match ready.kind {
            TransportType::Rtt => ready
                .rtt_recording_id
                .as_deref()
                .and_then(compact_recording_id)
                .or_else(|| {
                    ready
                        .peer_endpoint
                        .and_then(|peer| endpoint_recording_id(&peer.to_string()))
                        .and_then(|v| compact_recording_id(&format!("RTT-{v}-up0")))
                }),
            TransportType::Udp => ready
                .peer_endpoint
                .or(ready.udp_local)
                .and_then(|peer| endpoint_recording_id(&peer.to_string())),
            TransportType::Tcp | TransportType::Mqtt => endpoint_recording_id(&ready.endpoint)
                .or_else(|| {
                    ready
                        .peer_endpoint
                        .and_then(|peer| endpoint_recording_id(&peer.to_string()))
                }),
            _ => None,
        };

        if typed {
            stream.protocol = &binding::RAW;
        }

        stream.diagnostic_domain = ready.diagnostic_domain;
        if ready.kind == TransportType::Udp {
            stream.udp_multi_source = self
                .devices
                .capabilities(key.session_id)
                .is_some_and(|c| c.rx == crate::Route::Default);
        }
        self.connections.insert(
            key.session_id,
            Connection::Hardware {
                generation: Arc::new(AtomicU64::new(0)),
                stream,
            },
        );
        if let Some(identity) = ready.identity {
            self.automation_devices.insert(key.session_id, identity);
        }
        if let Some(metadata) = ready.mqtt_ready {
            self.mqtt_views.connected(key, metadata, ready.mqtt_version);
        }
        self.publish_connected(key.session_id, ready.kind);
        Ok(key)
    }

    pub fn request_disconnect(&mut self, key: SessionKey) -> Result<(), Error> {
        if self.devices.key(key.session_id) != Some(key) {
            return Err(Error::Disconnected(key.session_id));
        }
        self.cancel_modbus_write_for(key);
        self.cancel_rtt_reset_for(key);
        if let Some(Connection::Hardware { stream, .. }) = self.connections.get_mut(&key.session_id)
        {
            stream
                .history
                .transactions
                .modbus
                .begin_local_disconnect(Instant::now());
        }
        self.devices.disconnect(key.session_id)
    }
}

/// The listener is not a stream. Send and recording target a concrete accepted peer.
pub const TCP_LISTENER_MAX_PEERS: usize = 8;
const TCP_LISTENER_MAX: usize = 4;
// The Lua host issues at most 64 provisioned device IDs in one run. Keep
// exact close rights for all granted peers even after their sockets retire.
const LUA_TCP_PEER_GRANT_MAX: usize = 64;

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
    lua: bool,
    lua_peer_grants: Vec<SessionKey>,
}

/// A single arrival from a Lua-owned listener. Preparing the adopted
/// transport can block on the device worker; never do that on GPUI.
pub(super) struct LuaAcceptedSocket {
    listener: u64,
    stream: TcpStream,
    endpoint: SocketAddr,
    watermark: Instant,
}

pub(super) struct LuaPreparedTcpPeer {
    listener: u64,
    ready: PreparedNetwork,
}

impl LuaAcceptedSocket {
    pub(super) fn prepare(self) -> io::Result<LuaPreparedTcpPeer> {
        let handle = TcpTransport::adopt(self.stream)
            .and_then(|tcp| DeviceHandle::open(TransportSession::from(tcp)))?;
        Ok(LuaPreparedTcpPeer {
            listener: self.listener,
            ready: PreparedNetwork {
                handle,
                kind: TransportType::Tcp,
                started: self.watermark,
                endpoint: self.endpoint.to_string(),
                peer_endpoint: Some(self.endpoint),
                udp_local: None,
                rtt_channels: None,
                rtt_recording_id: None,
                identity: None,
                mqtt_ready: None,
                mqtt_version: MqttVersion::V311,
                diagnostic_domain: janus_core::diagnostic::Domain::Tcp,
            },
        })
    }
}

#[derive(Default)]
pub(super) struct TcpListeners {
    next: u64,
    listeners: std::collections::BTreeMap<u64, Listener>,
}

#[test]
fn listener_without_session_blocks_restart_until_stopped() {
    let mut app = AppService::with_mode(ServiceMode::Hardware);
    assert!(app.idle_for_restart());
    let listener = app
        .start_tcp_listener("127.0.0.1:0".parse().unwrap())
        .unwrap();
    assert!(!app.idle_for_restart());
    app.stop_tcp_listener(listener.id).unwrap();
    assert!(app.idle_for_restart());
}

#[test]
fn duplicate_listener_reports_address_in_use() {
    let mut app = AppService::with_mode(ServiceMode::Hardware);
    let first = app
        .start_tcp_listener("127.0.0.1:0".parse().unwrap())
        .unwrap();
    let failure = app.start_tcp_listener_detailed(first.endpoint).unwrap_err();
    assert!(app.tcp_listener_status(first.id).is_some());
    assert_eq!(failure, ListenerStartReason::AddressInUse);
}

/// Stable, user-presentable failure class; never contains OS messages or paths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ListenerStartReason {
    InvalidAddress,
    InvalidPort,
    AddressInUse,
    AddressUnavailable,
    PermissionDenied,
    Capacity,
    InvalidSerialSettings,
    SerialPortLeased,
    SerialPortUnavailable,
    SerialScanFailed,
    Other,
}

#[derive(Debug)]
struct StartFailure {
    reason: ListenerStartReason,
    legacy: Error,
}

impl StartFailure {
    fn new(reason: ListenerStartReason, legacy: Error) -> Self {
        Self { reason, legacy }
    }
    fn invalid(reason: ListenerStartReason, detail: &'static str) -> Self {
        Self::new(reason, Error::InvalidConfiguration(detail.into()))
    }
    fn socket_kind(kind: io::ErrorKind) -> ListenerStartReason {
        match kind {
            io::ErrorKind::AddrInUse => ListenerStartReason::AddressInUse,
            io::ErrorKind::AddrNotAvailable => ListenerStartReason::AddressUnavailable,
            io::ErrorKind::PermissionDenied => ListenerStartReason::PermissionDenied,
            _ => ListenerStartReason::Other,
        }
    }
}

fn listener_missing() -> Error {
    Error::InvalidConfiguration("unknown TCP listener".into())
}

fn listener_io(e: io::Error) -> Error {
    Error::Operation(format!("TCP listener: {e}"))
}

impl AppService {
    pub fn start_tcp_listener(&mut self, addr: SocketAddr) -> Result<TcpListenerStatus, Error> {
        self.start_tcp_listener_inner(addr, false)
            .map_err(|e| e.legacy)
    }

    pub fn start_tcp_listener_detailed(
        &mut self,
        addr: SocketAddr,
    ) -> Result<TcpListenerStatus, ListenerStartReason> {
        self.start_tcp_listener_inner(addr, false)
            .map_err(|e| e.reason)
    }

    pub(super) fn start_lua_tcp_listener(
        &mut self,
        addr: SocketAddr,
    ) -> Result<TcpListenerStatus, ListenerStartReason> {
        self.start_tcp_listener_inner(addr, true)
            .map_err(|e| e.reason)
    }

    fn start_tcp_listener_inner(
        &mut self,
        addr: SocketAddr,
        lua: bool,
    ) -> Result<TcpListenerStatus, StartFailure> {
        use ListenerStartReason as Reason;
        if self.mode != ServiceMode::Hardware {
            return Err(StartFailure::invalid(
                Reason::Other,
                "requires hardware mode",
            ));
        }
        let ip = addr.ip().to_canonical();
        if ip.is_unspecified() || ip.is_multicast() || ip == std::net::Ipv4Addr::BROADCAST {
            return Err(StartFailure::invalid(
                Reason::InvalidAddress,
                "TCP listener needs a concrete unicast address",
            ));
        }
        if self.tcp_listeners.listeners.len() >= TCP_LISTENER_MAX {
            return Err(StartFailure::invalid(
                Reason::Capacity,
                "TCP listener limit reached",
            ));
        }
        let socket = TcpListener::bind(addr)
            .map_err(|e| StartFailure::new(StartFailure::socket_kind(e.kind()), listener_io(e)))?;
        let startup_io = |e| StartFailure::new(Reason::Other, listener_io(e));
        socket.set_nonblocking(true).map_err(startup_io)?;
        let endpoint = socket.local_addr().map_err(startup_io)?;
        let id = self
            .tcp_listeners
            .next
            .checked_add(1)
            .ok_or_else(|| StartFailure::new(Reason::Capacity, listener_missing()))?;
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
                lua,
                lua_peer_grants: Vec::new(),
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
        if !self
            .tcp_listeners
            .listeners
            .get(&id)
            .is_some_and(|listener| !listener.lua)
        {
            return Err(listener_missing());
        }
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
                udp_local: None,
                rtt_channels: None,
                rtt_recording_id: None,
                // Ephemeral remote ports cannot identify a durable automation target.
                identity: None,
                mqtt_ready: None,
                mqtt_version: MqttVersion::V311,
                diagnostic_domain: janus_core::diagnostic::Domain::Tcp,
            })?;
            let peer = TcpAcceptedPeer { session, endpoint };
            listener.status.peers.push(peer);
            accepted.push(peer);
        }
        Ok(accepted)
    }

    /// Admit only one pending peer per explicit Lua accept. The run state
    /// serializes requests; this method leaves all transport startup off GPUI.
    pub(super) fn accept_lua_tcp_socket(
        &mut self,
        id: u64,
    ) -> Result<Option<LuaAcceptedSocket>, &'static str> {
        let listener = self
            .tcp_listeners
            .listeners
            .get_mut(&id)
            .filter(|listener| listener.lua)
            .ok_or("TCP listener unavailable")?;
        if listener.lua_peer_grants.len() >= LUA_TCP_PEER_GRANT_MAX {
            return Err("TCP listener grant capacity reached");
        }
        listener
            .status
            .peers
            .retain(|peer| self.devices.key(peer.session.session_id) == Some(peer.session));
        if listener.status.peers.len() >= TCP_LISTENER_MAX_PEERS {
            return Err("TCP listener peer capacity reached");
        }
        match listener.socket.accept() {
            Ok((stream, endpoint)) => Ok(Some(LuaAcceptedSocket {
                listener: id,
                stream,
                endpoint,
                watermark: Instant::now(),
            })),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock
                        | io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::Interrupted
                ) =>
            {
                Ok(None)
            }
            Err(_) => Err("TCP accept failed"),
        }
    }

    pub(super) fn attach_lua_tcp_peer(
        &mut self,
        listener: u64,
        prepared: LuaPreparedTcpPeer,
    ) -> Result<(TcpAcceptedPeer, crate::automation::ExternalHost), &'static str> {
        let current = self
            .tcp_listeners
            .listeners
            .get(&listener)
            .filter(|row| row.lua && prepared.listener == listener)
            .ok_or("TCP listener unavailable")?;
        if current.lua_peer_grants.len() >= LUA_TCP_PEER_GRANT_MAX {
            return Err("TCP listener grant capacity reached");
        }
        if current.status.peers.len() >= TCP_LISTENER_MAX_PEERS || self.next_device_id == u64::MAX {
            return Err("TCP listener peer capacity reached");
        }
        let endpoint = prepared.ready.peer_endpoint.ok_or("TCP peer unavailable")?;
        let watermark = prepared.ready.started;
        let session = self
            .attach_network(prepared.ready)
            .map_err(|_| "TCP peer unavailable")?;
        let peer = TcpAcceptedPeer { session, endpoint };
        self.tcp_listeners
            .listeners
            .get_mut(&listener)
            .expect("listener retained through attachment")
            .status
            .peers
            .push(peer);

        // The ready worker may already hold a remote banner in its event
        // queue. Reserve before the application next drains it, using the
        // authorized accept time rather than the later UI handoff time.
        let batch = vec![(
            session,
            crate::SendRequest::bytes(Vec::new()),
            crate::Route::Default,
        )];
        match self.automation_external_batch(batch, watermark) {
            Ok(mut hosts) => {
                self.tcp_listeners
                    .listeners
                    .get_mut(&listener)
                    .expect("listener retained through reservation")
                    .lua_peer_grants
                    .push(session);
                Ok((peer, hosts.pop().expect("one reserved TCP peer")))
            }
            Err(_) => {
                let _ = self.request_disconnect(session);
                Err("TCP peer automation unavailable")
            }
        }
    }

    pub(super) fn close_lua_tcp_peer(
        &mut self,
        listener: u64,
        session: SessionKey,
    ) -> Result<(), &'static str> {
        if !self
            .tcp_listeners
            .listeners
            .get(&listener)
            .is_some_and(|row| row.lua && row.lua_peer_grants.contains(&session))
        {
            return Err("TCP peer not owned by listener");
        }
        if self.session_key(session.session_id) != Some(session) {
            // It was this listener's peer. Remote EOF (or an earlier close)
            // already retired it; do not touch any successor epoch.
            return Ok(());
        }
        self.request_disconnect(session)
            .map_err(|_| "TCP peer unavailable")
    }

    pub fn stop_tcp_listener(&mut self, id: u64) -> Result<(), Error> {
        self.stop_tcp_listener_inner(id, false)
    }

    pub(super) fn stop_lua_tcp_listener(&mut self, id: u64) -> Result<(), Error> {
        self.stop_tcp_listener_inner(id, true)
    }

    fn stop_tcp_listener_inner(&mut self, id: u64, lua: bool) -> Result<(), Error> {
        if !self
            .tcp_listeners
            .listeners
            .get(&id)
            .is_some_and(|listener| listener.lua == lua)
        {
            return Err(listener_missing());
        }
        let Listener { socket, status, .. } = self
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

use janus_transports::rfc2217::Rfc2217Server;
pub use janus_transports::rfc2217::ServerStatus as Rfc2217ServerState;

const RFC2217_SERVER_MAX: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rfc2217ServerStatus {
    pub id: u64,
    pub endpoint: SocketAddr,
    pub serial_path: String,
    pub state: Rfc2217ServerState,
    pub last_error: Option<String>,
    pub peer: Option<SocketAddr>,
}

struct ManagedRfc2217Server {
    server: Rfc2217Server,
    serial_path: String,
    lease_key: String,
}

#[derive(Default)]
pub(super) struct Rfc2217Servers {
    next: u64,
    servers: std::collections::BTreeMap<u64, ManagedRfc2217Server>,
}

pub(super) fn serial_lease_key(path: &str) -> String {
    // Windows COM namespace aliases name the same exclusive device.
    if cfg!(windows) {
        let path = path
            .strip_prefix(r"\\.\")
            .or_else(|| path.strip_prefix(r"\\?\"))
            .unwrap_or(path);
        let name = path.strip_suffix(':').unwrap_or(path);
        return name.to_ascii_uppercase();
    }
    std::fs::canonicalize(path).map_or_else(
        |_| path.to_owned(),
        |canonical| canonical.to_string_lossy().into_owned(),
    )
}

fn rfc_server_missing() -> Error {
    Error::InvalidConfiguration("unknown RFC 2217 server".into())
}

fn rfc_server_io(e: io::Error) -> Error {
    Error::Operation(format!("RFC 2217 server: {e}"))
}

impl AppService {
    /// Include pending transport handles and listener-only sessions, not merely
    /// connected tabs visible to the UI.
    pub fn idle_for_restart(&self) -> bool {
        self.connections.is_empty()
            && self.devices.connected_ids().is_empty()
            && self.mqtt_sessions.is_empty()
            && self.recordings.values().all(|r| r.done())
            && self.csv_monitors.values().all(|m| m.finished())
            && self.tcp_listeners.listeners.is_empty()
            && self.rfc2217_servers.servers.is_empty()
            && self.modbus_simulator.is_none()
            && self.modbus_pending_write().is_none()
            && !self.automation.any_active()
            && self.rtt_resets_idle()
    }
    pub(super) fn ensure_serial_not_bridged(&self, path: &str) -> Result<(), Error> {
        if self.rfc2217_servers.servers.is_empty() {
            return Ok(());
        }
        let key = serial_lease_key(path);
        if self
            .rfc2217_servers
            .servers
            .values()
            .any(|srv| srv.lease_key == key)
        {
            return Err(Error::InvalidConfiguration(
                "serial port reserved by an RFC 2217 server".into(),
            ));
        }
        Ok(())
    }

    /// A preview cannot prove a raw alias names a different endpoint. Refuse
    /// while a same-port or unrecognized path already has a logical lease.
    #[cfg(all(windows, feature = "mcp-local-dev"))]
    pub(super) fn any_rfc_uart_lease(&self, clashes: impl Fn(&str) -> bool) -> bool {
        self.rfc2217_servers
            .servers
            .values()
            .any(|srv| clashes(&srv.lease_key))
    }

    pub fn start_rfc2217_server(
        &mut self,
        bind: SocketAddr,
        serial: janus_core::ConnectParams,
    ) -> Result<Rfc2217ServerStatus, Error> {
        self.start_rfc2217_server_with(bind, serial, Rfc2217Server::start)
            .map_err(|e| e.legacy)
    }

    pub fn start_rfc2217_server_detailed(
        &mut self,
        bind: SocketAddr,
        serial: janus_core::ConnectParams,
    ) -> Result<Rfc2217ServerStatus, ListenerStartReason> {
        self.start_rfc2217_server_with(bind, serial, Rfc2217Server::start)
            .map_err(|e| e.reason)
    }

    fn start_rfc2217_server_with(
        &mut self,
        bind: SocketAddr,
        serial: janus_core::ConnectParams,
        launch: impl FnOnce(SocketAddr, janus_transports::SerialConfig) -> io::Result<Rfc2217Server>,
    ) -> Result<Rfc2217ServerStatus, StartFailure> {
        use ListenerStartReason as Reason;
        if self.mode != ServiceMode::Hardware {
            return Err(StartFailure::invalid(
                Reason::Other,
                "requires hardware mode",
            ));
        }
        let ip = bind.ip().to_canonical();
        if ip.is_unspecified() || ip.is_multicast() || ip == std::net::Ipv4Addr::BROADCAST {
            return Err(StartFailure::invalid(
                Reason::InvalidAddress,
                "RFC 2217 server needs a concrete unicast address",
            ));
        }
        super::validate_params(&serial)
            .map_err(|e| StartFailure::new(Reason::InvalidSerialSettings, e))?;
        self.ensure_serial_not_bridged(&serial.port_name)
            .map_err(|e| StartFailure::new(Reason::SerialPortLeased, e))?;
        #[cfg(all(windows, feature = "mcp-local-dev"))]
        self.ensure_mcp_uart_reservation_free()
            .map_err(|e| StartFailure::new(Reason::SerialPortLeased, e))?;
        let lease_key = serial_lease_key(&serial.port_name);
        if self.automation_devices.iter().any(|(&id, identity)| {
            use crate::automation_plans::DeviceIdentity;
            matches!(identity, DeviceIdentity::Uart { port } if serial_lease_key(port) == lease_key)
                && self.session_key(id).is_some()
        }) {
            return Err(StartFailure::invalid(
                Reason::SerialPortLeased,
                "serial port already owned by a Janus session",
            ));
        }
        if self.rfc2217_servers.servers.len() >= RFC2217_SERVER_MAX {
            return Err(StartFailure::invalid(
                Reason::Capacity,
                "RFC 2217 server limit reached",
            ));
        }
        let id = self
            .rfc2217_servers
            .next
            .checked_add(1)
            .ok_or_else(|| StartFailure::new(Reason::Capacity, rfc_server_missing()))?;
        // Startup binds and spawns the owner; the backend opens the serial
        // endpoint only after a negotiated client arrives. AppService is
        // exclusively borrowed until the lease is published below.
        let serial_path = serial.port_name;
        let server = launch(
            bind,
            janus_transports::SerialConfig {
                port_name: serial_path.clone(),
                baud_rate: serial.baud_rate,
                parity: serial.parity,
                data_bits: serial.data_bits,
                stop_bits: serial.stop_bits,
                flow_control: serial.flow_control,
            },
        )
        .map_err(|e| StartFailure::new(StartFailure::socket_kind(e.kind()), rfc_server_io(e)))?;
        self.rfc2217_servers.next = id;
        let status = Rfc2217ServerStatus {
            id,
            endpoint: server.local_addr(),
            serial_path: serial_path.clone(),
            state: server.status(),
            last_error: server.last_error(),
            peer: server.peer_addr(),
        };
        self.rfc2217_servers.servers.insert(
            id,
            ManagedRfc2217Server {
                server,
                serial_path,
                lease_key,
            },
        );
        Ok(status)
    }

    pub fn rfc2217_server_status(&self, id: u64) -> Option<Rfc2217ServerStatus> {
        let server = self.rfc2217_servers.servers.get(&id)?;
        Some(Rfc2217ServerStatus {
            id,
            endpoint: server.server.local_addr(),
            serial_path: server.serial_path.clone(),
            state: server.server.status(),
            last_error: server.server.last_error(),
            peer: server.server.peer_addr(),
        })
    }

    pub fn stop_rfc2217_server(&mut self, id: u64) -> Result<(), Error> {
        let mut managed = self
            .rfc2217_servers
            .servers
            .remove(&id)
            .ok_or_else(rfc_server_missing)?;
        // Even a worker error is reported only after join; no serial lease survives.
        managed.server.stop().map_err(rfc_server_io)
    }
}

#[cfg(test)]
mod rfc_server_tests {
    use super::*;
    use janus_transports::rfc2217::{Command, Rfc2217Client, SerialEndpoint};
    use janus_transports::session::{Event, SendRequest, Transport as _};
    use std::{
        collections::VecDeque,
        io::{Read, Write},
        sync::atomic::AtomicUsize,
    };

    #[derive(Default)]
    struct FakeSerial(VecDeque<u8>);

    impl Read for FakeSerial {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.0.is_empty() {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            self.0.read(buf)
        }
    }

    impl Write for FakeSerial {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.extend(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    impl SerialEndpoint for FakeSerial {
        fn command(&mut self, request: Command) -> io::Result<Option<Command>> {
            Ok(Some(request))
        }
    }

    #[test]
    fn rfc_start_keeps_bind_error_distinct_from_deferred_serial_open() {
        let bind = "127.0.0.1:0".parse().unwrap();
        let mut app = AppService::with_mode(ServiceMode::Hardware);
        let serial = ConnectParams {
            port_name: "JANUS-FAKE".into(),
            ..Default::default()
        };
        for (kind, expected) in [
            (io::ErrorKind::AddrInUse, ListenerStartReason::AddressInUse),
            (
                io::ErrorKind::AddrNotAvailable,
                ListenerStartReason::AddressUnavailable,
            ),
            (
                io::ErrorKind::PermissionDenied,
                ListenerStartReason::PermissionDenied,
            ),
        ] {
            let error = app
                .start_rfc2217_server_with(bind, serial.clone(), |_, _| Err(io::Error::from(kind)))
                .unwrap_err();
            assert_eq!(error.reason, expected);
        }
        assert!(app.ensure_serial_not_bridged(&serial.port_name).is_ok());
    }

    #[test]
    fn rfc_server_leases_exact_serial_path_and_bridges_only_after_negotiation() {
        let bind = "127.0.0.1:0".parse().unwrap();
        let mut app = AppService::new();
        let params = ConnectParams {
            port_name: "JANUS-RFC-FAKE".to_owned(),
            ..Default::default()
        };
        let count = Arc::new(AtomicUsize::new(0));
        let factories = count.clone();
        let status = app
            .start_rfc2217_server_with(bind, params.clone(), move |bind, serial| {
                assert_eq!(serial.port_name, "JANUS-RFC-FAKE");
                Rfc2217Server::start_with(bind, move || {
                    factories.fetch_add(1, Ordering::Relaxed);
                    Ok(Box::<FakeSerial>::default())
                })
            })
            .unwrap();
        assert_eq!(status.state, Rfc2217ServerState::Listening);
        assert_eq!(count.load(Ordering::Relaxed), 0);
        assert_eq!(
            app.start_rfc2217_server_with(bind, params.clone(), |_, _| {
                panic!("duplicate serial lease must not launch")
            })
            .unwrap_err()
            .reason,
            ListenerStartReason::SerialPortLeased
        );
        assert!(matches!(
            app.connect(params.clone()),
            Err(Error::InvalidConfiguration(_))
        ));
        assert!(app.ensure_serial_not_bridged("OTHER-FAKE").is_ok());
        assert!(
            app.start_rfc2217_server_with("0.0.0.0:0".parse().unwrap(), params.clone(), |_, _| {
                panic!("wildcard bind must not launch")
            })
            .is_err()
        );

        let mut client =
            TransportSession::from(Rfc2217Client::new(status.endpoint, params.clone()).unwrap());
        let events = client.take_events().unwrap();
        client.open().unwrap();
        let wait = Duration::from_secs(5);
        assert_eq!(events.recv_timeout(wait).unwrap(), Event::Opening);
        assert_eq!(events.recv_timeout(wait).unwrap(), Event::Opened);
        assert_eq!(count.load(Ordering::Relaxed), 1);
        let connected = app.rfc2217_server_status(status.id).unwrap();
        assert_eq!(connected.state, Rfc2217ServerState::Connected);
        assert!(connected.peer.unwrap().ip().is_loopback());
        assert!(
            app.protocol_bindings().is_empty(),
            "server cable does not register as a Janus capture target"
        );
        client.send(SendRequest::bytes(vec![1, 255, 7])).unwrap();
        let until = Instant::now() + wait;
        let mut incoming = Vec::new();
        while incoming.len() < 3 {
            if let Event::Data {
                packet,
                request_id: None,
            } = events
                .recv_timeout(until.saturating_duration_since(Instant::now()))
                .unwrap()
            {
                incoming.extend_from_slice(&packet.payload);
            }
        }
        assert_eq!(incoming, [1, 255, 7]);
        app.stop_rfc2217_server(status.id).unwrap();
        assert!(app.rfc2217_server_status(status.id).is_none());
        assert!(TcpListener::bind(status.endpoint).is_ok());
        assert!(app.ensure_serial_not_bridged(&params.port_name).is_ok());
    }

    #[test]
    fn rfc_server_never_starts_when_an_app_session_owns_the_path() {
        let mut app = AppService::new();
        let key = app
            .attach_network(NetworkTarget::LocalEcho.open().unwrap())
            .unwrap();
        let params = ConnectParams {
            port_name: "JANUS-OWNED-FAKE".to_owned(),
            ..Default::default()
        };
        app.automation_devices.insert(
            key.session_id,
            crate::automation::serial_identity(&params.port_name),
        );
        let result =
            app.start_rfc2217_server_with("127.0.0.1:0".parse().unwrap(), params, |_, _| {
                panic!("existing ordinary serial session owns the leased path")
            });
        assert_eq!(
            result.unwrap_err().reason,
            ListenerStartReason::SerialPortLeased
        );
        app.disconnect(key.session_id).unwrap();
    }
}
