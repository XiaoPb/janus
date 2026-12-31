//! Both TCP and TLS use the same MQTT state machine. The session worker
//! is the only writer. A partially read packet survives intervening commands.
use super::qos::{Inflight, Kind, MqttQos, Pending, Progress, ReplyKind};
use super::v5;
use super::websocket;
use super::{
    ClientIdLease, INPUT, INVALID, LIMIT, Mqtt311Options, MqttConnAck, MqttReady, valid_topic,
};
use crate::{
    TransportError,
    session::{Boundary, Capabilities, Command, Output, Route, Session},
};
use bytes::{Bytes, BytesMut};
use rumqttc::mqttbytes::{
    QoS,
    v4::{
        Connect, ConnectReturnCode, Packet, PubAck, PubComp, PubRec, PubRel, Publish, Subscribe,
        SubscribeReasonCode, Unsubscribe,
    },
};
use std::{
    io::{self, ErrorKind},
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
    time::{Instant, timeout, timeout_at},
};

enum Endpoint {
    Tcp(SocketAddr),
    Host(String, u16),
    Tls {
        host: String,
        port: u16,
        ca: PathBuf,
    },
    WebSocket {
        host: String,
        port: u16,
        uri: tokio_tungstenite::tungstenite::http::Uri,
        ca: Option<PathBuf>,
    },
}
impl Endpoint {
    fn verified_tls(&self) -> bool {
        matches!(self, Self::Tls { .. } | Self::WebSocket { ca: Some(_), .. })
    }
}

pub fn session(addr: SocketAddr, id: &str, limit: Duration) -> Session {
    build(
        Endpoint::Tcp(addr),
        Mqtt311Options::legacy(id.into()),
        limit,
        MqttReady::default(),
        false,
    )
}

/// Plain TCP is selected explicitly; a TLS failure never falls back to this endpoint.
pub fn tcp_session(host: &str, port: u16, id: &str, limit: Duration) -> Session {
    build(
        Endpoint::Host(host.to_owned(), port),
        Mqtt311Options::legacy(id.into()),
        limit,
        MqttReady::default(),
        false,
    )
}

/// Verify the TLS peer's DNS name and certificate using only the selected PEM roots.
pub fn tls_session(host: &str, port: u16, id: &str, ca: &Path, limit: Duration) -> Session {
    build(
        Endpoint::Tls {
            host: host.into(),
            port,
            ca: ca.into(),
        },
        Mqtt311Options::legacy(id.into()),
        limit,
        MqttReady::default(),
        false,
    )
}

/// Explicit TCP. Credentials require an explicit opt-in before any connection.
pub fn tcp_session_with_options(
    host: &str,
    port: u16,
    options: Mqtt311Options,
    limit: Duration,
) -> io::Result<(Session, MqttReady)> {
    configured(Endpoint::Host(host.into(), port), options, limit)
}
/// Explicit TLS with a caller-supplied CA, never a plaintext fallback.
pub fn tls_session_with_options(
    host: &str,
    port: u16,
    ca: &Path,
    options: Mqtt311Options,
    limit: Duration,
) -> io::Result<(Session, MqttReady)> {
    configured(
        Endpoint::Tls {
            host: host.into(),
            port,
            ca: ca.into(),
        },
        options,
        limit,
    )
}
fn configured(
    endpoint: Endpoint,
    options: Mqtt311Options,
    limit: Duration,
) -> io::Result<(Session, MqttReady)> {
    validate_timeout(limit)?;
    if options.mqtt5_session() != (0, false) {
        return Err(io::Error::new(
            INPUT,
            "MQTT 5 session options require MQTT 5",
        ));
    }
    options.connect(endpoint.verified_tls())?;
    let ready = MqttReady::default();
    Ok((build(endpoint, options, limit, ready.clone(), false), ready))
}
/// Explicit MQTT 5 over TCP with optional broker expiry and in-process recovery.
pub fn tcp_session_v5(
    host: &str,
    port: u16,
    options: Mqtt311Options,
    limit: Duration,
) -> io::Result<(Session, MqttReady)> {
    configured_v5(Endpoint::Host(host.into(), port), options, limit)
}

/// Explicit MQTT 5 over TLS using the selected certificate roots, with no downgrade.
pub fn tls_session_v5(
    host: &str,
    port: u16,
    ca: &Path,
    options: Mqtt311Options,
    limit: Duration,
) -> io::Result<(Session, MqttReady)> {
    configured_v5(
        Endpoint::Tls {
            host: host.into(),
            port,
            ca: ca.into(),
        },
        options,
        limit,
    )
}

fn websocket_endpoint(
    host: &str,
    port: u16,
    path: &str,
    ca: Option<&Path>,
) -> io::Result<Endpoint> {
    Ok(Endpoint::WebSocket {
        host: host.into(),
        port,
        uri: websocket::uri(host, port, path, ca.is_some())?,
        ca: ca.map(Path::to_owned),
    })
}

/// Explicit MQTT 3.1.1 over WS. The path is an HTTP origin-form path.
pub fn ws_session_with_options(
    host: &str,
    port: u16,
    path: &str,
    options: Mqtt311Options,
    limit: Duration,
) -> io::Result<(Session, MqttReady)> {
    configured(websocket_endpoint(host, port, path, None)?, options, limit)
}
/// Explicit MQTT 3.1.1 over WSS, verifying the caller-supplied CA and host.
pub fn wss_session_with_options(
    host: &str,
    port: u16,
    path: &str,
    ca: &Path,
    options: Mqtt311Options,
    limit: Duration,
) -> io::Result<(Session, MqttReady)> {
    configured(
        websocket_endpoint(host, port, path, Some(ca))?,
        options,
        limit,
    )
}
/// Explicit MQTT 5 over WS with the same session policy as MQTT 5 over TCP.
pub fn ws_session_v5(
    host: &str,
    port: u16,
    path: &str,
    options: Mqtt311Options,
    limit: Duration,
) -> io::Result<(Session, MqttReady)> {
    configured_v5(websocket_endpoint(host, port, path, None)?, options, limit)
}
/// Explicit MQTT 5 over WSS, verifying the caller-supplied CA and host.
pub fn wss_session_v5(
    host: &str,
    port: u16,
    path: &str,
    ca: &Path,
    options: Mqtt311Options,
    limit: Duration,
) -> io::Result<(Session, MqttReady)> {
    configured_v5(
        websocket_endpoint(host, port, path, Some(ca))?,
        options,
        limit,
    )
}

fn configured_v5(
    endpoint: Endpoint,
    options: Mqtt311Options,
    limit: Duration,
) -> io::Result<(Session, MqttReady)> {
    validate_timeout(limit)?;
    let hello = options.connect(endpoint.verified_tls())?;
    if options.recover_in_process() {
        return Err(io::Error::new(
            INPUT,
            "use MQTT 5 session recovery options for MQTT 5",
        ));
    }
    if !hello.clean_session && options.mqtt5_session().0 == 0 {
        return Err(io::Error::new(
            INPUT,
            "MQTT 5 Clean Start off requires a nonzero Session Expiry Interval",
        ));
    }
    v5::encode_connect(hello, options.mqtt5_session().0)?;
    let ready = MqttReady::default();
    Ok((build(endpoint, options, limit, ready.clone(), true), ready))
}

fn validate_timeout(limit: Duration) -> io::Result<()> {
    if limit.is_zero() || limit > Duration::from_secs(300) {
        return Err(io::Error::new(INPUT, "invalid MQTT timeout"));
    }
    Ok(())
}
fn build(
    endpoint: Endpoint,
    options: Mqtt311Options,
    limit: Duration,
    ready: MqttReady,
    mqtt5: bool,
) -> Session {
    Session::new(
        Capabilities {
            boundary: Boundary::Message,
            rx: Route::Default,
            tx: Route::Default,
            topics: true,
        },
        move |commands, out| {
            ready.set(None);
            let run = || -> io::Result<()> {
                validate_timeout(limit)?;
                let hello = options.connect(endpoint.verified_tls())?;
                let (requested_expiry, recovery) = if mqtt5 {
                    options.mqtt5_session()
                } else {
                    (0, options.recover_in_process())
                };
                // Outlives the runtime/socket and every recovery attempt.
                let _lease = ClientIdLease::acquire(options.client_id(), recovery)?;
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                let target = Target::new(&endpoint)?;
                rt.block_on(run_session(
                    &target,
                    hello,
                    Cycle {
                        limit,
                        dial_scope: options.dial_scope(),
                        commands: &commands,
                        out: &out,
                        ready: &ready,
                        recover: recovery,
                        mqtt5,
                        requested_expiry,
                        effective_expiry: requested_expiry,
                        acknowledged: false,
                        flights: Inflight::default(),
                    },
                ))
            };
            run().map_err(transport_error)
        },
    )
    .with_mqtt5(mqtt5)
}

trait WireIo: AsyncRead + AsyncWrite + Unpin {}
impl<T: AsyncRead + AsyncWrite + Unpin> WireIo for T {}
type Stream = Box<dyn WireIo>;
enum Target<'a> {
    Socket(SocketAddr),
    Host(&'a str, u16),
    Tls {
        host: &'a str,
        port: u16,
        name: rustls::pki_types::ServerName<'static>,
        connector: tokio_rustls::TlsConnector,
    },
    WebSocket {
        host: &'a str,
        port: u16,
        uri: &'a tokio_tungstenite::tungstenite::http::Uri,
        tls: Option<(
            rustls::pki_types::ServerName<'static>,
            tokio_rustls::TlsConnector,
        )>,
    },
}
impl<'a> Target<'a> {
    fn new(endpoint: &'a Endpoint) -> io::Result<Self> {
        Ok(match endpoint {
            Endpoint::Tcp(addr) if addr.port() != 0 => Self::Socket(*addr),
            Endpoint::Host(host, port) if *port != 0 && !host.trim().is_empty() => {
                Self::Host(host, *port)
            }
            Endpoint::Tls { host, port, ca } if *port != 0 => Self::Tls {
                host,
                port: *port,
                name: rustls::pki_types::ServerName::try_from(host.clone())
                    .map_err(|e| io::Error::new(INPUT, e))?,
                connector: tls_connector(ca)?,
            },
            Endpoint::WebSocket {
                host,
                port,
                uri,
                ca,
            } => {
                let tls = match ca {
                    Some(ca) => Some((
                        rustls::pki_types::ServerName::try_from(host.clone())
                            .map_err(|e| io::Error::new(INPUT, e))?,
                        tls_connector(ca)?,
                    )),
                    None => None,
                };
                Self::WebSocket {
                    host,
                    port: *port,
                    uri,
                    tls,
                }
            }
            _ => return Err(INPUT.into()),
        })
    }
    /// Initially resolve the configured hostname as usual. A continuation
    /// must dial the exact established peer, not another DNS answer.
    async fn connect(
        &self,
        limit: Duration,
        pinned: Option<SocketAddr>,
        scope: Option<crate::DialScope>,
    ) -> io::Result<(Stream, SocketAddr)> {
        bounded(limit, async {
            let tcp = if let Some(peer) = pinned {
                if scope.is_some_and(|policy| !policy.allows(peer.ip())) {
                    return Err(ErrorKind::PermissionDenied.into());
                }
                TcpStream::connect(peer).await?
            } else {
                match self {
                    Self::Socket(addr) => {
                        if scope.is_some_and(|policy| !policy.allows(addr.ip())) {
                            return Err(ErrorKind::PermissionDenied.into());
                        }
                        TcpStream::connect(addr).await?
                    }
                    Self::Host(host, port)
                    | Self::Tls { host, port, .. }
                    | Self::WebSocket { host, port, .. } => {
                        if let Some(policy) = scope {
                            let addrs: Vec<_> = tokio::net::lookup_host((*host, *port))
                                .await?
                                .take(32)
                                .filter(|addr| policy.allows(addr.ip()))
                                .collect();
                            if addrs.is_empty() {
                                return Err(ErrorKind::PermissionDenied.into());
                            }
                            TcpStream::connect(addrs.as_slice()).await?
                        } else {
                            TcpStream::connect((*host, *port)).await?
                        }
                    }
                }
            };
            let peer = tcp.peer_addr()?;
            let stream: Stream = match self {
                // Still authenticate the originally selected DNS name and
                // root configuration when dialing the pinned numeric address.
                Self::Tls {
                    name, connector, ..
                } => Box::new(connector.connect(name.clone(), tcp).await?),
                Self::WebSocket { uri, tls, .. } => {
                    let base: Stream = match tls {
                        Some((name, connector)) => {
                            Box::new(connector.connect(name.clone(), tcp).await?)
                        }
                        None => Box::new(tcp),
                    };
                    Box::new(websocket::connect(base, uri).await?)
                }
                _ => Box::new(tcp),
            };
            Ok((stream, peer))
        })
        .await
    }
}

struct Cycle<'a> {
    limit: Duration,
    dial_scope: Option<crate::DialScope>,
    commands: &'a flume::Receiver<Command>,
    out: &'a Output,
    ready: &'a MqttReady,
    recover: bool,
    mqtt5: bool,
    requested_expiry: u32,
    effective_expiry: u32,
    acknowledged: bool,
    flights: Inflight,
}
fn retryable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::UnexpectedEof
            | ErrorKind::ConnectionReset
            | ErrorKind::ConnectionAborted
            | ErrorKind::BrokenPipe
    )
}
async fn stop_requested(out: &Output) {
    while !out.is_closing() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn run_session(target: &Target<'_>, hello: Connect, mut cycle: Cycle<'_>) -> io::Result<()> {
    let (limit, commands, out, ready, recover) = (
        cycle.limit,
        cycle.commands,
        cycle.out,
        cycle.ready,
        cycle.recover,
    );
    let dial = target.connect(limit, None, cycle.dial_scope);
    let (stream, peer) = if cycle.mqtt5 {
        tokio::select! {
            biased;
            _ = stop_requested(out) => return Ok(()),
            result = dial => result?,
        }
    } else {
        dial.await?
    };
    let websocket = matches!(target, Target::WebSocket { .. });
    let result = exchange(stream, hello.clone(), &mut cycle, None, websocket).await;
    let Err(error) = result else { return result };
    if !recover || !cycle.acknowledged || !retryable(&error) || out.is_closing() {
        return Err(error);
    }
    if cycle.mqtt5 && cycle.effective_expiry == 0 {
        return Err(io::Error::other(
            "MQTT 5 broker session expiry is zero; recovery stopped",
        ));
    }
    out.suspend_mqtt_admission(true);
    if cycle.flights.has_ambiguous_filter() {
        return Err(io::Error::other(
            "MQTT subscription outcome unknown; recovery stopped",
        ));
    }
    ready.set(None);
    // Commands admitted before the transport noticed the loss were never
    // written. Fail them rather than surprise-send after a reconnection.
    while let Ok(cmd) = commands.try_recv() {
        let failure = TransportError::Operation("not sent: MQTT recovering".into());
        match cmd {
            Command::Send(id, request) | Command::MqttPublish(id, request, _) => {
                out.sent(id, request, Err(failure))
            }
            #[cfg(feature = "ble-native")]
            Command::GattWrite(id, request, _) => {
                out.sent(id, request, Err(TransportError::Unsupported))
            }
            #[cfg(feature = "ble-native")]
            Command::BleMonitorRead(id, _) => out.completed(id, Err(failure)),
            Command::Subscribe(id, ..)
            | Command::Mqtt5Subscribe(id, ..)
            | Command::Unsubscribe(id, ..)
            | Command::ConfigureSerial(id, _)
            | Command::ConfigureSerialFraming(id, _)
            | Command::SetSerialLine(id, _)
            | Command::ReadSerialLines(id) => out.completed(id, Err(failure)),
            Command::ResetRtt(_, _, _) => {
                return Err(io::Error::other("RTT reset unavailable for MQTT"));
            }
            Command::Close => return Ok(()),
        }
    }
    // One attempt per logical open cycle. A timeout never extends original
    // message deadlines; neither connection nor replay can create new work.
    // As with an ordinary Session, timer progress assumes consumers drain
    // the established bounded event stream (Output applies backpressure).
    let recovery_limit = if cycle.mqtt5 {
        limit.min(Duration::from_secs(u64::from(cycle.effective_expiry)))
    } else {
        limit
    };
    let ceiling = write_deadline(Instant::now(), recovery_limit, cycle.flights.deadline());
    let dial = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        target.connect(limit, Some(peer), cycle.dial_scope).await
    };
    let (stream, _) = tokio::select! {
        biased;
        _=stop_requested(out)=>return Ok(()),
        result=timeout_at(ceiling,dial)=>result.map_err(|_|io::Error::from(ErrorKind::TimedOut))??,
    };
    let mut hello = hello;
    if cycle.mqtt5 {
        hello.clean_session = false;
    }
    exchange(stream, hello, &mut cycle, Some(ceiling), websocket).await
}

fn transport_error(e: io::Error) -> TransportError {
    if let Some(error) = e
        .get_ref()
        .and_then(|source| source.downcast_ref::<TransportError>())
    {
        return error.clone();
    }
    TransportError::Io(e.kind(), e.to_string())
}

fn tls_connector(path: &Path) -> io::Result<tokio_rustls::TlsConnector> {
    let mut pem = io::BufReader::new(std::fs::File::open(path)?);
    let mut roots = rustls::RootCertStore::empty();
    for certificate in rustls_pemfile::certs(&mut pem) {
        roots
            .add(certificate?)
            .map_err(|e| io::Error::new(INVALID, e))?;
    }
    if roots.is_empty() {
        return Err(io::Error::new(
            INVALID,
            "CA file contains no PEM certificates",
        ));
    }
    // Match the workspace's ring backend explicitly, including when another
    // dependency enables a second provider. No custom certificate verifier.
    #[allow(
        deprecated,
        reason = "ring is the workspace TLS provider; no post-quantum algorithms"
    )]
    let provider = rustls::crypto::ring::default_provider();
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config).into())
}

async fn bounded<T>(limit: Duration, future: impl Future<Output = io::Result<T>>) -> io::Result<T> {
    timeout(limit, future)
        .await
        .map_err(|_| io::Error::from(ErrorKind::TimedOut))?
}

async fn frame(
    reader: &mut (impl AsyncRead + Unpin),
    limit: Duration,
    mqtt5: bool,
) -> io::Result<v5::Incoming> {
    // Idle connections wait for a first byte without an artificial timeout.
    let header = reader.read_u8().await?;
    bounded(limit, async {
        let mut header_wire = [0; 4];
        header_wire[0] = header;
        let mut size = 0usize;
        for shift in [0, 7, 14] {
            let byte = reader.read_u8().await?;
            header_wire[1 + shift / 7] = byte;
            size |= usize::from(byte & 127) << shift;
            if size > LIMIT || (shift != 0 && byte == 0) {
                return Err(INVALID.into());
            }
            if byte < 128 {
                let valid = if mqtt5 {
                    match header {
                        0x20 => size >= 3,
                        0x40 | 0x50 | 0x62 | 0x70 => size >= 2,
                        0x90 | 0xb0 => size >= 4,
                        0xd0 => size == 0,
                        0xe0 => true,
                        0x30..=0x3f => valid_publish_header(header),
                        _ => false,
                    }
                } else {
                    match header {
                        0x20 => size == 2,
                        0x40 | 0x50 | 0x62 | 0x70 | 0xb0 => size == 2,
                        0x90 => size == 3,
                        0xd0 => size == 0,
                        0x30..=0x3f => valid_publish_header(header),
                        _ => false,
                    }
                };
                let prefix = 2 + shift / 7;
                if !valid || (mqtt5 && size + prefix > LIMIT) {
                    return Err(INVALID.into());
                }
                let mut wire = BytesMut::with_capacity(size + prefix);
                wire.extend_from_slice(&header_wire[..prefix]);
                wire.resize(size + prefix, 0);
                reader.read_exact(&mut wire[prefix..]).await?;
                if mqtt5 {
                    return v5::decode(wire, prefix);
                }
                // CONNACK permits only bit 0; validate clean-session semantics in exchange.
                if header == 0x20 && wire[prefix] & !1 != 0 {
                    return Err(INVALID.into());
                }
                return Packet::read(&mut wire, LIMIT)
                    .map(v5::Incoming::Shared)
                    .map_err(|e| io::Error::new(INVALID, e));
            }
        }
        Err(INVALID.into())
    })
    .await
}

fn valid_publish_header(header: u8) -> bool {
    let qos = (header >> 1) & 3;
    qos != 3 && (qos != 0 || header & 8 == 0)
}

fn encode(packet: Packet, max_v5: Option<u32>) -> io::Result<BytesMut> {
    if let Some(max) = max_v5 {
        return v5::encode(packet, max);
    }
    let mut wire = BytesMut::new();
    packet
        .write(&mut wire, LIMIT + 4)
        .map_err(|e| io::Error::new(INPUT, e))?;
    Ok(wire)
}

async fn write(
    writer: &mut (impl AsyncWrite + Unpin),
    wire: io::Result<BytesMut>,
    limit: Duration,
    active_deadline: Option<Instant>,
) -> io::Result<()> {
    // Drop the session on an interrupted write: a prefix may already be on
    // the stream. Never resume that packet or account it as successful.
    let deadline = write_deadline(Instant::now(), limit, active_deadline);
    let wire = wire?;
    timeout_at(deadline, async {
        writer.write_all(&wire).await?;
        writer.flush().await
    })
    .await
    .map_err(|_| io::Error::from(ErrorKind::TimedOut))?
}

async fn write_missing_release(
    writer: &mut (impl AsyncWrite + Unpin),
    id: u16,
    max_v5: Option<u32>,
    limit: Duration,
    deadline: Option<Instant>,
) -> io::Result<()> {
    use rumqttc::v5::mqttbytes::v5 as wire;
    if id == 0 {
        return Err(INVALID.into());
    }
    let mut reply = wire::PubComp::new(id, None);
    reply.reason = wire::PubCompReason::PacketIdentifierNotFound;
    let packet = v5::encode5(
        wire::Packet::PubComp(reply),
        max_v5.expect("validated MQTT 5 version"),
    );
    write(writer, packet, limit, deadline).await
}

fn write_deadline(now: Instant, limit: Duration, active: Option<Instant>) -> Instant {
    let limit = now + limit;
    active.map_or(limit, |active| active.min(limit))
}

#[derive(Default)]
struct Incoming {
    reply: Option<Packet>,
    deliver: Option<Publish>,
    comp_marker: Option<u16>,
}

fn incoming(
    packet: Packet,
    flights: &mut Inflight,
    out: &Output,
    high_qos: bool,
    recover: bool,
    limit: Duration,
) -> io::Result<Incoming> {
    let now = Instant::now();
    let mut action = Incoming::default();
    match packet {
        Packet::SubAck(ack) => {
            let Progress::Finished(p) = flights.acknowledge(ack.pkid, ReplyKind::Sub, now)? else {
                unreachable!()
            };
            let Kind::Subscribe(qos) = p.kind else {
                unreachable!()
            };
            match ack.return_codes.as_slice() {
                [SubscribeReasonCode::Success(granted)] if MqttQos::from(*granted) <= qos => {
                    out.mqtt_subscription_granted(p.request, (*granted).into());
                }
                [SubscribeReasonCode::Failure] => out.completed(
                    p.request,
                    Err(TransportError::Io(
                        ErrorKind::PermissionDenied,
                        "subscription denied".into(),
                    )),
                ),
                _ => return Err(INVALID.into()),
            }
        }
        Packet::UnsubAck(ack) => {
            let Progress::Finished(p) = flights.acknowledge(ack.pkid, ReplyKind::Unsub, now)?
            else {
                unreachable!()
            };
            out.completed(p.request, Ok(()));
        }
        Packet::PubAck(ack) => {
            complete_publish(flights.acknowledge(ack.pkid, ReplyKind::PubAck, now)?, out)
        }
        Packet::PubComp(ack) => {
            complete_publish(flights.acknowledge(ack.pkid, ReplyKind::PubComp, now)?, out)
        }
        Packet::PubRec(ack) => {
            let Progress::SendRelease = flights.acknowledge(ack.pkid, ReplyKind::PubRec, now)?
            else {
                unreachable!()
            };
            action.reply = Some(Packet::PubRel(PubRel::new(ack.pkid)));
        }
        Packet::Publish(p) if valid_topic(&p.topic) => match p.qos {
            QoS::AtMostOnce => action.deliver = Some(p),
            QoS::AtLeastOnce if high_qos && p.pkid != 0 => {
                action.reply = Some(Packet::PubAck(PubAck::new(p.pkid)));
                action.deliver = Some(p);
            }
            QoS::ExactlyOnce if high_qos && p.pkid != 0 => {
                let id = p.pkid;
                flights.accept_qos2(p, now + limit)?;
                action.reply = Some(Packet::PubRec(PubRec::new(id)));
            }
            _ => return Err(INVALID.into()),
        },
        Packet::PubRel(rel) if high_qos && rel.pkid != 0 => {
            // Reply even if the prior PUBCOMP was lost. Unknown IDs never
            // create deliveries or consume memory.
            let released = if recover {
                flights.mark_delivered(rel.pkid)
            } else {
                flights.release_incoming(rel.pkid)
            };
            if recover {
                action.comp_marker = Some(rel.pkid);
            }
            if let Some((p, expires)) = released {
                if now >= expires {
                    return Err(ErrorKind::TimedOut.into());
                }
                action.deliver = Some(p);
            }
            action.reply = Some(Packet::PubComp(PubComp::new(rel.pkid)));
        }
        _ => return Err(INVALID.into()),
    }
    Ok(action)
}
fn complete_publish(progress: Progress, out: &Output) {
    let Progress::Finished(p) = progress else {
        unreachable!()
    };
    let Kind::Publish { request, stage } = p.kind else {
        unreachable!()
    };
    let qos = match stage {
        ReplyKind::PubAck => MqttQos::AtLeastOnce,
        ReplyKind::PubComp => MqttQos::ExactlyOnce,
        _ => unreachable!(),
    };
    out.mqtt_sent(p.request, request, qos, Ok(()));
}
async fn quiet_v5_disconnect(
    writer: &mut (impl AsyncWrite + Unpin),
    max_v5: Option<u32>,
    limit: Duration,
    deadline: Option<Instant>,
) {
    // No expiry property override. The validated broker CONNACK may have
    // armed a Will; avoid firing it because we rejected local session state.
    let _ = write(writer, encode(Packet::Disconnect, max_v5), limit, deadline).await;
}

async fn exchange(
    stream: impl AsyncRead + AsyncWrite + Unpin,
    hello: Connect,
    cycle: &mut Cycle<'_>,
    resume: Option<Instant>,
    websocket: bool,
) -> io::Result<()> {
    let Cycle {
        limit,
        commands,
        out,
        ready,
        recover,
        mqtt5,
        requested_expiry,
        effective_expiry,
        acknowledged,
        flights,
        ..
    } = cycle;
    let (limit, commands, out, ready, recover) = (*limit, *commands, *out, *ready, *recover);
    let (mut reader, mut writer) = tokio::io::split(stream);
    let clean = hello.clean_session;
    let mqtt5 = *mqtt5;
    let high_qos = clean || recover || mqtt5;
    let mut max_v5 = mqtt5.then_some(LIMIT as u32);
    let mut limits = None;
    let mut keepalive = Duration::from_secs(u64::from(hello.keep_alive));
    let establish = async {
        write(
            &mut writer,
            if mqtt5 {
                v5::encode_connect(hello, *requested_expiry)
            } else {
                encode(Packet::Connect(hello), None)
            },
            limit,
            resume,
        )
        .await?;
        let mut outbound = Instant::now();
        let session_present = match bounded(limit, frame(&mut reader, limit, mqtt5)).await? {
            v5::Incoming::Shared(Packet::ConnAck(ack))
                if ack.code == ConnectReturnCode::Success && (!clean || !ack.session_present) =>
            {
                ack.session_present
            }
            v5::Incoming::ConnAck(ack) => {
                let session_present = ack.session_present;
                let negotiated = v5::Limits::from_ack(ack, clean)?;
                *effective_expiry = negotiated.expiry.unwrap_or(*requested_expiry);
                max_v5 = Some(negotiated.packet_size);
                if let Some(seconds) = negotiated.keep_alive {
                    keepalive = Duration::from_secs(u64::from(seconds));
                }
                limits = Some(negotiated);
                session_present
            }
            v5::Incoming::Shared(Packet::ConnAck(ack))
                if ack.code != ConnectReturnCode::Success && !ack.session_present =>
            {
                return Err(io::Error::new(
                    ErrorKind::ConnectionRefused,
                    "broker refused CONNECT",
                ));
            }
            _ => return Err(INVALID.into()),
        };
        // Once a successful resumed CONNACK is validated, a concurrent user
        // close can disarm the Will when we're still between complete packets.
        if mqtt5
            && let Some(deadline) = resume
            && out.is_closing()
        {
            quiet_v5_disconnect(&mut writer, max_v5, limit, Some(deadline)).await;
            return Ok(None);
        }
        if (mqtt5 || recover) && session_present != resume.is_some() {
            if mqtt5 {
                quiet_v5_disconnect(&mut writer, max_v5, limit, resume).await;
            }
            // If either peer has no matching state, reject the session rather
            // than sending any replay, fresh PUBLISH or SUBSCRIBE.
            return Err(io::Error::other(
                "MQTT persisted state mismatch; delivery outcome unknown",
            ));
        }
        if let Some(deadline) = resume {
            let packets = flights.replay()?;
            if let Some(limits) = &limits {
                let publishes = packets
                    .iter()
                    .filter(|packet| matches!(packet, Packet::Publish(_)));
                if publishes.clone().count() > limits.receive_max
                    || publishes.into_iter().any(|packet| {
                        let Packet::Publish(p) = packet else {
                            unreachable!()
                        };
                        MqttQos::from(p.qos) > limits.qos || (p.retain && !limits.retain)
                    })
                {
                    quiet_v5_disconnect(&mut writer, max_v5, limit, Some(deadline)).await;
                    return Err(io::Error::other(
                        "MQTT 5 resumed broker limits reject pending publications; delivery outcome unknown",
                    ));
                }
            }
            // Validate every pending packet under the latest constraints before
            // writing any of them: a later rejection must not cause partial replay.
            let encoded = packets
                .into_iter()
                .map(|packet| encode(packet, max_v5))
                .collect::<io::Result<Vec<_>>>();
            let packets = match encoded {
                Ok(packets) => packets,
                Err(err) => {
                    if mqtt5 {
                        quiet_v5_disconnect(&mut writer, max_v5, limit, Some(deadline)).await;
                    }
                    return Err(err);
                }
            };
            for packet in packets {
                if out.is_closing() {
                    if mqtt5 {
                        quiet_v5_disconnect(&mut writer, max_v5, limit, Some(deadline)).await;
                    }
                    return Ok(None);
                }
                write(&mut writer, Ok(packet), limit, Some(deadline)).await?;
                outbound = Instant::now();
            }
        }
        if resume.is_some() && out.is_closing() {
            if mqtt5 {
                quiet_v5_disconnect(&mut writer, max_v5, limit, resume).await;
            }
            return Ok(None);
        }
        ready.set(Some((
            MqttConnAck { session_present },
            mqtt5.then_some(*effective_expiry),
        )));
        Ok(Some(outbound))
    };
    let Some(mut outbound) = (if let Some(ceiling) = resume {
        tokio::select! {
            biased;
            _=stop_requested(out)=>return Ok(()),
            result=timeout_at(ceiling,establish)=>result.map_err(|_|io::Error::from(ErrorKind::TimedOut))??,
        }
    } else if mqtt5 {
        tokio::select! {
            biased;
            _ = stop_requested(out) => return Ok(()),
            result = establish => result?,
        }
    } else {
        establish.await?
    }) else {
        return Ok(());
    };
    *acknowledged = true;
    if resume.is_some() {
        if out.is_closing() {
            if mqtt5 {
                quiet_v5_disconnect(&mut writer, max_v5, limit, resume).await;
                ready.set(None);
            }
            return Ok(());
        }
        out.suspend_mqtt_admission(false)
    } else {
        out.opened()
    }
    let mut pong_due = None;

    loop {
        let next = frame(&mut reader, limit, mqtt5);
        tokio::pin!(next);
        loop {
            let now = Instant::now();
            let deadline = flights.deadline().into_iter().chain(pong_due).min();
            if deadline.is_some_and(|d| d <= now) {
                return Err(ErrorKind::TimedOut.into());
            }
            let ping_due =
                (!keepalive.is_zero() && pong_due.is_none()).then_some(outbound + keepalive);
            if ping_due.is_some_and(|d| d <= now) {
                write(
                    &mut writer,
                    encode(Packet::PingReq, max_v5),
                    limit,
                    deadline,
                )
                .await?;
                outbound = Instant::now();
                pong_due = Some(outbound + limit);
                continue;
            }
            let wake = deadline.into_iter().chain(ping_due).min();
            enum Next {
                Packet(io::Result<v5::Incoming>),
                Command(Result<Command, flume::RecvError>),
            }
            let event = tokio::select! {
                data=&mut next=>Next::Packet(data),
                command=commands.recv_async()=>Next::Command(command),
                _=tokio::time::sleep_until(wake.unwrap_or(now)), if wake.is_some()=>continue,
            };
            let command = match event {
                Next::Command(command) => command,
                Next::Packet(packet) => {
                    match packet? {
                        v5::Incoming::Shared(Packet::PingResp) if pong_due.take().is_some() => {}
                        v5::Incoming::UnsubDenied(id) => {
                            let Progress::Finished(p) =
                                flights.acknowledge(id, ReplyKind::Unsub, Instant::now())?
                            else {
                                unreachable!()
                            };
                            out.completed(
                                p.request,
                                Err(TransportError::Io(
                                    ErrorKind::PermissionDenied,
                                    "broker denied UNSUBSCRIBE".into(),
                                )),
                            );
                        }
                        v5::Incoming::PublishDenied(id, stage) => {
                            let p = flights.deny_publish(id, stage, Instant::now())?;
                            let Kind::Publish { request, .. } = p.kind else {
                                unreachable!()
                            };
                            out.sent(
                                p.request,
                                request,
                                Err(TransportError::Operation(
                                    "broker denied MQTT publication".into(),
                                )),
                            );
                        }
                        v5::Incoming::ReleaseMissing(id) => {
                            let _ = flights.release_incoming(id);
                            write_missing_release(&mut writer, id, max_v5, limit, deadline).await?;
                            outbound = Instant::now();
                        }
                        v5::Incoming::Shared(Packet::PubRel(rel))
                            if mqtt5 && !flights.has_incoming(rel.pkid) =>
                        {
                            write_missing_release(&mut writer, rel.pkid, max_v5, limit, deadline)
                                .await?;
                            outbound = Instant::now();
                        }
                        v5::Incoming::Disconnect => {
                            return Err(io::Error::other("broker sent MQTT 5 DISCONNECT"));
                        }
                        v5::Incoming::ConnAck(_) => return Err(INVALID.into()),
                        v5::Incoming::Shared(packet) => {
                            let mut action =
                                incoming(packet, flights, out, high_qos, recover, limit)?;
                            if action.comp_marker.is_some()
                                && let Some(p) = action.deliver.take()
                            {
                                out.mqtt_received(
                                    p.topic,
                                    p.payload.to_vec(),
                                    p.retain,
                                    p.qos.into(),
                                );
                            }
                            if let Some(reply) = action.reply {
                                write(&mut writer, encode(reply, max_v5), limit, deadline).await?;
                                outbound = Instant::now();
                                if let Some(id) = action.comp_marker {
                                    flights.finish_incoming(id);
                                }
                            }
                            if let Some(p) = action.deliver {
                                out.mqtt_received(
                                    p.topic,
                                    p.payload.to_vec(),
                                    p.retain,
                                    p.qos.into(),
                                );
                            }
                        }
                    }
                    break;
                }
            };
            match command {
                Ok(Command::Close) | Err(_) => {
                    write(
                        &mut writer,
                        encode(Packet::Disconnect, max_v5),
                        limit,
                        deadline,
                    )
                    .await?;
                    if websocket {
                        // MQTT DISCONNECT must reach the peer before the RFC 6455 close frame.
                        timeout_at(
                            write_deadline(Instant::now(), limit, deadline),
                            writer.shutdown(),
                        )
                        .await
                        .map_err(|_| io::Error::from(ErrorKind::TimedOut))??;
                    }
                    return Ok(());
                }
                Ok(Command::Send(id, request)) => {
                    let Route::Topic(topic) = &request.route else {
                        return Err(INPUT.into());
                    };
                    if limits.as_ref().is_some_and(|l| !l.retain && request.retain) {
                        out.sent(id, request, Err(TransportError::Unsupported));
                        continue;
                    }
                    let mut publication = Publish::from_bytes(
                        topic.clone(),
                        QoS::AtMostOnce,
                        Bytes::copy_from_slice(&request.payload),
                    );
                    publication.retain = request.retain;
                    let wire = encode(Packet::Publish(publication), max_v5);
                    if limits.is_some() && wire.is_err() {
                        out.sent(
                            id,
                            request,
                            Err(TransportError::InvalidConfiguration(
                                "MQTT 5 packet exceeds negotiated limits".into(),
                            )),
                        );
                        continue;
                    }
                    let result = write(&mut writer, wire, limit, deadline).await;
                    out.mqtt_sent(
                        id,
                        request,
                        MqttQos::AtMostOnce,
                        result
                            .as_ref()
                            .map(|_| ())
                            .map_err(|e| TransportError::Io(e.kind(), e.to_string())),
                    );
                    result?;
                    outbound = Instant::now();
                }
                Ok(Command::ResetRtt(_, _, _)) => {
                    return Err(io::Error::new(
                        ErrorKind::Unsupported,
                        "RTT reset unavailable for MQTT",
                    ));
                }
                Ok(
                    Command::ConfigureSerial(id, _)
                    | Command::ConfigureSerialFraming(id, _)
                    | Command::SetSerialLine(id, _)
                    | Command::ReadSerialLines(id),
                ) => out.completed(id, Err(TransportError::Unsupported)),
                #[cfg(feature = "ble-native")]
                Ok(Command::GattWrite(id, request, _)) => {
                    out.sent(id, request, Err(TransportError::Unsupported))
                }
                #[cfg(feature = "ble-native")]
                Ok(Command::BleMonitorRead(id, _)) => {
                    out.completed(id, Err(TransportError::Unsupported))
                }
                Ok(Command::MqttPublish(id, request, qos)) => {
                    if limits
                        .as_ref()
                        .is_some_and(|l| qos > l.qos || (request.retain && !l.retain))
                    {
                        out.sent(id, request, Err(TransportError::Unsupported));
                        continue;
                    }
                    if limits
                        .as_ref()
                        .is_some_and(|l| flights.publish_count() >= l.receive_max)
                    {
                        out.sent(
                            id,
                            request,
                            Err(TransportError::Operation(
                                "broker MQTT 5 receive maximum reached".into(),
                            )),
                        );
                        continue;
                    }
                    if !high_qos || !flights.may_publish(request.payload.len()) {
                        out.sent(
                            id,
                            request,
                            Err(if high_qos {
                                TransportError::Operation(
                                    "MQTT in-flight byte capacity exceeded".into(),
                                )
                            } else {
                                TransportError::Unsupported
                            }),
                        );
                        continue;
                    }
                    let Route::Topic(topic) = &request.route else {
                        return Err(INPUT.into());
                    };
                    let packet_id = flights.next_id()?;
                    let mut publication = Publish::from_bytes(
                        topic.clone(),
                        qos.into(),
                        Bytes::copy_from_slice(&request.payload),
                    );
                    publication.pkid = packet_id;
                    publication.retain = request.retain;
                    let stage = if qos == MqttQos::AtLeastOnce {
                        ReplyKind::PubAck
                    } else {
                        ReplyKind::PubRec
                    };
                    let wire = encode(Packet::Publish(publication), max_v5);
                    if limits.is_some() && wire.is_err() {
                        out.sent(
                            id,
                            request,
                            Err(TransportError::InvalidConfiguration(
                                "MQTT 5 packet exceeds negotiated limits".into(),
                            )),
                        );
                        continue;
                    }
                    let pending = Pending {
                        request: id,
                        deadline: Instant::now() + limit,
                        kind: Kind::Publish { stage, request },
                    };
                    if recover {
                        // Record intent before any bytes reach the socket.
                        flights.insert(packet_id, pending);
                        write(
                            &mut writer,
                            wire,
                            limit,
                            flights.deadline().into_iter().chain(pong_due).min(),
                        )
                        .await?;
                        outbound = Instant::now();
                    } else {
                        if let Err(e) = write(&mut writer, wire, limit, deadline).await {
                            let Kind::Publish { request, .. } = pending.kind else {
                                unreachable!()
                            };
                            let error = TransportError::diagnosed_io(
                                janus_core::diagnostic::Domain::Mqtt,
                                janus_core::diagnostic::Operation::Send,
                                &e,
                                e.to_string(),
                            );
                            out.sent(id, request, Err(error.clone()));
                            return Err(io::Error::new(e.kind(), error));
                        }
                        outbound = Instant::now();
                        flights.insert(
                            packet_id,
                            Pending {
                                deadline: outbound + limit,
                                ..pending
                            },
                        );
                    }
                }
                Ok(
                    command @ (Command::Subscribe(..)
                    | Command::Mqtt5Subscribe(..)
                    | Command::Unsubscribe(..)),
                ) => {
                    let id = flights.next_id()?;
                    let (request, kind, wire) = match command {
                        Command::Subscribe(request, filter, qos) if limits.is_none() => {
                            if !high_qos && qos != MqttQos::AtMostOnce {
                                out.completed(request, Err(TransportError::Unsupported));
                                continue;
                            }
                            let mut p = Subscribe::new(filter.into_string(), qos.into());
                            p.pkid = id;
                            (
                                request,
                                Kind::Subscribe(qos),
                                encode(Packet::Subscribe(p), None),
                            )
                        }
                        Command::Subscribe(request, filter, qos) => {
                            let limits = limits.as_ref().expect("MQTT 5 negotiated");
                            let opt = super::Mqtt5SubscribeOptions::plain(qos);
                            if opt.validate_filter(&filter).is_err()
                                || !limits.allows_subscribe(&filter, &opt)
                            {
                                out.completed(request, Err(TransportError::Unsupported));
                                continue;
                            }
                            let wire = v5::encode5(
                                rumqttc::v5::mqttbytes::v5::Packet::Subscribe(opt.wire(id, filter)),
                                limits.packet_size,
                            );
                            (request, Kind::Subscribe(qos), wire)
                        }
                        Command::Mqtt5Subscribe(request, filter, opt) => {
                            let Some(limits) = limits.as_ref() else {
                                out.completed(request, Err(TransportError::Unsupported));
                                continue;
                            };
                            if !limits.allows_subscribe(&filter, &opt) {
                                out.completed(request, Err(TransportError::Unsupported));
                                continue;
                            }
                            let qos = opt.qos();
                            let wire = v5::encode5(
                                rumqttc::v5::mqttbytes::v5::Packet::Subscribe(opt.wire(id, filter)),
                                limits.packet_size,
                            );
                            (request, Kind::Subscribe(qos), wire)
                        }
                        Command::Unsubscribe(request, filter) => {
                            if limits.is_some() && v5::validate_filter(&filter).is_err() {
                                out.completed(
                                    request,
                                    Err(TransportError::InvalidConfiguration(
                                        "invalid MQTT 5 subscription filter".into(),
                                    )),
                                );
                                continue;
                            }
                            let mut p = Unsubscribe::new(filter.into_string());
                            p.pkid = id;
                            (
                                request,
                                Kind::Unsubscribe,
                                encode(Packet::Unsubscribe(p), max_v5),
                            )
                        }
                        _ => unreachable!(),
                    };
                    if limits.is_some() && wire.is_err() {
                        out.completed(
                            request,
                            Err(TransportError::InvalidConfiguration(
                                "MQTT 5 packet exceeds negotiated limits".into(),
                            )),
                        );
                        continue;
                    }
                    let pending = Pending {
                        request,
                        deadline: Instant::now() + limit,
                        kind,
                    };
                    if recover {
                        // A partial SUB/UNSUB is ambiguous. Record it before
                        // writing so a broken socket cannot auto-replay it.
                        flights.insert(id, pending);
                        write(
                            &mut writer,
                            wire,
                            limit,
                            flights.deadline().into_iter().chain(pong_due).min(),
                        )
                        .await?;
                        outbound = Instant::now();
                    } else {
                        write(&mut writer, wire, limit, deadline).await?;
                        outbound = Instant::now();
                        flights.insert(
                            id,
                            Pending {
                                deadline: outbound + limit,
                                ..pending
                            },
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mqtt5_close_just_after_valid_resumed_connack_quietly_disconnects() {
        use crate::session::Transport;
        use std::{
            pin::Pin,
            task::{Context, Poll},
        };
        struct Wire {
            ack: &'static [u8],
            read: usize,
            accepted: std::sync::mpsc::SyncSender<()>,
            release: std::sync::mpsc::Receiver<()>,
            bytes: Arc<std::sync::Mutex<Vec<u8>>>,
        }
        impl AsyncRead for Wire {
            fn poll_read(
                mut self: Pin<&mut Self>,
                _: &mut Context<'_>,
                buf: &mut tokio::io::ReadBuf<'_>,
            ) -> Poll<io::Result<()>> {
                let n = buf.remaining().min(self.ack.len() - self.read);
                buf.put_slice(&self.ack[self.read..self.read + n]);
                self.read += n;
                if n != 0 && self.read == self.ack.len() {
                    self.accepted.send(()).unwrap();
                    self.release.recv_timeout(Duration::from_secs(2)).unwrap();
                }
                Poll::Ready(Ok(()))
            }
        }
        impl AsyncWrite for Wire {
            fn poll_write(
                self: Pin<&mut Self>,
                _: &mut Context<'_>,
                bytes: &[u8],
            ) -> Poll<io::Result<usize>> {
                self.bytes.lock().unwrap().extend_from_slice(bytes);
                Poll::Ready(Ok(bytes.len()))
            }
            fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
                Poll::Ready(Ok(()))
            }
            fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
                Poll::Ready(Ok(()))
            }
        }
        let bytes = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (accepted, ack_read) = std::sync::mpsc::sync_channel(0);
        let (release, closed) = std::sync::mpsc::channel();
        let mut wire = Some(Wire {
            ack: &[0x20, 3, 1, 0, 0],
            read: 0,
            accepted,
            release: closed,
            bytes: Arc::clone(&bytes),
        });
        let mut session = Session::new(
            Capabilities {
                boundary: Boundary::Message,
                rx: Route::Default,
                tx: Route::Default,
                topics: true,
            },
            move |commands, out| {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                let ready = MqttReady::default();
                rt.block_on(async {
                    let timeout = Duration::from_secs(2);
                    let mut hello = Connect::new("cancel-test");
                    hello.clean_session = false;
                    let mut cycle = Cycle {
                        dial_scope: None,
                        limit: timeout,
                        commands: &commands,
                        out: &out,
                        ready: &ready,
                        recover: true,
                        mqtt5: true,
                        requested_expiry: 30,
                        effective_expiry: 30,
                        acknowledged: true,
                        flights: Inflight::default(),
                    };
                    exchange(
                        wire.take().unwrap(),
                        hello,
                        &mut cycle,
                        Some(Instant::now() + timeout),
                        false,
                    )
                    .await
                    .map_err(transport_error)
                })
            },
        );
        let events = session.take_events().unwrap();
        session.open().unwrap();
        assert_eq!(
            events.recv_timeout(Duration::from_secs(2)).unwrap(),
            crate::session::Event::Opening
        );
        ack_read.recv_timeout(Duration::from_secs(2)).unwrap();
        session.close().unwrap();
        release.send(()).unwrap();
        while !matches!(
            events.recv_timeout(Duration::from_secs(2)).unwrap(),
            crate::session::Event::Closed { .. }
        ) {}
        let bytes = bytes.lock().unwrap();
        let connect_end = 2 + usize::from(bytes[1]);
        assert_eq!(&bytes[connect_end..], &[0xe0, 0]);
    }

    #[test]
    fn recovery_dials_pinned_peer_even_if_configured_resolution_changes() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let original = tokio::net::TcpListener::bind(("127.0.0.1", 0))
                    .await
                    .unwrap();
                let replacement = tokio::net::TcpListener::bind(("127.0.0.1", 0))
                    .await
                    .unwrap();
                let limit = Duration::from_secs(1);
                let (first, peer) =
                    Target::Host("127.0.0.1", original.local_addr().unwrap().port())
                        .connect(limit, None, None)
                        .await
                        .unwrap();
                let _ = original.accept().await.unwrap();
                assert_eq!(peer, original.local_addr().unwrap());
                drop(first);
                let (_next, actual) =
                    Target::Host("127.0.0.1", replacement.local_addr().unwrap().port())
                        .connect(limit, Some(peer), None)
                        .await
                        .unwrap();
                assert_eq!(actual, peer);
                tokio::time::timeout(limit, original.accept())
                    .await
                    .unwrap()
                    .unwrap();
                assert!(
                    tokio::time::timeout(Duration::from_millis(20), replacement.accept())
                        .await
                        .is_err()
                );
            });
    }

    #[test]
    fn mqtt_blocked_packet_write_ends_at_active_ack_deadline() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let (mut writer, mut unread) = tokio::io::duplex(1);
                let now = Instant::now();
                let error = write(
                    &mut writer,
                    encode(Packet::PingReq, None),
                    Duration::from_secs(2),
                    Some(now + Duration::from_millis(35)),
                )
                .await
                .unwrap_err();
                assert_eq!(error.kind(), ErrorKind::TimedOut);
                assert!(now.elapsed() < Duration::from_secs(1));
                // The wire already has a prefix. The driver therefore must not
                // reuse the stream or report a successfully completed packet.
                drop(writer);
                let mut prefix = vec![];
                unread.read_to_end(&mut prefix).await.unwrap();
                assert_eq!(prefix, [0xc0]);
            });
    }

    #[test]
    fn mqtt_writes_respect_the_earliest_active_checkpoint() {
        let now = Instant::now();
        let first = now + Duration::from_millis(100);
        let later = now + Duration::from_secs(2);
        assert_eq!(
            write_deadline(now, Duration::from_secs(1), Some(first)),
            first
        );
        assert_eq!(
            write_deadline(now, Duration::from_secs(1), Some(later)),
            now + Duration::from_secs(1)
        );
        assert_eq!(
            write_deadline(now, Duration::from_secs(1), None),
            now + Duration::from_secs(1)
        );
    }
}
