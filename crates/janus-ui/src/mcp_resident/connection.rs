//! Client-owned connections opened from snapshots approved in the local UI.
use super::*;
use janus_services::{AppService, ConnectParams, LuaConnections, LuaProfile, NetworkTarget};
use std::sync::atomic::AtomicBool;

const ALIAS: &str = "mcp-approved";
const OPEN_BUDGET: Duration = Duration::from_secs(15);
const LEASE_BUDGET: Duration = Duration::from_secs(24 * 60 * 60);
pub(super) const MAX_OPEN: usize = 8;

#[derive(Clone)]
pub(super) enum Target {
    Uart(ConnectParams),
    Tcp(String, u16),
    Rfc2217(String, u16, ConnectParams),
    Ble(janus_services::ScanDevice, String, String),
}
impl PartialEq for Target {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Uart(a), Self::Uart(b)) => a == b,
            (Self::Tcp(ah, ap), Self::Tcp(bh, bp)) => ah == bh && ap == bp,
            (Self::Rfc2217(ah, ap, aser), Self::Rfc2217(bh, bp, bser)) => {
                ah == bh && ap == bp && aser == bser
            }
            (Self::Ble(a, ar, at), Self::Ble(b, br, bt)) => {
                a.same_device(b) && ar == br && at == bt
            }
            _ => false,
        }
    }
}
impl Eq for Target {}

impl Target {
    pub(super) fn label(&self) -> String {
        match self {
            Self::Uart(p) => format!("{} · {} bps", p.port_name, p.baud_rate),
            Self::Tcp(host, port) if host.contains(':') => format!("[{host}]:{port}"),
            Self::Tcp(host, port) => format!("{host}:{port}"),
            Self::Rfc2217(host, port, params) => {
                format!("RFC 2217 {host}:{port} · {} bps", params.baud_rate)
            }
            Self::Ble(peer, rx, tx) => format!(
                "BLE {} · RX {rx} · TX {tx}",
                peer.mac
                    .as_deref()
                    .or(peer.name.as_deref())
                    .unwrap_or("BLE")
            ),
        }
    }

    fn profile(&self) -> Result<LuaProfile, &'static str> {
        match self {
            Self::Uart(p) => LuaProfile::serial(p.clone()),
            Self::Tcp(host, port) => LuaProfile::network(NetworkTarget::TcpHost {
                host: host.clone(),
                port: *port,
            }),
            Self::Rfc2217(host, port, serial) => LuaProfile::network(NetworkTarget::Rfc2217 {
                host: host.clone(),
                port: *port,
                serial: serial.clone(),
            }),
            Self::Ble(peer, rx, tx) if !rx.is_empty() && !tx.is_empty() => {
                LuaProfile::native_ble(peer.clone(), rx, tx)
            }
            Self::Ble(..) => Err("Select BLE RX and TX in Janus first"),
        }
    }

    pub(super) fn domain(&self) -> &'static str {
        match self {
            Self::Uart(_) => "uart",
            Self::Tcp(..) | Self::Rfc2217(..) => "tcp",
            Self::Ble(..) => "ble",
        }
    }

    pub(super) fn reserve(
        &self,
        workspace: &mut crate::pages::connect::DeviceWorkspace,
    ) -> Result<Option<Arc<()>>, &'static str> {
        match self {
            Self::Ble(peer, ..) => workspace.reserve_lua_ble(peer).map(Some),
            _ => Ok(None),
        }
    }

    pub(super) fn valid(&self) -> bool {
        self.profile().is_ok()
    }
}

pub(super) struct Profile {
    pub(super) id: u32,
    pub(super) target: Target,
    pub(super) job: Option<Job>,
}

pub(super) struct Job {
    runner: LuaConnections,
    deadline: Instant,
    pub(super) handle: Option<(u32, SessionKey)>,
}

impl Job {
    #[cfg(test)]
    pub(super) fn start(app: &AppService, target: &Target) -> Result<Self, &'static str> {
        Self::start_guarded(app, target, None)
    }

    pub(super) fn start_guarded(
        app: &AppService,
        target: &Target,
        guard: Option<Arc<()>>,
    ) -> Result<Self, &'static str> {
        let now = Instant::now();
        let mut runner = LuaConnections::new(
            vec![(ALIAS.to_owned(), target.profile()?)],
            Arc::new(AtomicBool::new(false)),
            now + LEASE_BUDGET,
        )?;
        runner.begin_guarded(app, ALIAS, guard)?;
        Ok(Self {
            runner,
            deadline: now + OPEN_BUDGET,
            handle: None,
        })
    }

    pub(super) fn poll(
        &mut self,
        app: &mut AppService,
    ) -> Result<Option<SessionKey>, &'static str> {
        if self.expired() {
            return Err("Connection open timed out");
        }
        self.runner.poll(app, ALIAS)
    }

    pub(super) fn scope(
        &self,
        app: &AppService,
        target: &Target,
        key: SessionKey,
    ) -> Result<Scope, &'static str> {
        match target {
            Target::Uart(_) => Ok(Scope::Uart),
            Target::Tcp(..) | Target::Rfc2217(..) => Ok(Scope::Tcp),
            Target::Ble(..) => {
                let (tx, rx) = self.runner.routes(app, ALIAS)?;
                let tx = janus_services::ble::Path::from_route(&tx).ok_or("Missing BLE TX")?;
                let rx = janus_services::ble::Path::from_route(&rx).ok_or("Missing BLE RX")?;
                ble_scope(&app.ble_channels(key), rx, tx)
            }
        }
    }

    pub(super) fn expired(&self) -> bool {
        self.handle.is_none() && Instant::now() >= self.deadline
    }

    pub(super) fn close(&mut self, app: &mut AppService) -> Result<(), &'static str> {
        self.runner.close(app, ALIAS)
    }
}

fn ble_scope(
    channels: &[janus_services::ble::Channel],
    rx: janus_services::ble::Path,
    tx: janus_services::ble::Path,
) -> Result<Scope, &'static str> {
    use janus_services::ble::WriteMode;
    if !channels.iter().any(|c| c.path == rx && c.notify) {
        return Err("Missing authorized BLE RX");
    }
    let output = channels
        .iter()
        .find(|c| c.path == tx)
        .ok_or("Missing authorized BLE TX")?;
    let mode = if output.write {
        WriteMode::WithResponse
    } else if output.write_without_response {
        WriteMode::WithoutResponse
    } else {
        return Err("Missing authorized BLE write mode");
    };
    Ok(Scope::Ble { rx, tx, mode })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn opens_preapproved_tcp_without_ui_session_and_closes_only_owned_socket() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut app = AppService::with_mode(ServiceMode::Hardware);
        let manual = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let _manual_peer = listener.accept().unwrap();
        let mut job = Job::start(&app, &Target::Tcp("127.0.0.1".into(), port)).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        let owned = loop {
            if let Some(key) = job.poll(&mut app).unwrap() {
                break key;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        };
        let _mcp_peer = listener.accept().unwrap();
        assert_ne!(manual, owned.session_id);
        job.handle = Some((1, owned));
        assert_eq!(job.poll(&mut app).unwrap(), Some(owned));
        job.close(&mut app).unwrap();
        assert!(app.is_connected(manual));
        assert!(job.poll(&mut app).is_err());
        app.disconnect(manual).unwrap();
    }

    #[test]
    fn ble_route_resolution_rejects_same_characteristic_on_another_service() {
        use janus_services::ble::{Channel, Path, WriteMode};
        let rx = Path {
            service: 1,
            characteristic: 7,
        };
        let tx = Path {
            service: 2,
            characteristic: 8,
        };
        let channels = [
            Channel {
                path: rx,
                notify: true,
                write: false,
                write_without_response: false,
            },
            Channel {
                path: tx,
                notify: false,
                write: false,
                write_without_response: true,
            },
        ];
        assert_eq!(
            ble_scope(&channels, rx, tx).unwrap(),
            Scope::Ble {
                rx,
                tx,
                mode: WriteMode::WithoutResponse
            }
        );
        assert!(ble_scope(&channels, Path { service: 9, ..rx }, tx).is_err());
        assert!(ble_scope(&channels, rx, Path { service: 9, ..tx }).is_err());
    }

    #[test]
    fn pending_timeout_does_not_publish_a_device() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut app = AppService::with_mode(ServiceMode::Hardware);
        let mut job = Job::start(
            &app,
            &Target::Tcp("127.0.0.1".into(), listener.local_addr().unwrap().port()),
        )
        .unwrap();
        job.deadline = Instant::now();
        assert!(job.poll(&mut app).is_err());
        assert!(job.handle.is_none());
    }
}
