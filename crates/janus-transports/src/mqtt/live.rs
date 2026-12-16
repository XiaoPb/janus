//! Both TCP and TLS use the same MQTT state machine. The session worker
//! is the only writer. A partially read packet survives intervening commands.
use super::{INPUT, INVALID, LIMIT, valid_topic};
use crate::{
    TransportError,
    session::{Boundary, Capabilities, Command, Output, RequestId, Route, Session},
};
use bytes::{Bytes, BytesMut};
use rumqttc::mqttbytes::{
    QoS,
    v4::{Connect, ConnectReturnCode, Packet, Publish, Subscribe, SubscribeReasonCode},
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
    time::{Instant, timeout},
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
    build(Endpoint::Tcp(addr), id, limit)
}

/// Plain TCP is selected explicitly; a TLS failure never falls back to this endpoint.
pub fn tcp_session(host: &str, port: u16, id: &str, limit: Duration) -> Session {
    build(Endpoint::Host(host.to_owned(), port), id, limit)
}

/// Verify the TLS peer's DNS name and certificate using only the selected PEM roots.
pub fn tls_session(host: &str, port: u16, id: &str, ca: &Path, limit: Duration) -> Session {
    build(
        Endpoint::Tls {
            host: host.into(),
            port,
            ca: ca.into(),
        },
        id,
        limit,
    )
}

fn build(endpoint: Endpoint, id: &str, limit: Duration) -> Session {
    let id = id.to_owned();
    Session::new(
        Capabilities {
            boundary: Boundary::Message,
            rx: Route::Default,
            tx: Route::Default,
            topics: true,
        },
        move |commands, out| {
            let run = || -> io::Result<()> {
                if limit.is_zero()
                    || limit > Duration::from_secs(300)
                    || id.is_empty()
                    || id.len() > u16::MAX as usize
                    || id.contains('\0')
                {
                    return Err(io::Error::new(INPUT, "invalid MQTT timeout or client ID"));
                }
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?;
                match &endpoint {
                    Endpoint::Tcp(addr) => {
                        if addr.port() == 0 {
                            return Err(io::Error::new(INPUT, "expected nonzero MQTT port"));
                        }
                        let stream = rt.block_on(bounded(limit, TcpStream::connect(addr)))?;
                        rt.block_on(exchange(stream, &id, limit, commands, out))
                    }
                    Endpoint::Host(host, port) => {
                        if *port == 0 || host.trim().is_empty() {
                            return Err(INPUT.into());
                        }
                        let stream = rt
                            .block_on(bounded(limit, TcpStream::connect((host.as_str(), *port))))?;
                        rt.block_on(exchange(stream, &id, limit, commands, out))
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
                        rt.block_on(exchange(stream, &id, limit, commands, out))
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
                if !matches!(header, 0x20 | 0x30 | 0x31 | 0x90)
                    || (header == 0x20 && size != 2)
                    || (header == 0x90 && size != 3)
                {
                    return Err(INVALID.into());
                }
                let prefix = 2 + shift / 7;
                let mut wire = BytesMut::with_capacity(size + prefix);
                wire.extend_from_slice(&header_wire[..prefix]);
                wire.resize(size + prefix, 0);
                reader.read_exact(&mut wire[prefix..]).await?;
                // CONNACK reserved flags must stay zero with a clean session.
                if header == 0x20 && wire[prefix] != 0 {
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
) -> io::Result<()> {
    let mut wire = BytesMut::new();
    packet
        .write(&mut wire, LIMIT + 4)
        .map_err(|e| io::Error::new(INPUT, e))?;
    bounded(limit, async {
        writer.write_all(&wire).await?;
        writer.flush().await
    })
    .await
}

type Pending = HashMap<u16, (RequestId, Instant)>;

fn incoming(packet: Packet, pending: &mut Pending, out: &Output) -> io::Result<()> {
    match packet {
        Packet::SubAck(ack) => {
            let (id, _) = pending.remove(&ack.pkid).ok_or(INVALID)?;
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
        Packet::Publish(p) if valid_topic(&p.topic) => {
            out.rx(Route::Topic(p.topic), p.payload.to_vec(), p.retain);
        }
        _ => return Err(INVALID.into()),
    }
    Ok(())
}

async fn exchange(
    stream: impl AsyncRead + AsyncWrite + Unpin,
    id: &str,
    limit: Duration,
    commands: flume::Receiver<Command>,
    out: Output,
) -> io::Result<()> {
    let (mut reader, mut writer) = tokio::io::split(stream);
    let mut hello = Connect::new(id);
    hello.keep_alive = 0;
    write(&mut writer, Packet::Connect(hello), limit).await?;
    match bounded(limit, frame(&mut reader, limit)).await? {
        Packet::ConnAck(ack) if ack.code == ConnectReturnCode::Success => {}
        Packet::ConnAck(_) => {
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
    loop {
        let next = frame(&mut reader, limit);
        tokio::pin!(next);
        loop {
            let deadline = pending.values().map(|(_, d)| *d).min();
            if deadline.is_some_and(|d| d <= Instant::now()) {
                return Err(ErrorKind::TimedOut.into());
            }
            let command = tokio::select! {
                data=&mut next => {
                    incoming(data?,&mut pending,&out)?;
                    break;
                }
                command=commands.recv_async()=>command,
                _=tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() =>return Err(ErrorKind::TimedOut.into()),
            };
            match command {
                Ok(Command::Close) | Err(_) => {
                    return write(&mut writer, Packet::Disconnect, limit).await;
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
                    let result = write(&mut writer, Packet::Publish(publication), limit).await;
                    out.sent(
                        id,
                        request,
                        result
                            .as_ref()
                            .map(|_| ())
                            .map_err(|e| TransportError::Io(e.kind(), e.to_string())),
                    );
                    result?;
                }
                Ok(Command::ConfigureSerial(id, _)) => {
                    out.completed(id, Err(TransportError::Unsupported))
                }
                Ok(Command::Subscribe(id, topic)) => {
                    let n = (0..u16::MAX)
                        .find_map(|_| {
                            next_id = if next_id == u16::MAX { 1 } else { next_id + 1 };
                            (!pending.contains_key(&next_id)).then_some(next_id)
                        })
                        .ok_or_else(|| io::Error::other("no MQTT identifier available"))?;
                    let mut sub = Subscribe::new(topic, QoS::AtMostOnce);
                    sub.pkid = n;
                    write(&mut writer, Packet::Subscribe(sub), limit).await?;
                    pending.insert(n, (id, Instant::now() + limit));
                }
            }
        }
    }
}
