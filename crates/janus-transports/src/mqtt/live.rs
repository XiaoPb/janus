//! Both TCP and TLS use the same MQTT state machine. The session worker
//! is the only writer. A partially read packet survives intervening commands.
use super::{INPUT, INVALID, LIMIT, Mqtt311Options, MqttConnAck, MqttReady, valid_topic};
use crate::{
    TransportError,
    session::{Boundary, Capabilities, Command, Output, RequestId, Route, Session},
};
use bytes::{Bytes, BytesMut};
use rumqttc::mqttbytes::{
    QoS,
    v4::{
        Connect, ConnectReturnCode, Packet, Publish, Subscribe, SubscribeReasonCode, Unsubscribe,
    },
};
use std::{
    collections::HashMap,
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
}

pub fn session(addr: SocketAddr, id: &str, limit: Duration) -> Session {
    build(
        Endpoint::Tcp(addr),
        Mqtt311Options::legacy(id.into()),
        limit,
        MqttReady::default(),
    )
}

/// Plain TCP is selected explicitly; a TLS failure never falls back to this endpoint.
pub fn tcp_session(host: &str, port: u16, id: &str, limit: Duration) -> Session {
    build(
        Endpoint::Host(host.to_owned(), port),
        Mqtt311Options::legacy(id.into()),
        limit,
        MqttReady::default(),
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
    options.connect(matches!(endpoint, Endpoint::Tls { .. }))?;
    let ready = MqttReady::default();
    Ok((build(endpoint, options, limit, ready.clone()), ready))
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
                let hello = options.connect(matches!(endpoint, Endpoint::Tls { .. }))?;
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                match &endpoint {
                    Endpoint::Tcp(addr) => {
                        if addr.port() == 0 {
                            return Err(io::Error::new(INPUT, "expected nonzero MQTT port"));
                        }
                        let stream = rt.block_on(bounded(limit, TcpStream::connect(addr)))?;
                        rt.block_on(exchange(stream, hello, limit, commands, out, &ready))
                    }
                    Endpoint::Host(host, port) => {
                        if *port == 0 || host.trim().is_empty() {
                            return Err(INPUT.into());
                        }
                        let stream = rt
                            .block_on(bounded(limit, TcpStream::connect((host.as_str(), *port))))?;
                        rt.block_on(exchange(stream, hello, limit, commands, out, &ready))
                    }
                    Endpoint::Tls { host, port, ca } => {
                        if *port == 0 {
                            return Err(INPUT.into());
                        }
                        let name = rustls::pki_types::ServerName::try_from(host.clone())
                            .map_err(|e| io::Error::new(INPUT, e))?;
                        let connector = tls_connector(ca)?;
                        let stream = rt.block_on(bounded(limit, async {
                            let tcp = TcpStream::connect((host.as_str(), *port)).await?;
                            connector.connect(name, tcp).await
                        }))?;
                        rt.block_on(exchange(stream, hello, limit, commands, out, &ready))
                    }
                }
            };
            run().map_err(transport_error)
        },
    )
}

fn transport_error(e: io::Error) -> TransportError {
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

async fn frame(reader: &mut (impl AsyncRead + Unpin), limit: Duration) -> io::Result<Packet> {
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
                if !matches!(header, 0x20 | 0x30 | 0x31 | 0x90 | 0xb0 | 0xd0)
                    || (header == 0x20 && size != 2)
                    || (header == 0x90 && size != 3)
                    || (header == 0xb0 && size != 2)
                    || (header == 0xd0 && size != 0)
                {
                    return Err(INVALID.into());
                }
                let prefix = 2 + shift / 7;
                let mut wire = BytesMut::with_capacity(size + prefix);
                wire.extend_from_slice(&header_wire[..prefix]);
                wire.resize(size + prefix, 0);
                reader.read_exact(&mut wire[prefix..]).await?;
                // CONNACK permits only bit 0; validate clean-session semantics in exchange.
                if header == 0x20 && wire[prefix] & !1 != 0 {
                    return Err(INVALID.into());
                }
                return Packet::read(&mut wire, LIMIT).map_err(|e| io::Error::new(INVALID, e));
            }
        }
        Err(INVALID.into())
    })
    .await
}

async fn write(
    writer: &mut (impl AsyncWrite + Unpin),
    packet: Packet,
    limit: Duration,
    active_deadline: Option<Instant>,
) -> io::Result<()> {
    // Drop the session on an interrupted write: a prefix may already be on
    // the stream. Never resume that packet or account it as successful.
    let deadline = write_deadline(Instant::now(), limit, active_deadline);
    let mut wire = BytesMut::new();
    packet
        .write(&mut wire, LIMIT + 4)
        .map_err(|e| io::Error::new(INPUT, e))?;
    timeout_at(deadline, async {
        writer.write_all(&wire).await?;
        writer.flush().await
    })
    .await
    .map_err(|_| io::Error::from(ErrorKind::TimedOut))?
}

fn write_deadline(now: Instant, limit: Duration, active: Option<Instant>) -> Instant {
    let limit = now + limit;
    active.map_or(limit, |active| active.min(limit))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FilterOperation {
    Subscribe,
    Unsubscribe,
}

struct PendingFilter {
    request: RequestId,
    deadline: Instant,
    kind: FilterOperation,
}
type Pending = HashMap<u16, PendingFilter>;

fn acknowledged(pending: &mut Pending, pkid: u16, kind: FilterOperation) -> io::Result<RequestId> {
    if !pending
        .get(&pkid)
        .is_some_and(|request| request.kind == kind)
    {
        return Err(io::Error::new(
            INVALID,
            "unexpected MQTT subscription acknowledgment",
        ));
    }
    Ok(pending.remove(&pkid).expect("validated packet id").request)
}

fn incoming(packet: Packet, pending: &mut Pending, out: &Output) -> io::Result<()> {
    match packet {
        Packet::SubAck(ack) => {
            let id = acknowledged(pending, ack.pkid, FilterOperation::Subscribe)?;
            let result = match ack.return_codes.as_slice() {
                [SubscribeReasonCode::Success(QoS::AtMostOnce)] => Ok(()),
                [SubscribeReasonCode::Failure] => Err(TransportError::Io(
                    ErrorKind::PermissionDenied,
                    "subscription denied".into(),
                )),
                _ => return Err(INVALID.into()),
            };
            out.completed(id, result);
        }
        Packet::UnsubAck(ack) => out.completed(
            acknowledged(pending, ack.pkid, FilterOperation::Unsubscribe)?,
            Ok(()),
        ),
        Packet::Publish(p) if valid_topic(&p.topic) => {
            out.rx(Route::Topic(p.topic), p.payload.to_vec(), p.retain);
        }
        _ => return Err(INVALID.into()),
    }
    Ok(())
}

async fn exchange(
    stream: impl AsyncRead + AsyncWrite + Unpin,
    hello: Connect,
    limit: Duration,
    commands: flume::Receiver<Command>,
    out: Output,
    ready: &MqttReady,
) -> io::Result<()> {
    let (mut reader, mut writer) = tokio::io::split(stream);
    let clean = hello.clean_session;
    let keepalive = Duration::from_secs(u64::from(hello.keep_alive));
    write(&mut writer, Packet::Connect(hello), limit, None).await?;
    let mut outbound = Instant::now();
    match bounded(limit, frame(&mut reader, limit)).await? {
        Packet::ConnAck(ack)
            if ack.code == ConnectReturnCode::Success && (!clean || !ack.session_present) =>
        {
            ready.set(Some(MqttConnAck {
                session_present: ack.session_present,
            }));
        }
        Packet::ConnAck(ack) if ack.code != ConnectReturnCode::Success && !ack.session_present => {
            return Err(io::Error::new(
                ErrorKind::ConnectionRefused,
                "broker refused CONNECT",
            ));
        }
        _ => return Err(INVALID.into()),
    }
    out.opened();
    let mut pending = Pending::new();
    let mut next_id = 0u16;
    let mut pong_due = None;

    loop {
        let next = frame(&mut reader, limit);
        tokio::pin!(next);
        loop {
            let now = Instant::now();
            let deadline = pending
                .values()
                .map(|request| request.deadline)
                .chain(pong_due)
                .min();
            if deadline.is_some_and(|d| d <= now) {
                return Err(ErrorKind::TimedOut.into());
            }
            let ping_due =
                (!keepalive.is_zero() && pong_due.is_none()).then_some(outbound + keepalive);
            if ping_due.is_some_and(|d| d <= now) {
                write(&mut writer, Packet::PingReq, limit, deadline).await?;
                outbound = Instant::now();
                pong_due = Some(outbound + limit);
                continue;
            }
            let wake = deadline.into_iter().chain(ping_due).min();
            let command = tokio::select! {
                data=&mut next => {
                    match data?{
                        Packet::PingResp if pong_due.take().is_some()=>{},
                        packet=>incoming(packet,&mut pending,&out)?,
                    }
                    break;
                }
                command=commands.recv_async()=>command,
                _=tokio::time::sleep_until(wake.unwrap_or(now)), if wake.is_some()=>continue,
            };
            match command {
                Ok(Command::Close) | Err(_) => {
                    return write(&mut writer, Packet::Disconnect, limit, deadline).await;
                }
                Ok(Command::Send(id, request)) => {
                    let Route::Topic(topic) = &request.route else {
                        return Err(INPUT.into());
                    };
                    let mut publication = Publish::from_bytes(
                        topic.clone(),
                        QoS::AtMostOnce,
                        Bytes::copy_from_slice(&request.payload),
                    );
                    publication.retain = request.retain;
                    let result =
                        write(&mut writer, Packet::Publish(publication), limit, deadline).await;
                    out.sent(
                        id,
                        request,
                        result
                            .as_ref()
                            .map(|_| ())
                            .map_err(|e| TransportError::Io(e.kind(), e.to_string())),
                    );
                    result?;
                    outbound = Instant::now();
                }
                Ok(Command::ConfigureSerial(id, _)) => {
                    out.completed(id, Err(TransportError::Unsupported))
                }
                Ok(command @ (Command::Subscribe(..) | Command::Unsubscribe(..))) => {
                    let (request, filter, kind) = match command {
                        Command::Subscribe(id, filter) => (id, filter, FilterOperation::Subscribe),
                        Command::Unsubscribe(id, filter) => {
                            (id, filter, FilterOperation::Unsubscribe)
                        }
                        _ => unreachable!(),
                    };
                    let n = (0..u16::MAX)
                        .find_map(|_| {
                            next_id = if next_id == u16::MAX { 1 } else { next_id + 1 };
                            (!pending.contains_key(&next_id)).then_some(next_id)
                        })
                        .ok_or_else(|| io::Error::other("no MQTT identifier available"))?;
                    let wire = match kind {
                        FilterOperation::Subscribe => {
                            let mut sub = Subscribe::new(filter.into_string(), QoS::AtMostOnce);
                            sub.pkid = n;
                            Packet::Subscribe(sub)
                        }
                        FilterOperation::Unsubscribe => {
                            let mut unsub = Unsubscribe::new(filter.into_string());
                            unsub.pkid = n;
                            Packet::Unsubscribe(unsub)
                        }
                    };
                    write(&mut writer, wire, limit, deadline).await?;
                    outbound = Instant::now();
                    pending.insert(
                        n,
                        PendingFilter {
                            request,
                            deadline: outbound + limit,
                            kind,
                        },
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
                    Packet::PingReq,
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
