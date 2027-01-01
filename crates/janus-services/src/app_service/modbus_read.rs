//! Operator-confirmed Modbus transactions on existing exact byte-stream sessions.
//! The runtime is embedded in the ordinary transaction guard, not a new transport.
use super::*;
use crate::automation_plans::DeviceIdentity;
use crate::{Control, SessionKey, TransportState};
use janus_protocols::modbus::{Mode, Operation, ReadRequest, WriteRequest};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModbusTarget {
    pub key: SessionKey,
    pub mode: Mode,
    pub label: String,
    pub raw: bool,
    pub claimed: bool,
}

const WRITE_PREVIEW_TTL: Duration = Duration::from_secs(30);

/// A local operator's immutable preview, not a send authorization or grant.
#[derive(Clone, Debug)]
pub struct ModbusWritePreview {
    pub id: u64,
    pub origin: Option<RemoteModbusWriteOrigin>,
    pub key: SessionKey,
    pub mode: Mode,
    pub label: String,
    pub request: WriteRequest,
    pub timeout_ms: u64,
    pub expires_at: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AdmissionStamp {
    binding: StreamBinding,
    claimed: bool,
    last: Option<(Option<crate::RequestId>, ModbusPhase)>,
}
/// Set only by the trusted host entry point, never remote tool arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteModbusWriteOrigin {
    Lua,
    Mcp,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteModbusWriteStatus {
    Pending,
    Cancelled,
    Submitted(crate::RequestId),
    Failed,
}
struct RemoteWrite {
    preview: ModbusWritePreview,
    stamp: AdmissionStamp,
    permit: super::lua_connect::TypedPermit,
    active: Box<dyn Fn() -> bool + Send + Sync>,
    status: RemoteModbusWriteStatus,
}
impl RemoteWrite {
    fn valid(&self, now: Instant) -> bool {
        now < self.preview.expires_at && self.permit.active() && (self.active)()
    }
    fn owns(&self, permit: &super::lua_connect::TypedPermit) -> bool {
        std::sync::Arc::ptr_eq(&self.permit.token, &permit.token)
    }
}
const MAX_REMOTE_WRITES: usize = 32;
struct PreparedWrite {
    preview: ModbusWritePreview,
    stamp: AdmissionStamp,
}
/// At most one local preview; IDs are never reused for an AppService lifetime.
#[derive(Default)]
pub(super) struct ModbusWriteTickets {
    sequence: u64,
    pending: Option<PreparedWrite>,
    remote: std::collections::HashMap<SessionKey, RemoteWrite>,
}
fn stale_preview() -> Error {
    Error::Operation("Modbus write preview expired or changed; preview again".into())
}

/// Minimum host-observed RTU frame gap, using the framing actually passed to
/// successful initial attachment. OS reads do not expose individual character
/// times. A software-flow-control channel is not binary transparent.
pub(super) fn serial_gap(params: &ConnectParams) -> Option<Duration> {
    if params.baud_rate == 0
        || params.data_bits != 8
        || !matches!(params.stop_bits, 1 | 2)
        || params.flow_control == janus_core::SerialFlowControl::XonXoff
    {
        return None;
    }
    if params.baud_rate > 19_200 {
        return Some(Duration::from_micros(1_750));
    }
    let bits = 1
        + u64::from(params.data_bits)
        + u64::from(params.parity != janus_core::Parity::None)
        + u64::from(params.stop_bits);
    Some(Duration::from_micros(
        (bits * 3_500_000).div_ceil(u64::from(params.baud_rate)),
    ))
}
fn unavailable() -> Error {
    Error::InvalidConfiguration(
        "Modbus requires an open ordinary TCP client or 8-bit binary-transparent UART".into(),
    )
}
fn busy() -> Error {
    Error::Operation(
        "Modbus requires an idle connection; reconnect if it has already been used".into(),
    )
}

impl AppService {
    pub(super) fn modbus_target(&self, key: SessionKey, typed: bool) -> Option<ModbusTarget> {
        if self.mode != ServiceMode::Hardware
            || self.session_key(key.session_id) != Some(key)
            || if typed {
                !self.lua_typed_session(key)
            } else {
                self.lua_owns_session(key)
            }
        {
            return None;
        }
        let live = self.live_session(key)?;
        if live.state != TransportState::Open
            || live.capabilities.boundary != crate::Boundary::Stream
            || live.capabilities.tx != crate::Route::Default
            || live.capabilities.rx != crate::Route::Default
        {
            return None;
        }
        let Connection::Hardware { stream, .. } = self.connections.get(&key.session_id)? else {
            return None;
        };
        // Identity is admitted at actual outbound connect or serial attachment.
        // Incoming TCP peers, RFC2217, local echo, RTT, UDP and BLE do not have
        // an eligible matching identity; never infer from UI captions or ports.
        let (mode, label) = match (stream.source, self.automation_devices.get(&key.session_id)?) {
            ("tcp", DeviceIdentity::Tcp { endpoint }) => {
                let label = if typed && self.lua_modbus_write_session(key) {
                    // Fail closed if the write-purpose lease has no actual
                    // peer proof; never display the configured DNS hostname as
                    // if it were the connected address.
                    self.lua_modbus_write_peer(key)?.to_string()
                } else {
                    endpoint.clone()
                };
                (Mode::Tcp, label)
            }
            ("serial", DeviceIdentity::Uart { port }) if stream.modbus_serial_gap.is_some() => {
                (Mode::Rtu, port.clone())
            }
            _ => return None,
        };
        Some(ModbusTarget {
            key,
            mode,
            label,
            raw: *stream.protocol == binding::RAW,
            claimed: stream.history.transactions.modbus.claimed().is_some(),
        })
    }
    pub fn modbus_targets(&self) -> Vec<ModbusTarget> {
        let mut result: Vec<_> = self
            .connections
            .keys()
            .filter_map(|id| {
                self.session_key(*id)
                    .and_then(|key| self.modbus_target(key, false))
            })
            .collect();
        result.sort_unstable_by_key(|v| (v.key.session_id, v.key.epoch));
        result
    }
    pub(super) fn modbus_claimed(&self, key: SessionKey) -> bool {
        self.session_key(key.session_id) == Some(key)
            && matches!(self.connections.get(&key.session_id),Some(Connection::Hardware{stream,..}) if stream.history.transactions.modbus.blocks_external())
    }
    pub(super) fn settle_modbus_events(&mut self, key: SessionKey) {
        if self.session_key(key.session_id) == Some(key) {
            // Exact bounded waterline: do not skip a queued response when
            // claiming a session or expiring a request. Never dispatch a
            // different session or wait on IO from this local operation.
            for event in self.devices.drain_ready_snapshot(key.session_id) {
                self.handle_device_event(key.session_id, event);
            }
        }
    }
    /// Explicit UI switch only; no hidden profile mutation during a Read.
    pub fn modbus_use_raw(&mut self, key: SessionKey) -> Result<(), Error> {
        self.settle_modbus_events(key);
        let target = self.modbus_target(key, false).ok_or_else(unavailable)?;
        if target.raw {
            return Ok(());
        }
        if self.automation.active(key) || !self.devices.protocol_admission_idle(key, true) {
            return Err(busy());
        }
        self.unbind_protocol(self.stream_binding(key.session_id)?)?;
        Ok(())
    }
    /// Check only the exact current session and bounded L0 waterline; do not
    /// reserve a transaction ID, claim the stream or write a byte.
    fn modbus_admission(
        &mut self,
        key: SessionKey,
        operation: &Operation,
        timeout_ms: u64,
        typed: bool,
    ) -> Result<(ModbusTarget, AdmissionStamp), Error> {
        if !(1..=60_000).contains(&timeout_ms) {
            return Err(Error::InvalidConfiguration("Invalid Modbus timeout".into()));
        }
        self.settle_modbus_events(key);
        let target = self.modbus_target(key, typed).ok_or_else(unavailable)?;
        operation
            .validate(target.mode)
            .map_err(|e| Error::InvalidConfiguration(e.to_string()))?;
        if !target.raw {
            return Err(Error::InvalidConfiguration(
                "Switch to Raw before reading Modbus".into(),
            ));
        }
        if self.automation.active(key)
            || !self.devices.protocol_admission_idle(key, !target.claimed)
        {
            return Err(busy());
        }
        let binding = self.stream_binding(key.session_id)?;
        let stream = self.checked_stream(binding)?;
        if !target.claimed && stream.history.transactions.busy() {
            return Err(busy());
        }
        let status = self.modbus_status_inner(key);
        if status.as_ref().is_some_and(|s| s.reconnect_required) {
            return Err(Error::Operation("Reconnect required".into()));
        }
        if status
            .as_ref()
            .is_some_and(|s| matches!(s.phase, ModbusPhase::Queued | ModbusPhase::Transmitted))
        {
            return Err(Error::Operation("Modbus read is already pending".into()));
        }
        let stamp = AdmissionStamp {
            binding,
            claimed: target.claimed,
            last: status.as_ref().map(|s| (s.request_id, s.phase)),
        };
        Ok((target, stamp))
    }
    /// Queue exactly one function 1-4 read on the selected already-open session.
    pub fn modbus_read(
        &mut self,
        key: SessionKey,
        request: ReadRequest,
        timeout_ms: u64,
    ) -> Result<crate::RequestId, Error> {
        self.cancel_modbus_write_for(key);
        self.submit_modbus_operation(key, Operation::Read(request), timeout_ms)
    }
    /// Stage a write only. This is the local operator's explicit preview, not
    /// an actual transport action and never an MCP/Lua authorization.
    pub fn modbus_prepare_write(
        &mut self,
        key: SessionKey,
        request: WriteRequest,
        timeout_ms: u64,
    ) -> Result<ModbusWritePreview, Error> {
        self.modbus_prepare_write_at(key, request, timeout_ms, Instant::now())
    }
    fn modbus_prepare_write_at(
        &mut self,
        key: SessionKey,
        request: WriteRequest,
        timeout_ms: u64,
        now: Instant,
    ) -> Result<ModbusWritePreview, Error> {
        // An invalid new draft invalidates any earlier user-visible preview.
        self.modbus_write_tickets.pending = None;
        let operation = Operation::Write(request.clone());
        let (target, stamp) = self.modbus_admission(key, &operation, timeout_ms, false)?;
        let id = self
            .modbus_write_tickets
            .sequence
            .checked_add(1)
            .ok_or_else(stale_preview)?;
        let expires_at = now
            .checked_add(WRITE_PREVIEW_TTL)
            .ok_or_else(stale_preview)?;
        self.modbus_write_tickets.sequence = id;
        let preview = ModbusWritePreview {
            id,
            origin: None,
            key,
            mode: target.mode,
            label: target.label,
            request,
            timeout_ms,
            expires_at,
        };
        self.modbus_write_tickets.pending = Some(PreparedWrite {
            preview: preview.clone(),
            stamp,
        });
        Ok(preview)
    }
    pub fn modbus_pending_write(&self) -> Option<ModbusWritePreview> {
        self.modbus_write_tickets
            .pending
            .as_ref()
            .filter(|p| Instant::now() < p.preview.expires_at)
            .map(|p| p.preview.clone())
    }
    /// Stage a typed write, never queue transport IO. Pending tickets cannot be overwritten.
    pub(super) fn lua_prepare_modbus_write(
        &mut self,
        key: SessionKey,
        request: WriteRequest,
        timeout_ms: u64,
        permit: super::lua_connect::TypedPermit,
        origin: RemoteModbusWriteOrigin,
        active: Box<dyn Fn() -> bool + Send + Sync>,
    ) -> Result<ModbusWritePreview, Error> {
        self.reap_remote_modbus_writes(Instant::now());
        if !permit.active() || !active() {
            return Err(stale_preview());
        }
        let remote = &self.modbus_write_tickets.remote;
        if remote
            .get(&key)
            .is_some_and(|p| p.status == RemoteModbusWriteStatus::Pending)
            || (!remote.contains_key(&key) && remote.len() >= MAX_REMOTE_WRITES)
        {
            return Err(busy());
        }
        let (target, stamp) =
            self.modbus_admission(key, &Operation::Write(request.clone()), timeout_ms, true)?;
        if !permit.active() || !active() {
            return Err(stale_preview());
        }
        let id = self
            .modbus_write_tickets
            .sequence
            .checked_add(1)
            .ok_or_else(stale_preview)?;
        let preview = ModbusWritePreview {
            id,
            origin: Some(origin),
            key,
            mode: target.mode,
            label: target.label,
            request,
            timeout_ms,
            expires_at: Instant::now()
                .checked_add(WRITE_PREVIEW_TTL)
                .ok_or_else(stale_preview)?,
        };
        self.modbus_write_tickets.sequence = id;
        self.modbus_write_tickets.remote.insert(
            key,
            RemoteWrite {
                preview: preview.clone(),
                stamp,
                permit,
                active,
                status: RemoteModbusWriteStatus::Pending,
            },
        );
        Ok(preview)
    }

    fn reap_remote_modbus_writes(&mut self, now: Instant) -> bool {
        let mut changed = false;
        self.modbus_write_tickets.remote.retain(|key, ticket| {
            if self.devices.key(key.session_id) != Some(*key) || !ticket.permit.active() {
                changed = true;
                return false;
            }
            if ticket.status == RemoteModbusWriteStatus::Pending && !ticket.valid(now) {
                ticket.status = RemoteModbusWriteStatus::Cancelled;
                changed = true;
            }
            true
        });
        changed
    }

    /// The local UI is the only call site allowed to approve a staged ticket.
    pub fn modbus_remote_pending_writes(&self) -> Vec<ModbusWritePreview> {
        let now = Instant::now();
        let mut pending: Vec<_> = self
            .modbus_write_tickets
            .remote
            .values()
            .filter(|p| p.status == RemoteModbusWriteStatus::Pending && p.valid(now))
            .map(|p| p.preview.clone())
            .collect();
        pending.sort_unstable_by_key(|p| p.id);
        pending
    }

    pub(super) fn lua_remote_write_status(
        &mut self,
        key: SessionKey,
        id: u64,
        permit: &super::lua_connect::TypedPermit,
    ) -> Option<RemoteModbusWriteStatus> {
        self.reap_remote_modbus_writes(Instant::now());
        self.modbus_write_tickets
            .remote
            .get(&key)
            .filter(|p| p.preview.id == id && p.owns(permit))
            .map(|p| p.status)
    }

    pub(super) fn lua_cancel_remote_write(
        &mut self,
        key: SessionKey,
        id: u64,
        permit: &super::lua_connect::TypedPermit,
    ) -> bool {
        if let Some(ticket) = self.modbus_write_tickets.remote.get_mut(&key).filter(|p| {
            p.preview.id == id && p.owns(permit) && p.status == RemoteModbusWriteStatus::Pending
        }) {
            ticket.status = RemoteModbusWriteStatus::Cancelled;
            true
        } else {
            false
        }
    }

    pub fn modbus_reject_remote_write(&mut self, id: u64) -> bool {
        if let Some(ticket) = self
            .modbus_write_tickets
            .remote
            .values_mut()
            .find(|p| p.preview.id == id && p.status == RemoteModbusWriteStatus::Pending)
        {
            ticket.status = RemoteModbusWriteStatus::Cancelled;
            true
        } else {
            false
        }
    }

    pub fn modbus_confirm_remote_write(&mut self, id: u64) -> Result<crate::RequestId, Error> {
        let key = self
            .modbus_write_tickets
            .remote
            .iter()
            .find(|(_, p)| p.preview.id == id && p.status == RemoteModbusWriteStatus::Pending)
            .map(|(k, _)| *k)
            .ok_or_else(stale_preview)?;
        let mut ticket = self
            .modbus_write_tickets
            .remote
            .remove(&key)
            .ok_or_else(stale_preview)?;
        // Consume once before revalidating; even a failed queue attempt cannot retry.
        ticket.status = RemoteModbusWriteStatus::Failed;
        let result = self.confirm_remote_write_inner(&ticket);
        if let Ok(id) = result.as_ref() {
            ticket.status = RemoteModbusWriteStatus::Submitted(*id);
        }
        self.modbus_write_tickets.remote.insert(key, ticket);
        result
    }

    fn confirm_remote_write_inner(
        &mut self,
        ticket: &RemoteWrite,
    ) -> Result<crate::RequestId, Error> {
        if !ticket.valid(Instant::now()) {
            return Err(stale_preview());
        }
        let preview = &ticket.preview;
        let operation = Operation::Write(preview.request.clone());
        let (target, stamp) =
            self.modbus_admission(preview.key, &operation, preview.timeout_ms, true)?;
        if stamp != ticket.stamp || target.mode != preview.mode || target.label != preview.label {
            return Err(stale_preview());
        }
        self.queue_modbus_operation(
            preview.key,
            operation,
            preview.timeout_ms,
            target,
            stamp,
            Some(preview.expires_at),
            Some((&ticket.permit, ticket.active.as_ref())),
            &mut Instant::now,
        )
    }

    /// A stale callback cannot cancel a different newly-prepared preview.
    pub fn modbus_cancel_write(&mut self, id: u64) -> bool {
        if self
            .modbus_write_tickets
            .pending
            .as_ref()
            .is_some_and(|p| p.preview.id == id)
        {
            self.modbus_write_tickets.pending = None;
            true
        } else {
            false
        }
    }
    pub(super) fn cancel_modbus_write_for(&mut self, key: SessionKey) {
        if let Some(ticket) = self.modbus_write_tickets.remote.get_mut(&key)
            && ticket.status == RemoteModbusWriteStatus::Pending
        {
            ticket.status = RemoteModbusWriteStatus::Cancelled;
        }
        if self
            .modbus_write_tickets
            .pending
            .as_ref()
            .is_some_and(|p| p.preview.key == key)
        {
            self.modbus_write_tickets.pending = None;
        }
    }
    /// Consume the matching ID once, even on a failed current-state check.
    /// Caller cannot supply, replace or extend the staged function/value bytes.
    pub fn modbus_confirm_write(
        &mut self,
        key: SessionKey,
        id: u64,
    ) -> Result<crate::RequestId, Error> {
        self.modbus_confirm_write_clock(key, id, Instant::now)
    }
    #[cfg(test)]
    fn modbus_confirm_write_at(
        &mut self,
        key: SessionKey,
        id: u64,
        now: Instant,
    ) -> Result<crate::RequestId, Error> {
        self.modbus_confirm_write_clock(key, id, || now)
    }
    fn modbus_confirm_write_clock(
        &mut self,
        key: SessionKey,
        id: u64,
        mut clock: impl FnMut() -> Instant,
    ) -> Result<crate::RequestId, Error> {
        if !self
            .modbus_write_tickets
            .pending
            .as_ref()
            .is_some_and(|p| p.preview.id == id)
        {
            return Err(stale_preview());
        }
        let prepared = self
            .modbus_write_tickets
            .pending
            .take()
            .ok_or_else(stale_preview)?;
        let preview = prepared.preview;
        if key != preview.key || clock() >= preview.expires_at {
            return Err(stale_preview());
        }
        let operation = Operation::Write(preview.request);
        let (target, stamp) = self.modbus_admission(key, &operation, preview.timeout_ms, false)?;
        if stamp != prepared.stamp || target.mode != preview.mode || target.label != preview.label {
            return Err(stale_preview());
        }
        // Use exactly this revalidated waterline. Do not settle unrelated work
        // again between the final expiry check and actual L0 admission.
        self.queue_modbus_operation(
            key,
            operation,
            preview.timeout_ms,
            target,
            stamp,
            Some(preview.expires_at),
            None,
            &mut clock,
        )
    }
    /// Called only after a successful serial-control admission. Read-only
    /// modem status polls leave the same preview intact.
    pub(super) fn modbus_note_admitted_control(&mut self, key: SessionKey, control: &Control) {
        if matches!(
            control,
            Control::ConfigureSerial(_)
                | Control::ConfigureSerialFraming(_)
                | Control::SetSerialLine(_)
        ) {
            self.cancel_modbus_write_for(key);
        }
    }
    fn submit_modbus_operation(
        &mut self,
        key: SessionKey,
        operation: Operation,
        timeout_ms: u64,
    ) -> Result<crate::RequestId, Error> {
        let (target, stamp) = self.modbus_admission(key, &operation, timeout_ms, false)?;
        let mut clock = Instant::now;
        self.queue_modbus_operation(
            key, operation, timeout_ms, target, stamp, None, None, &mut clock,
        )
    }
    pub(super) fn lua_modbus_read(
        &mut self,
        key: SessionKey,
        request: ReadRequest,
        timeout_ms: u64,
        permit: &super::lua_connect::TypedPermit,
        active: &dyn Fn() -> bool,
    ) -> Result<crate::RequestId, Error> {
        if !permit.active() {
            return Err(unavailable());
        }
        self.cancel_modbus_write_for(key);
        let operation = Operation::Read(request);
        let (target, stamp) = self.modbus_admission(key, &operation, timeout_ms, true)?;
        let mut clock = Instant::now;
        self.queue_modbus_operation(
            key,
            operation,
            timeout_ms,
            target,
            stamp,
            None,
            Some((permit, active)),
            &mut clock,
        )
    }
    /// The only engine admission path. Writes reach here only after the
    /// single-use immutable preview has been consumed and revalidated.
    #[allow(clippy::too_many_arguments)]
    fn queue_modbus_operation(
        &mut self,
        key: SessionKey,
        operation: Operation,
        timeout_ms: u64,
        target: ModbusTarget,
        stamp: AdmissionStamp,
        expires_at: Option<Instant>,
        permit: Option<(&super::lua_connect::TypedPermit, &dyn Fn() -> bool)>,
        clock: &mut impl FnMut() -> Instant,
    ) -> Result<crate::RequestId, Error> {
        let binding = stamp.binding;
        let now = clock();
        if expires_at.is_some_and(|deadline| now >= deadline) {
            return Err(stale_preview());
        }
        let stream = self.checked_stream(binding)?;
        let gap = match target.mode {
            Mode::Rtu => stream.modbus_serial_gap.ok_or_else(unavailable)?,
            Mode::Tcp => Duration::ZERO,
        };
        let runtime = &mut stream.history.transactions.modbus;
        runtime.initialize(key, stream.started);
        let bytes = runtime
            .prepare_operation(
                key,
                target.mode,
                operation,
                Duration::from_millis(timeout_ms),
                gap,
                now,
            )
            .map_err(|e| Error::Operation(e.into()))?;
        let admit_at = clock();
        if expires_at.is_some_and(|deadline| admit_at >= deadline) {
            // No request ID was admitted and no byte has been queued.
            runtime.enqueue_failed(admit_at);
            return Err(stale_preview());
        }
        let request = crate::SendRequest::bytes(bytes);
        let queued = if let Some((permit, active)) = permit {
            self.devices
                .send_typed_before(key, request, &permit.token, expires_at, || {
                    permit.active() && active() && permit.active()
                })
        } else {
            match expires_at {
                // Recheck the actual monotonic deadline inside the L0 admission
                // lock, after any contention and immediately before try_send.
                Some(deadline) => self
                    .devices
                    .send_default_stream_before(key, request, deadline),
                None => self.devices.send_request(key, request),
            }
        };
        let runtime = &mut self.checked_stream(binding)?.history.transactions.modbus;
        match queued {
            Ok(id) if runtime.accepted(id) => Ok(id),
            Ok(_) => {
                runtime.begin_local_disconnect(Instant::now());
                let _ = self.request_disconnect(key);
                Err(Error::Operation(
                    "Modbus request identity lost; reconnect".into(),
                ))
            }
            Err(e) => {
                let now = Instant::now();
                runtime.enqueue_failed(now);
                if expires_at.is_some_and(|deadline| now >= deadline) {
                    Err(stale_preview())
                } else {
                    Err(e)
                }
            }
        }
    }
    pub(crate) fn acquisition_modbus_ready_at(
        &self,
        key: SessionKey,
        now: Instant,
    ) -> Option<Instant> {
        let target = self.modbus_target(key, false)?;
        if target.mode != Mode::Rtu {
            return Some(now);
        }
        let Connection::Hardware { stream, .. } = self.connections.get(&key.session_id)? else {
            return None;
        };
        let gap = stream.modbus_serial_gap?;
        Some(
            stream
                .history
                .transactions
                .modbus
                .ready_at(target.mode, gap, stream.started),
        )
    }
    pub fn modbus_status(&self, key: SessionKey) -> Option<ModbusStatus> {
        if self.lua_typed_session(key) {
            return None;
        }
        self.modbus_status_inner(key)
    }
    pub(super) fn modbus_status_inner(&self, key: SessionKey) -> Option<ModbusStatus> {
        if self.session_key(key.session_id) != Some(key) {
            return None;
        }
        let Connection::Hardware { stream, .. } = self.connections.get(&key.session_id)? else {
            return None;
        };
        stream.history.transactions.modbus.status(Instant::now())
    }
    /// The owner has already validated its exact lease before and after the
    /// bounded queue drain. Finalize only this runtime's actual deadline.
    pub(super) fn lua_modbus_settled_status(
        &mut self,
        key: SessionKey,
        now: Instant,
    ) -> Option<ModbusStatus> {
        if self.session_key(key.session_id) != Some(key) || !self.lua_typed_session(key) {
            return None;
        }
        let Connection::Hardware { stream, .. } = self.connections.get_mut(&key.session_id)? else {
            return None;
        };
        let runtime = &mut stream.history.transactions.modbus;
        runtime.tick(now);
        runtime.status(now)
    }
    pub fn modbus_release(&mut self, key: SessionKey) -> Result<(), Error> {
        self.cancel_modbus_write_for(key);
        self.settle_modbus_events(key);
        let _ = self.modbus_target(key, false).ok_or_else(unavailable)?;
        let binding = self.stream_binding(key.session_id)?;
        let runtime = &mut self.checked_stream(binding)?.history.transactions.modbus;
        runtime.tick(Instant::now());
        if !runtime.release() {
            return Err(Error::Operation(
                "Modbus read pending or reconnect required".into(),
            ));
        }
        // Keep the existing raw binding. L0 remembers earlier write admission,
        // so a used released stream cannot be claimed again without reconnect.
        Ok(())
    }
    /// Called from the existing bounded UI heartbeat after ordinary dispatch.
    /// Only due exact sessions get one queue-watermark settlement; a timely
    /// response already in that FIFO cannot be discarded just due to UI delay.
    pub fn modbus_tick(&mut self, now: Instant) -> bool {
        let due: Vec<_> = self
            .connections
            .iter()
            .filter_map(|(&id, c)| {
                let Connection::Hardware { stream, .. } = c else {
                    return None;
                };
                stream
                    .history
                    .transactions
                    .modbus
                    .deadline_due(now)
                    .then(|| self.session_key(id))
                    .flatten()
            })
            .collect();
        let mut changed = self
            .modbus_write_tickets
            .pending
            .as_ref()
            .is_some_and(|p| now >= p.preview.expires_at);
        if changed {
            self.modbus_write_tickets.pending = None;
        }
        changed |= self.reap_remote_modbus_writes(now);
        changed |= self.reap_owned_modbus_simulator();
        let simulator_stats = self.modbus_simulator_status().map(|s| s.stats);
        changed |= simulator_stats != self.modbus_simulator_observed;
        self.modbus_simulator_observed = simulator_stats;
        for key in due {
            self.settle_modbus_events(key);
            if self.session_key(key.session_id) != Some(key) {
                continue;
            }
            if let Some(Connection::Hardware { stream, .. }) =
                self.connections.get_mut(&key.session_id)
            {
                let runtime = &mut stream.history.transactions.modbus;
                if runtime.deadline_due(now) {
                    runtime.tick(now);
                    changed = true;
                }
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matched_tcp_modbus_read_feed_stays_separate_and_exact() {
        use crate::dashboard::{Feed, Field, Group, Value};
        use janus_protocols::modbus::ReadFunction;
        use std::{
            io::{Read, Write},
            net::TcpListener,
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut app = AppService::new();
        let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let key = app.session_key(id).unwrap();
        app.dispatch_ready();
        app.modbus_use_raw(key).unwrap();
        let source = app.modbus_read_binding(id).expect("eligible raw sidecar");
        let primary = app.stream_binding(id).unwrap();
        assert_ne!(source, primary);
        let mut feed = Feed::attach(&app, source).unwrap();
        assert_eq!(feed.rows().count(), 0);
        let request = ReadRequest {
            unit: 7,
            function: ReadFunction::HoldingRegisters,
            address: 31,
            quantity: 2,
        };
        let req = app.modbus_read(key, request, 1000).unwrap();
        let mut wire = [0; 12];
        peer.read_exact(&mut wire).unwrap();
        assert_eq!(&wire[6..], &[7, 3, 0, 31, 0, 2]);
        let reply = [wire[0], wire[1], 0, 0, 0, 7, 7, 3, 4, 0xab, 0xcd, 0, 0];
        // Wait for the actual TX receipt (TCP write and peer read are distinct
        // events). Then fragment the response; only the full reply projects.
        let deadline = Instant::now() + Duration::from_secs(3);
        while !app
            .modbus_status(key)
            .is_some_and(|s| s.phase == ModbusPhase::Transmitted)
        {
            app.pump();
            assert!(
                Instant::now() < deadline,
                "TX: {:?}",
                app.modbus_status(key)
            );
            thread::sleep(Duration::from_millis(2));
        }
        // Fragment the physical response and require exactly one matched record.
        peer.write_all(&reply[..6]).unwrap();
        thread::sleep(Duration::from_millis(20));
        app.pump();
        assert!(feed.refresh(&app));
        assert_eq!(feed.rows().count(), 0);
        peer.write_all(&reply[6..]).unwrap();
        let wait = |app: &mut AppService, phase| {
            let deadline = Instant::now() + Duration::from_secs(3);
            loop {
                app.pump();
                if app.modbus_status(key).is_some_and(|s| s.phase == phase) {
                    break;
                }
                assert!(
                    Instant::now() < deadline,
                    "wanted {phase:?}, got {:?}",
                    app.modbus_status(key)
                );
                thread::sleep(Duration::from_millis(2));
            }
        };
        wait(&mut app, ModbusPhase::Matched);
        assert_eq!(app.modbus_status(key).unwrap().request_id, Some(req));
        assert!(feed.refresh(&app));
        assert_eq!(feed.rows().count(), 1);
        let values = feed.recent_samples(
            Group::Generic,
            &[
                Field::Signal("modbus.u7.fc03.r31"),
                Field::Signal("modbus.u7.fc03.r32"),
            ],
            4,
        );
        assert_eq!(
            values[0].values,
            vec![Some(Value::Number(43981.0)), Some(Value::Number(0.0))]
        );
        assert_eq!(app.protocol_summary(primary).unwrap().records, 0);
        // Duplicate, wrong-id and unsolicited data cannot be projected again.
        let request2 = app.modbus_read(key, request, 1000).unwrap();
        let mut second = [0; 12];
        peer.read_exact(&mut second).unwrap();
        assert_ne!(&second[..2], &wire[..2]);
        wait(&mut app, ModbusPhase::Transmitted);
        peer.write_all(&reply).unwrap(); // old TID is discarded, not treated as the new reply.
        thread::sleep(Duration::from_millis(20));
        app.pump();
        assert!(feed.refresh(&app));
        assert_eq!(feed.rows().count(), 1);
        // An actual exception for the current TID still cannot become a sample.
        peer.write_all(&[second[0], second[1], 0, 0, 0, 3, 7, 0x83, 2])
            .unwrap();
        wait(&mut app, ModbusPhase::Exception);
        assert_eq!(app.modbus_status(key).unwrap().request_id, Some(request2));
        assert!(feed.refresh(&app));
        assert_eq!(feed.rows().count(), 1);
        app.modbus_release(key).unwrap();
        app.bind_protocol(primary, "plain-text", 1, None).unwrap();
        assert!(app.modbus_read_binding(id).is_none());
        assert!(!feed.refresh(&app));
    }

    #[test]
    fn preview_expiry_exact_boundary_consumes_ticket_without_wire() {
        use std::{io::Read, net::TcpListener};
        let mut app = AppService::new();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        let key = app.session_key(id).unwrap();
        app.dispatch_ready();
        app.modbus_use_raw(key).unwrap();
        let now = Instant::now();
        let request = WriteRequest {
            unit: 1,
            address: 0,
            values: janus_protocols::modbus::WriteValues::SingleCoil(true),
        };
        let ticket = app
            .modbus_prepare_write_at(key, request, 1000, now)
            .unwrap();
        assert!(ticket.expires_at >= now + WRITE_PREVIEW_TTL);
        assert!(
            app.modbus_confirm_write_at(key, ticket.id, ticket.expires_at)
                .is_err()
        );
        assert!(app.modbus_pending_write().is_none());
        assert!(app.modbus_confirm_write_at(key, ticket.id, now).is_err());
        assert!(app.modbus_status(key).is_none());
        peer.set_nonblocking(true).unwrap();
        assert_eq!(
            peer.read(&mut [0u8; 1]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        let second = app
            .modbus_prepare_write_at(
                key,
                WriteRequest {
                    unit: 1,
                    address: 1,
                    values: janus_protocols::modbus::WriteValues::SingleRegister(7),
                },
                1000,
                now,
            )
            .unwrap();
        assert!(app.modbus_tick(second.expires_at));
        assert!(app.modbus_confirm_write_at(key, second.id, now).is_err());
    }

    #[test]
    fn expiry_crossing_admission_or_frame_prepare_never_queues_write() {
        use std::{collections::VecDeque, io::Read, net::TcpListener};
        for cross_before_prepare in [true, false] {
            let mut app = AppService::new();
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
            let (mut peer, _) = listener.accept().unwrap();
            let key = app.session_key(id).unwrap();
            app.dispatch_ready();
            app.modbus_use_raw(key).unwrap();
            let now = Instant::now();
            let preview = app
                .modbus_prepare_write_at(
                    key,
                    WriteRequest {
                        unit: 1,
                        address: 5,
                        values: janus_protocols::modbus::WriteValues::SingleRegister(0xcafe),
                    },
                    1000,
                    now,
                )
                .unwrap();
            // Before and at the final deadline, supplied by a deterministic clock.
            let before = preview.expires_at - Duration::from_millis(1);
            let mut times = if cross_before_prepare {
                VecDeque::from([before, preview.expires_at])
            } else {
                VecDeque::from([before, before, preview.expires_at])
            };
            assert!(
                app.modbus_confirm_write_clock(key, preview.id, || times
                    .pop_front()
                    .unwrap_or(preview.expires_at))
                    .is_err()
            );
            assert!(times.is_empty());
            assert!(app.modbus_pending_write().is_none());
            assert!(!app.modbus_claimed(key));
            assert!(
                app.modbus_status(key)
                    .is_none_or(|s| s.request_id.is_none())
            );
            peer.set_nonblocking(true).unwrap();
            assert_eq!(
                peer.read(&mut [0u8; 1]).unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
        }
    }

    #[test]
    fn admitted_control_invalidates_only_exact_mutating_preview() {
        use std::net::TcpListener;
        let mut app = AppService::new();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (_peer, _) = listener.accept().unwrap();
        let key = app.session_key(id).unwrap();
        app.dispatch_ready();
        app.modbus_use_raw(key).unwrap();
        let ticket = app
            .modbus_prepare_write(
                key,
                WriteRequest {
                    unit: 1,
                    address: 5,
                    values: janus_protocols::modbus::WriteValues::SingleCoil(true),
                },
                1000,
            )
            .unwrap();
        // This hook is called strictly after successful L0 control admission;
        // no actual UART signal/driver is required for the negative test.
        app.modbus_note_admitted_control(key, &Control::ReadSerialLines);
        assert_eq!(app.modbus_pending_write().unwrap().id, ticket.id);
        let other = SessionKey {
            session_id: key.session_id + 1,
            ..key
        };
        app.modbus_note_admitted_control(
            other,
            &Control::SetSerialLine(crate::SerialLineControl::Dtr(true)),
        );
        assert_eq!(app.modbus_pending_write().unwrap().id, ticket.id);
        app.modbus_note_admitted_control(
            key,
            &Control::SetSerialLine(crate::SerialLineControl::Rts(false)),
        );
        assert!(app.modbus_pending_write().is_none());
        assert!(app.modbus_confirm_write(key, ticket.id).is_err());
    }

    // An independent reliable software byte stream emulates the attached UART.
    // The serial identity is installed only by this private test fixture; no
    // real serialport, user preferences, or external endpoint is touched.
    #[test]
    fn rtu_service_claim_and_crc_with_software_byte_stream() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let io = janus_transports::TcpTransport::new(listener.local_addr().unwrap()).unwrap();
        let handle =
            crate::device_manager::DeviceHandle::open(crate::TransportSession::from(io)).unwrap();
        let (mut peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let mut app = AppService::new();
        let params = ConnectParams {
            port_name: "fixture-rtu-software-only".into(),
            baud_rate: 9600,
            stop_bits: 2,
            ..Default::default()
        };
        let key = app
            .attach_opened_serial(&params, handle, Instant::now() - Duration::from_millis(20))
            .unwrap();
        app.modbus_use_raw(key).unwrap();
        assert_eq!(app.modbus_targets()[0].mode, Mode::Rtu);
        let source = app.modbus_read_binding(key.session_id).unwrap();
        let mut feed = crate::dashboard::Feed::attach(&app, source).unwrap();
        let request = ReadRequest {
            unit: 1,
            function: janus_protocols::modbus::ReadFunction::HoldingRegisters,
            address: 5,
            quantity: 1,
        };
        let wait = |app: &mut AppService, phase: ModbusPhase| {
            let until = Instant::now() + Duration::from_secs(3);
            let wake = app.wakeups();
            loop {
                app.dispatch_ready();
                if app.modbus_status(key).is_some_and(|s| s.phase == phase) {
                    break;
                }
                assert!(Instant::now() < until, "{:?}", app.modbus_status(key));
                let _ = wake.recv_timeout(Duration::from_millis(10));
            }
        };
        app.modbus_read(key, request, 1000).unwrap();
        let mut wire = [0; 8];
        peer.read_exact(&mut wire).unwrap();
        assert_eq!(wire, [1, 3, 0, 5, 0, 1, 0x94, 0x0b]);
        wait(&mut app, ModbusPhase::Transmitted);
        assert!(app.execute(key, crate::Control::ReadSerialLines).is_err());
        assert!(
            app.execute(key, crate::Control::ConfigureSerial(params.clone()))
                .is_err()
        );
        assert!(app.send(key.session_id, b"raw").is_err());
        peer.write_all(&[1, 3, 2, 0x12]).unwrap();
        let until = Instant::now() + Duration::from_secs(3);
        while app.live_session(key).unwrap().rx_bytes < 4 {
            app.dispatch_ready();
            assert!(Instant::now() < until);
            std::thread::yield_now();
        }
        app.dispatch_ready();
        peer.write_all(&[0x34, 0xb5, 0x33]).unwrap();
        wait(&mut app, ModbusPhase::Matched);
        assert_eq!(
            app.modbus_status(key).unwrap().reply,
            Some(janus_protocols::modbus::Reply::Registers(vec![0x1234]))
        );
        assert!(feed.refresh(&app));
        assert_eq!(feed.rows().count(), 1);
        assert_eq!(
            feed.rows().next().unwrap().fields,
            vec![("modbus.u1.fc03.r5".into(), 4660.0)]
        );
        // Deterministic gap math is verified below and in the fake-clock runtime;
        // here wait beyond it before intentionally injecting a bad CRC.
        std::thread::sleep(Duration::from_millis(10));
        app.modbus_read(key, request, 1000).unwrap();
        peer.read_exact(&mut wire).unwrap();
        wait(&mut app, ModbusPhase::Transmitted);
        peer.write_all(&[1, 3, 2, 0x12, 0x34, 0xb5, 0x32]).unwrap();
        wait(&mut app, ModbusPhase::Failed);
        assert!(feed.refresh(&app));
        assert_eq!(feed.rows().count(), 1);
        let status = app.modbus_status(key).unwrap();
        assert!(status.reconnect_required && status.reply.is_none());
        assert!(app.modbus_read(key, request, 1000).is_err());
        assert!(app.modbus_release(key).is_err());
        app.request_disconnect(key).unwrap();
        assert!(app.modbus_read(key, request, 1000).is_err());
    }

    #[test]
    fn rtu_frame_gap_uses_confirmed_framing_and_high_speed_floor() {
        let base = ConnectParams {
            baud_rate: 9600,
            ..Default::default()
        };
        assert_eq!(serial_gap(&base), Some(Duration::from_micros(3646)));
        assert_eq!(
            serial_gap(&ConnectParams {
                parity: janus_core::Parity::Even,
                ..base.clone()
            }),
            Some(Duration::from_micros(4011))
        );
        assert_eq!(
            serial_gap(&ConnectParams {
                stop_bits: 2,
                ..base.clone()
            }),
            Some(Duration::from_micros(4011))
        );
        assert_eq!(
            serial_gap(&ConnectParams {
                baud_rate: 115200,
                ..base.clone()
            }),
            Some(Duration::from_micros(1750))
        );
        assert_eq!(
            serial_gap(&ConnectParams {
                data_bits: 7,
                ..base.clone()
            }),
            None
        );
        assert_eq!(
            serial_gap(&ConnectParams {
                flow_control: janus_core::SerialFlowControl::XonXoff,
                ..base.clone()
            }),
            None
        );
        assert_eq!(
            serial_gap(&ConnectParams {
                baud_rate: 0,
                ..base
            }),
            None
        );
    }
}
