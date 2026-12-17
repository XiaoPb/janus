//! Foreground handoff for explicitly granted, worker-owned connections.
use super::*;
use janus_services::{ConnectParams, LuaConnections, LuaProfile, NetworkTarget};
use std::{collections::BTreeMap, sync::mpsc, time::Duration};
use tokio::sync::mpsc as async_mpsc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Candidate {
    Uart(ConnectParams),
    Tcp(String, u16),
    Ble(janus_services::ScanDevice, String, String),
    Mqtt(Box<janus_services::MqttProfile>, String, String),
}

impl Candidate {
    pub(super) fn alias(&self) -> String {
        match self {
            Self::Uart(p) => format!("uart:{}", p.port_name),
            Self::Tcp(host, port) if host.contains(':') => format!("tcp:[{host}]:{port}"),
            Self::Tcp(host, port) => format!("tcp:{host}:{port}"),
            Self::Mqtt(profile, ..) => format!("mqtt:{}", profile.name),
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
            Self::Uart(p) => format!("{} · {} · {:?}", self.alias(), p.baud_rate, p.parity),
            Self::Tcp(..) => self.alias(),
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
    fn transport(&self) -> &'static str {
        match self {
            Self::Uart(_) => "uart",
            Self::Tcp(..) => "tcp",
            Self::Ble(..) => "ble",
            Self::Mqtt(..) => "mqtt",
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
    host: ExternalHost,
}

use std::sync::atomic::AtomicU8;
const OFFERED: u8 = 0;
const ACCEPTED: u8 = 1;
const ABANDONED: u8 = 2;

enum Request {
    Open {
        alias: String,
        deadline: Instant,
        handoff: Arc<AtomicU8>,
        reply: mpsc::SyncSender<Result<Connection, String>>,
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
    ) -> Result<(Device, ExtraGrant, ExternalHost), String> {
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
        opened.host.set_deadline(host_deadline);
        Ok((opened.device, opened.grant, opened.host))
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
    cx: &mut Ctx<'_>,
) -> Result<Option<HostLink>, String> {
    if grants.is_empty() {
        return Ok(None);
    }
    let mut profiles = Vec::with_capacity(grants.len());
    let mut rights = BTreeMap::new();
    for grant in grants {
        let alias = grant.candidate.alias();
        if grant.candidate.requires_read() && !grant.read {
            return Err("permission_denied".into());
        }
        profiles.push((alias.clone(), grant.candidate.profile()?));
        if rights.insert(alias, grant).is_some() {
            return Err("ambiguous".into());
        }
    }
    let mut connections = LuaConnections::new(profiles, cancel.clone(), deadline)?;
    let (tx, mut rx) = async_mpsc::channel(1);
    let stopped = cancel.clone();
    cx.spawn(async move |this, cx| {
        let mut opened = BTreeMap::<String, (String, Option<Arc<()>>)>::new();
        let mut next = 0_u64;
        while let Some(request) = rx.recv().await {
            match request {
                Request::Close { id, reply } => {
                    let r = match opened.get(&id) {
                        Some((alias, _)) => this
                            .update(cx, |app, _| connections.close(&mut app.service, alias))
                            .map_err(|_| "disconnected")
                            .and_then(|r| r),
                        None => Err("not_found"),
                    };
                    if r.is_ok() {
                        opened.remove(&id);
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
                    if opened.values().any(|(v, _)| v == &alias) {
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
                            connections.begin(&app.service, &alias)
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
                                Ok(Some(Connection {
                                    host: hosts.remove(0),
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
                                    opened.insert(id.clone(), (alias.clone(), ble_hold.take()));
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
        let _ = this.update(cx, |app, _| connections.shutdown(&mut app.service));
    })
    .detach();
    Ok(Some(HostLink {
        tx,
        cancel,
        deadline: None,
    }))
}
