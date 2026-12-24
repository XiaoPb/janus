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
    Udp(janus_services::UdpConfig, janus_services::DialScope),
    ModbusUart(ConnectParams, bool),
    ModbusTcp(String, u16, janus_services::DialScope, bool),
    #[cfg(test)]
    Tcp(String, u16),
    DirectTcp(String, u16, janus_services::DialScope),
    Rfc2217(String, u16, ConnectParams),
    Ble(janus_services::ScanDevice, String, String),
    Mqtt(
        Box<janus_services::MqttProfile>,
        Option<mqtt::Subscription>,
        String,
        janus_services::DialScope,
        Option<Arc<LocalMqttLogin>>,
    ),
}
impl PartialEq for Target {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Uart(a), Self::Uart(b)) => a == b,
            (Self::ModbusUart(a, aw), Self::ModbusUart(b, bw)) => a == b && aw == bw,
            (Self::Udp(a, sa), Self::Udp(b, sb)) => a == b && sa == sb,
            (Self::ModbusTcp(ah, ap, ascope, aw), Self::ModbusTcp(bh, bp, bscope, bw)) => {
                ah == bh && ap == bp && ascope == bscope && aw == bw
            }
            #[cfg(test)]
            (Self::Tcp(ah, ap), Self::Tcp(bh, bp)) => ah == bh && ap == bp,
            (Self::Rfc2217(ah, ap, aser), Self::Rfc2217(bh, bp, bser)) => {
                ah == bh && ap == bp && aser == bser
            }
            (Self::Ble(a, ar, at), Self::Ble(b, br, bt)) => {
                a.same_device(b) && ar == br && at == bt
            }
            (Self::DirectTcp(ah, ap, a), Self::DirectTcp(bh, bp, b)) => {
                ah == bh && ap == bp && a == b
            }
            (Self::Mqtt(a, ar, at, ascope, al), Self::Mqtt(b, br, bt, bscope, bl)) => {
                a == b
                    && ar == br
                    && at == bt
                    && ascope == bscope
                    && match (al, bl) {
                        (None, None) => true,
                        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                        _ => false,
                    }
            }
            _ => false,
        }
    }
}
impl Eq for Target {}

impl Target {
    pub(super) fn label(&self) -> String {
        match self {
            Self::Udp(config, _) => format!(
                "UDP {} / {}",
                config.bind,
                config
                    .peer
                    .map(|p| p.to_string())
                    .unwrap_or_else(|| "receive only".into())
            ),
            Self::ModbusUart(p, writable) => format!(
                "Modbus RTU {} / {} bps{}",
                p.port_name,
                p.baud_rate,
                if *writable { " / write approval" } else { "" }
            ),
            Self::ModbusTcp(host, port, _, writable) => format!(
                "Modbus TCP {host}:{port}{}",
                if *writable { " / write approval" } else { "" }
            ),
            Self::Uart(p) => format!(
                "{} · {} bps / {}{:?}{} / {}",
                p.port_name,
                p.baud_rate,
                p.data_bits,
                p.parity,
                p.stop_bits,
                p.flow_control.wire_name()
            ),
            Self::DirectTcp(host, port, _) if host.contains(':') => {
                format!("[{host}]:{port}")
            }
            Self::DirectTcp(host, port, _) => format!("{host}:{port}"),
            #[cfg(test)]
            Self::Tcp(host, port) => format!("{host}:{port}"),
            Self::Rfc2217(host, port, params) => {
                format!(
                    "RFC 2217 {host}:{port} · {} bps / {}{:?}{} / {}",
                    params.baud_rate,
                    params.data_bits,
                    params.parity,
                    params.stop_bits,
                    params.flow_control.wire_name()
                )
            }
            Self::Mqtt(profile, ..) => format!("MQTT {}:{}", profile.host, profile.port),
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
            Self::Udp(config, scope) => LuaProfile::udp(config.clone(), *scope),
            Self::ModbusUart(p, false) => LuaProfile::modbus_serial(p.clone()),
            Self::ModbusUart(p, true) => LuaProfile::modbus_write_serial(p.clone()),
            Self::ModbusTcp(host, port, scope, writable) => {
                let target = NetworkTarget::TcpScoped {
                    host: host.clone(),
                    port: *port,
                    scope: *scope,
                };
                if *writable {
                    LuaProfile::modbus_write_tcp(target)
                } else {
                    LuaProfile::modbus_tcp(target)
                }
            }
            #[cfg(test)]
            Self::Tcp(host, port) => LuaProfile::network(NetworkTarget::TcpHost {
                host: host.clone(),
                port: *port,
            }),
            Self::DirectTcp(host, port, scope) => LuaProfile::network(NetworkTarget::TcpScoped {
                host: host.clone(),
                port: *port,
                scope: *scope,
            }),
            Self::Rfc2217(host, port, serial) => LuaProfile::network(NetworkTarget::Rfc2217 {
                host: host.clone(),
                port: *port,
                serial: serial.clone(),
            }),
            Self::Ble(peer, rx, tx) => LuaProfile::native_ble(peer.clone(), rx, tx),
            Self::Mqtt(profile, _, _, scope, login) => LuaProfile::network(
                crate::pages::connect::DeviceWorkspace::mcp_mqtt_target(
                    profile,
                    login
                        .as_ref()
                        .map(|a| (a.username.as_str(), a.password.as_deref())),
                )
                .map_err(|_| "Invalid MQTT connection")?
                .with_mqtt_dial_scope(*scope)?,
            ),
        }
    }

    pub(super) fn domain(&self) -> &'static str {
        match self {
            Self::Uart(_) => "uart",
            Self::Udp(..) => "udp",
            Self::ModbusUart(..) | Self::ModbusTcp(..) => "modbus",
            Self::DirectTcp(..) | Self::Rfc2217(..) => "tcp",
            #[cfg(test)]
            Self::Tcp(..) => "tcp",
            Self::Ble(..) => "ble",
            Self::Mqtt(..) => "mqtt",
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

    pub(super) fn reserve_direct(
        &self,
        workspace: &mut crate::pages::connect::DeviceWorkspace,
    ) -> Result<Option<Arc<()>>, &'static str> {
        match self {
            Self::Ble(peer, ..) => workspace.reserve_mcp_ble(peer).map(Some),
            _ => self.reserve(workspace),
        }
    }

    pub(super) fn has_mqtt_subscription(&self) -> bool {
        matches!(self, Self::Mqtt(_, Some(_), _, _, _))
    }

    pub(super) fn has_mqtt_login(&self) -> bool {
        matches!(self, Self::Mqtt(_, _, _, _, Some(_)))
    }

    pub(super) fn needs_public(&self) -> bool {
        if let Self::Rfc2217(host, ..) = self {
            return !host
                .parse()
                .is_ok_and(|ip| janus_services::DialScope::Local.allows(ip));
        }
        matches!(
            self,
            Self::DirectTcp(_, _, janus_services::DialScope::Public)
                | Self::ModbusTcp(_, _, janus_services::DialScope::Public, _)
                | Self::Udp(_, janus_services::DialScope::Public)
                | Self::Mqtt(_, _, _, janus_services::DialScope::Public, _)
        )
    }

    pub(super) fn valid(&self) -> bool {
        self.profile().is_ok()
    }
}

pub(super) fn direct_host(
    host: &str,
    allow_public: bool,
) -> Option<(String, janus_services::DialScope)> {
    use janus_services::DialScope;
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    if host.eq_ignore_ascii_case("localhost") {
        return Some(("127.0.0.1".into(), DialScope::Local));
    }
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        let ip = ip.to_canonical();
        let scope = if DialScope::Local.allows(ip) {
            DialScope::Local
        } else {
            DialScope::Public
        };
        return ((scope == DialScope::Local || allow_public) && scope.allows(ip))
            .then(|| (ip.to_string(), scope));
    }
    if host.len() > 253
        || !host.trim_end_matches('.').split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return None;
    }
    Some((
        host.to_owned(),
        if allow_public {
            DialScope::Public
        } else {
            DialScope::Local
        },
    ))
}

pub(super) struct Profile {
    pub(super) id: u32,
    pub(super) target: Target,
    pub(super) job: Option<Job>,
    pub(super) direct: Option<Direct>,
}

pub(super) struct Job {
    runner: LuaConnections,
    deadline: Instant,
    pub(super) handle: Option<(u32, SessionKey)>,
    mqtt_rx: Option<mqtt::Subscription>,
    mqtt_submitted: bool,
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
            mqtt_rx: match target {
                Target::Mqtt(_, rx, _, _, _) => rx.clone(),
                _ => None,
            },
            mqtt_submitted: false,
        })
    }

    pub(super) fn poll(
        &mut self,
        app: &mut AppService,
    ) -> Result<Option<SessionKey>, &'static str> {
        if self.expired() {
            return Err("Connection open timed out");
        }
        let ready = self.runner.poll(app, ALIAS)?;
        if self.handle.is_none()
            && let (Some(key), Some(rx)) = (ready, self.mqtt_rx.as_ref())
        {
            if !self.mqtt_submitted {
                app.execute(key, rx.control())
                    .map_err(|_| "MQTT subscription could not be submitted")?;
                self.mqtt_submitted = true;
            }
            if !app
                .mqtt_snapshot_since(key, u64::MAX)
                .is_some_and(|s| s.granted_qos.contains_key(&rx.filter))
            {
                return Ok(None);
            }
        }
        Ok(ready)
    }

    pub(super) fn mqtt_receive(&self, app: &AppService, key: SessionKey) -> Option<mqtt::Receive> {
        let subscription = self.mqtt_rx.as_ref()?;
        let snapshot = app.mqtt_snapshot_since(key, u64::MAX)?;
        let qos = snapshot.granted_qos.get(&subscription.filter)?;
        Some(mqtt::Receive::active(subscription.clone(), *qos))
    }

    pub(super) fn scope(
        &self,
        app: &AppService,
        target: &Target,
        key: SessionKey,
    ) -> Result<Scope, &'static str> {
        match target {
            Target::Uart(_) => Ok(Scope::Uart),
            Target::Udp(config, _) => Ok(Scope::Udp {
                local: self.runner.udp_local(app, ALIAS)?,
                peer: config.peer,
            }),
            Target::ModbusUart(_, writable) => Ok(Scope::Modbus {
                mode: janus_services::ModbusMode::Rtu,
                writable: *writable,
            }),
            Target::ModbusTcp(_, _, _, writable) => Ok(Scope::Modbus {
                mode: janus_services::ModbusMode::Tcp,
                writable: *writable,
            }),
            Target::DirectTcp(..) | Target::Rfc2217(..) => Ok(Scope::Tcp),
            #[cfg(test)]
            Target::Tcp(..) => Ok(Scope::Tcp),
            Target::Mqtt(_, rx, tx, _, _) => Ok(Scope::Mqtt {
                rx: rx.as_ref().map(|r| r.topic.clone()).unwrap_or_default(),
                tx: tx.clone(),
            }),
            Target::Ble(..) => {
                let (tx, rx) = self.runner.routes(app, ALIAS)?;
                let tx = janus_services::ble::Path::from_route(&tx).ok_or("Missing BLE TX")?;
                let rx = janus_services::ble::Path::from_route(&rx).ok_or("Missing BLE RX")?;
                ble_scope(&app.ble_channels(key), rx, tx)
            }
        }
    }

    pub(super) fn udp_local(&self, app: &AppService) -> Result<std::net::SocketAddr, &'static str> {
        self.runner.udp_local(app, ALIAS)
    }

    pub(super) fn connected_output(&self, app: &AppService, id: u32) -> Value {
        if let Ok(local) = self.udp_local(app) {
            output(json!({"status":"connected","device":id,"local":local.to_string()}))
        } else {
            output(json!({"status":"connected","device":id}))
        }
    }

    pub(super) fn udp_send(
        &self,
        app: &mut AppService,
        bytes: Vec<u8>,
        active: impl Fn() -> bool,
    ) -> Result<janus_services::RequestId, &'static str> {
        self.runner.udp_send_guarded(app, ALIAS, bytes, active)
    }
    pub(super) fn modbus_read(
        &self,
        app: &mut AppService,
        request: janus_services::ModbusReadRequest,
        timeout_ms: u64,
        active: impl Fn() -> bool,
    ) -> Result<janus_services::RequestId, &'static str> {
        self.runner
            .modbus_read_guarded(app, ALIAS, request, timeout_ms, active)
    }
    pub(super) fn modbus_prepare_write(
        &self,
        app: &mut AppService,
        request: janus_services::ModbusWriteRequest,
        timeout_ms: u64,
        active: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Result<janus_services::ModbusWritePreview, &'static str> {
        self.runner
            .modbus_prepare_write_for_mcp_guarded(app, ALIAS, request, timeout_ms, active)
    }
    pub(super) fn modbus_write_status(
        &self,
        app: &mut AppService,
        id: u64,
    ) -> Result<janus_services::RemoteModbusWriteStatus, &'static str> {
        self.runner.modbus_write_status(app, ALIAS, id)
    }
    pub(super) fn modbus_cancel_write(
        &self,
        app: &mut AppService,
        id: u64,
    ) -> Result<bool, &'static str> {
        self.runner.modbus_cancel_write(app, ALIAS, id)
    }
    pub(super) fn modbus_status(
        &self,
        app: &mut AppService,
    ) -> Result<Option<janus_services::ModbusStatus>, &'static str> {
        self.runner.modbus_status(app, ALIAS)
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
    fn address_policy_disallows_metadata_ranges_even_with_public_access() {
        use janus_services::DialScope;
        assert_eq!(
            direct_host("localhost", false),
            Some(("127.0.0.1".into(), DialScope::Local))
        );
        assert_eq!(
            direct_host("dev-broker.example", false),
            Some(("dev-broker.example".into(), DialScope::Local))
        );
        assert!(direct_host("169.254.169.254", true).is_none());
        assert!(direct_host("::ffff:169.254.169.254", true).is_none());
        assert!(direct_host("fe80::1", true).is_none());
        assert!(direct_host("https://broker.example", true).is_none());
        assert!(direct_host("203.0.113.5", false).is_none());
        assert!(direct_host("203.0.113.5", true).is_some());
    }

    #[test]
    fn scoped_tcp_resolves_localhost_and_retires_only_its_lease() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut app = AppService::with_mode(ServiceMode::Hardware);
        let target = Target::DirectTcp("localhost".into(), port, janus_services::DialScope::Local);
        let mut job = Job::start(&app, &target).unwrap();
        let limit = Instant::now() + Duration::from_secs(4);
        let key = loop {
            app.pump();
            if let Some(key) = job.poll(&mut app).unwrap() {
                break key;
            }
            assert!(Instant::now() < limit);
            std::thread::sleep(Duration::from_millis(5));
        };
        let (peer, _) = listener.accept().unwrap();
        assert!(peer.peer_addr().unwrap().ip().is_loopback());
        job.handle = Some((1, key));
        assert_eq!(job.scope(&app, &target, key).unwrap(), Scope::Tcp);
        job.close(&mut app).unwrap();
    }

    #[test]
    fn direct_mqtt_waits_for_the_exact_subscription_ack() {
        use std::io::{Read, Write};
        fn packet(peer: &mut std::net::TcpStream) -> (u8, Vec<u8>) {
            let mut header = [0; 2];
            peer.read_exact(&mut header).unwrap();
            assert!(header[1] < 128);
            let mut body = vec![0; header[1] as usize];
            peer.read_exact(&mut body).unwrap();
            (header[0], body)
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let (submitted, received) = std::sync::mpsc::sync_channel(1);
        let (release, hold) = std::sync::mpsc::sync_channel(1);
        let broker = std::thread::spawn(move || {
            let limit = Instant::now() + Duration::from_secs(4);
            let mut peer = loop {
                match listener.accept() {
                    Ok((peer, _)) => break peer,
                    Err(e)
                        if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < limit =>
                    {
                        std::thread::sleep(Duration::from_millis(2))
                    }
                    Err(e) => panic!("broker accept failed: {e}"),
                }
            };
            peer.set_nonblocking(false).unwrap();
            peer.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
            let (head, _) = packet(&mut peer);
            assert_eq!(head, 0x10);
            peer.write_all(&[0x20, 2, 0, 0]).unwrap();
            let (head, sub) = packet(&mut peer);
            assert_eq!(head, 0x82);
            assert_eq!(&sub[4..sub.len() - 1], b"janus/direct/rx");
            submitted.send(()).unwrap();
            hold.recv_timeout(Duration::from_secs(4)).unwrap();
            peer.write_all(&[0x90, 3, sub[0], sub[1], 0]).unwrap();
            let mut close = [0; 2];
            let _ = peer.read(&mut close);
        });
        let mut app = AppService::with_mode(ServiceMode::Hardware);
        let profile = janus_services::MqttProfile {
            host: "localhost".into(),
            port,
            plain_tcp: true,
            ..Default::default()
        };
        let target = Target::Mqtt(
            Box::new(profile),
            mqtt::Subscription::parse(
                "janus/direct/rx",
                None,
                janus_services::mqtt::MqttVersion::V311,
            )
            .unwrap(),
            "janus/direct/tx".into(),
            janus_services::DialScope::Local,
            None,
        );
        let mut job = Job::start(&app, &target).unwrap();
        let limit = Instant::now() + Duration::from_secs(5);
        loop {
            app.pump();
            assert!(
                job.poll(&mut app).unwrap().is_none(),
                "not ready before SUBACK"
            );
            if received.try_recv().is_ok() {
                break;
            }
            assert!(Instant::now() < limit);
            std::thread::sleep(Duration::from_millis(5));
        }
        release.send(()).unwrap();
        let key = loop {
            app.pump();
            if let Some(key) = job.poll(&mut app).unwrap() {
                break key;
            }
            assert!(Instant::now() < limit);
            std::thread::sleep(Duration::from_millis(5));
        };
        job.handle = Some((1, key));
        assert_eq!(
            job.scope(&app, &target, key).unwrap(),
            Scope::Mqtt {
                rx: "janus/direct/rx".into(),
                tx: "janus/direct/tx".into()
            }
        );
        job.close(&mut app).unwrap();
        broker.join().unwrap();
    }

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
