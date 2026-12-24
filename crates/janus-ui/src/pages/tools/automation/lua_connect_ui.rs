//! Foreground handoff for explicitly granted, worker-owned connections.
use super::*;
use janus_automation_lua::Listener;
use janus_services::{ConnectParams, LuaConnections, LuaProfile, LuaTcpListeners, NetworkTarget};
use std::{collections::BTreeMap, sync::mpsc, time::Duration};
use tokio::sync::mpsc as async_mpsc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Candidate {
    Uart(ConnectParams),
    Tcp(String, u16),
    Ble(janus_services::ScanDevice, String, String),
    Mqtt(Box<janus_services::MqttProfile>, String, String),
    Listen(std::net::SocketAddr),
    Udp(janus_services::UdpConfig),
    ModbusTcp(std::net::SocketAddr),
    ModbusRtu(ConnectParams),
    ModbusTcpWrite(std::net::SocketAddr),
    ModbusRtuWrite(ConnectParams),
    ModbusSimulator,
}

impl Candidate {
    pub(super) fn alias(&self) -> String {
        match self {
            Self::Uart(p) => format!("uart:{}", p.port_name),
            Self::Tcp(host, port) if host.contains(':') => format!("tcp:[{host}]:{port}"),
            Self::Tcp(host, port) => format!("tcp:{host}:{port}"),
            Self::Mqtt(profile, ..) => format!("mqtt:{}", profile.name),
            Self::Listen(addr) => format!("listen:{addr}"),
            Self::Udp(_) => "udp:configured".into(),
            Self::ModbusSimulator => "modbus_simulator".into(),
            Self::ModbusTcpWrite(addr) => format!("modbus_tcp_write:{addr}"),
            Self::ModbusRtuWrite(params) => format!("modbus_rtu_write:{}", params.port_name),
            Self::ModbusTcp(addr) => format!("modbus_tcp:{addr}"),
            Self::ModbusRtu(params) => format!("modbus_rtu:{}", params.port_name),
            Self::Ble(peer, ..) => format!(
                "ble:{}",
                peer.mac
                    .as_deref()
                    .or(peer.name.as_deref())
                    .unwrap_or_default()
            ),
        }
    }
    pub(super) fn label(&self) -> String {
        match self {
            Self::ModbusSimulator => "Modbus TCP simulator (loopback)".into(),
            Self::Uart(p) => format!(
                "{} / {} / {}{:?}{} / {}",
                self.alias(),
                p.baud_rate,
                p.data_bits,
                p.parity,
                p.stop_bits,
                p.flow_control.wire_name()
            ),
            Self::Tcp(..) | Self::Listen(..) | Self::ModbusTcp(..) | Self::ModbusTcpWrite(..) => {
                self.alias()
            }
            Self::Udp(config) => format!(
                "{} / bind {} / peer {}",
                self.alias(),
                config.bind,
                config
                    .peer
                    .map(|p| p.to_string())
                    .unwrap_or_else(|| "-".into())
            ),
            Self::ModbusRtu(p) | Self::ModbusRtuWrite(p) => format!(
                "{} / {} / {}{:?}{} / {}",
                self.alias(),
                p.baud_rate,
                p.data_bits,
                p.parity,
                p.stop_bits,
                p.flow_control.wire_name()
            ),
            Self::Mqtt(profile, tx, rx) => format!(
                "{} · {}:{} · TX {} · RX {}",
                self.alias(),
                profile.host,
                profile.port,
                tx,
                rx
            ),
            Self::Ble(peer, rx, tx) => format!(
                "{} · {} · RX {} · TX {}",
                self.alias(),
                peer.name.as_deref().unwrap_or_default(),
                rx,
                tx
            ),
        }
    }
    pub(super) fn requires_read(&self) -> bool {
        matches!(self, Self::Ble(..) | Self::Mqtt(..))
    }
    pub(super) fn purpose(&self) -> Option<janus_automation_lua::TypedPurpose> {
        use janus_automation_lua::TypedPurpose::*;
        match self {
            Self::Udp(config) => Some(if config.peer.is_some() {
                UdpFixedPeer
            } else {
                UdpReceiveOnly
            }),
            Self::ModbusTcpWrite(_) => Some(ModbusTcpWrite),
            Self::ModbusRtuWrite(_) => Some(ModbusRtuWrite),
            Self::ModbusTcp(_) => Some(ModbusTcpRead),
            Self::ModbusRtu(_) => Some(ModbusRtuRead),
            _ => None,
        }
    }
    fn transport(&self) -> &'static str {
        match self {
            Self::Uart(_) => "uart",
            Self::Tcp(..) | Self::Listen(..) => "tcp",
            Self::Ble(..) => "ble",
            Self::Mqtt(..) => "mqtt",
            Self::Udp(..) => "udp",
            Self::ModbusSimulator => "modbus_simulator",
            Self::ModbusTcpWrite(..) => "modbus_tcp_write",
            Self::ModbusRtuWrite(..) => "modbus_rtu_write",
            Self::ModbusTcp(..) => "modbus_tcp",
            Self::ModbusRtu(..) => "modbus_rtu",
        }
    }
    pub(super) fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Ble(a, ar, at), Self::Ble(b, br, bt)) => {
                a.same_device(b) && ar == br && at == bt
            }
            _ => self == other,
        }
    }
    fn profile(&self) -> Result<LuaProfile, &'static str> {
        match self {
            Self::Uart(params) => LuaProfile::serial(params.clone()),
            Self::Udp(config) => LuaProfile::udp(config.clone(), janus_services::DialScope::Local),
            Self::ModbusTcpWrite(addr) => LuaProfile::modbus_write_tcp(NetworkTarget::Tcp(*addr)),
            Self::ModbusRtuWrite(params) => LuaProfile::modbus_write_serial(params.clone()),
            Self::ModbusTcp(addr) => LuaProfile::modbus_tcp(NetworkTarget::Tcp(*addr)),
            Self::ModbusRtu(params) => LuaProfile::modbus_serial(params.clone()),
            Self::Listen(..) | Self::ModbusSimulator => Err("invalid device grant"),
            Self::Tcp(host, port) => LuaProfile::network(NetworkTarget::TcpHost {
                host: host.clone(),
                port: *port,
            }),
            Self::Ble(peer, rx, tx) => LuaProfile::native_ble(peer.clone(), rx, tx),
            Self::Mqtt(profile, ..) => LuaProfile::network(
                crate::pages::connect::DeviceWorkspace::lua_mqtt_target(profile)
                    .map_err(|_| "invalid MQTT connection grant")?,
            ),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Grant {
    pub(super) candidate: Candidate,
    pub(super) read: bool,
    pub(super) write: bool,
}

pub(super) fn candidates(
    ctx: &PageContext<'_>,
    cx: &gpui_kit::App,
    topics: (&str, &str),
    typed: (&str, &str, &str),
) -> Vec<Candidate> {
    if ctx.mock() {
        return vec![];
    }
    let all = ctx
        .available_ports
        .iter()
        .filter(|port| !ctx.connected_ports.contains(&port.port_name))
        .map(|port| {
            Candidate::Uart(ConnectParams {
                port_name: port.port_name.clone(),
                ..ctx.serial_params.clone()
            })
        })
        .chain(
            ctx.devices_ui
                .lua_tcp_profiles()
                .map(|(host, port)| Candidate::Tcp(host.to_owned(), port)),
        );
    let valid = |topic: &str| {
        !topic.is_empty()
            && topic.len() <= 1024
            && !topic.contains(['#', '+', '\0'])
            && topic.trim() == topic
    };
    let mqtt = ctx
        .devices_ui
        .lua_mqtt_profiles()
        .iter()
        .filter(|_| valid(topics.0) && valid(topics.1))
        .map(|p| {
            Candidate::Mqtt(
                Box::new(p.clone()),
                topics.0.to_owned(),
                topics.1.to_owned(),
            )
        });
    let all: Vec<_> = all
        .chain(ctx.devices_ui.lua_tcp_listeners().map(Candidate::Listen))
        .chain(mqtt)
        .chain(
            ctx.devices_ui
                .lua_ble_profiles(cx)
                .into_iter()
                .map(|(peer, rx, tx)| Candidate::Ble(peer, rx, tx)),
        )
        .filter(|item| {
            let a = item.alias();
            a.len() <= 64 && !a.ends_with(':') && !a.chars().any(char::is_control)
        })
        .collect();
    let mut all = all;
    all.push(Candidate::ModbusSimulator);
    for port in ctx
        .available_ports
        .iter()
        .filter(|p| !ctx.connected_ports.contains(&p.port_name))
    {
        all.push(Candidate::ModbusRtuWrite(ConnectParams {
            port_name: port.port_name.clone(),
            ..ctx.serial_params.clone()
        }));
        all.push(Candidate::ModbusRtu(ConnectParams {
            port_name: port.port_name.clone(),
            ..ctx.serial_params.clone()
        }));
    }
    if let Some(addr) = typed_ui::modbus_endpoint(typed.0) {
        all.push(Candidate::ModbusTcp(addr));
        all.push(Candidate::ModbusTcpWrite(addr));
    }
    if let Some(config) = typed_ui::udp_profile(typed.1, typed.2) {
        all.push(Candidate::Udp(config));
    }
    all.retain(|item| {
        let a = item.alias();
        a.len() <= 64 && !a.ends_with(':') && !a.chars().any(char::is_control)
    });
    let mut counts = BTreeMap::new();
    for item in &all {
        *counts.entry(item.alias()).or_insert(0) += 1;
    }
    all.into_iter()
        .filter(|item| counts[&item.alias()] == 1)
        .collect()
}

struct Connection {
    device: Device,
    grant: ExtraGrant,
    host: Option<ExternalHost>,
    purpose: Option<janus_automation_lua::TypedPurpose>,
    characteristics: Option<serde_json::Value>,
}

use std::sync::atomic::AtomicU8;
const OFFERED: u8 = 0;
const ACCEPTED: u8 = 1;
const ABANDONED: u8 = 2;

enum Owned {
    Connection(String, Option<Arc<()>>),
    Accepted(String, SessionKey),
}

enum Request {
    Listen {
        alias: String,
        deadline: Instant,
        handoff: Arc<AtomicU8>,
        reply: mpsc::SyncSender<Result<Listener, String>>,
    },
    Accept {
        listener: String,
        deadline: Instant,
        handoff: Arc<AtomicU8>,
        reply: mpsc::SyncSender<Result<Connection, String>>,
    },
    CloseListener {
        listener: String,
        reply: mpsc::SyncSender<Result<(), String>>,
    },
    Open {
        alias: String,
        deadline: Instant,
        handoff: Arc<AtomicU8>,
        reply: mpsc::SyncSender<Result<Connection, String>>,
    },
    Simulator {
        op: String,
        params: serde_json::Value,
        deadline: Instant,
        reply: mpsc::SyncSender<Result<serde_json::Value, String>>,
    },
    Typed {
        id: String,
        call: typed_ui::Call,
        deadline: Instant,
        reply: mpsc::SyncSender<Result<serde_json::Value, String>>,
    },
    Close {
        id: String,
        reply: mpsc::SyncSender<Result<(), String>>,
    },
}

pub(super) struct HostLink {
    tx: async_mpsc::Sender<Request>,
    cancel: Arc<AtomicBool>,
    deadline: Option<Instant>,
}

impl HostLink {
    pub(super) fn deadline(&mut self, at: Instant) {
        self.deadline = Some(at);
    }
    fn wait<T>(
        &self,
        rx: mpsc::Receiver<Result<T, String>>,
        deadline: Instant,
    ) -> Result<T, String> {
        loop {
            if self.cancel.load(Ordering::Acquire) {
                return Err("cancelled".into());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("timeout".into());
            }
            match rx.recv_timeout(remaining.min(Duration::from_millis(20))) {
                Ok(result) => return result,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err("disconnected".into()),
            }
        }
    }
    pub(super) fn connect(
        &self,
        alias: &str,
        timeout_ms: u64,
    ) -> Result<
        (
            Device,
            ExtraGrant,
            Option<ExternalHost>,
            Option<serde_json::Value>,
            Option<janus_automation_lua::TypedPurpose>,
        ),
        String,
    > {
        let host_deadline = self.deadline.ok_or_else(|| "disconnected".to_owned())?;
        let now = Instant::now();
        let deadline = host_deadline.min(now + Duration::from_millis(timeout_ms.min(600_000)));
        let (reply, rx) = mpsc::sync_channel(1);
        let handoff = Arc::new(AtomicU8::new(OFFERED));
        self.tx
            .try_send(Request::Open {
                alias: alias.to_owned(),
                deadline,
                handoff: handoff.clone(),
                reply,
            })
            .map_err(|_| "busy")?;
        let opened = match self.wait(rx, deadline) {
            Ok(opened) if Instant::now() < deadline && !self.cancel.load(Ordering::Acquire) => {
                opened
            }
            result => {
                handoff.store(ABANDONED, Ordering::Release);
                return Err(result.err().unwrap_or_else(|| "timeout".into()));
            }
        };
        handoff
            .compare_exchange(OFFERED, ACCEPTED, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "timeout")?;
        if let Some(host) = &opened.host {
            host.set_deadline(host_deadline);
        }
        Ok((
            opened.device,
            opened.grant,
            opened.host,
            opened.characteristics,
            opened.purpose,
        ))
    }
    fn absolute(&self, timeout_ms: u64) -> Result<Instant, String> {
        let host = self.deadline.ok_or_else(|| "disconnected".to_owned())?;
        Ok(host.min(Instant::now() + Duration::from_millis(timeout_ms.min(600_000))))
    }
    fn await_offer<T>(
        &self,
        rx: mpsc::Receiver<Result<T, String>>,
        deadline: Instant,
        handoff: &AtomicU8,
    ) -> Result<T, String> {
        match self.wait(rx, deadline) {
            Ok(result) if Instant::now() < deadline && !self.cancel.load(Ordering::Acquire) => {
                handoff
                    .compare_exchange(OFFERED, ACCEPTED, Ordering::AcqRel, Ordering::Acquire)
                    .map_err(|_| "timeout")?;
                Ok(result)
            }
            result => {
                handoff.store(ABANDONED, Ordering::Release);
                Err(result.err().unwrap_or_else(|| "timeout".into()))
            }
        }
    }
    pub(super) fn listen(&self, alias: &str, timeout_ms: u64) -> Result<Listener, String> {
        let deadline = self.absolute(timeout_ms)?;
        let handoff = Arc::new(AtomicU8::new(OFFERED));
        let (reply, rx) = mpsc::sync_channel(1);
        self.tx
            .try_send(Request::Listen {
                alias: alias.to_owned(),
                deadline,
                handoff: handoff.clone(),
                reply,
            })
            .map_err(|_| "busy")?;
        self.await_offer(rx, deadline, &handoff)
    }
    pub(super) fn accept(
        &self,
        listener: &str,
        timeout_ms: u64,
    ) -> Result<(Device, ExtraGrant, ExternalHost), String> {
        let deadline = self.absolute(timeout_ms)?;
        let handoff = Arc::new(AtomicU8::new(OFFERED));
        let (reply, rx) = mpsc::sync_channel(1);
        self.tx
            .try_send(Request::Accept {
                listener: listener.to_owned(),
                deadline,
                handoff: handoff.clone(),
                reply,
            })
            .map_err(|_| "busy")?;
        let connected = self.await_offer(rx, deadline, &handoff)?;
        let host = connected.host.ok_or("invalid_route")?;
        host.set_deadline(self.deadline.ok_or_else(|| "disconnected".to_owned())?);
        Ok((connected.device, connected.grant, host))
    }
    pub(super) fn close_listener(&self, listener: &str) -> Result<(), String> {
        let deadline = self.deadline.ok_or_else(|| "disconnected".to_owned())?;
        let (reply, rx) = mpsc::sync_channel(1);
        self.tx
            .try_send(Request::CloseListener {
                listener: listener.to_owned(),
                reply,
            })
            .map_err(|_| "busy")?;
        self.wait(rx, deadline)
    }
    pub(super) fn typed(
        &self,
        id: &str,
        call: typed_ui::Call,
    ) -> Result<serde_json::Value, String> {
        let host = self.deadline.ok_or("disconnected")?;
        let deadline = host.min(Instant::now() + Duration::from_millis(call.timeout().max(50)));
        let (reply, rx) = mpsc::sync_channel(1);
        self.tx
            .try_send(Request::Typed {
                id: id.to_owned(),
                call,
                deadline,
                reply,
            })
            .map_err(|_| "busy")?;
        // UI worker gets a small settlement window, not a longer wire deadline.
        self.wait(rx, host.min(deadline + Duration::from_millis(50)))
    }
    pub(super) fn simulator(
        &self,
        op: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let deadline = self.deadline.ok_or("disconnected")?;
        let (reply, rx) = mpsc::sync_channel(1);
        self.tx
            .try_send(Request::Simulator {
                op: op.into(),
                params,
                deadline,
                reply,
            })
            .map_err(|_| "busy")?;
        self.wait(rx, deadline)
    }
    pub(super) fn close(&self, id: &str) -> Result<(), String> {
        let deadline = self.deadline.ok_or_else(|| "disconnected".to_owned())?;
        let (reply, rx) = mpsc::sync_channel(1);
        self.tx
            .try_send(Request::Close {
                id: id.to_owned(),
                reply,
            })
            .map_err(|_| "busy")?;
        self.wait(rx, deadline)
    }
}

pub(super) fn start(
    grants: Vec<Grant>,
    cancel: Arc<AtomicBool>,
    deadline: Instant,
    secondary_ble: Option<(String, janus_services::ble::Path)>,
    cx: &mut Ctx<'_>,
) -> Result<Option<HostLink>, String> {
    if grants.is_empty() {
        return Ok(None);
    }
    let mut profiles = Vec::with_capacity(grants.len());
    let mut listen_grants = Vec::new();
    let mut rights = BTreeMap::new();
    let mut allow_simulator = false;
    for grant in grants {
        let alias = grant.candidate.alias();
        if grant.candidate.requires_read() && !grant.read {
            return Err("permission_denied".into());
        }
        if matches!(grant.candidate, Candidate::ModbusSimulator) {
            if !grant.read || grant.write || allow_simulator {
                return Err("permission_denied".into());
            }
            allow_simulator = true;
            continue;
        }
        if let Candidate::Listen(addr) = grant.candidate {
            listen_grants.push((alias.clone(), addr));
        } else {
            profiles.push((alias.clone(), grant.candidate.profile()?));
        }
        if rights.insert(alias, grant).is_some() {
            return Err("ambiguous".into());
        }
    }
    let mut connections = LuaConnections::new(profiles, cancel.clone(), deadline)?;
    let mut listeners = LuaTcpListeners::new(listen_grants, cancel.clone(), deadline)?;
    let (tx, mut rx) = async_mpsc::channel(1);
    let stopped = cancel.clone();
    cx.spawn(async move |this, cx| {
        let mut opened = BTreeMap::<String, Owned>::new();
        let mut typed = BTreeMap::<String,typed_ui::TypedConnection>::new();
        let mut open_listeners = BTreeMap::<String, String>::new();
        let mut next = 0_u64;
        let run_deadline = deadline;
        let mut simulator_owner=None;
        while let Some(request) = rx.recv().await {
            match request {
                Request::Listen {
                    alias,
                    deadline,
                    handoff,
                    reply,
                } => {
                    let ready = rights
                        .get(&alias)
                        .is_some_and(|r| matches!(r.candidate, Candidate::Listen(_)));
                    if !ready || open_listeners.values().any(|old| old == &alias) {
                        let _ = reply.try_send(Err("permission_denied".into()));
                        continue;
                    }
                    let result = this
                        .update(cx, |app, _| {
                            if stopped.load(Ordering::Acquire)
                                || Instant::now() >= deadline
                                || handoff.load(Ordering::Acquire) == ABANDONED
                            {
                                return Err("timeout");
                            }
                            listeners.listen(&mut app.service, &alias)
                        })
                        .map_err(|_| "disconnected")
                        .and_then(|r| r);
                    match result {
                        Ok(addr) => {
                            let id = format!("listener-{next}");
                            next += 1;
                            let sent = reply
                                .try_send(Ok(Listener {
                                    id: id.clone(),
                                    local_addr: addr.to_string(),
                                }))
                                .is_ok();
                            if sent {
                                while handoff.load(Ordering::Acquire) == OFFERED
                                    && Instant::now() < deadline
                                    && !stopped.load(Ordering::Acquire)
                                {
                                    cx.background_executor()
                                        .timer(Duration::from_millis(3))
                                        .await;
                                }
                            }
                            if sent
                                && handoff.compare_exchange(
                                    OFFERED,
                                    ABANDONED,
                                    Ordering::AcqRel,
                                    Ordering::Acquire,
                                ) == Err(ACCEPTED)
                            {
                                open_listeners.insert(id, alias);
                            } else {
                                let _ = this.update(cx, |app, _| {
                                    listeners.close_listener(&mut app.service, &alias)
                                });
                            }
                        }
                        Err(e) => {
                            let _ = reply.try_send(Err(e.into()));
                        }
                    }
                }
                Request::Accept {
                    listener,
                    deadline,
                    handoff,
                    reply,
                } => {
                    let Some(alias) = open_listeners.get(&listener).cloned() else {
                        let _ = reply.try_send(Err("not_found".into()));
                        continue;
                    };
                    let (read, write) = rights
                        .get(&alias)
                        .map(|g| (g.read, g.write))
                        .unwrap_or_default();
                    let result = this
                        .update(cx, |app, _| {
                            if stopped.load(Ordering::Acquire)
                                || Instant::now() >= deadline
                                || handoff.load(Ordering::Acquire) == ABANDONED
                            {
                                return Err("timeout");
                            }
                            listeners.begin_accept(&app.service, &alias, deadline)
                        })
                        .map_err(|_| "disconnected")
                        .and_then(|r| r);
                    if let Err(e) = result {
                        let _ = reply.try_send(Err(e.into()));
                        continue;
                    }
                    loop {
                        let peer = this
                            .update(cx, |app, _| {
                                if stopped.load(Ordering::Acquire)
                                    || Instant::now() >= deadline
                                    || handoff.load(Ordering::Acquire) == ABANDONED
                                {
                                    let _ = listeners.cancel_accept(&app.service, &alias);
                                    return Err("timeout");
                                }
                                listeners.poll_accept(&mut app.service, &alias)
                            })
                            .map_err(|_| "disconnected")
                            .and_then(|r| r);
                        match peer {
                            Ok(None) => {
                                cx.background_executor()
                                    .timer(Duration::from_millis(15))
                                    .await
                            }
                            Ok(Some(peer)) => {
                                let key = peer.key;
                                let id = format!("provisioned-{next}");
                                next += 1;
                                let connected = Connection {
                                    device: Device {
                                        id: id.clone(),
                                        name: peer.endpoint.to_string(),
                                        transport: "tcp".into(),
                                        read,
                                        write,
                                    },
                                    grant: ExtraGrant {
                                        key,
                                        route: (Wire::Default, Wire::Default),
                                        read,
                                        write,
                                    },
                                    host: Some(peer.host),
                                    purpose: None,
                                    characteristics: None,
                                };
                                let sent = reply.try_send(Ok(connected)).is_ok();
                                if sent {
                                    while handoff.load(Ordering::Acquire) == OFFERED
                                        && Instant::now() < deadline
                                        && !stopped.load(Ordering::Acquire)
                                    {
                                        cx.background_executor()
                                            .timer(Duration::from_millis(3))
                                            .await;
                                    }
                                }
                                if sent
                                    && handoff.compare_exchange(
                                        OFFERED,
                                        ABANDONED,
                                        Ordering::AcqRel,
                                        Ordering::Acquire,
                                    ) == Err(ACCEPTED)
                                {
                                    opened.insert(id, Owned::Accepted(alias.clone(), key));
                                } else {
                                    let _ = this.update(cx, |app, _| {
                                        listeners.close_peer(&mut app.service, &alias, key)
                                    });
                                }
                                break;
                            }
                            Err(e) => {
                                let _ = reply.try_send(Err(e.into()));
                                break;
                            }
                        }
                    }
                }
                Request::CloseListener { listener, reply } => {
                    let result = match open_listeners.get(&listener) {
                        Some(alias) => this
                            .update(cx, |app, _| {
                                listeners.close_listener(&mut app.service, alias)
                            })
                            .map_err(|_| "disconnected")
                            .and_then(|r| r),
                        None => Err("not_found"),
                    };
                    if result.is_ok()
                        && let Some(alias) = open_listeners.remove(&listener)
                    {
                        opened
                            .retain(|_, v| !matches!(v,Owned::Accepted(which,_) if which==&alias));
                    }
                    let _ = reply.try_send(result.map_err(str::to_owned));
                }
                Request::Simulator{op,params,deadline,reply}=>{
                    let result=this.update(cx,|app,_|{
                        if !allow_simulator||stopped.load(Ordering::Acquire)||Instant::now()>=deadline{return Err("permission_denied".into());}
                        typed_ui::simulator_call(&mut app.service,&mut simulator_owner,stopped.clone(),run_deadline,&op,params)
                    }).map_err(|_|"disconnected".to_owned()).and_then(|r|r);
                    let _=reply.try_send(result);
                }
                Request::Typed{id,call,deadline,reply}=>{
                    let Some(Owned::Connection(alias,_))=opened.get(&id) else{let _=reply.try_send(Err("permission_denied".into()));continue;};
                    let Some(connection)=typed.get_mut(&id) else{let _=reply.try_send(Err("permission_denied".into()));continue;};
                    if !call.allowed(connection.purpose)||!connections.is_typed(alias){
                        let _=reply.try_send(Err("permission_denied".into()));continue;
                    }
                    let mut request=None;
                    let result=loop{
                        let result=this.update(cx,|app,_|->Result<Option<serde_json::Value>,String>{
                            if stopped.load(Ordering::Acquire){return Err("cancelled".into());}
                            if !connection.live(&app.service){return Err("disconnected".into());}
                            if connection.local.is_some(){if Some(connections.udp_local(&app.service,alias)?)!=connection.local{return Err("disconnected".into());}}
                            else if matches!(&call,typed_ui::Call::Status){let _=connections.modbus_status(&mut app.service,alias)?;}
                            let now=Instant::now();
                            match &call {
                                typed_ui::Call::Status=>Ok(Some(serde_json::json!({"local_addr":connection.local.map(|a|a.to_string())}))),
                                typed_ui::Call::UdpRead(_)=>{
                                    if let Some(packet)=connection.read()? {return Ok(Some(packet));}
                                    if now>=deadline{return Ok(Some(serde_json::Value::Null));}
                                    Ok(None)
                                }
                                typed_ui::Call::UdpSend(bytes)=>{
                                    if let Some(rid)=request{
                                        if let Some(n)=connection.drain(Some(rid))?{
                                            if n!=bytes.len(){return Err("send_failed".into());}
                                            return Ok(Some(serde_json::Value::from(n as u64)));
                                        }
                                        if now>=deadline{return Err("send_outcome_unknown".into());}
                                    }else{
                                        connection.drain(None)?;
                                        if now>=deadline{return Err("timeout".into());}
                                        request=Some(connections.udp_send_guarded(&mut app.service,alias,bytes.clone(),||Instant::now()<deadline&&!stopped.load(Ordering::Acquire))?);
                                    }
                                    Ok(None)
                                }
                                typed_ui::Call::ModbusPrepare(req,ms)=>{
                                    if now>=deadline { return Err("timeout".into()); }
                                    let active=stopped.clone();
                                    let preview=connections.modbus_prepare_write_guarded(&mut app.service,alias,req.clone(),*ms,move || Instant::now()<run_deadline&&!active.load(Ordering::Acquire))?;
                                    Ok(Some(serde_json::Value::from(preview.id)))
                                }
                                typed_ui::Call::ModbusWriteStatus(ticket)=>{
                                    use janus_services::RemoteModbusWriteStatus::*;
                                    let phase=match connections.modbus_write_status(&mut app.service,alias,*ticket)? {
                                        Pending=>"pending",
                                        Cancelled=>"cancelled",
                                        Failed=>"failed",
                                        Submitted(rid)=> {
                                            use janus_services::ModbusPhase as P;
                                            match connections.modbus_status(&mut app.service,alias)? {
                                                Some(status) if status.request_id==Some(rid)=> match status.phase {
                                                    P::Queued|P::Transmitted=>"submitted",P::Matched=>"matched",P::Exception=>"exception",
                                                    P::TimedOut=>"timed_out",P::Cancelled=>"outcome_unknown",P::ReconnectRequired|P::Failed=>"outcome_unknown"
                                                },
                                                _=>"outcome_unknown"
                                            }
                                        }
                                    };
                                    Ok(Some(serde_json::json!({"phase":phase})))
                                }
                                typed_ui::Call::ModbusCancelWrite(ticket)=>{
                                    Ok(Some(serde_json::Value::Bool(connections.modbus_cancel_write(&mut app.service,alias,*ticket)?)))
                                }
                                typed_ui::Call::Modbus(req,ms)=>{
                                    if let Some(rid)=request{
                                        if let Some(status)=connections.modbus_status(&mut app.service,alias)?{
                                            if let Some(result)=typed_ui::modbus_reply(status,rid)?{return Ok(Some(result));}
                                        }
                                        if now>=deadline{return Err("timeout".into());}
                                    }else{
                                        let remaining=deadline.saturating_duration_since(now).as_millis().min(u64::MAX as u128) as u64;
                                        if remaining==0{return Err("timeout".into());}
                                        request=Some(connections.modbus_read_guarded(&mut app.service,alias,*req,(*ms).min(remaining),||Instant::now()<deadline&&!stopped.load(Ordering::Acquire))?);
                                    }
                                    Ok(None)
                                }
                            }
                        }).map_err(|_|"disconnected".to_owned()).and_then(|r|r);
                        match result{
                            Ok(Some(result))=>break Ok(result),
                            Err(err)=>break Err(err),
                            Ok(None)=>cx.background_executor().timer(Duration::from_millis(3)).await,
                        }
                    };
                    let _=reply.try_send(result);
                }
                Request::Close { id, reply } => {
                    let r = match opened.get(&id) {
                        Some(Owned::Accepted(alias, key)) => this
                            .update(cx, |app, _| {
                                listeners.close_peer(&mut app.service, alias, *key)
                            })
                            .map_err(|_| "disconnected")
                            .and_then(|r| r),
                        Some(Owned::Connection(alias, _hold)) => this
                            .update(cx, |app, _| connections.close(&mut app.service, alias))
                            .map_err(|_| "disconnected")
                            .and_then(|r| r),
                        None => Err("not_found"),
                    };
                    if r.is_ok() {
                        opened.remove(&id);
                        typed.remove(&id);
                    }
                    let _ = reply.try_send(r.map_err(str::to_owned));
                }
                Request::Open {
                    alias,
                    deadline,
                    handoff,
                    reply,
                } => {
                    let Some(grant) = rights.get(&alias) else {
                        let _ = reply.try_send(Err("permission_denied".into()));
                        continue;
                    };
                    if matches!(grant.candidate, Candidate::Listen(_))
                        || opened
                            .values()
                            .any(|v| matches!(v,Owned::Connection(old,_) if old==&alias))
                    {
                        let _ = reply.try_send(Err("busy".into()));
                        continue;
                    }
                    let mut ble_hold = None;
                    let result = if Instant::now() >= deadline
                        || stopped.load(Ordering::Acquire)
                        || handoff.load(Ordering::Acquire) == ABANDONED
                    {
                        Err("timeout")
                    } else {
                        this.update(cx, |app, _| {
                            if let Candidate::Ble(peer, ..) = &grant.candidate {
                                ble_hold = Some(app.devices_ui.reserve_lua_ble(peer)?);
                            }
                            connections.begin_guarded(&app.service, &alias, ble_hold.clone())
                        })
                        .map_err(|_| "disconnected")
                        .and_then(|r| r)
                    };
                    if let Err(e) = result {
                        let _ = reply.try_send(Err(e.into()));
                        continue;
                    }
                    let id = format!("provisioned-{next}");
                    next += 1;
                    let mut subscription: Option<janus_services::LuaMqttRxSubscription> = None;
                    let mut sub_ready = false;
                    let mut pending_typed=None;
                    loop {
                        let expired = Instant::now() >= deadline;
                        let result = this
                            .update(cx, |app, _| {
                                if expired
                                    || stopped.load(Ordering::Acquire)
                                    || handoff.load(Ordering::Acquire) == ABANDONED
                                    || Instant::now() >= deadline
                                {
                                    let _ = connections.close(&mut app.service, &alias);
                                    return Err("timeout".to_owned());
                                }
                                let Some(key) = connections.poll(&mut app.service, &alias)? else {
                                    return Ok(None);
                                };
                                if stopped.load(Ordering::Acquire) || Instant::now() >= deadline {
                                    let _ = connections.close(&mut app.service, &alias);
                                    return Err("timeout".to_owned());
                                }
                                if let Some(purpose)=grant.candidate.purpose(){
                                    let (local,peer)=if let Candidate::Udp(config)=&grant.candidate {
                                        let local=match connections.udp_local(&app.service,&alias){Ok(v)=>v,Err(e)=>{let _=connections.close(&mut app.service,&alias);return Err(e.into());}};
                                        (Some(local),config.peer)
                                    }else{(None,None)};
                                    pending_typed=Some(typed_ui::TypedConnection::new(&app.service,key,purpose,local,peer));
                                    return Ok(Some(Connection{
                                        host:None,
                                        purpose:Some(purpose),
                                        characteristics:None,
                                        grant:ExtraGrant{key,route:(Wire::Default,Wire::Default),read:false,write:false},
                                        device:Device{id:id.clone(),name:local.map_or_else(||alias.clone(),|addr|format!("{alias} / {addr}")),transport:grant.candidate.transport().into(),read:false,write:false},
                                    }));
                                }
                                let routed = if let Candidate::Mqtt(_, tx, rx) = &grant.candidate {
                                    let rx = Wire::Topic(rx.clone());
                                    if !sub_ready {
                                        if subscription.is_none() {
                                            match app.service.begin_lua_mqtt_rx(
                                                key,
                                                &rx,
                                                janus_services::mqtt::MqttQos::AtMostOnce,
                                                deadline,
                                            ) {
                                                Ok(ticket) => subscription = Some(ticket),
                                                Err(error) => {
                                                    let _ =
                                                        connections.close(&mut app.service, &alias);
                                                    return Err(error.into());
                                                }
                                            }
                                        }
                                        match subscription.as_mut().unwrap().try_complete() {
                                            Ok(None) => return Ok(None),
                                            Ok(Some(_)) => sub_ready = true,
                                            Err(error) => {
                                                let _ = connections.close(&mut app.service, &alias);
                                                return Err(error.into());
                                            }
                                        }
                                    }
                                    Ok((Wire::Topic(tx.clone()), rx))
                                } else {
                                    connections.routes(&app.service, &alias)
                                };
                                let (tx, rx) = match routed {
                                    Ok(routes) => routes,
                                    Err(e) => {
                                        let _ = connections.close(&mut app.service, &alias);
                                        return Err(e.into());
                                    }
                                };
                                let mut request = SendRequest::bytes(Vec::new());
                                request.route = tx.clone();
                                let mut hosts = match app.service.automation_external_batch(
                                    vec![(key, request, rx.clone())],
                                    Instant::now(),
                                ) {
                                    Ok(hosts) => hosts,
                                    Err(e) => {
                                        let _ = connections.close(&mut app.service, &alias);
                                        return Err(e);
                                    }
                                };
                                let mut host = hosts.remove(0);
                                if grant.read
                                    && matches!(grant.candidate, Candidate::Ble(..))
                                    && let Err(error) = connections.authorize_ble_protocol(
                                        &mut app.service,
                                        &alias,
                                        &host,
                                    )
                                {
                                    let _ = connections.close(&mut app.service, &alias);
                                    return Err(error.into());
                                }
                                #[cfg(windows)]
                                if grant.read
                                    && matches!(grant.candidate, Candidate::Ble(..))
                                    && let Wire::Gatt {
                                        service,
                                        characteristic,
                                    } = &rx
                                {
                                    // Optional: ordinary notifications and writes remain
                                    // available if this exact RX cannot be actively read.
                                    let path = janus_services::ble::Path {
                                        service: *service,
                                        characteristic: *characteristic,
                                    };
                                    let _ = connections.authorize_ble_read(
                                        &mut app.service,
                                        &alias,
                                        path,
                                        &host,
                                    );
                                }
                                if grant.read
                                    && let Some((approved_alias, path)) = &secondary_ble
                                    && approved_alias == &alias
                                    && let Ok(permit) = connections.authorize_ble_notification(
                                        &app.service,
                                        &alias,
                                        *path,
                                    )
                                {
                                    host.install_ble_notify_permit(permit);
                                }
                                if grant.read
                                    && let Candidate::Mqtt(_, _, topic) = &grant.candidate
                                {
                                    // A non-transient or non-owned session can still
                                    // use its existing authorized RX without changing it.
                                    let _ = connections.authorize_mqtt_control(
                                        &mut app.service,
                                        &alias,
                                        topic,
                                        &mut host,
                                    );
                                }
                                if grant.write
                                    && matches!(grant.candidate, Candidate::Uart(_))
                                    && let Err(error) = connections.authorize_serial_config(
                                        &mut app.service,
                                        &alias,
                                        &host,
                                    )
                                {
                                    let _ = connections.close(&mut app.service, &alias);
                                    return Err(error.into());
                                }
                                Ok(Some(Connection {
                                    host:Some(host),
                                    purpose:None,
                                    characteristics: (grant.candidate.transport() == "ble")
                                        .then(|| ble_catalog(&app.service, key)),
                                    grant: ExtraGrant {
                                        key,
                                        route: (tx, rx),
                                        read: grant.read,
                                        write: grant.write,
                                    },
                                    device: Device {
                                        id: id.clone(),
                                        name: alias.clone(),
                                        transport: grant.candidate.transport().to_owned(),
                                        read: grant.read,
                                        write: grant.write,
                                    },
                                }))
                            })
                            .map_err(|_| "disconnected".to_owned())
                            .and_then(|r| r);
                        match result {
                            Ok(None) => {
                                cx.background_executor()
                                    .timer(Duration::from_millis(15))
                                    .await
                            }
                            Ok(Some(connection)) => {
                                let sent = reply.try_send(Ok(connection)).is_ok();
                                if sent {
                                    while handoff.load(Ordering::Acquire) == OFFERED
                                        && Instant::now() < deadline
                                        && !stopped.load(Ordering::Acquire)
                                    {
                                        cx.background_executor()
                                            .timer(Duration::from_millis(3))
                                            .await;
                                    }
                                }
                                if sent
                                    && handoff.compare_exchange(
                                        OFFERED,
                                        ABANDONED,
                                        Ordering::AcqRel,
                                        Ordering::Acquire,
                                    ) == Err(ACCEPTED)
                                {
                                    if let Some(connection)=pending_typed.take(){typed.insert(id.clone(),connection);}
                                    opened.insert(
                                        id.clone(),
                                        Owned::Connection(alias.clone(), ble_hold.take()),
                                    );
                                } else {
                                    let _ = this.update(cx, |app, _| {
                                        connections.close(&mut app.service, &alias)
                                    });
                                }
                                break;
                            }
                            Err(err) => {
                                let _ = reply.try_send(Err(err));
                                break;
                            }
                        }
                    }
                }
            }
        }
        let _ = this.update(cx, |app, _| {
            if let Some(owner)=simulator_owner.take(){owner.revoke();app.service.retire_modbus_simulator(&owner);}
            listeners.shutdown(&mut app.service);
            connections.shutdown(&mut app.service);
        });
    })
    .detach();
    Ok(Some(HostLink {
        tx,
        cancel,
        deadline: None,
    }))
}

#[cfg(test)]
mod candidate_tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn modbus_write_and_simulator_aliases_are_distinct() {
        let addr = "127.0.0.1:12345".parse().unwrap();
        let read = Candidate::ModbusTcp(addr);
        let write = Candidate::ModbusTcpWrite(addr);
        let sim = Candidate::ModbusSimulator;
        assert_eq!(read.alias(), "modbus_tcp:127.0.0.1:12345");
        assert_eq!(write.alias(), "modbus_tcp_write:127.0.0.1:12345");
        assert_ne!(read.purpose(), write.purpose());
        assert!(!read.same(&write));
        assert_eq!(sim.alias(), "modbus_simulator");
        assert_ne!(sim.label(), sim.alias());
        assert!(sim.purpose().is_none());
        assert!(sim.profile().is_err());
    }
}
