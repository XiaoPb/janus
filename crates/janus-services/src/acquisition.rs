//! Explicit, session-fenced periodic reads for dashboard sources.
use crate::*;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

pub const MAX_DEFINITIONS: usize = 32;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Definition {
    pub id: u32,
    pub slot: u32,
    pub interval_ms: u64,
    pub action: Action,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    RawText {
        payload: String,
    },
    RawHex {
        payload: String,
    },
    MqttPublish {
        topic: String,
        qos: u8,
        hex: bool,
        payload: String,
    },
    BleRead {
        service: String,
        characteristic: String,
    },
    RpcVersion {
        kind: u8,
    },
    RpcRegister {
        address: u16,
        count: u8,
    },
    RpcLink {
        kind: u8,
    },
    Gh3220Link,
    Gh3220Version {
        kind: u8,
    },
    Gh3220Opened,
    Gh3220Register {
        address: u16,
        count: u8,
    },
    ModbusRead {
        unit: u8,
        function: u8,
        address: u16,
        quantity: u16,
        timeout_ms: u64,
    },
}
impl Action {
    fn raw(&self) -> Option<Vec<u8>> {
        match self {
            Self::RawText { payload } => Some(payload.as_bytes().to_vec()),
            Self::RawHex { payload } => crate::decode_hex(payload).ok(),
            _ => None,
        }
    }
    fn mqtt(&self) -> Option<(&str, crate::mqtt::MqttQos, Vec<u8>)> {
        let Self::MqttPublish {
            topic,
            qos,
            hex,
            payload,
        } = self
        else {
            return None;
        };
        if topic.is_empty()
            || topic.len() > 65535
            || topic.contains(['#', '+', '\0'])
            || payload.len() > 8192
        {
            return None;
        }
        let qos = match qos {
            0 => crate::mqtt::MqttQos::AtMostOnce,
            1 => crate::mqtt::MqttQos::AtLeastOnce,
            2 => crate::mqtt::MqttQos::ExactlyOnce,
            _ => return None,
        };
        let bytes = if *hex {
            crate::decode_hex(payload).ok()?
        } else {
            payload.as_bytes().to_vec()
        };
        (bytes.len() <= 4096).then_some((topic, qos, bytes))
    }
    fn gatt(&self) -> Option<(u128, u128)> {
        match self {
            Self::BleRead {
                service,
                characteristic,
            } => {
                fn uuid(s: &str) -> Option<u128> {
                    if s.len() != 32
                        && (s.len() != 36
                            || !s.bytes().enumerate().all(|(i, b)| {
                                if matches!(i, 8 | 13 | 18 | 23) {
                                    b == b'-'
                                } else {
                                    b.is_ascii_hexdigit()
                                }
                            }))
                    {
                        return None;
                    }
                    if s.len() == 32 && !s.bytes().all(|b| b.is_ascii_hexdigit()) {
                        return None;
                    }
                    let compact = s.replace('-', "");
                    if compact.len() != 32 {
                        return None;
                    }
                    u128::from_str_radix(&compact, 16).ok()
                }
                Some((uuid(service)?, uuid(characteristic)?))
            }
            _ => None,
        }
    }
    fn modbus(&self) -> Option<(ModbusReadRequest, u64)> {
        let Self::ModbusRead {
            unit,
            function,
            address,
            quantity,
            timeout_ms,
        } = self
        else {
            return None;
        };
        let function = match function {
            1 => ModbusReadFunction::Coils,
            2 => ModbusReadFunction::DiscreteInputs,
            3 => ModbusReadFunction::HoldingRegisters,
            4 => ModbusReadFunction::InputRegisters,
            _ => return None,
        };
        let r = ModbusReadRequest {
            unit: *unit,
            function,
            address: *address,
            quantity: *quantity,
        };
        (r.validate(ModbusMode::Tcp).is_ok() && (1..=60_000).contains(timeout_ms))
            .then_some((r, *timeout_ms))
    }
    pub fn supports(&self, protocol: &str) -> bool {
        match self {
            Self::MqttPublish { .. } | Self::RawText { .. } | Self::RawHex { .. } => {
                !matches!(protocol, "ble-gatt" | "modbus-read")
            }
            Self::BleRead { .. } => protocol == "ble-gatt",
            Self::RpcVersion { .. } | Self::RpcRegister { .. } | Self::RpcLink { .. } => {
                protocol == "gh-rpc"
            }
            Self::Gh3220Link
            | Self::Gh3220Register { .. }
            | Self::Gh3220Version { .. }
            | Self::Gh3220Opened => protocol == "gh-uprotocol",
            Self::ModbusRead { .. } => protocol == "modbus-read",
        }
    }
    pub fn valid(&self) -> bool {
        match self {
            Self::RawText { payload } | Self::RawHex { payload } => {
                payload.len() <= 8192
                    && self.raw().is_some_and(|v| !v.is_empty() && v.len() <= 4096)
            }
            Self::MqttPublish { .. } => self.mqtt().is_some(),
            Self::BleRead { .. } => self
                .gatt()
                .is_some_and(|(s, c)| crate::ble_gatt::characteristic_info(s, c).is_some()),
            Self::RpcVersion { kind } => validate_rpc(GhRpcCommand::Version { kind: *kind }),
            Self::RpcLink { kind } => validate_rpc(GhRpcCommand::LinkStatus { kind: *kind }),
            Self::RpcRegister { count, address } => validate_rpc(GhRpcCommand::RegRead {
                addr: *address,
                count: *count,
            }),
            Self::Gh3220Register { count, address } => validate_gh3220(Gh3220Command::RegRead {
                addr: *address,
                count: *count,
            }),
            Self::Gh3220Link => validate_gh3220(Gh3220Command::LinkCheck),
            Self::Gh3220Version { kind } => janus_protocols::profile::builtin("gh-uprotocol")
                .is_ok_and(|p| {
                    janus_protocols::capabilities::preview(&p, "gh3220.version", Some(*kind), 1)
                        .is_ok()
                }),
            Self::Gh3220Opened => true,
            Self::ModbusRead { .. } => self.modbus().is_some(),
        }
    }
    pub fn same(&self, other: &Self) -> bool {
        if let (Some(a), Some(b)) = (self.mqtt(), other.mqtt()) {
            return a == b;
        }
        match (self.raw(), other.raw()) {
            (Some(a), Some(b)) => a == b,
            _ => match (self.gatt(), other.gatt()) {
                (Some(a), Some(b)) => a == b,
                _ => self == other,
            },
        }
    }
}
fn validate_rpc(cmd: GhRpcCommand) -> bool {
    janus_protocols::profile::builtin("gh-rpc")
        .is_ok_and(|p| janus_protocols::capabilities::preview_gh_rpc(&p, &cmd, 1).is_ok())
}
fn validate_gh3220(cmd: Gh3220Command) -> bool {
    janus_protocols::profile::builtin("gh-uprotocol")
        .is_ok_and(|p| janus_protocols::capabilities::preview_gh3220(&p, &cmd).is_ok())
}
impl Definition {
    pub fn valid(&self) -> bool {
        self.id > 0
            && self.slot > 0
            && (100..=3_600_000).contains(&self.interval_ms)
            && self.action.valid()
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Source {
    pub session: SessionKey,
    pub binding: StreamBinding,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wait {
    Transport,
    Typed,
    Gh3220Idle,
    Modbus,
    Mqtt,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Waiting,
    Pending,
    Stopped,
    Failed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct JobKey {
    pub owner: u64,
    pub definition: u32,
}
impl JobKey {
    fn legacy(definition: u32) -> Self {
        Self {
            owner: 0,
            definition,
        }
    }
}
struct Job {
    key: JobKey,
    retired: bool,
    def: Definition,
    source: Source,
    due: Instant,
    state: State,
    pending: Option<(RequestId, Wait, Instant)>,
    error: Option<String>,
    link_due: Option<Instant>,
}
/// The scheduler owns timers and request correlation. An abandoned request is
/// kept until terminal acknowledgement; stopping never frees its send fence early.
#[derive(Default)]
pub struct Scheduler {
    jobs: Vec<Job>,
}
impl Scheduler {
    pub fn state(&self, id: u32) -> Option<State> {
        self.state_for(JobKey::legacy(id))
    }
    pub fn state_for(&self, key: JobKey) -> Option<State> {
        self.jobs
            .iter()
            .rev()
            .find(|j| j.key == key && !j.retired)
            .map(|j| j.state)
    }
    pub fn failure(&self, id: u32) -> Option<&str> {
        self.failure_for(JobKey::legacy(id))
    }
    pub fn failure_for(&self, key: JobKey) -> Option<&str> {
        self.jobs
            .iter()
            .rev()
            .find(|j| j.key == key && !j.retired)
            .and_then(|j| j.error.as_deref())
    }
    pub fn start(&mut self, def: Definition, source: Source, now: Instant) -> bool {
        self.start_for(JobKey::legacy(def.id), def, source, now)
    }
    pub fn start_for(
        &mut self,
        key: JobKey,
        def: Definition,
        source: Source,
        now: Instant,
    ) -> bool {
        if key.definition != def.id
            || !def.valid()
            || source.session.session_id != source.binding.device_id
            || (source.binding.transport == TransportType::Mqtt)
                != matches!(def.action, Action::MqttPublish { .. })
            || !def.action.supports(source.binding.protocol.id)
            || self.jobs.iter().any(|j| {
                (j.state == State::Waiting || j.state == State::Pending || j.pending.is_some())
                    && (j.key == key
                        || (j.source.session == source.session && j.def.action.same(&def.action)))
            })
        {
            return false;
        }
        self.jobs.retain(|j| j.key != key || j.pending.is_some());
        let capacity = MAX_DEFINITIONS * 64 * 2;
        if self.jobs.len() >= capacity {
            self.jobs.retain(|j| {
                j.pending.is_some() || matches!(j.state, State::Waiting | State::Pending)
            });
        }
        if self.jobs.len() >= capacity {
            return false;
        }
        self.jobs.push(Job {
            key,
            retired: false,
            def,
            source,
            due: now,
            state: State::Waiting,
            pending: None,
            error: None,
            link_due: None,
        });
        true
    }
    pub fn stop(&mut self, id: u32) {
        self.stop_for(JobKey::legacy(id));
    }
    pub fn stop_for(&mut self, key: JobKey) {
        for j in &mut self.jobs {
            if j.key == key {
                j.state = State::Stopped;
                j.link_due = None;
            }
        }
    }
    pub fn stop_owner(&mut self, owner: u64) {
        for j in self.jobs.iter_mut().filter(|j| j.key.owner == owner) {
            j.state = State::Stopped;
            j.link_due = None;
        }
    }
    pub fn retire_owner(&mut self, owner: u64) {
        self.stop_owner(owner);
        for j in self.jobs.iter_mut().filter(|j| j.key.owner == owner) {
            j.retired = true;
        }
        self.jobs.retain(|j| !j.retired || j.pending.is_some());
    }
    pub fn stop_all(&mut self) {
        for j in &mut self.jobs {
            j.state = State::Stopped;
            j.link_due = None;
        }
    }
    pub fn active_keys(&self) -> impl Iterator<Item = JobKey> + '_ {
        self.jobs
            .iter()
            .filter(|j| matches!(j.state, State::Waiting | State::Pending))
            .map(|j| j.key)
    }
    pub fn deadline(&self) -> Option<Instant> {
        let busy: std::collections::HashSet<_> = self
            .jobs
            .iter()
            .filter(|j| j.pending.is_some() || j.link_due.is_some())
            .map(|j| j.source.session)
            .collect();
        self.jobs
            .iter()
            .filter_map(|j| {
                if let Some(at) = j.link_due {
                    Some(at)
                } else if let Some((_, _, at)) = j.pending {
                    (j.state == State::Pending).then_some(at)
                } else if j.state == State::Waiting && !busy.contains(&j.source.session) {
                    Some(j.due)
                } else {
                    None
                }
            })
            .min()
    }
    fn finish(j: &mut Job, success: bool, now: Instant) {
        j.pending = None;
        j.link_due = None;
        if j.state == State::Pending {
            if !success {
                j.error.get_or_insert_with(|| "Request failed".into());
            }
            j.state = if success {
                State::Waiting
            } else {
                State::Failed
            };
            j.due = now + Duration::from_millis(j.def.interval_ms);
        }
    }
    pub fn observe(&mut self, key: SessionKey, event: &TransportEvent, now: Instant) -> bool {
        let mut changed = false;
        for j in &mut self.jobs {
            if j.source.session != key {
                continue;
            }
            match event {
                TransportEvent::Closing => {
                    j.state = State::Stopped;
                    j.link_due = None;
                    changed = true;
                }
                TransportEvent::Closed { .. } => {
                    j.state = State::Stopped;
                    j.pending = None;
                    j.link_due = None;
                    changed = true;
                }
                TransportEvent::Data {
                    packet,
                    request_id: Some(id),
                } if packet.direction == Direction::Tx
                    && j.pending
                        .is_some_and(|p| p.0 == *id && p.1 == Wait::Transport) =>
                {
                    // TX transport admission, not a protocol response. GATT reads
                    // complete via explicit command completion, never arbitrary RX.
                    if j.def.action.raw().is_some() {
                        Self::finish(j, true, now);
                        changed = true;
                    }
                }
                TransportEvent::CommandCompleted { request_id, result }
                    if j.pending
                        .is_some_and(|p| p.0 == *request_id && p.1 == Wait::Transport) =>
                {
                    if let Err(error) = result {
                        j.error = Some(error.to_string());
                    }
                    Self::finish(j, result.is_ok(), now);
                    changed = true;
                }
                TransportEvent::SendFailed { request_id, error }
                    if j.pending.is_some_and(|p| p.0 == *request_id) =>
                {
                    j.error = Some(error.to_string());
                    if j.pending.is_some_and(|p| p.1 == Wait::Transport) {
                        Self::finish(j, false, now);
                    } else if j.state == State::Pending {
                        // A typed write failure may be partial; no matched response
                        // is available. Preserve the fence until proven terminal.
                        j.state = State::Failed;
                    }
                    changed = true;
                }
                _ => {}
            }
        }
        self.jobs.retain(|j| !j.retired || j.pending.is_some());
        changed
    }
    pub fn tick(
        &mut self,
        s: &mut AppService,
        now: Instant,
        active: impl Fn(&Definition, Source) -> bool,
    ) -> bool {
        self.tick_owned(s, now, |_, d, src| active(d, src))
    }
    pub fn tick_owned(
        &mut self,
        s: &mut AppService,
        now: Instant,
        active: impl Fn(JobKey, &Definition, Source) -> bool,
    ) -> bool {
        let mut changed = false;
        for j in &mut self.jobs {
            if s.session_key(j.source.binding.device_id) != Some(j.source.session) {
                changed |= j.state != State::Stopped || j.pending.is_some();
                j.state = State::Stopped;
                j.pending = None;
                j.link_due = None;
                continue;
            }
            let open = if j.source.binding.transport == TransportType::Mqtt {
                s.acquisition_mqtt_is_open(j.source.session, j.source.binding)
            } else {
                s.live_session(j.source.session)
                    .is_some_and(|x| x.state == TransportState::Open)
            };
            if (!open
                || !s.binding_is_current(j.source.binding)
                || !active(j.key, &j.def, j.source))
                && matches!(j.state, State::Waiting | State::Pending)
            {
                j.state = State::Stopped;
                j.link_due = None;
                changed = true;
            }
            if let Some((id, wait, deadline)) = j.pending {
                let completed = match wait {
                    Wait::Transport => None,
                    Wait::Mqtt => s
                        .mqtt_acquisition_status(j.source.session, id)
                        .map(|r| r.is_ok()),
                    Wait::Typed | Wait::Gh3220Idle => s
                        .typed_status(j.source.binding)
                        .filter(|x| x.request_id == id)
                        .and_then(|x| match x.phase {
                            TypedPhase::Matched => Some(true),
                            TypedPhase::Rejected => Some(false),
                            _ => None,
                        }),
                    Wait::Modbus => s
                        .modbus_status(j.source.session)
                        .filter(|x| x.request_id == Some(id))
                        .and_then(|x| match x.phase {
                            ModbusPhase::Matched if !x.reconnect_required => Some(true),
                            ModbusPhase::Exception if !x.reconnect_required => Some(false),
                            _ => None,
                        }),
                };
                if let Some(ok) = completed {
                    if wait == Wait::Gh3220Idle && ok && j.state == State::Pending {
                        j.pending = None;
                        if s.gh3220_idle_confirmed(j.source.binding) {
                            j.link_due = Some(now + Duration::from_millis(100));
                        } else {
                            j.error =
                                Some("GH3220 link check requires confirmed idle functions".into());
                            Self::finish(j, false, now);
                        }
                    } else {
                        Self::finish(j, ok, now);
                    }
                    changed = true;
                } else if (now >= deadline
                    || match wait {
                        Wait::Typed | Wait::Gh3220Idle => {
                            s.typed_status(j.source.binding).is_some_and(|x| {
                                x.request_id == id
                                    && matches!(
                                        x.phase,
                                        TypedPhase::TimedOut
                                            | TypedPhase::Cancelled
                                            | TypedPhase::Failed
                                    )
                            })
                        }
                        Wait::Modbus => s.modbus_status(j.source.session).is_some_and(|x| {
                            x.request_id == Some(id)
                                && (x.reconnect_required
                                    || matches!(
                                        x.phase,
                                        ModbusPhase::TimedOut
                                            | ModbusPhase::Cancelled
                                            | ModbusPhase::Failed
                                            | ModbusPhase::ReconnectRequired
                                    ))
                        }),
                        _ => false,
                    })
                    && j.state == State::Pending
                {
                    // An uncertain terminal event is not permission to submit
                    // another operation on this session. Keep fence until close.
                    j.state = State::Failed;
                    j.error = Some(
                        "Unconfirmed request completion; reconnect if it remains pending".into(),
                    );
                    j.pending = Some((id, wait, now + Duration::from_secs(60)));
                    changed = true;
                } else if now >= deadline {
                    j.pending = Some((id, wait, now + Duration::from_secs(60)));
                }
            }
        }
        for j in &mut self.jobs {
            if j.state == State::Pending && j.link_due.is_some_and(|t| now >= t) {
                j.link_due = None;
                let result = s
                    .prepare_gh3220(j.source.binding, &Gh3220Command::LinkCheck)
                    .and_then(|ticket| s.submit_typed_acquisition(ticket));
                match result {
                    Ok(id) => j.pending = Some((id, Wait::Typed, now + Duration::from_secs(60))),
                    Err(error) => {
                        j.error = Some(error.to_string());
                        Self::finish(j, false, now);
                    }
                }
                changed = true;
            }
        }
        // Oldest deadline first; no catch-up bursts.
        let mut busy: std::collections::HashSet<_> = self
            .jobs
            .iter()
            .filter(|j| j.pending.is_some() || j.link_due.is_some())
            .map(|j| j.source.session)
            .collect();
        let mut order: Vec<_> = (0..self.jobs.len())
            .filter(|&i| self.jobs[i].state == State::Waiting)
            .collect();
        order.sort_by_key(|&i| self.jobs[i].due);
        for i in order {
            let j = &self.jobs[i];
            if j.state != State::Waiting || now < j.due || busy.contains(&j.source.session) {
                continue;
            }
            if matches!(j.def.action, Action::ModbusRead { .. })
                && let Some(ready) = s.acquisition_modbus_ready_at(j.source.session, now)
                && ready > now
            {
                self.jobs[i].due = ready;
                changed = true;
                continue;
            }
            let result = dispatch(s, j.source, &j.def.action);
            let j = &mut self.jobs[i];
            match result {
                Ok((id, wait, timeout)) => {
                    j.state = State::Pending;
                    j.pending = Some((id, wait, now + timeout));
                    busy.insert(j.source.session);
                }
                Err(error) => {
                    j.state = State::Failed;
                    j.error = Some(error.to_string());
                }
            }
            changed = true;
        }
        self.jobs.retain(|j| !j.retired || j.pending.is_some());
        changed
    }
}
fn invalid() -> Error {
    Error::InvalidConfiguration("Invalid or unsupported acquisition action".into())
}
fn dispatch(
    s: &mut AppService,
    src: Source,
    action: &Action,
) -> Result<(RequestId, Wait, Duration), Error> {
    if !action.supports(src.binding.protocol.id) {
        return Err(invalid());
    }
    let (id, wait, ms) = match action {
        Action::MqttPublish { .. } => {
            if src.binding.transport != TransportType::Mqtt {
                return Err(invalid());
            }
            let (topic, qos, payload) = action.mqtt().ok_or_else(invalid)?;
            (
                s.acquisition_mqtt_publish(src.session, src.binding, topic, payload, qos)?,
                Wait::Mqtt,
                60_000,
            )
        }
        Action::RawText { .. } | Action::RawHex { .. } => {
            if src.binding.transport == TransportType::Mqtt {
                return Err(invalid());
            }
            if s.stream_binding(src.binding.device_id).ok() != Some(src.binding) {
                return Err(invalid());
            }
            let route = s
                .live_session(src.session)
                .ok_or_else(invalid)?
                .capabilities
                .tx;
            if matches!(route, Route::RttUp(_)) {
                return Err(invalid());
            }
            let req = SendRequest {
                route,
                payload: action.raw().ok_or_else(invalid)?.into(),
                retain: false,
            };
            (s.send_request(src.session, req)?, Wait::Transport, 10000)
        }
        Action::BleRead { .. } => {
            #[cfg(feature = "ble-native")]
            {
                if s.standard_gatt_binding(src.binding.device_id) != Some(src.binding) {
                    return Err(invalid());
                }
                let (service, characteristic) = action.gatt().ok_or_else(invalid)?;
                let path = crate::ble::Path {
                    service,
                    characteristic,
                };
                if !s.standard_gatt_readable_paths(src.session).contains(&path) {
                    return Err(invalid());
                }
                (
                    s.read_standard_gatt(src.session, path)?,
                    Wait::Transport,
                    10000,
                )
            }
            #[cfg(not(feature = "ble-native"))]
            return Err(invalid());
        }
        Action::RpcVersion { kind } => {
            let ticket = s.prepare_gh_rpc(src.binding, &GhRpcCommand::Version { kind: *kind })?;
            (s.submit_typed_acquisition(ticket)?, Wait::Typed, 60000)
        }
        Action::RpcRegister { address, count } => {
            let ticket = s.prepare_gh_rpc(
                src.binding,
                &GhRpcCommand::RegRead {
                    addr: *address,
                    count: *count,
                },
            )?;
            (s.submit_typed_acquisition(ticket)?, Wait::Typed, 60000)
        }
        Action::RpcLink { kind } => {
            let ticket =
                s.prepare_gh_rpc(src.binding, &GhRpcCommand::LinkStatus { kind: *kind })?;
            (s.submit_typed_acquisition(ticket)?, Wait::Typed, 60000)
        }
        Action::Gh3220Version { .. } | Action::Gh3220Opened => {
            let (name, kind) = match action {
                Action::Gh3220Version { kind } => ("gh3220.version", Some(*kind)),
                _ => ("gh3220.opened_func", None),
            };
            let ticket = s.prepare_typed(src.binding, name, kind)?;
            (s.submit_typed_acquisition(ticket)?, Wait::Typed, 60000)
        }
        Action::Gh3220Link => {
            let ticket = s.prepare_typed(src.binding, "gh3220.opened_func", None)?;
            (s.submit_typed_acquisition(ticket)?, Wait::Gh3220Idle, 60000)
        }
        Action::Gh3220Register { .. } => {
            let cmd = match action {
                Action::Gh3220Register { address, count } => Gh3220Command::RegRead {
                    addr: *address,
                    count: *count,
                },
                _ => Gh3220Command::LinkCheck,
            };
            let ticket = s.prepare_gh3220(src.binding, &cmd)?;
            (s.submit_typed_acquisition(ticket)?, Wait::Typed, 60000)
        }
        Action::ModbusRead { .. } => {
            if src.binding.protocol.id != "modbus-read" {
                return Err(invalid());
            }
            let (r, timeout) = action.modbus().ok_or_else(invalid)?;
            (
                s.modbus_read(src.session, r, timeout)?,
                Wait::Modbus,
                timeout + 2000,
            )
        }
    };
    Ok((id, wait, Duration::from_millis(ms)))
}

#[test]
fn validates_payloads_and_typed_ranges() {
    assert!(
        Action::RawHex {
            payload: "00 AF".into()
        }
        .valid()
    );
    assert!(
        !Action::RawHex {
            payload: "0".into()
        }
        .valid()
    );
    assert!(!Action::RawText { payload: "".into() }.valid());
    assert!(
        !Action::ModbusRead {
            unit: 1,
            function: 6,
            address: 0,
            quantity: 1,
            timeout_ms: 1000
        }
        .valid()
    );
    assert!(
        !Action::RpcRegister {
            address: 0,
            count: 0
        }
        .valid()
    );
}

#[cfg(test)]
mod loopback {
    use super::*;
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        thread,
    };
    fn connect(
        protocol: Option<&str>,
    ) -> (
        AppService,
        Source,
        TcpStream,
        std::sync::mpsc::Receiver<AppEvent>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut s = AppService::new();
        let events = s.subscribe(EventFilter::all());
        let id = s.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let key = s.session_key(id).unwrap();
        let mut b = s.stream_binding(id).unwrap();
        if let Some(protocol) = protocol {
            b = s.bind_protocol(b, protocol, 1, None).unwrap();
        }
        let end = Instant::now() + Duration::from_secs(3);
        while !s
            .live_session(key)
            .is_some_and(|l| l.state == TransportState::Open)
        {
            s.pump();
            assert!(Instant::now() < end);
            thread::sleep(Duration::from_millis(2));
        }
        (
            s,
            Source {
                session: key,
                binding: b,
            },
            peer,
            events,
        )
    }
    fn def(id: u32, action: Action) -> Definition {
        Definition {
            id,
            slot: id,
            interval_ms: 100,
            action,
        }
    }
    fn step(
        s: &mut AppService,
        q: &mut Scheduler,
        events: &std::sync::mpsc::Receiver<AppEvent>,
        t: Instant,
    ) {
        s.pump();
        for event in events.try_iter() {
            if let AppEvent::Transport { session, event, .. } = event {
                q.observe(session, &event, t);
            }
        }
        q.tick(s, t, |_, _| true);
    }
    fn wait(
        s: &mut AppService,
        q: &mut Scheduler,
        events: &std::sync::mpsc::Receiver<AppEvent>,
        until: impl Fn(&Scheduler) -> bool,
    ) {
        let end = Instant::now() + Duration::from_secs(3);
        while !until(q) {
            step(s, q, events, Instant::now());
            assert!(Instant::now() < end);
            thread::sleep(Duration::from_millis(2));
        }
    }
    #[test]
    fn more_than_sixty_four_distinct_rules_across_boards_can_be_admitted() {
        let (_s, src, _peer, _events) = connect(None);
        let mut q = Scheduler::default();
        let now = Instant::now();
        for owner in 1..=3 {
            for id in 1..=32 {
                assert!(q.start_for(
                    JobKey {
                        owner,
                        definition: id
                    },
                    def(
                        id,
                        Action::RawText {
                            payload: format!("{owner}:{id}"),
                        }
                    ),
                    src,
                    now
                ));
            }
        }
        assert_eq!(q.active_keys().count(), 96);
        q.retire_owner(2);
        assert_eq!(q.active_keys().count(), 64);
        assert_eq!(
            q.state_for(JobKey {
                owner: 2,
                definition: 1
            }),
            None
        );
        assert_eq!(
            q.state_for(JobKey {
                owner: 3,
                definition: 1
            }),
            Some(State::Waiting)
        );
    }

    #[test]
    fn board_scoped_jobs_share_one_session_and_preserve_retired_fence() {
        let (mut s, src, mut peer, events) = connect(None);
        let mut q = Scheduler::default();
        let now = Instant::now();
        let a = JobKey {
            owner: 1,
            definition: 1,
        };
        let b = JobKey {
            owner: 2,
            definition: 1,
        };
        let d = |payload: &str| {
            def(
                1,
                Action::RawText {
                    payload: payload.into(),
                },
            )
        };
        assert!(q.start_for(a, d("A"), src, now));
        assert!(q.start_for(b, d("B"), src, now));
        assert!(!q.start_for(
            JobKey {
                owner: 3,
                definition: 1
            },
            d("A"),
            src,
            now
        ));
        q.tick_owned(&mut s, now, |_, _, _| true);
        assert_eq!(q.state_for(a), Some(State::Pending));
        assert_eq!(q.state_for(b), Some(State::Waiting));
        let mut byte = [0];
        peer.read_exact(&mut byte).unwrap();
        assert_eq!(&byte, b"A");
        q.retire_owner(a.owner);
        assert_eq!(q.state_for(a), None);
        assert!(q.jobs.iter().any(|j| j.key == a && j.pending.is_some()));
        // Even a different owner must wait for the exact acknowledgement.
        q.tick_owned(&mut s, now, |_, _, _| true);
        assert_eq!(q.state_for(b), Some(State::Waiting));
        wait(&mut s, &mut q, &events, |q| {
            q.state_for(b) == Some(State::Pending)
        });
        peer.read_exact(&mut byte).unwrap();
        assert_eq!(&byte, b"B");
        q.stop_owner(b.owner);
        wait(&mut s, &mut q, &events, |q| {
            q.jobs.iter().all(|j| j.pending.is_none())
        });
        assert_eq!(q.state_for(b), Some(State::Stopped));
        assert!(!q.jobs.iter().any(|j| j.key == a));
    }

    #[test]
    fn raw_loopback_duplicate_no_overlap_stop_and_rebind() {
        let (mut s, src, mut peer, events) = connect(None);
        let mut q = Scheduler::default();
        let now = Instant::now();
        let a = def(
            1,
            Action::RawText {
                payload: "A".into(),
            },
        );
        assert!(q.start(a.clone(), src, now));
        assert!(!q.start(
            def(
                2,
                Action::RawHex {
                    payload: "41".into()
                }
            ),
            src,
            now
        ));
        assert!(q.start(
            def(
                3,
                Action::RawText {
                    payload: "B".into()
                }
            ),
            src,
            now
        ));
        q.tick(&mut s, now, |_, _| true);
        assert_eq!(q.state(1), Some(State::Pending));
        assert_eq!(q.state(3), Some(State::Waiting));
        let mut wire = [0];
        peer.read_exact(&mut wire).unwrap();
        assert_eq!(wire, b"A"[..]);
        q.stop(1);
        assert!(!q.start(a, src, now));
        wait(&mut s, &mut q, &events, |q| {
            q.state(3) == Some(State::Pending)
        });
        peer.read_exact(&mut wire).unwrap();
        assert_eq!(wire, b"B"[..]);
        q.stop_all();
        wait(&mut s, &mut q, &events, |q| {
            q.jobs.iter().all(|j| j.pending.is_none())
        });
        let a = def(
            4,
            Action::RawText {
                payload: "C".into(),
            },
        );
        assert!(q.start(a, src, Instant::now()));
        s.bind_protocol(src.binding, "justfloat", 1, None).unwrap();
        q.tick(&mut s, Instant::now(), |_, _| true);
        assert_eq!(q.state(4), Some(State::Stopped));
        peer.set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        assert!(peer.read_exact(&mut wire).is_err());
    }
    #[test]
    fn gh3220_native_version_correlation_not_raw() {
        let (mut s, src, mut peer, events) = connect(Some("gh-uprotocol"));
        let mut q = Scheduler::default();
        let now = Instant::now();
        assert!(q.start(def(1, Action::Gh3220Version { kind: 1 }), src, now));
        q.tick(&mut s, now, |_, _| true);
        let mut wire = [0; 6];
        peer.read_exact(&mut wire).unwrap();
        assert_eq!(
            wire.to_vec(),
            janus_protocols::gh3220::encode_command(0x19, &[1]).unwrap()
        );
        peer.write_all(&janus_protocols::gh3220::encode_command(0x19, &[10, 1, 42]).unwrap())
            .unwrap();
        thread::sleep(Duration::from_millis(30));
        step(&mut s, &mut q, &events, Instant::now());
        assert_eq!(q.state(1), Some(State::Pending));
        peer.write_all(&janus_protocols::gh3220::encode_command(0x19, &[1, 1, 42]).unwrap())
            .unwrap();
        wait(&mut s, &mut q, &events, |q| {
            q.state(1) == Some(State::Waiting)
        });
        q.stop_all();
    }
    #[test]
    fn cancelled_typed_request_keeps_cross_board_fence_until_real_close() {
        let (mut s, src, mut peer, events) = connect(Some("gh-rpc"));
        let mut q = Scheduler::default();
        let now = Instant::now();
        let a = JobKey {
            owner: 11,
            definition: 1,
        };
        let b = JobKey {
            owner: 22,
            definition: 1,
        };
        assert!(q.start_for(a, def(1, Action::RpcLink { kind: 0 }), src, now));
        assert!(q.start_for(b, def(1, Action::RpcVersion { kind: 32 }), src, now));
        q.tick_owned(&mut s, now, |_, _, _| true);
        let mut header = [0; 3];
        peer.read_exact(&mut header).unwrap();
        peer.read_exact(&mut vec![0; header[2] as usize + 1])
            .unwrap();
        step(&mut s, &mut q, &events, Instant::now());
        s.cancel_typed(src.binding).unwrap();
        q.tick_owned(&mut s, Instant::now(), |_, _, _| true);
        assert_eq!(q.state_for(a), Some(State::Failed));
        assert_eq!(q.state_for(b), Some(State::Waiting));
        q.retire_owner(a.owner);
        q.tick_owned(
            &mut s,
            Instant::now() + Duration::from_secs(61),
            |_, _, _| true,
        );
        assert!(q.jobs.iter().any(|j| j.key == a && j.pending.is_some()));
        assert_eq!(q.state_for(b), Some(State::Waiting));
        assert_eq!(q.deadline(), None);
        peer.set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        assert!(peer.read_exact(&mut [0]).is_err());
        s.disconnect(src.session.session_id).unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        while q.jobs.iter().any(|j| j.key == a) {
            step(&mut s, &mut q, &events, Instant::now());
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(q.state_for(b), Some(State::Stopped));
    }

    #[test]
    fn rpc_native_loopback_matches_only_valid_reply() {
        let (mut s, src, mut peer, events) = connect(Some("gh-rpc"));
        let mut q = Scheduler::default();
        let now = Instant::now();
        q.start(def(1, Action::RpcLink { kind: 0 }), src, now);
        q.tick(&mut s, now, |_, _| true);
        assert_eq!(q.state(1), Some(State::Pending));
        let mut header = [0; 3];
        peer.read_exact(&mut header).unwrap();
        let mut body = vec![0; header[2] as usize + 1];
        peer.read_exact(&mut body).unwrap();
        let request = janus_protocols::rpc::RpcFrame::command(
            b"get_chip_link_status",
            None,
            None,
            &[0x59, 0],
        )
        .unwrap()
        .encode()
        .unwrap();
        assert_eq!([header.as_slice(), body.as_slice()].concat(), request);
        let reply = |value| {
            janus_protocols::rpc::RpcFrame::command(
                b"get_chip_link_status",
                None,
                None,
                &[0x5e, 1, value],
            )
            .unwrap()
            .encode()
            .unwrap()
        };
        peer.write_all(&reply(2)).unwrap();
        thread::sleep(Duration::from_millis(30));
        step(&mut s, &mut q, &events, Instant::now());
        assert_eq!(q.state(1), Some(State::Pending));
        peer.write_all(&reply(0)).unwrap();
        wait(&mut s, &mut q, &events, |q| {
            q.state(1) == Some(State::Waiting)
        });
        q.stop_all();
    }
    #[test]
    fn modbus_native_loopback_matches_and_does_not_repeat_when_stopped() {
        let (mut s, mut src, mut peer, events) = connect(None);
        s.modbus_use_raw(src.session).unwrap();
        src.binding = s.modbus_read_binding(src.session.session_id).unwrap();
        let now = Instant::now();
        let mut q = Scheduler::default();
        let d = def(
            1,
            Action::ModbusRead {
                unit: 1,
                function: 3,
                address: 5,
                quantity: 1,
                timeout_ms: 1000,
            },
        );
        assert!(q.start(d, src, now));
        q.tick(&mut s, now, |_, _| true);
        let mut wire = [0; 12];
        peer.read_exact(&mut wire).unwrap();
        assert_eq!(&wire[2..], &[0, 0, 0, 6, 1, 3, 0, 5, 0, 1]);
        let mut reply = vec![wire[0], wire[1], 0, 0, 0, 5, 1, 3, 2, 0x12, 0x34];
        peer.write_all(&reply).unwrap();
        wait(&mut s, &mut q, &events, |q| {
            q.state(1) == Some(State::Waiting)
        });
        assert_eq!(
            s.modbus_status(src.session).unwrap().reply,
            Some(ModbusReply::Registers(vec![0x1234]))
        );
        q.stop(1);
        reply.clear();
        thread::sleep(Duration::from_millis(120));
        step(&mut s, &mut q, &events, Instant::now());
        peer.set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        assert!(peer.read_exact(&mut [0]).is_err());
    }
    #[test]
    fn uncertain_completion_holds_fence_and_terminal_failure_never_restarts() {
        let (mut s, src, mut peer, _events) = connect(None);
        let mut q = Scheduler::default();
        let d = def(
            1,
            Action::RawText {
                payload: "A".into(),
            },
        );
        let t = Instant::now();
        assert!(q.start(d.clone(), src, t));
        q.tick(&mut s, t, |_, _| true);
        let id = q.jobs[0].pending.unwrap().0;
        peer.read_exact(&mut [0; 1]).unwrap();
        q.tick(&mut s, t + Duration::from_secs(11), |_, _| true);
        assert_eq!(q.state(1), Some(State::Failed));
        assert_eq!(q.deadline(), None);
        assert!(!q.start(d.clone(), src, t + Duration::from_secs(12)));
        let wrong = TransportEvent::CommandCompleted {
            request_id: id + 1,
            result: Ok(()),
        };
        assert!(!q.observe(src.session, &wrong, t + Duration::from_secs(12)));
        assert!(q.jobs[0].pending.is_some());
        let final_event = TransportEvent::CommandCompleted {
            request_id: id,
            result: Ok(()),
        };
        assert!(q.observe(src.session, &final_event, t + Duration::from_secs(12)));
        assert!(q.jobs[0].pending.is_none());
        assert_eq!(q.state(1), Some(State::Failed));
        assert_eq!(q.deadline(), None);
        q.tick(&mut s, t + Duration::from_secs(13), |_, _| true);
        peer.set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        assert!(peer.read_exact(&mut [0]).is_err());
        assert!(q.start(d, src, t + Duration::from_secs(14)));
        q.tick(&mut s, t + Duration::from_secs(14), |_, _| false);
        assert_eq!(q.state(1), Some(State::Stopped));
        assert!(peer.read_exact(&mut [0]).is_err());
    }
    #[test]
    fn stopped_with_queued_request_cannot_be_reactivated_by_completion() {
        let (mut s, src, mut peer, _events) = connect(None);
        let mut q = Scheduler::default();
        let t = Instant::now();
        assert!(q.start(
            def(
                1,
                Action::RawText {
                    payload: "A".into()
                }
            ),
            src,
            t
        ));
        q.tick(&mut s, t, |_, _| true);
        peer.read_exact(&mut [0; 1]).unwrap();
        let id = q.jobs[0].pending.unwrap().0;
        q.stop(1);
        q.observe(
            src.session,
            &TransportEvent::CommandCompleted {
                request_id: id,
                result: Ok(()),
            },
            t,
        );
        assert_eq!(q.state(1), Some(State::Stopped));
        assert_eq!(q.deadline(), None);
        q.tick(&mut s, t + Duration::from_secs(1), |_, _| true);
        peer.set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        assert!(peer.read_exact(&mut [0]).is_err());
    }
    #[test]
    fn mqtt_topic_encoding_validation_and_deduplication() {
        let p = |topic: &str, qos, hex, payload: &str| Action::MqttPublish {
            topic: topic.into(),
            qos,
            hex,
            payload: payload.into(),
        };
        assert!(p("bench/request", 1, false, "A").valid());
        assert!(p("bench/request", 1, false, "A").same(&p("bench/request", 1, true, "41")));
        for topic in ["", "bench/#", "bench/+", "a\0b"] {
            assert!(!p(topic, 1, false, "A").valid());
        }
        assert!(!p("bench/request", 3, false, "A").valid());
        assert!(!p("bench/request", 1, true, "G1").valid());
        assert!(!p("bench/request", 1, false, "A").same(&p("another/request", 1, true, "41")));
    }
    #[test]
    fn gh3220_link_check_rechecks_idle_each_cycle_and_never_changes_sampling() {
        let (mut s, src, mut peer, events) = connect(Some("gh-uprotocol"));
        let mut q = Scheduler::default();
        assert!(q.start(def(1, Action::Gh3220Link), src, Instant::now()));
        q.tick(&mut s, Instant::now(), |_, _| true);
        let mut wire = [0; 6];
        peer.read_exact(&mut wire).unwrap();
        assert_eq!(wire[2], 0x25);
        peer.write_all(&janus_protocols::gh3220::encode_command(0x25, &[0; 5]).unwrap())
            .unwrap();
        wait(&mut s, &mut q, &events, |q| q.jobs[0].link_due.is_some());
        wait(&mut s, &mut q, &events, |q| {
            q.jobs[0].pending.is_some_and(|p| p.1 == Wait::Typed)
        });
        peer.read_exact(&mut wire).unwrap();
        assert_eq!(
            wire.to_vec(),
            janus_protocols::gh3220::encode_command(0x1a, &[0xff]).unwrap()
        );
        peer.write_all(&janus_protocols::gh3220::encode_command(0x1a, &[0]).unwrap())
            .unwrap();
        wait(&mut s, &mut q, &events, |q| {
            q.state(1) == Some(State::Waiting)
        });
        wait(&mut s, &mut q, &events, |q| {
            q.jobs[0].pending.is_some_and(|p| p.1 == Wait::Gh3220Idle)
        });
        peer.read_exact(&mut wire).unwrap();
        assert_eq!(wire[2], 0x25);
        peer.write_all(&janus_protocols::gh3220::encode_command(0x25, &[0, 0, 0, 0, 1]).unwrap())
            .unwrap();
        wait(&mut s, &mut q, &events, |q| {
            q.state(1) == Some(State::Failed)
        });
        assert!(q.failure(1).unwrap().contains("idle"));
        peer.set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        assert!(peer.read_exact(&mut [0]).is_err());
    }
    #[test]
    fn udp_sends_only_configured_peer_never_last_sender() {
        use std::net::UdpSocket;
        let peer = UdpSocket::bind("127.0.0.1:0").unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        for dest in [Some(peer.local_addr().unwrap()), None] {
            let mut s = AppService::new();
            let ready = NetworkTarget::Udp(UdpConfig {
                bind: "127.0.0.1:0".parse().unwrap(),
                peer: dest,
                receive_from_peer_only: false,
            })
            .open()
            .unwrap();
            let local = ready.endpoint.parse::<std::net::SocketAddr>().unwrap();
            let key = s.attach_network(ready).unwrap();
            s.pump();
            let src = Source {
                session: key,
                binding: s.stream_binding(key.session_id).unwrap(),
            };
            if dest.is_none() {
                peer.send_to(b"do not infer peer", local).unwrap();
                thread::sleep(Duration::from_millis(10));
                s.pump();
            }
            let mut q = Scheduler::default();
            q.start(
                def(
                    1,
                    Action::RawHex {
                        payload: "FF 00".into(),
                    },
                ),
                src,
                Instant::now(),
            );
            q.tick(&mut s, Instant::now(), |_, _| true);
            let mut bytes = [0; 8];
            if dest.is_some() {
                let (n, from) = peer.recv_from(&mut bytes).unwrap();
                assert_eq!(from, local);
                assert_eq!(&bytes[..n], &[0xff, 0]);
            } else {
                assert_eq!(q.state(1), Some(State::Failed));
                assert!(peer.recv_from(&mut bytes).is_err());
            }
            q.stop_all();
        }
    }
    #[test]
    fn rtt_bridge_raw_acquisition_uses_existing_transport() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut s = AppService::new();
        let ready = NetworkTarget::RttBridge(listener.local_addr().unwrap())
            .open()
            .unwrap();
        let (peer, _) = listener.accept().unwrap();
        let mut peer = peer;
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let key = s.attach_network(ready).unwrap();
        s.pump();
        let src = Source {
            session: key,
            binding: s.stream_binding(key.session_id).unwrap(),
        };
        assert_eq!(src.binding.transport, TransportType::Rtt);
        let mut q = Scheduler::default();
        q.start(
            def(
                1,
                Action::RawText {
                    payload: "ping".into(),
                },
            ),
            src,
            Instant::now(),
        );
        q.tick(&mut s, Instant::now(), |_, _| true);
        let mut wire = [0; 4];
        peer.read_exact(&mut wire).unwrap();
        assert_eq!(&wire, b"ping");
        q.stop_all();
    }
    #[test]
    fn definition_json_never_contains_live_identity_and_validates_read_path() {
        let d = def(
            1,
            Action::BleRead {
                service: "0000180f00001000800000805f9b34fb".into(),
                characteristic: "00002a1900001000800000805f9b34fb".into(),
            },
        );
        assert!(d.valid());
        let bytes = serde_json::to_string(&d).unwrap();
        assert!(!bytes.contains("session") && !bytes.contains("pending"));
        assert_eq!(serde_json::from_str::<Definition>(&bytes).unwrap(), d);
        let unknown = Action::BleRead {
            service: "0000180f00001000800000805f9b34fb".into(),
            characteristic: "00002a3700001000800000805f9b34fb".into(),
        };
        assert!(!unknown.valid());
    }
}
