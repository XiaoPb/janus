//! Client-owned connections opened from snapshots approved in the local UI.
use super::*;
use janus_services::{AppService, ConnectParams, LuaConnections, LuaProfile, NetworkTarget};
use std::sync::atomic::AtomicBool;

const ALIAS: &str = "mcp-approved";
const OPEN_BUDGET: Duration = Duration::from_secs(15);
const LEASE_BUDGET: Duration = Duration::from_secs(24 * 60 * 60);
pub(super) const MAX_OPEN: usize = 8;

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Target {
    Uart(ConnectParams),
    Tcp(String, u16),
}

impl Target {
    pub(super) fn label(&self) -> String {
        match self {
            Self::Uart(p) => format!("{} · {} bps", p.port_name, p.baud_rate),
            Self::Tcp(host, port) if host.contains(':') => format!("[{host}]:{port}"),
            Self::Tcp(host, port) => format!("{host}:{port}"),
        }
    }

    fn profile(&self) -> Result<LuaProfile, &'static str> {
        match self {
            Self::Uart(p) => LuaProfile::serial(p.clone()),
            Self::Tcp(host, port) => LuaProfile::network(NetworkTarget::TcpHost {
                host: host.clone(),
                port: *port,
            }),
        }
    }

    pub(super) fn scope(&self) -> Scope {
        match self {
            Self::Uart(_) => Scope::Uart,
            Self::Tcp(..) => Scope::Tcp,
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
    pub(super) fn start(app: &AppService, target: &Target) -> Result<Self, &'static str> {
        let now = Instant::now();
        let mut runner = LuaConnections::new(
            vec![(ALIAS.to_owned(), target.profile()?)],
            Arc::new(AtomicBool::new(false)),
            now + LEASE_BUDGET,
        )?;
        runner.begin(app, ALIAS)?;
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

    pub(super) fn expired(&self) -> bool {
        self.handle.is_none() && Instant::now() >= self.deadline
    }

    pub(super) fn close(&mut self, app: &mut AppService) -> Result<(), &'static str> {
        self.runner.close(app, ALIAS)
    }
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
