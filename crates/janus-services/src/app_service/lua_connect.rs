//! Host-supplied, one-shot connection grants for a single Lua run.
//!
//! The script can name a grant but cannot construct a target, inspect secrets,
//! choose a different endpoint or present a raw session ID to close.
use super::{AppService, ServiceMode, validate_params};
use crate::{
    ConnectParams, DeviceManager, NetworkTarget, PreparedNetwork, Route, SessionKey,
    TransportState, TransportType, device_manager::DeviceHandle,
};
use std::{
    collections::{HashMap, HashSet},
    net::SocketAddr,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

type Outcome<T> = Result<T, &'static str>;
const EXPIRED: &str = "connection grant expired";
const UNAVAILABLE: &str = "connection unavailable";
const INVALID: &str = "invalid connection grant";

type Opener = Box<dyn FnOnce(&dyn Fn() -> bool) -> Outcome<Ready> + Send>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Purpose {
    Raw,
    Modbus,
    ModbusWrite,
    Udp,
}

/// Deliberately neither serializable, cloneable nor printable.
pub struct LuaProfile {
    purpose: Purpose,
    transient_mqtt: bool,
    transport: TransportType,
    prepare: Opener,
    serial_port: Option<String>,
}

enum Ready {
    Serial(ConnectParams, Box<DeviceHandle>, Instant),
    Network(Box<PreparedNetwork>),
    #[cfg(feature = "ble-native")]
    Ble(Box<crate::PreparedBle>),
}

impl LuaProfile {
    pub fn serial(params: ConnectParams) -> Outcome<Self> {
        validate_params(&params).map_err(|_| INVALID)?;
        Ok(Self {
            purpose: Purpose::Raw,
            transient_mqtt: false,
            transport: TransportType::Serial,
            serial_port: Some(params.port_name.clone()),
            prepare: Box::new(move |_| {
                let started = Instant::now();
                let handle = DeviceManager::prepare_serial(&params).map_err(|_| UNAVAILABLE)?;
                Ok(Ready::Serial(params, Box::new(handle), started))
            }),
        })
    }

    pub fn network(target: NetworkTarget) -> Outcome<Self> {
        use NetworkTarget::*;
        let (transport, port) = match &target {
            Tcp(addr) => {
                janus_transports::TcpTransport::new(*addr).map_err(|_| INVALID)?;
                (TransportType::Tcp, addr.port())
            }
            TcpHost { host, port } | TcpScoped { host, port, .. } | Rfc2217 { host, port, .. } => {
                janus_transports::TcpTransport::with_host(host, *port).map_err(|_| INVALID)?;
                (TransportType::Tcp, *port)
            }
            MqttTcp { host, port, .. }
            | MqttTls { host, port, .. }
            | MqttTcpConfigured { host, port, .. }
            | MqttTlsConfigured { host, port, .. }
            | Mqtt5TcpConfigured { host, port, .. }
            | Mqtt5TlsConfigured { host, port, .. }
            | MqttWebSocketConfigured { host, port, .. }
                if !host.trim().is_empty() =>
            {
                (TransportType::Mqtt, *port)
            }
            _ => return Err(INVALID),
        };
        if port == 0 {
            return Err(INVALID);
        }
        let transient_mqtt = match &target {
            MqttTcp { .. } | MqttTls { .. } => true,
            MqttTcpConfigured { options, .. }
            | MqttTlsConfigured { options, .. }
            | Mqtt5TcpConfigured { options, .. }
            | Mqtt5TlsConfigured { options, .. }
            | MqttWebSocketConfigured { options, .. } => options.is_transient_session(),
            _ => false,
        };
        Ok(Self {
            purpose: Purpose::Raw,
            transient_mqtt,
            transport,
            serial_port: None,
            prepare: Box::new(move |_| {
                target
                    .open()
                    .map(|p| Ready::Network(Box::new(p)))
                    .map_err(|_| UNAVAILABLE)
            }),
        })
    }

    #[cfg(feature = "ble-native")]
    pub fn ble<B: crate::ble::BleBackend>(
        backend: B,
        config: crate::ble::BleConfig<B::Id>,
    ) -> Outcome<Self> {
        if [config.rx, config.tx]
            .iter()
            .any(|p| p.service == 0 || p.characteristic == 0)
        {
            return Err(INVALID);
        }
        Ok(Self {
            purpose: Purpose::Raw,
            transient_mqtt: false,
            transport: TransportType::BleNative,
            serial_port: None,
            // Do not subscribe to characteristics outside the selected RX path.
            prepare: Box::new(move |_| {
                crate::PreparedBle::with_scope(backend, config, true)
                    .map(|p| Ready::Ble(Box::new(p)))
                    .map_err(|_| UNAVAILABLE)
            }),
        })
    }

    /// Consume an actual scan result. Only the UI may select the UUIDs;
    /// leaving them blank requires an unambiguous discovery result.
    #[cfg(feature = "ble-native")]
    pub fn native_ble(device: crate::ScanDevice, notify: &str, write: &str) -> Outcome<Self> {
        use crate::ble_scan::parse_characteristic;
        let requested = (
            parse_characteristic(notify).map_err(|_| INVALID)?,
            parse_characteristic(write).map_err(|_| INVALID)?,
        );
        Ok(Self {
            purpose: Purpose::Raw,
            transient_mqtt: false,
            transport: TransportType::BleNative,
            serial_port: None,
            prepare: Box::new(move |active| {
                device
                    .prepare_lua(requested, active)
                    .map(|p| Ready::Ble(Box::new(p)))
                    .map_err(|_| UNAVAILABLE)
            }),
        })
    }

    pub fn modbus_serial(params: ConnectParams) -> Outcome<Self> {
        if super::modbus_read::serial_gap(&params).is_none() {
            return Err(INVALID);
        }
        let mut profile = Self::serial(params)?;
        profile.purpose = Purpose::Modbus;
        Ok(profile)
    }

    pub fn modbus_tcp(target: NetworkTarget) -> Outcome<Self> {
        match &target {
            NetworkTarget::Tcp(addr)
                if addr.ip().to_canonical() == addr.ip()
                    && crate::DialScope::Local.allows(addr.ip()) => {}
            NetworkTarget::TcpScoped { host, scope, .. } => {
                if let Ok(ip) = host.trim_matches(['[', ']']).parse::<std::net::IpAddr>() {
                    if ip.to_canonical() != ip || !scope.allows(ip) {
                        return Err(INVALID);
                    }
                }
            }
            _ => return Err(INVALID),
        }
        let mut profile = Self::network(target)?;
        profile.purpose = Purpose::Modbus;
        Ok(profile)
    }

    /// Explicit separate profile; an existing read-only alias cannot be promoted.
    pub fn modbus_write_serial(params: ConnectParams) -> Outcome<Self> {
        let mut profile = Self::modbus_serial(params)?;
        profile.purpose = Purpose::ModbusWrite;
        Ok(profile)
    }

    pub fn modbus_write_tcp(target: NetworkTarget) -> Outcome<Self> {
        let mut profile = Self::modbus_tcp(target)?;
        profile.purpose = Purpose::ModbusWrite;
        Ok(profile)
    }

    pub fn udp(config: crate::UdpConfig, scope: crate::DialScope) -> Outcome<Self> {
        config.validate().map_err(|_| INVALID)?;
        let bind = config.bind.ip();
        if bind.to_canonical() != bind || !crate::DialScope::Local.allows(bind) {
            return Err(INVALID);
        }
        match config.peer {
            Some(peer)
                if config.receive_from_peer_only
                    && peer.ip().to_canonical() == peer.ip()
                    && scope.allows(peer.ip()) => {}
            None if !config.receive_from_peer_only && bind.is_loopback() => {}
            _ => return Err(INVALID),
        }
        Ok(Self {
            purpose: Purpose::Udp,
            transient_mqtt: false,
            transport: TransportType::Udp,
            serial_port: None,
            prepare: Box::new(move |_| {
                NetworkTarget::Udp(config)
                    .open()
                    .map(|p| Ready::Network(Box::new(p)))
                    .map_err(|_| UNAVAILABLE)
            }),
        })
    }

    pub fn is_typed(&self) -> bool {
        self.purpose != Purpose::Raw
    }
    pub fn transport(&self) -> TransportType {
        self.transport
    }
}

struct Run {
    cancel: Arc<AtomicBool>,
    deadline: Instant,
    stopped: AtomicBool,
}

impl Run {
    fn active(&self) -> bool {
        !self.stopped.load(Ordering::Acquire)
            && !self.cancel.load(Ordering::Acquire)
            && Instant::now() < self.deadline
    }
}

#[derive(Default)]
pub(super) struct Leases {
    service: Arc<()>,
    owned: HashMap<SessionKey, Lease>,
    closing_guards: HashMap<SessionKey, Arc<()>>,
    typed_epochs: HashSet<SessionKey>,
}

struct Lease {
    purpose: Purpose,
    typed_token: Option<Arc<()>>,
    udp_local: Option<SocketAddr>,
    modbus_write_peer: Option<SocketAddr>,
    run: Weak<Run>,
    transient_mqtt: bool,
    retire: Arc<AtomicBool>,
    serial_port: Option<String>,
    guard: Option<Arc<()>>,
}

impl Lease {
    fn active(&self) -> bool {
        !self.retire.load(Ordering::Acquire) && self.run.upgrade().is_some_and(|r| r.active())
    }

    fn belongs_to(&self, run: &Arc<Run>) -> bool {
        self.run.ptr_eq(&Arc::downgrade(run))
    }
}

/// Exact private capability; active flags are checked by the actual L0
/// admission, not solely by the caller-side alias lookup.
#[derive(Clone)]
pub(super) struct TypedPermit {
    pub(super) token: Arc<()>,
    run: Weak<Run>,
    retire: Arc<AtomicBool>,
}
impl TypedPermit {
    pub(super) fn active(&self) -> bool {
        !self.retire.load(Ordering::Acquire) && self.run.upgrade().is_some_and(|r| r.active())
    }
}

impl AppService {
    /// Identify an exact exclusive typed session without exposing its token.
    pub fn is_typed_lua_session(&self, key: SessionKey) -> bool {
        self.lua_typed_session(key)
    }
    /// Exact numeric peer captured from the successfully opened socket before
    /// attachment. A write-capable TCP lease never follows DNS or reconnects
    /// to a different peer. Ordinary/manual identities remain unchanged.
    pub(super) fn lua_modbus_write_peer(&self, key: SessionKey) -> Option<SocketAddr> {
        self.lua_leases
            .owned
            .get(&key)
            .filter(|lease| lease.purpose == Purpose::ModbusWrite && lease.active())
            .and_then(|lease| lease.modbus_write_peer)
    }

    pub(super) fn lua_modbus_write_session(&self, key: SessionKey) -> bool {
        self.lua_leases
            .owned
            .get(&key)
            .is_some_and(|lease| lease.purpose == Purpose::ModbusWrite)
    }

    pub(super) fn lua_typed_session(&self, key: SessionKey) -> bool {
        self.lua_leases.typed_epochs.contains(&key)
    }
    pub(super) fn reject_lua_typed(&self, key: SessionKey) -> Result<(), crate::Error> {
        if self.lua_typed_session(key) {
            Err(crate::Error::Operation(
                "typed Lua session is exclusive".into(),
            ))
        } else {
            Ok(())
        }
    }
    /// True for a currently owned or retiring exact Worker/agent session.
    pub(super) fn lua_owns_session(&self, key: SessionKey) -> bool {
        // Retired leases may still own the exact transport until their close
        // tail is drained; never adopt one as a local Modbus session.
        self.lua_leases.owned.contains_key(&key)
            || self.lua_leases.closing_guards.contains_key(&key)
            || self.lua_typed_session(key)
    }

    /// Prove this exact session is script-owned and has no persistent broker state.
    pub(crate) fn lua_mqtt_control_owned(&self, key: SessionKey) -> bool {
        self.lua_leases
            .owned
            .get(&key)
            .is_some_and(|lease| lease.active() && lease.transient_mqtt)
            && self.session_key(key.session_id) == Some(key)
            && self
                .mqtt_connack(key)
                .is_some_and(|ack| !ack.session_present)
            && match self.mqtt_version(key) {
                Some(crate::mqtt::MqttVersion::V311) => true,
                Some(crate::mqtt::MqttVersion::V5) => self.mqtt5_session_expiry(key) == Some(0),
                None => false,
            }
    }

    pub(crate) fn lua_mqtt_control_retire(&self, key: SessionKey) -> Option<Arc<AtomicBool>> {
        self.lua_mqtt_control_owned(key)
            .then(|| self.lua_leases.owned[&key].retire.clone())
    }

    #[cfg(all(windows, feature = "ble-native"))]
    pub(crate) fn lua_owns_ble_rx(&self, key: SessionKey, path: crate::ble::Path) -> bool {
        self.lua_leases.owned.get(&key).is_some_and(Lease::active)
            && self.session_key(key.session_id) == Some(key)
            && self.live_session(key).is_some_and(|session| {
                session.state == TransportState::Open && session.capabilities.rx == path.into()
            })
    }

    #[cfg(feature = "ble-native")]
    fn lua_ble_routes_owned(&self, key: SessionKey, tx: &Route, rx: &Route) -> bool {
        self.lua_leases.owned.get(&key).is_some_and(Lease::active)
            && self.session_key(key.session_id) == Some(key)
            && self.devices.ble_session(key).is_some()
            && self.live_session(key).is_some_and(|session| {
                session.state == TransportState::Open
                    && &session.capabilities.tx == tx
                    && &session.capabilities.rx == rx
            })
    }

    /// A script connection starts RAW. Explicitly bind its live decoder on
    /// its original, authorized routes only; never reinitialize a binding.
    #[cfg(feature = "ble-native")]
    pub(crate) fn bind_lua_ble_gh3220(
        &mut self,
        key: SessionKey,
        previous: Option<crate::StreamBinding>,
        tx: &Route,
        rx: Option<&Route>,
    ) -> Result<(crate::StreamBinding, Option<Instant>), String> {
        let rx = rx.ok_or("route_mismatch")?;
        if !self.lua_ble_routes_owned(key, tx, rx) {
            return Err("permission_denied".into());
        }
        if !self.automation_ready(key) {
            return Err("busy".into());
        }
        let b = previous
            .filter(|b| b.device_id == key.session_id && b.transport == TransportType::BleNative)
            .filter(|b| self.stream_binding(key.session_id).ok() == Some(*b))
            .ok_or("not_bound")?;
        let [receive, send] = self.protocol_ble_paths(b).ok_or("route_mismatch")?;
        if *tx != send.into() || *rx != receive.into() {
            return Err("route_mismatch".into());
        }
        if b.protocol.id == "gh-uprotocol" {
            return Ok((b, None));
        }
        if b.protocol.id != "raw" {
            return Err("binding_conflict".into());
        }
        let next = self
            .bind_ble_protocol(
                b,
                [receive, send],
                crate::ProtocolConfig {
                    id: "gh-uprotocol".into(),
                    version: 1,
                    line: None,
                },
                None,
                None,
            )
            .map_err(|e| e.to_string())?;
        // Same cutoff as L2 so an undelivered L0 notification belongs to
        // both new decoders or to neither. No other event is processed here.
        let boundary = self
            .checked_stream(next)
            .map_err(|e| e.to_string())?
            .boundary;
        Ok((next, Some(boundary)))
    }

    /// Resolve the immutable endpoint only for an exact live Lua-owned UART.
    pub(crate) fn lua_serial_port(&self, key: SessionKey) -> Option<&str> {
        let lease = self.lua_leases.owned.get(&key)?;
        if self.session_key(key.session_id) != Some(key) || !lease.active() {
            return None;
        }
        if lease.purpose != Purpose::Raw {
            return None;
        }
        lease.serial_port.as_deref()
    }

    pub(super) fn reap_lua_closing_guards(&mut self) {
        self.lua_leases
            .typed_epochs
            .retain(|key| self.devices.key(key.session_id) == Some(*key));
        self.lua_leases
            .closing_guards
            .retain(|key, _| self.devices.key(key.session_id) == Some(*key));
    }

    /// Handle an abandoned runner as well as explicit shutdown. A later epoch
    /// using the same numeric ID is never closed by an old lease.
    pub(crate) fn reap_lua_connections(&mut self) {
        self.reap_lua_closing_guards();
        self.lua_leases.owned.retain(|key, owner| {
            if self.devices.key(key.session_id) != Some(*key) {
                return false;
            }
            if owner.active() {
                return true;
            }
            if self.devices.disconnect(key.session_id).is_err() {
                return true;
            }
            if let Some(guard) = owner.guard.take() {
                self.lua_leases.closing_guards.insert(*key, guard);
            }
            false
        });
    }
}

struct Prepared {
    result: Option<Outcome<Ready>>,
    guard: Option<Arc<()>>,
}

impl Prepared {
    fn take(mut self) -> Outcome<(Ready, Option<Arc<()>>)> {
        Ok((self.result.take().ok_or(UNAVAILABLE)??, self.guard.take()))
    }
}

impl Drop for Prepared {
    fn drop(&mut self) {
        #[cfg(feature = "ble-native")]
        if self.guard.is_some()
            && matches!(self.result, Some(Ok(Ready::Ble(_))))
            && let (Some(Ok(Ready::Ble(ready))), Some(guard)) =
                (self.result.take(), self.guard.take())
        {
            ready.discard_with_guard(guard);
        }
    }
}

enum State {
    Frozen(LuaProfile),
    Pending(flume::Receiver<Prepared>),
    Live(SessionKey),
    Closed,
    Spent,
}
struct Grant {
    purpose: Purpose,
    transient_mqtt: bool,
    transport: TransportType,
    state: State,
}

fn serial_available(app: &AppService, port: &str) -> Outcome<()> {
    app.ensure_serial_not_bridged(port)
        .map_err(|_| UNAVAILABLE)?;
    #[cfg(all(windows, feature = "mcp-local-dev"))]
    app.ensure_mcp_uart_reservation_free()
        .map_err(|_| UNAVAILABLE)?;
    Ok(())
}

impl Ready {
    fn serial_port(&self) -> Option<&str> {
        match self {
            Self::Serial(params, ..) => Some(&params.port_name),
            _ => None,
        }
    }

    fn seal_typed(&self, owner: &Arc<()>) -> Outcome<()> {
        match self {
            Self::Serial(_, handle, _) => handle.seal_typed(owner).map_err(|_| UNAVAILABLE),
            Self::Network(ready) => ready.seal_typed(owner).map_err(|_| UNAVAILABLE),
            #[cfg(feature = "ble-native")]
            Self::Ble(_) => Err(INVALID),
        }
    }
    fn udp_local(&self) -> Option<SocketAddr> {
        match self {
            Self::Network(ready) => ready.typed_udp_local(),
            _ => None,
        }
    }

    fn attach(self, app: &mut AppService) -> Outcome<SessionKey> {
        match self {
            Self::Serial(params, handle, started) => {
                serial_available(app, &params.port_name)?;
                app.attach_opened_serial(&params, *handle, started)
                    .map_err(|_| UNAVAILABLE)
            }
            Self::Network(network) => app.attach_network(*network).map_err(|_| UNAVAILABLE),
            #[cfg(feature = "ble-native")]
            Self::Ble(ble) => {
                let id = app.attach_ble(*ble).map_err(|_| UNAVAILABLE)?;
                app.session_key(id).ok_or(UNAVAILABLE)
            }
        }
    }
}

/// Call begin on an explicit script request, poll from the normal app pump,
/// and shut down on all exit paths. No target is opened on construction.
pub struct LuaConnections {
    grants: HashMap<String, Grant>,
    run: Arc<Run>,
    service: Option<Arc<()>>,
}

impl LuaConnections {
    pub fn new(
        profiles: Vec<(String, LuaProfile)>,
        cancel: Arc<AtomicBool>,
        deadline: Instant,
    ) -> Outcome<Self> {
        if profiles.len() > 8 {
            return Err(INVALID);
        }
        let mut grants = HashMap::new();
        for (alias, profile) in profiles {
            if alias.is_empty()
                || alias.len() > 64
                || alias.trim() != alias
                || alias.chars().any(char::is_control)
                || grants.contains_key(&alias)
            {
                return Err(INVALID);
            }
            grants.insert(
                alias,
                Grant {
                    purpose: profile.purpose,
                    transient_mqtt: profile.transient_mqtt,
                    transport: profile.transport(),
                    state: State::Frozen(profile),
                },
            );
        }
        let run = Arc::new(Run {
            cancel,
            deadline,
            stopped: AtomicBool::new(false),
        });
        if !run.active() {
            return Err(EXPIRED);
        }
        Ok(Self {
            grants,
            run,
            service: None,
        })
    }

    pub fn transport(&self, alias: &str) -> Option<TransportType> {
        self.grants.get(alias).map(|g| g.transport)
    }

    pub fn is_typed(&self, alias: &str) -> bool {
        self.grants
            .get(alias)
            .is_some_and(|g| g.purpose != Purpose::Raw)
    }
    fn typed(
        &self,
        app: &AppService,
        alias: &str,
        purpose: Purpose,
    ) -> Outcome<(SessionKey, TypedPermit)> {
        self.check_service(app)?;
        if !self.run.active() {
            return Err(EXPIRED);
        }
        let grant = self
            .grants
            .get(alias)
            .filter(|g| g.purpose == purpose)
            .ok_or(INVALID)?;
        let State::Live(key) = grant.state else {
            return Err(UNAVAILABLE);
        };
        Self::check_live(app, &self.run, key)?;
        let lease = app
            .lua_leases
            .owned
            .get(&key)
            .filter(|l| l.purpose == purpose && l.active())
            .ok_or(UNAVAILABLE)?;
        let permit = TypedPermit {
            token: lease.typed_token.clone().ok_or(INVALID)?,
            run: lease.run.clone(),
            retire: lease.retire.clone(),
        };
        Ok((key, permit))
    }
    fn typed_modbus_read(
        &self,
        app: &AppService,
        alias: &str,
    ) -> Outcome<(SessionKey, TypedPermit)> {
        match self.grants.get(alias).map(|g| g.purpose) {
            Some(Purpose::ModbusWrite) => self.typed(app, alias, Purpose::ModbusWrite),
            _ => self.typed(app, alias, Purpose::Modbus),
        }
    }

    pub fn modbus_prepare_write_guarded(
        &self,
        app: &mut AppService,
        alias: &str,
        request: janus_protocols::modbus::WriteRequest,
        timeout_ms: u64,
        active: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Outcome<super::ModbusWritePreview> {
        self.prepare_remote_modbus_write(
            app,
            alias,
            request,
            timeout_ms,
            super::RemoteModbusWriteOrigin::Lua,
            active,
        )
    }

    /// MCP's trusted resident host entry point; the caller cannot supply an
    /// origin string as a tool argument or impersonate the local operator.
    pub fn modbus_prepare_write_for_mcp_guarded(
        &self,
        app: &mut AppService,
        alias: &str,
        request: janus_protocols::modbus::WriteRequest,
        timeout_ms: u64,
        active: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Outcome<super::ModbusWritePreview> {
        self.prepare_remote_modbus_write(
            app,
            alias,
            request,
            timeout_ms,
            super::RemoteModbusWriteOrigin::Mcp,
            active,
        )
    }

    fn prepare_remote_modbus_write(
        &self,
        app: &mut AppService,
        alias: &str,
        request: janus_protocols::modbus::WriteRequest,
        timeout_ms: u64,
        origin: super::RemoteModbusWriteOrigin,
        active: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Outcome<super::ModbusWritePreview> {
        let (key, permit) = self.typed(app, alias, Purpose::ModbusWrite)?;
        if !active() {
            return Err(EXPIRED);
        }
        app.lua_prepare_modbus_write(key, request, timeout_ms, permit, origin, Box::new(active))
            .map_err(|_| UNAVAILABLE)
    }

    pub fn modbus_write_status(
        &self,
        app: &mut AppService,
        alias: &str,
        id: u64,
    ) -> Outcome<super::RemoteModbusWriteStatus> {
        let (key, permit) = self.typed(app, alias, Purpose::ModbusWrite)?;
        app.lua_remote_write_status(key, id, &permit)
            .ok_or(UNAVAILABLE)
    }

    pub fn modbus_cancel_write(&self, app: &mut AppService, alias: &str, id: u64) -> Outcome<bool> {
        let (key, permit) = self.typed(app, alias, Purpose::ModbusWrite)?;
        Ok(app.lua_cancel_remote_write(key, id, &permit))
    }

    pub fn modbus_read(
        &self,
        app: &mut AppService,
        alias: &str,
        request: janus_protocols::modbus::ReadRequest,
        timeout_ms: u64,
    ) -> Outcome<crate::RequestId> {
        self.modbus_read_guarded(app, alias, request, timeout_ms, || true)
    }
    /// Additional authority (e.g. resident client wall-clock trust) is
    /// rechecked at actual L0 admission, not merely at RPC dispatch.
    pub fn modbus_read_guarded(
        &self,
        app: &mut AppService,
        alias: &str,
        request: janus_protocols::modbus::ReadRequest,
        timeout_ms: u64,
        active: impl Fn() -> bool,
    ) -> Outcome<crate::RequestId> {
        let (key, permit) = self.typed_modbus_read(app, alias)?;
        if !active() {
            return Err(EXPIRED);
        }
        app.lua_modbus_read(key, request, timeout_ms, &permit, &active)
            .map_err(|_| UNAVAILABLE)
    }
    pub fn modbus_status(
        &self,
        app: &mut AppService,
        alias: &str,
    ) -> Outcome<Option<crate::ModbusStatus>> {
        self.modbus_status_at(app, alias, Instant::now())
    }
    fn modbus_status_at(
        &self,
        app: &mut AppService,
        alias: &str,
        now: Instant,
    ) -> Outcome<Option<crate::ModbusStatus>> {
        let (key, _) = self.typed_modbus_read(app, alias)?;
        // Drain a bounded exact-session waterline before presenting a terminal
        // status. An RX packet timestamped before its deadline may be queued.
        app.settle_modbus_events(key);
        let (current, permit) = self.typed_modbus_read(app, alias)?;
        if current != key || !permit.active() {
            return Err(UNAVAILABLE);
        }
        Ok(app.lua_modbus_settled_status(key, now))
    }
    pub fn udp_send(
        &self,
        app: &mut AppService,
        alias: &str,
        data: Vec<u8>,
    ) -> Outcome<crate::RequestId> {
        self.udp_send_guarded(app, alias, data, || true)
    }
    pub fn udp_send_guarded(
        &self,
        app: &mut AppService,
        alias: &str,
        data: Vec<u8>,
        active: impl Fn() -> bool,
    ) -> Outcome<crate::RequestId> {
        let (key, permit) = self.typed(app, alias, Purpose::Udp)?;
        if data.len() > crate::MAX_UDP_PAYLOAD {
            return Err(INVALID);
        }
        if !active() {
            return Err(EXPIRED);
        }
        app.devices
            .send_typed(key, crate::SendRequest::bytes(data), &permit.token, || {
                permit.active() && active()
            })
            .map_err(|_| UNAVAILABLE)
    }
    pub fn udp_local(&self, app: &AppService, alias: &str) -> Outcome<SocketAddr> {
        let (key, _) = self.typed(app, alias, Purpose::Udp)?;
        app.lua_leases
            .owned
            .get(&key)
            .and_then(|l| l.udp_local)
            .ok_or(UNAVAILABLE)
    }

    /// Actual (TX, RX) routes for the live grant. MQTT topics must be
    /// explicitly supplied by the host; a connection does not authorize one.
    pub fn routes(&self, app: &AppService, alias: &str) -> Outcome<(Route, Route)> {
        self.check_service(app)?;
        if !self.run.active() {
            return Err(EXPIRED);
        }
        let grant = self.grants.get(alias).ok_or(INVALID)?;
        let State::Live(key) = grant.state else {
            return Err(UNAVAILABLE);
        };
        Self::check_live(app, &self.run, key)?;
        if grant.transport == TransportType::Mqtt || grant.purpose != Purpose::Raw {
            return Err(INVALID);
        }
        let caps = app.capabilities(key.session_id).ok_or(UNAVAILABLE)?;
        Ok((caps.tx.clone(), caps.rx.clone()))
    }

    /// Bind explicit permission to this run's UART and its exact worker host.
    pub fn authorize_serial_config(
        &self,
        app: &mut AppService,
        alias: &str,
        host: &crate::automation::ExternalHost,
    ) -> Outcome<()> {
        self.check_service(app)?;
        if !self.run.active() {
            return Err(EXPIRED);
        }
        let grant = self.grants.get(alias).ok_or(INVALID)?;
        let State::Live(key) = grant.state else {
            return Err(UNAVAILABLE);
        };
        Self::check_live(app, &self.run, key)?;
        if grant.purpose != Purpose::Raw
            || self.transport(alias) != Some(TransportType::Serial)
            || app.lua_serial_port(key).is_none()
        {
            return Err(INVALID);
        }
        app.grant_lua_serial_config(key, host)
    }

    /// Allow this exact worker bridge to bind its run-owned BLE session's
    /// GH3220 protocol. Does not change connection parameters or read/write grants.
    #[cfg(feature = "ble-native")]
    pub fn authorize_ble_protocol(
        &self,
        app: &mut AppService,
        alias: &str,
        host: &crate::automation::ExternalHost,
    ) -> Outcome<()> {
        let (tx, rx) = self.routes(app, alias)?;
        let State::Live(key) = self.grants.get(alias).ok_or(INVALID)?.state else {
            return Err(UNAVAILABLE);
        };
        if self.transport(alias) != Some(TransportType::BleNative)
            || !app.lua_ble_routes_owned(key, &tx, &rx)
        {
            return Err("permission_denied");
        }
        app.grant_lua_ble_protocol(key, &tx, &rx, host)
    }

    /// Approve a read only on the actually readable RX characteristic of a
    /// newly opened run-owned BLE session, never a borrowed user connection.
    #[cfg(all(windows, feature = "ble-native"))]
    pub fn authorize_ble_read(
        &self,
        app: &mut AppService,
        alias: &str,
        path: crate::ble::Path,
        host: &crate::automation::ExternalHost,
    ) -> Outcome<()> {
        self.check_service(app)?;
        if !self.run.active() {
            return Err(EXPIRED);
        }
        let grant = self.grants.get(alias).ok_or(INVALID)?;
        let State::Live(key) = grant.state else {
            return Err(UNAVAILABLE);
        };
        Self::check_live(app, &self.run, key)?;
        if grant.transport != TransportType::BleNative || !app.lua_ble_read_ready(key, path) {
            return Err("permission_denied");
        }
        app.grant_lua_ble_read(key, path, host)
    }

    /// Grant one operator-selected secondary notification path, on a BLE
    /// session opened by this exact Lua run, never on a borrowed connection.
    #[cfg(feature = "ble-native")]
    pub fn authorize_ble_notification(
        &self,
        app: &AppService,
        alias: &str,
        path: crate::ble::Path,
    ) -> Outcome<crate::ble::GattNotifyPermit> {
        self.check_service(app)?;
        if !self.run.active() {
            return Err(EXPIRED);
        }
        let grant = self.grants.get(alias).ok_or(INVALID)?;
        let State::Live(key) = grant.state else {
            return Err(UNAVAILABLE);
        };
        Self::check_live(app, &self.run, key)?;
        if grant.transport != TransportType::BleNative {
            return Err("permission_denied");
        }
        app.lua_notification_permit(key, path)
    }

    /// Freeze the exact approved RX topic onto this run's own worker bridge.
    pub fn authorize_mqtt_control(
        &self,
        app: &mut AppService,
        alias: &str,
        topic: &str,
        host: &mut crate::automation::ExternalHost,
    ) -> Outcome<()> {
        self.check_service(app)?;
        if !self.run.active() {
            return Err(EXPIRED);
        }
        let grant = self.grants.get(alias).ok_or(INVALID)?;
        let State::Live(key) = grant.state else {
            return Err(UNAVAILABLE);
        };
        Self::check_live(app, &self.run, key)?;
        if !app.lua_mqtt_control_owned(key) {
            return Err("permission_denied");
        }
        app.grant_lua_mqtt_control(key, topic, host)
    }

    fn check_service(&self, app: &AppService) -> Outcome<()> {
        if app.mode != ServiceMode::Hardware
            || self
                .service
                .as_ref()
                .is_some_and(|id| !Arc::ptr_eq(id, &app.lua_leases.service))
        {
            return Err(INVALID);
        }
        Ok(())
    }

    fn check_live(app: &AppService, run: &Arc<Run>, key: SessionKey) -> Outcome<()> {
        if app
            .lua_leases
            .owned
            .get(&key)
            .is_some_and(|lease| lease.belongs_to(run) && lease.active())
            && app
                .live_session(key)
                .is_some_and(|v| v.state == TransportState::Open)
        {
            Ok(())
        } else {
            Err(UNAVAILABLE)
        }
    }

    pub fn begin(&mut self, app: &AppService, alias: &str) -> Outcome<()> {
        self.begin_guarded(app, alias, None)
    }

    /// Hold an in-process BLE reservation until native preparation stops or
    /// the opened device enters the exact-session lease. The native occupancy
    /// check remains an independent requirement before connecting.
    pub fn begin_guarded(
        &mut self,
        app: &AppService,
        alias: &str,
        guard: Option<Arc<()>>,
    ) -> Outcome<()> {
        self.check_service(app)?;
        if !self.run.active() {
            return Err(EXPIRED);
        }
        let grant = self.grants.get_mut(alias).ok_or(INVALID)?;
        if guard.is_some() && grant.transport != TransportType::BleNative {
            return Err(INVALID);
        }
        match &grant.state {
            State::Pending(_) => return Ok(()),
            State::Live(key) => return Self::check_live(app, &self.run, *key),
            State::Closed | State::Spent => return Err(UNAVAILABLE),
            State::Frozen(profile) => {
                if let Some(port) = &profile.serial_port {
                    serial_available(app, port)?
                }
            }
        }
        self.service
            .get_or_insert_with(|| app.lua_leases.service.clone());
        let State::Frozen(profile) = std::mem::replace(&mut grant.state, State::Spent) else {
            unreachable!()
        };
        let run = Arc::downgrade(&self.run);
        let (tx, rx) = flume::bounded(0);
        thread::Builder::new()
            .name("janus-lua-open".into())
            .spawn(move || {
                if !run.upgrade().is_some_and(|r| r.active()) || tx.is_disconnected() {
                    return;
                }
                let result = (profile.prepare)(&|| {
                    !tx.is_disconnected() && run.upgrade().is_some_and(|r| r.active())
                });
                let mut prepared = Prepared {
                    result: Some(result),
                    guard,
                };

                // A dropped or expired request never leaves an open transport
                // queued indefinitely. Discard late successes on the opener.
                while let Some(r) = run.upgrade().filter(|r| r.active()) {
                    let wait = r
                        .deadline
                        .saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(50));
                    drop(r);
                    match tx.send_timeout(prepared, wait) {
                        Err(flume::SendTimeoutError::Timeout(ready)) => prepared = ready,
                        _ => break,
                    }
                }
            })
            .map_err(|_| UNAVAILABLE)?;
        grant.state = State::Pending(rx);
        Ok(())
    }

    pub fn poll(&mut self, app: &mut AppService, alias: &str) -> Outcome<Option<SessionKey>> {
        self.check_service(app)?;
        if !self.run.active() {
            self.shutdown(app);
            return Err(EXPIRED);
        }
        let grant = self.grants.get_mut(alias).ok_or(INVALID)?;
        let result = match &grant.state {
            State::Live(key) => return Self::check_live(app, &self.run, *key).map(|_| Some(*key)),
            State::Pending(rx) => match rx.try_recv() {
                Ok(r) => Ok(r),
                Err(flume::TryRecvError::Empty) => return Ok(None),
                Err(flume::TryRecvError::Disconnected) => Err(UNAVAILABLE),
            },
            _ => return Err(UNAVAILABLE),
        };
        grant.state = State::Spent;
        let prepared = result?;
        if !self.run.active() {
            return Err(EXPIRED);
        }
        // Any attach rejection must run the prepared guard's disposal path.
        let next = app.next_device_id;
        if app.connections.contains_key(&next) || app.devices.key(next).is_some() {
            return Err(UNAVAILABLE);
        }
        let (ready, guard) = prepared.take()?;
        let serial_port = ready.serial_port().map(str::to_owned);
        let typed_token = (grant.purpose != Purpose::Raw).then(|| Arc::new(()));
        let udp_local = ready.udp_local();
        // Only write-purpose TCP uses this peer proof. The established socket
        // obtains peer_endpoint from actual peer_addr(), never from the alias,
        // caller's hostname or a second DNS resolution.
        let modbus_write_peer = match (&ready, grant.purpose) {
            (Ready::Network(network), Purpose::ModbusWrite) => {
                Some(network.peer_endpoint.ok_or(UNAVAILABLE)?)
            }
            _ => None,
        };
        if let Some(token) = &typed_token {
            ready.seal_typed(token)?;
        }
        let key = ready.attach(app)?;
        if typed_token.is_some() {
            app.lua_leases.typed_epochs.insert(key);
        }

        app.lua_leases.owned.insert(
            key,
            Lease {
                purpose: grant.purpose,
                typed_token,
                udp_local,
                modbus_write_peer,
                run: Arc::downgrade(&self.run),
                transient_mqtt: grant.transient_mqtt,
                retire: Arc::new(AtomicBool::new(false)),
                serial_port,
                guard,
            },
        );
        grant.state = State::Live(key);
        if !self.run.active() {
            self.shutdown(app);
            return Err(EXPIRED);
        }
        if let Err(e) = Self::check_live(app, &self.run, key) {
            let _ = self.close(app, alias);
            return Err(e);
        }
        Ok(Some(key))
    }

    pub fn close(&mut self, app: &mut AppService, alias: &str) -> Outcome<()> {
        self.check_service(app)?;
        let grant = self.grants.get_mut(alias).ok_or(INVALID)?;
        match grant.state {
            State::Pending(_) | State::Closed => {}
            State::Live(key) => {
                // An expired owner or remote EOF may already have retired
                // this grant. Never apply its close to a replacement session.
                if app
                    .lua_leases
                    .owned
                    .get(&key)
                    .is_some_and(|lease| lease.belongs_to(&self.run))
                {
                    if let Some(lease) = app.lua_leases.owned.get(&key) {
                        lease.retire.store(true, Ordering::Release);
                    }
                    if app.session_key(key.session_id) == Some(key) {
                        app.request_disconnect(key).map_err(|_| UNAVAILABLE)?;
                    }
                    if let Some(lease) = app.lua_leases.owned.remove(&key)
                        && let Some(guard) = lease.guard
                        && app.session_key(key.session_id) == Some(key)
                    {
                        app.lua_leases.closing_guards.insert(key, guard);
                    }
                }
            }
            State::Frozen(_) | State::Spent => return Err(UNAVAILABLE),
        }
        grant.state = State::Closed;
        Ok(())
    }

    pub fn shutdown(&mut self, app: &mut AppService) {
        self.run.stopped.store(true, Ordering::Release);
        // Keep only tombstones for already-opened aliases, not the profile,
        // pending receivers or credentials, so racing close is idempotent.
        self.grants.retain(|_, grant| {
            if matches!(grant.state, State::Frozen(_) | State::Spent) {
                return false;
            }
            grant.state = State::Closed;
            true
        });
        if self.check_service(app).is_ok() {
            app.reap_lua_connections()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Route, SendRequest};
    use std::{
        io::{Read, Write},
        net::{Ipv4Addr, TcpListener},
    };

    fn accept(listener: &TcpListener) -> std::net::TcpStream {
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match listener.accept() {
                Ok((socket, _)) => {
                    socket.set_nonblocking(false).unwrap();
                    return socket;
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    thread::sleep(Duration::from_millis(2))
                }
                Err(e) => panic!("no test peer: {e}"),
            }
        }
    }

    fn profile(listener: &TcpListener) -> LuaProfile {
        LuaProfile::network(NetworkTarget::Tcp(listener.local_addr().unwrap())).unwrap()
    }

    fn roster(profile: LuaProfile) -> LuaConnections {
        LuaConnections::new(
            vec![("aux".into(), profile)],
            Arc::new(AtomicBool::new(false)),
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap()
    }

    fn opened(run: &mut LuaConnections, app: &mut AppService) -> SessionKey {
        loop {
            if let Some(key) = run.poll(app, "aux").unwrap() {
                return key;
            }
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn closed(app: &mut AppService, key: SessionKey) {
        // The TCP read timeout alone is 2 s on Windows. Allow its final
        // shutdown event to propagate through the service dispatcher.
        let timeout = Instant::now() + Duration::from_secs(5);
        while app.session_key(key.session_id) == Some(key) {
            assert!(Instant::now() < timeout);
            app.pump();
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn typed_modbus_read_only_lease_blocks_raw_before_first_claim() {
        use janus_protocols::modbus::ReadRequest;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut app = AppService::new();
        let mut owner = roster(
            LuaProfile::modbus_tcp(NetworkTarget::Tcp(listener.local_addr().unwrap())).unwrap(),
        );
        let mut other = roster(profile(&listener));
        owner.begin(&app, "aux").unwrap();
        let key = opened(&mut owner, &mut app);
        let mut peer = accept(&listener);
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let req = ReadRequest {
            unit: 1,
            function: janus_protocols::modbus::ReadFunction::HoldingRegisters,
            address: 0,
            quantity: 1,
        };
        assert!(owner.routes(&app, "aux").is_err());
        assert!(app.send_request(key, SendRequest::bytes([1])).is_err());
        assert!(
            app.devices
                .send_request(key, SendRequest::bytes([1]))
                .is_err()
        );
        assert!(!app.automation_ready(key));
        assert!(app.execute(key, crate::Control::ReadSerialLines).is_err());
        let binding = app.stream_binding(key.session_id).unwrap();
        assert_eq!(binding.protocol.id, "raw");
        assert!(app.bind_protocol(binding, "gh-rpc", 1, None).is_err());
        assert!(app.cancel_typed(binding).is_err());
        assert!(app.modbus_status(key).is_none());

        assert!(app.modbus_read(key, req, 1000).is_err());
        assert!(app.modbus_targets().iter().all(|t| t.key != key));
        assert!(app.modbus_read_binding(key.session_id).is_none());
        assert!(other.modbus_read(&mut app, "aux", req, 1000).is_err());
        let checks = std::cell::Cell::new(0);
        assert!(
            owner
                .modbus_read_guarded(&mut app, "aux", req, 1000, || {
                    let seen = checks.get();
                    checks.set(seen + 1);
                    seen == 0
                })
                .is_err()
        );
        assert_eq!(
            checks.get(),
            2,
            "authorization checked before and at L0 admission"
        );
        assert!(
            !app.modbus_claimed(key),
            "failed admission cannot retain a fresh claim"
        );
        assert!(
            app.devices.protocol_admission_idle(key, true),
            "no wire write admitted"
        );
        owner.modbus_read(&mut app, "aux", req, 1000).unwrap();
        let mut wire = [0u8; 12];
        peer.read_exact(&mut wire).unwrap();
        assert_eq!(&wire[2..], &[0, 0, 0, 6, 1, 3, 0, 0, 0, 1]);
        peer.write_all(&[wire[0], wire[1], 0, 0, 0, 5, 1, 3, 2, 0x12, 0x34])
            .unwrap();
        let until = Instant::now() + Duration::from_secs(2);
        loop {
            app.pump();
            if owner
                .modbus_status(&mut app, "aux")
                .unwrap()
                .is_some_and(|s| s.phase == crate::ModbusPhase::Matched)
            {
                break;
            }
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(2));
        }
        assert!(app.modbus_read_binding(key.session_id).is_none());
        assert_eq!(app.protocol_summary(binding).unwrap().records, 0);
        owner.shutdown(&mut app);
        assert!(owner.modbus_read(&mut app, "aux", req, 1000).is_err());
        other.shutdown(&mut app);
    }

    #[test]
    fn typed_modbus_write_requires_single_local_confirmation_and_owner() {
        use janus_protocols::modbus::{WriteRequest, WriteValues};
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut app = AppService::new();
        let mut owner = roster(
            LuaProfile::modbus_write_tcp(NetworkTarget::TcpScoped {
                host: "localhost".into(),
                port: listener.local_addr().unwrap().port(),
                scope: crate::DialScope::Local,
            })
            .unwrap(),
        );
        let mut other = roster(
            LuaProfile::modbus_tcp(NetworkTarget::Tcp(listener.local_addr().unwrap())).unwrap(),
        );
        owner.begin(&app, "aux").unwrap();
        let key = opened(&mut owner, &mut app);
        let mut peer = accept(&listener);
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        other.begin(&app, "aux").unwrap();
        let _ = opened(&mut other, &mut app);
        let _other_peer = accept(&listener);
        let mut writer2 = roster(
            LuaProfile::modbus_write_tcp(NetworkTarget::Tcp(listener.local_addr().unwrap()))
                .unwrap(),
        );
        writer2.begin(&app, "aux").unwrap();
        let key2 = opened(&mut writer2, &mut app);
        let _writer2_peer = accept(&listener);
        let req = WriteRequest {
            unit: 1,
            address: 2,
            values: WriteValues::SingleRegister(0x3456),
        };
        assert!(
            other
                .modbus_prepare_write_guarded(&mut app, "aux", req.clone(), 1000, || true)
                .is_err()
        );
        let ticket = owner
            .modbus_prepare_write_guarded(&mut app, "aux", req.clone(), 1000, || true)
            .unwrap();
        assert!(app.devices.protocol_admission_idle(key, true));
        assert_eq!(app.modbus_remote_pending_writes()[0].id, ticket.id);
        assert_eq!(ticket.label, listener.local_addr().unwrap().to_string());
        assert_eq!(ticket.origin, Some(crate::RemoteModbusWriteOrigin::Lua));
        assert_eq!(app.modbus_remote_pending_writes()[0].label, ticket.label);
        assert_ne!(ticket.label, "aux");
        // A changed recorded peer would invalidate the immutable preview,
        // even if the epoch accidentally stayed the same. Actual TCP uses a
        // single connected socket for its entire epoch; simulate corruption
        // only in this isolated fixture and restore the original proof.
        let lease = app.lua_leases.owned.get_mut(&key).unwrap();
        lease.modbus_write_peer = Some(SocketAddr::from((Ipv4Addr::LOCALHOST, 1)));
        assert!(app.modbus_confirm_remote_write(ticket.id).is_err());
        assert!(app.devices.protocol_admission_idle(key, true));
        app.lua_leases
            .owned
            .get_mut(&key)
            .unwrap()
            .modbus_write_peer = Some(listener.local_addr().unwrap());
        let ticket = owner
            .modbus_prepare_write_guarded(&mut app, "aux", req.clone(), 1000, || true)
            .unwrap();
        assert!(
            other
                .modbus_cancel_write(&mut app, "aux", ticket.id)
                .is_err()
        );
        assert!(
            !writer2
                .modbus_cancel_write(&mut app, "aux", ticket.id)
                .unwrap()
        );
        assert!(
            writer2
                .modbus_write_status(&mut app, "aux", ticket.id)
                .is_err()
        );
        let ticket2 = writer2
            .modbus_prepare_write_for_mcp_guarded(&mut app, "aux", req.clone(), 1000, || true)
            .unwrap();
        assert_eq!(ticket2.origin, Some(crate::RemoteModbusWriteOrigin::Mcp));
        assert!(app.devices.protocol_admission_idle(key2, true));
        assert!(
            !owner
                .modbus_cancel_write(&mut app, "aux", ticket2.id)
                .unwrap()
        );
        assert!(
            writer2
                .modbus_cancel_write(&mut app, "aux", ticket2.id)
                .unwrap()
        );
        assert!(
            owner
                .modbus_prepare_write_guarded(&mut app, "aux", req.clone(), 1000, || true)
                .is_err()
        );
        assert!(app.modbus_confirm_write(key, ticket.id).is_err());
        assert!(app.modbus_reject_remote_write(ticket.id));
        assert!(app.modbus_confirm_remote_write(ticket.id).is_err());
        assert_eq!(
            owner
                .modbus_write_status(&mut app, "aux", ticket.id)
                .unwrap(),
            crate::RemoteModbusWriteStatus::Cancelled
        );

        // Authorization changes between the local review and L0 admission.
        let checks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let guard = checks.clone();
        let stale = owner
            .modbus_prepare_write_guarded(&mut app, "aux", req.clone(), 1000, move || {
                guard.fetch_add(1, Ordering::AcqRel) < 4
            })
            .unwrap();
        assert!(app.modbus_confirm_remote_write(stale.id).is_err());
        assert!(app.devices.protocol_admission_idle(key, true));
        assert_eq!(checks.load(Ordering::Acquire), 5);
        assert_eq!(
            owner
                .modbus_write_status(&mut app, "aux", stale.id)
                .unwrap(),
            crate::RemoteModbusWriteStatus::Failed
        );

        let approved = owner
            .modbus_prepare_write_guarded(&mut app, "aux", req.clone(), 1000, || true)
            .unwrap();
        let id = app.modbus_confirm_remote_write(approved.id).unwrap();
        assert!(app.modbus_confirm_remote_write(approved.id).is_err());
        assert!(
            !owner
                .modbus_cancel_write(&mut app, "aux", approved.id)
                .unwrap()
        );
        assert_eq!(
            owner
                .modbus_write_status(&mut app, "aux", approved.id)
                .unwrap(),
            crate::RemoteModbusWriteStatus::Submitted(id)
        );
        let mut wire = [0u8; 12];
        peer.read_exact(&mut wire).unwrap();
        assert_eq!(&wire[2..], &[0, 0, 0, 6, 1, 6, 0, 2, 0x34, 0x56]);
        peer.write_all(&wire).unwrap();
        let until = Instant::now() + Duration::from_secs(2);
        loop {
            app.pump();
            if owner
                .modbus_status(&mut app, "aux")
                .unwrap()
                .is_some_and(|s| s.phase == crate::ModbusPhase::Matched)
            {
                break;
            }
            assert!(Instant::now() < until);
            thread::yield_now();
        }
        let expires = owner
            .modbus_prepare_write_guarded(&mut app, "aux", req.clone(), 1000, || true)
            .unwrap();
        app.modbus_tick(expires.expires_at);
        assert!(app.modbus_confirm_remote_write(expires.id).is_err());
        let pending = owner
            .modbus_prepare_write_guarded(&mut app, "aux", req, 1000, || true)
            .unwrap();
        owner.shutdown(&mut app);
        assert!(app.modbus_confirm_remote_write(pending.id).is_err());
        assert!(app.modbus_remote_pending_writes().is_empty());
        writer2.shutdown(&mut app);
        other.shutdown(&mut app);
    }

    #[test]
    fn typed_modbus_status_settles_timely_queued_reply_at_deadline() {
        use janus_protocols::modbus::{ReadFunction, ReadRequest};
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut app = AppService::new();
        let mut owner = roster(
            LuaProfile::modbus_tcp(NetworkTarget::Tcp(listener.local_addr().unwrap())).unwrap(),
        );
        owner.begin(&app, "aux").unwrap();
        let key = opened(&mut owner, &mut app);
        let mut peer = accept(&listener);
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        owner
            .modbus_read(
                &mut app,
                "aux",
                ReadRequest {
                    unit: 1,
                    function: ReadFunction::HoldingRegisters,
                    address: 0,
                    quantity: 1,
                },
                4000,
            )
            .unwrap();
        let mut wire = [0u8; 12];
        peer.read_exact(&mut wire).unwrap();
        peer.write_all(&[wire[0], wire[1], 0, 0, 0, 5, 1, 3, 2, 0x12, 0x34])
            .unwrap();
        let until = Instant::now() + Duration::from_secs(2);
        // Wait for actual ordered L0 TX and RX, not an assumed wall delay.
        // No service dispatcher is called between admission and this check.
        while app.devices.fixture_queued_l0_events(key).unwrap_or(0) < 2 {
            assert!(Instant::now() < until, "TX and RX did not reach the queue");
            thread::yield_now();
        }
        let future = Instant::now() + Duration::from_secs(5);
        let stream = app
            .checked_stream(app.stream_binding(key.session_id).unwrap())
            .unwrap();
        assert_eq!(
            stream
                .history
                .transactions
                .modbus
                .status(future)
                .unwrap()
                .phase,
            crate::ModbusPhase::TimedOut
        );
        let status = owner
            .modbus_status_at(&mut app, "aux", future)
            .unwrap()
            .unwrap();
        assert_eq!(status.phase, crate::ModbusPhase::Matched);
        assert!(!status.reconnect_required);
        owner.shutdown(&mut app);
    }

    #[test]
    fn typed_udp_scope_and_mode_validation() {
        fn config(bind: &str, peer: Option<&str>, only: bool) -> crate::UdpConfig {
            crate::UdpConfig {
                bind: bind.parse().unwrap(),
                peer: peer.map(|s| s.parse().unwrap()),
                receive_from_peer_only: only,
            }
        }
        for invalid in [
            config("0.0.0.0:0", None, false),
            config("192.168.1.2:0", None, false),
            config("127.0.0.1:0", Some("127.0.0.1:4000"), false),
            config("127.0.0.1:0", Some("8.8.8.8:4000"), true),
            config("[::ffff:127.0.0.1]:0", None, false),
            config("169.254.0.1:0", None, false),
        ] {
            assert!(LuaProfile::udp(invalid, crate::DialScope::Local).is_err());
        }
        assert!(
            LuaProfile::udp(config("127.0.0.1:0", None, false), crate::DialScope::Local).is_ok()
        );
        assert!(
            LuaProfile::udp(
                config("192.168.1.2:0", Some("8.8.8.8:4000"), true),
                crate::DialScope::Public
            )
            .is_ok()
        );
        assert!(LuaProfile::modbus_tcp(NetworkTarget::LocalEcho).is_err());
    }

    #[test]
    fn typed_udp_fixed_peer_and_receive_only_do_not_authorize_raw_send() {
        let peer = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let config = crate::UdpConfig {
            bind: "127.0.0.1:0".parse().unwrap(),
            peer: Some(peer.local_addr().unwrap()),
            receive_from_peer_only: true,
        };
        let mut app = AppService::new();
        let mut owner = roster(LuaProfile::udp(config.clone(), crate::DialScope::Local).unwrap());
        owner.begin(&app, "aux").unwrap();
        let key = opened(&mut owner, &mut app);
        let local = owner.udp_local(&app, "aux").unwrap();
        assert_ne!(local.port(), 0);
        assert!(app.send_request(key, SendRequest::bytes([9])).is_err());
        assert!(owner.routes(&app, "aux").is_err());
        let checks = std::cell::Cell::new(0);
        assert!(
            owner
                .udp_send_guarded(&mut app, "aux", vec![9], || {
                    let seen = checks.get();
                    checks.set(seen + 1);
                    seen == 0
                })
                .is_err()
        );
        assert_eq!(checks.get(), 2);
        assert!(app.devices.protocol_admission_idle(key, true));
        owner.udp_send(&mut app, "aux", Vec::new()).unwrap();
        let mut out = [0u8; 8];
        let (count, src) = peer.recv_from(&mut out).unwrap();
        assert_eq!((count, src), (0, local));
        owner.shutdown(&mut app);
        assert!(owner.udp_send(&mut app, "aux", vec![1]).is_err());
        let mut listen = roster(
            LuaProfile::udp(
                crate::UdpConfig {
                    peer: None,
                    receive_from_peer_only: false,
                    ..config
                },
                crate::DialScope::Local,
            )
            .unwrap(),
        );
        listen.begin(&app, "aux").unwrap();
        let _ = opened(&mut listen, &mut app);
        assert!(listen.udp_send(&mut app, "aux", vec![]).is_err());
        listen.shutdown(&mut app);
    }

    #[test]
    fn only_unique_frozen_aliases_and_valid_transports() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        for alias in ["", " aux", "aux", "au\nx"] {
            assert!(
                LuaConnections::new(
                    vec![
                        ("aux".into(), profile(&listener)),
                        (alias.into(), profile(&listener))
                    ],
                    Arc::new(AtomicBool::new(false)),
                    Instant::now() + Duration::from_secs(5)
                )
                .is_err()
            );
        }
        assert!(LuaProfile::network(NetworkTarget::LocalEcho).is_err());
        assert!(
            LuaProfile::serial(ConnectParams {
                baud_rate: 0,
                ..Default::default()
            })
            .is_err()
        );
        let mut run = roster(LuaProfile::serial(ConnectParams::default()).unwrap());
        assert_eq!(run.transport("aux"), Some(TransportType::Serial));
        assert!(run.close(&mut AppService::new(), "aux").is_err());
        assert!(run.begin(&AppService::new(), "COM1").is_err());
        assert!(
            run.begin(&AppService::with_mode(ServiceMode::Mock), "aux")
                .is_err()
        );
    }

    #[test]
    fn tcp_reuses_one_live_epoch_and_never_touches_borrowed_or_foreign_sessions() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut app = AppService::new();
        let mut other = AppService::new();
        let mut run = roster(profile(&listener));
        let mut foreign = roster(profile(&listener));
        run.begin(&app, "aux").unwrap();
        let key = opened(&mut run, &mut app);
        let _peer = accept(&listener);
        foreign.begin(&other, "aux").unwrap();
        let same_key = opened(&mut foreign, &mut other);
        let _other_peer = accept(&listener);
        assert_eq!(same_key, key);
        assert!(run.close(&mut other, "aux").is_err());
        assert!(run.poll(&mut other, "aux").is_err());
        run.begin(&app, "aux").unwrap();
        assert_eq!(run.poll(&mut app, "aux").unwrap(), Some(key));
        assert_eq!(
            run.routes(&app, "aux"),
            Ok((Route::Default, Route::Default))
        );
        assert!(run.routes(&other, "aux").is_err());
        let (_, mut io) = app
            .automation_external(
                key,
                SendRequest::bytes(Vec::new()),
                Route::Default,
                Instant::now(),
            )
            .unwrap();
        assert!(run.authorize_serial_config(&mut app, "aux", &io).is_err());
        io.finish(Ok(()));
        let borrowed = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let _user_peer = accept(&listener);
        assert!(run.close(&mut app, "other").is_err());
        run.close(&mut app, "aux").unwrap();
        closed(&mut app, key);
        run.close(&mut app, "aux").unwrap();
        assert!(run.begin(&app, "aux").is_err());
        assert!(app.is_connected(borrowed));
        assert_eq!(other.live_session(key).unwrap().state, TransportState::Open);
        drop(foreign);
        closed(&mut other, key);
    }

    #[test]
    fn cancellation_after_tcp_handshake_cannot_attach_late() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut app = AppService::new();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut run = LuaConnections::new(
            vec![("aux".into(), profile(&listener))],
            cancel.clone(),
            Instant::now() + Duration::from_secs(2),
        )
        .unwrap();
        run.begin(&app, "aux").unwrap();
        let mut peer = accept(&listener);
        cancel.store(true, Ordering::Release);
        assert!(run.poll(&mut app, "aux").is_err());
        assert_eq!(app.next_device_id, 1);
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        assert_eq!(peer.read(&mut [0; 1]).unwrap(), 0);
    }

    #[test]
    fn mqtt_waits_for_connack_and_releases_on_shutdown() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let mut app = AppService::new();
        let mut run = roster(
            LuaProfile::network(NetworkTarget::MqttTcp {
                host: addr.ip().to_string(),
                port: addr.port(),
                client_id: "j1".into(),
            })
            .unwrap(),
        );
        run.begin(&app, "aux").unwrap();
        let mut socket = accept(&listener);
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut connect = [0; 16];
        socket.read_exact(&mut connect).unwrap();
        assert_eq!(&connect[4..8], b"MQTT");
        assert_eq!(run.poll(&mut app, "aux").unwrap(), None);
        assert_eq!(app.next_device_id, 1);
        assert!(run.routes(&app, "aux").is_err());
        socket.write_all(&[0x20, 2, 0, 0]).unwrap();
        let key = opened(&mut run, &mut app);
        assert!(run.routes(&app, "aux").is_err());
        run.run.cancel.store(true, Ordering::Release);
        app.pump();
        assert!(!app.lua_leases.owned.contains_key(&key));
        run.close(&mut app, "aux").unwrap();
        closed(&mut app, key);
        run.shutdown(&mut app);
        run.close(&mut app, "aux").unwrap();
        assert!(run.close(&mut app, "unknown").is_err());
        assert!(run.begin(&app, "aux").is_err());
    }

    #[test]
    fn absolute_deadline_cannot_be_extended_by_poll_or_reopen() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut app = AppService::new();
        let deadline = Instant::now() + Duration::from_millis(100);
        let mut run = LuaConnections::new(
            vec![("aux".into(), profile(&listener))],
            Arc::new(AtomicBool::new(false)),
            deadline,
        )
        .unwrap();
        run.begin(&app, "aux").unwrap();
        thread::sleep(
            deadline.saturating_duration_since(Instant::now()) + Duration::from_millis(1),
        );
        assert_eq!(run.poll(&mut app, "aux"), Err(EXPIRED));
        assert!(run.begin(&app, "aux").is_err());
        assert_eq!(app.next_device_id, 1);
    }
    #[cfg(feature = "ble-native")]
    mod gatt {
        use super::*;
        use crate::ble::{Advertisement, BleBackend, BleConfig, Channel, Gatt, Path};
        use futures_util::{Stream, stream};
        type Res<T> = Result<T, janus_transports::TransportError>;
        const RX: Path = Path {
            service: 123,
            characteristic: 11,
        };
        const TX: Path = Path {
            service: 123,
            characteristic: 12,
        };
        const OTHER: Path = Path {
            service: 123,
            characteristic: 13,
        };
        #[derive(Clone)]
        struct Fixture {
            subscribed: flume::Sender<Path>,
            notifications: Option<flume::Receiver<Vec<u8>>>,
            close_gate: Option<(flume::Sender<()>, flume::Receiver<()>)>,
            #[cfg(windows)]
            read_gate: Option<(flume::Sender<Path>, flume::Receiver<()>)>,
        }
        impl BleBackend for Fixture {
            type Id = u8;
            type Connection = Self;
            async fn advertisements(&self) -> Res<impl Stream<Item = Advertisement<u8>> + '_> {
                Ok(stream::empty())
            }
            async fn connect(&self, id: &u8) -> Res<Self> {
                assert_eq!(*id, 3);
                Ok(self.clone())
            }
        }
        impl Gatt for Fixture {
            async fn discover(&mut self) -> Res<Vec<Channel>> {
                Ok([RX, TX, OTHER]
                    .into_iter()
                    .map(|path| Channel {
                        path,
                        notify: path != TX,
                        write: path == TX,
                        write_without_response: false,
                    })
                    .collect())
            }
            async fn subscribe(&self, rx: Path) -> Res<impl Stream<Item = Res<Vec<u8>>> + '_> {
                self.subscribed.send(rx).unwrap();
                Ok(stream::unfold(
                    self.notifications.clone(),
                    |rx| async move {
                        let packet = if let Some(rx) = &rx {
                            rx.recv_async().await.ok()?
                        } else {
                            std::future::pending().await
                        };
                        Some((Ok(packet), rx))
                    },
                ))
            }
            async fn write(&self, _: Path, _: &[u8], _: bool) -> Res<()> {
                panic!("unsolicited write")
            }
            #[cfg(windows)]
            fn readable(&self, path: Path) -> bool {
                self.read_gate.is_some() && matches!(path, RX | OTHER)
            }
            #[cfg(windows)]
            async fn read(&self, path: Path) -> Res<Vec<u8>> {
                let (signal, wait) = self.read_gate.as_ref().unwrap();
                assert_eq!(path, RX);
                signal.try_send(path).unwrap();
                wait.recv_async().await.unwrap();
                Ok(vec![0, 255, 17])
            }
            async fn disconnect(self) -> Res<()> {
                if let Some((closing, wait)) = self.close_gate {
                    let _ = closing.try_send(());
                    let _ = wait.recv_async().await;
                }
                Ok(())
            }
        }
        #[test]
        fn selected_notification_is_subscribed_before_attaching() {
            let (tx, rx) = flume::bounded(2);
            let mut app = AppService::new();
            let mut run = roster(
                LuaProfile::ble(
                    Fixture {
                        subscribed: tx,
                        notifications: None,
                        close_gate: None,
                        #[cfg(windows)]
                        read_gate: None,
                    },
                    BleConfig {
                        id: 3,
                        rx: RX,
                        tx: TX,
                        without_response: false,
                    },
                )
                .unwrap(),
            );
            run.begin(&app, "aux").unwrap();
            let key = opened(&mut run, &mut app);
            assert_eq!(run.routes(&app, "aux"), Ok((TX.into(), RX.into())));
            assert_eq!(rx.try_recv(), Ok(RX));
            assert!(rx.is_empty());
            assert!(app.ble_unavailable_notifications(key).contains(&OTHER));
            run.shutdown(&mut app);
            closed(&mut app, key);
        }

        fn with_worker<T: Send>(
            app: &mut AppService,
            host: &mut crate::automation::ExternalHost,
            call: impl FnOnce(&mut crate::automation::ExternalHost) -> T + Send,
        ) -> T {
            let (reply, result) = flume::bounded(1);
            let cancel = host.cancellation();
            thread::scope(|scope| {
                scope.spawn(move || {
                    let _ = reply.send(call(host));
                });
                let until = Instant::now() + Duration::from_secs(2);
                loop {
                    if let Ok(answer) = result.try_recv() {
                        return answer;
                    }
                    if Instant::now() >= until {
                        cancel.store(true, Ordering::Release);
                        panic!("protocol callback stalled");
                    }
                    app.pump();
                    app.automation_tick_non_timers(Instant::now());
                    thread::sleep(Duration::from_millis(1));
                }
            })
        }

        fn protocol_call(
            app: &mut AppService,
            host: &mut crate::automation::ExternalHost,
            op: &str,
            params: serde_json::Value,
        ) -> Result<serde_json::Value, String> {
            with_worker(app, host, |host| host.protocol(op, params))
        }

        fn observe_rx(app: &mut AppService, key: SessionKey, count: u64) {
            let until = Instant::now() + Duration::from_secs(2);
            while app.live_session(key).unwrap().rx_bytes < count {
                assert!(Instant::now() < until, "BLE fixture RX stalled");
                app.pump();
                thread::sleep(Duration::from_millis(1));
            }
            app.pump();
        }

        fn owned_ble_fixture(
            app: &mut AppService,
        ) -> (LuaConnections, SessionKey, flume::Sender<Vec<u8>>) {
            let (subscribed, sub) = flume::bounded(1);
            let (feed, notifications) = flume::bounded(2);
            let mut run = roster(
                LuaProfile::ble(
                    Fixture {
                        subscribed,
                        notifications: Some(notifications),
                        close_gate: None,
                        #[cfg(windows)]
                        read_gate: None,
                    },
                    BleConfig {
                        id: 3,
                        rx: RX,
                        tx: TX,
                        without_response: false,
                    },
                )
                .unwrap(),
            );
            run.begin(app, "aux").unwrap();
            let key = opened(&mut run, app);
            assert_eq!(sub.try_recv(), Ok(RX));
            (run, key, feed)
        }

        #[test]
        fn lua_owned_ble_explicit_gh3220_bind_reaches_the_live_session_without_writing() {
            use serde_json::json;

            let mut app = AppService::new();
            let (mut run, key, feed) = owned_ble_fixture(&mut app);
            let raw = app.stream_binding(key.session_id).unwrap();
            assert_eq!(raw.protocol.id, "raw");
            let (tx, rx) = run.routes(&app, "aux").unwrap();
            let mut send = SendRequest::bytes(Vec::new());
            send.route = tx.clone();
            let mut host = app
                .automation_external_batch(vec![(key, send, rx.clone())], Instant::now())
                .unwrap()
                .remove(0);

            let gh = json!({"protocol_id":"gh-uprotocol"});
            // L2 checks active lease and unchanged generation and both
            // frozen routes, independently of what the worker requests.
            assert_eq!(
                app.bind_lua_ble_gh3220(key, Some(raw), &tx, Some(&OTHER.into())),
                Err("permission_denied".into())
            );
            assert_eq!(
                app.bind_lua_ble_gh3220(
                    SessionKey {
                        epoch: key.epoch + 1,
                        ..key
                    },
                    Some(raw),
                    &tx,
                    Some(&rx),
                ),
                Err("permission_denied".into())
            );

            let exclusive = app.devices.ble_session(key).unwrap().lease_gatt().unwrap();
            assert_eq!(
                app.bind_lua_ble_gh3220(key, Some(raw), &tx, Some(&rx)),
                Err("busy".into())
            );
            drop(exclusive);

            assert!(host.protocol("bind", gh.clone()).is_ok());
            assert_eq!(app.stream_binding(key.session_id).unwrap(), raw);
            assert!(
                run.authorize_ble_protocol(&mut app, "wrong", &host)
                    .is_err()
            );
            run.authorize_ble_protocol(&mut app, "aux", &host).unwrap();
            assert!(
                host.protocol("bind", json!({"protocol_id":"plain-text"}))
                    .is_ok()
            );
            assert_eq!(app.stream_binding(key.session_id).unwrap(), raw);

            // A complete old notification and an incomplete GH prefix are
            // already queued at the raw side of the transition.
            feed.send(vec![3, 2, 1]).unwrap();
            feed.send(vec![0xaa, 0x11]).unwrap();
            observe_rx(&mut app, key, 5);
            let first = protocol_call(&mut app, &mut host, "bind", gh.clone()).unwrap();
            let bound = app.stream_binding(key.session_id).unwrap();
            assert_eq!(bound.protocol.id, "gh-uprotocol");
            assert_eq!(bound.generation, raw.generation + 1);
            assert_eq!(app.protocol_ble_paths(bound), Some([RX, TX]));
            assert_eq!(app.live_session(key).unwrap().tx_bytes, 0);
            assert!(
                with_worker(&mut app, &mut host, |host| host.next_notification(0))
                    .unwrap()
                    .is_none()
            );
            feed.send(vec![0x19, 0x01, 0x01, 0xec]).unwrap();
            observe_rx(&mut app, key, 9);

            let second = protocol_call(&mut app, &mut host, "bind", gh).unwrap();
            assert_ne!(first["handle"], second["handle"]);
            assert_eq!(app.stream_binding(key.session_id).unwrap(), bound);
            assert_eq!(
                protocol_call(&mut app, &mut host, "current", json!({})).unwrap()["protocol_id"],
                "gh-uprotocol",
            );
            // An idempotent bind must not flush a notification that belongs
            // to the already active generation; the stale prefix is gone.
            let retained = with_worker(&mut app, &mut host, |host| host.next_notification(100))
                .unwrap()
                .unwrap();
            assert_eq!(retained.payload.as_ref(), [0x19, 0x01, 0x01, 0xec]);
            assert_eq!(app.live_session(key).unwrap().tx_bytes, 0);
            assert!(app.protocol_csv_status(bound).is_none());
            run.shutdown(&mut app);
            assert!(run.authorize_ble_protocol(&mut app, "aux", &host).is_err());
            closed(&mut app, key);
        }

        #[test]
        fn abandoned_lua_live_bind_and_wrong_owner_leave_binding_alone() {
            let mut app = AppService::new();
            let (mut run, key, _feed) = owned_ble_fixture(&mut app);
            let (mut foreign, other, _other_feed) = owned_ble_fixture(&mut app);
            let (tx, rx) = run.routes(&app, "aux").unwrap();

            let command = crate::ProtocolConfig {
                id: "gh-rpc".into(),
                version: 1,
                line: None,
            };
            let previous = app.stream_binding(other.session_id).unwrap();
            let other_binding = app
                .bind_ble_protocol(previous, [RX, TX], command, None, None)
                .unwrap();
            assert_eq!(
                app.bind_lua_ble_gh3220(other, Some(other_binding), &tx, Some(&rx)),
                Err("binding_conflict".into())
            );
            let mut send = SendRequest::bytes(Vec::new());
            send.route = tx;
            let mut hosts = app
                .automation_external_batch(
                    vec![(key, send.clone(), rx.clone()), (other, send, rx)],
                    Instant::now(),
                )
                .unwrap();
            let wrong = hosts.pop().unwrap();
            let mut host = hosts.pop().unwrap();
            assert!(run.authorize_ble_protocol(&mut app, "aux", &wrong).is_err());
            assert!(
                foreign
                    .authorize_ble_protocol(&mut app, "aux", &host)
                    .is_err()
            );
            run.authorize_ble_protocol(&mut app, "aux", &host).unwrap();

            let raw = app.stream_binding(key.session_id).unwrap();
            // The worker queues its call but the deadline has already passed.
            // No L2 tick occurs between enqueue and reply receiver drop.
            host.set_deadline(Instant::now());
            assert_eq!(
                host.protocol("bind", serde_json::json!({"protocol_id":"gh-uprotocol"})),
                Err("script timeout".into())
            );
            for _ in 0..3 {
                app.pump();
                app.automation_tick_non_timers(Instant::now());
            }
            assert_eq!(app.stream_binding(key.session_id).unwrap(), raw);
            assert_eq!(app.stream_binding(other.session_id).unwrap(), other_binding);
            assert_eq!(app.live_session(key).unwrap().tx_bytes, 0);
            run.shutdown(&mut app);
            foreign.shutdown(&mut app);
            closed(&mut app, key);
            closed(&mut app, other);
        }

        #[test]
        fn closing_pending_guarded_gatt_keeps_reservation_through_driver_shutdown() {
            let (subscribed, sub) = flume::bounded(1);
            let (closing, close_seen) = flume::bounded(1);
            let (allow_close, wait) = flume::bounded(1);
            let mut app = AppService::new();
            let mut run = roster(
                LuaProfile::ble(
                    Fixture {
                        subscribed,
                        notifications: None,
                        close_gate: Some((closing, wait)),
                        #[cfg(windows)]
                        read_gate: None,
                    },
                    BleConfig {
                        id: 3,
                        rx: RX,
                        tx: TX,
                        without_response: false,
                    },
                )
                .unwrap(),
            );
            let reservation = Arc::new(());
            let observe = Arc::downgrade(&reservation);
            run.begin_guarded(&app, "aux", Some(reservation)).unwrap();
            assert_eq!(sub.recv_timeout(Duration::from_secs(2)), Ok(RX));
            // The app never polls the ready result. Cancelling drops the
            // receiver and must keep the reservation while shutdown waits.
            run.close(&mut app, "aux").unwrap();
            close_seen.recv_timeout(Duration::from_secs(2)).unwrap();
            assert!(observe.upgrade().is_some());
            assert_eq!(app.next_device_id, 1);
            allow_close.send(()).unwrap();
            let until = Instant::now() + Duration::from_secs(2);
            while observe.upgrade().is_some() {
                assert!(
                    Instant::now() < until,
                    "reservation retained after shutdown"
                );
                thread::sleep(Duration::from_millis(2));
            }
        }

        #[cfg(windows)]
        #[test]
        fn private_ble_read_requires_exact_opened_rx_and_keeps_notifications_unchanged() {
            private_ble_read_fixture(false);
        }

        #[cfg(windows)]
        #[test]
        fn private_ble_read_does_not_bypass_a_concurrent_gatt_lease() {
            private_ble_read_fixture(true);
        }

        #[cfg(windows)]
        fn private_ble_read_fixture(ota_claims_after_read: bool) {
            let (subscribed, sub) = flume::bounded(1);
            let (started, seen) = flume::bounded(1);
            let (complete, wait) = flume::bounded(1);
            let mut app = AppService::new();
            let mut run = roster(
                LuaProfile::ble(
                    Fixture {
                        subscribed,
                        notifications: None,
                        close_gate: None,
                        read_gate: Some((started, wait)),
                    },
                    BleConfig {
                        id: 3,
                        rx: RX,
                        tx: TX,
                        without_response: false,
                    },
                )
                .unwrap(),
            );
            run.begin(&app, "aux").unwrap();
            let key = opened(&mut run, &mut app);
            assert_eq!(sub.recv_timeout(Duration::from_secs(2)), Ok(RX));
            let mut send = SendRequest::bytes(Vec::new());
            send.route = TX.into();
            let mut host = app
                .automation_external_batch(vec![(key, send, RX.into())], Instant::now())
                .unwrap()
                .remove(0);
            assert_eq!(
                host.read_ble_characteristic(RX, 100),
                Err("permission_denied".into())
            );
            assert!(
                run.authorize_ble_read(&mut app, "missing", RX, &host)
                    .is_err()
            );
            assert!(
                run.authorize_ble_read(&mut app, "aux", OTHER, &host)
                    .is_err()
            );
            run.authorize_ble_read(&mut app, "aux", RX, &host).unwrap();
            assert_eq!(
                host.read_ble_characteristic(OTHER, 100),
                Err("permission_denied".into())
            );
            let events = app.subscribe(crate::EventFilter::all());
            let (result, read) = flume::bounded(1);
            thread::scope(|s| {
                s.spawn(move || {
                    // A timeout above the native budget should be clamped, not
                    // rejected as "read_unavailable" by the driver.
                    result
                        .send(host.read_ble_characteristic(RX, 60_000))
                        .unwrap();
                });
                let until = Instant::now() + Duration::from_secs(2);
                loop {
                    assert!(Instant::now() < until);
                    app.pump();
                    app.automation_tick_non_timers(Instant::now());
                    if let Ok(path) = seen.try_recv() {
                        assert_eq!(path, RX);
                        break;
                    }
                    thread::sleep(Duration::from_millis(1));
                }
                // Own private operation must not deadlock or be treated as
                // someone else taking the GATT lease.
                app.automation_tick_non_timers(Instant::now());
                assert!(read.is_empty());
                complete.send(()).unwrap();
                // Deliberately do not pump L2 here. Once L0 releases its
                // private read slot, an exclusive GATT owner can win while
                // the old reply is still queued for the Lua runner.
                let _exclusive = ota_claims_after_read.then(|| {
                    loop {
                        assert!(Instant::now() < until);
                        if let Ok(lease) = app.devices.ble_session(key).unwrap().lease_gatt() {
                            break lease;
                        }
                        thread::sleep(Duration::from_millis(1));
                    }
                });
                loop {
                    assert!(Instant::now() < until);
                    app.pump();
                    app.automation_tick_non_timers(Instant::now());
                    if let Ok(value) = read.try_recv() {
                        if ota_claims_after_read {
                            assert_eq!(value, Err("cancelled".into()));
                            assert_eq!(
                                app.automation_snapshot(key).unwrap().error.as_deref(),
                                Some("session changed")
                            );
                        } else {
                            assert_eq!(value, Ok(vec![0, 255, 17]));
                        }
                        break;
                    }
                    thread::sleep(Duration::from_millis(1));
                }
            });
            assert_eq!(app.devices_stats(key.session_id), Some((0, 0)));
            assert!(!events.try_iter().any(|event| matches!(
                event,
                crate::AppEvent::Transport {
                    event: crate::TransportEvent::Data { .. },
                    ..
                }
            )));
            run.shutdown(&mut app);
            closed(&mut app, key);
        }
    }
}
