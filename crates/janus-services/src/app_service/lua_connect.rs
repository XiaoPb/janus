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
    collections::HashMap,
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

/// Deliberately neither serializable, cloneable nor printable.
pub struct LuaProfile {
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
}

struct Lease {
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

impl AppService {
    /// True for a currently owned or retiring exact Worker/agent session.
    pub(super) fn lua_owns_session(&self, key: SessionKey) -> bool {
        // Retired leases may still own the exact transport until their close
        // tail is drained; never adopt one as a local Modbus session.
        self.lua_leases.owned.contains_key(&key)
            || self.lua_leases.closing_guards.contains_key(&key)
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
        lease.serial_port.as_deref()
    }

    pub(super) fn reap_lua_closing_guards(&mut self) {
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
        if grant.transport == TransportType::Mqtt {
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
        if self.transport(alias) != Some(TransportType::Serial)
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
            .is_some_and(|lease| lease.belongs_to(run))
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
        let key = ready.attach(app)?;
        app.lua_leases.owned.insert(
            key,
            Lease {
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
