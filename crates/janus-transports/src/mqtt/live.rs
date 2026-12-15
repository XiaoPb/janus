//! Both TCP and TLS use the same MQTT state machine. The session worker
//! is the only writer. A partially read packet survives intervening commands.
use super::{INPUT, INVALID, LIMIT, decode, field, packet};
use crate::{
    TransportError,
    session::{Boundary, Capabilities, Command, Output, RequestId, Route, Session},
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

async fn frame(
    reader: &mut (impl AsyncRead + Unpin),
    limit: Duration,
) -> io::Result<(u8, Vec<u8>)> {
    // Idle connections wait for a first byte without an artificial timeout.
    let header = reader.read_u8().await?;
    bounded(limit, async {
        let mut size = 0usize;
        for shift in [0, 7, 14] {
            let byte = reader.read_u8().await?;
            size |= usize::from(byte & 127) << shift;
            if size > LIMIT || (shift != 0 && byte == 0) {
                return Err(INVALID.into());
            }
            if byte < 128 {
                let mut body = vec![0; size];
                reader.read_exact(&mut body).await?;
                return Ok((header, body));
            }
        }
        Err(INVALID.into())
    })
    .await
}

async fn write(
    writer: &mut (impl AsyncWrite + Unpin),
    header: u8,
    body: &[u8],
    limit: Duration,
) -> io::Result<()> {
    bounded(limit, async {
        writer.write_all(&packet(header, body)).await?;
        writer.flush().await
    })
    .await
}

type Pending = HashMap<u16, (RequestId, Instant)>;

fn incoming(header: u8, body: Vec<u8>, pending: &mut Pending, out: &Output) -> io::Result<()> {
    if header == 0x90 {
        let [hi, lo, code] = body.as_slice() else {
            return Err(INVALID.into());
        };
        let (id, _) = pending
            .remove(&u16::from_be_bytes([*hi, *lo]))
            .ok_or(INVALID)?;
        let result = match code {
            0 => Ok(()),
            128 => Err(TransportError::Io(
                ErrorKind::PermissionDenied,
                "subscription denied".into(),
            )),
            _ => return Err(INVALID.into()),
        };
        out.completed(id, result);
    } else {
        let p = decode(header, body)?;
        out.rx(Route::Topic(p.topic), p.payload, p.retain);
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
    let mut hello = b"\0\x04MQTT\x04\x02\0\0".to_vec();
    hello.extend_from_slice(&super::client_field(id)?);
    write(&mut writer, 0x10, &hello, limit).await?;
    match bounded(limit, frame(&mut reader, limit)).await? {
        (0x20, b) if b == [0, 0] => {}
        (0x20, b) if matches!(b.as_slice(), [0, 1..=5]) => {
            return Err(io::Error::new(
                ErrorKind::ConnectionRefused,
                "broker refused CONNECT",
            ));
        }
        _ => return Err(INVALID.into()),
    }
    out.opened();
    let mut pending = Pending::new();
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
                    let (header,body)=data?;
                    incoming(header,body,&mut pending,&out)?;
                    break;
                }
                command=commands.recv_async()=>command,
                _=tokio::time::sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() =>return Err(ErrorKind::TimedOut.into()),
            };
            match command {
                Ok(Command::Close) | Err(_) => return write(&mut writer, 0xe0, &[], limit).await,
                Ok(Command::Send(id, request)) => {
                    let Route::Topic(topic) = &request.route else {
                        return Err(INPUT.into());
                    };
                    let mut body = field(topic)?;
                    body.extend_from_slice(&request.payload);
                    let result =
                        write(&mut writer, 0x30 | u8::from(request.retain), &body, limit).await;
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
                    let n = (1..=u16::MAX)
                        .find(|n| !pending.contains_key(n))
                        .ok_or_else(|| io::Error::other("no MQTT identifier available"))?;
                    let mut body = n.to_be_bytes().to_vec();
                    body.extend_from_slice(&field(&topic)?);
                    body.push(0);
                    write(&mut writer, 0x82, &body, limit).await?;
                    pending.insert(n, (id, Instant::now() + limit));
                }
            }
        }
    }
}
