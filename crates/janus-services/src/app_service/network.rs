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
                (TransportSession::from(tcp), TransportType::Tcp, endpoint)
            }
        };
        let handle = DeviceHandle::open(session)?;
        let identity = if echo.is_some() {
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
