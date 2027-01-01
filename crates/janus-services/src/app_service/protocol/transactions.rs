//! Explicit typed commands. A transport write is never a matched device reply.
use super::*;
use crate::{RequestId, SessionKey, TransportEvent, TransportState};
use janus_core::diagnostic::{self, DiagnosticId, Domain, Incident, Operation, Reason, Severity};
use janus_protocols::{
    capabilities::{self, Gh3220Command, GhRpcCommand, TypedRequest},
    session::{BinaryMessage, StructuredEvent},
};
use std::sync::OnceLock;

#[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
const MCP_GH_RPC_QUERY_DECISION: Duration = Duration::from_secs(10);

#[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
struct McpGhRpcQueryIdentity {
    binding: StreamBinding,
    key: SessionKey,
    owner: Arc<AtomicU64>,
    profile_revision: u64,
    route: String,
}

/// Local UI receipt only: never serialize, clone, or give its internals to MCP.
#[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
pub struct McpGhRpcLinkStatusConsent {
    identity: McpGhRpcQueryIdentity,
    issued: Instant,
    expires: Instant,
}

#[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum McpGhRpcQueryRefusal {
    Stale,
    Expired,
    Busy,
    Unavailable,
}

#[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
impl McpGhRpcLinkStatusConsent {
    fn consume(
        self,
        now: Instant,
        observe: impl FnOnce(StreamBinding, SessionKey) -> Option<McpGhRpcQueryIdentity>,
    ) -> Result<StreamBinding, McpGhRpcQueryRefusal> {
        use McpGhRpcQueryRefusal::{Expired, Stale};
        if now < self.issued || now >= self.expires {
            return Err(Expired);
        }
        let expected = self.identity;
        let current = observe(expected.binding, expected.key).ok_or(Stale)?;
        if current.binding != expected.binding
            || current.key != expected.key
            || !Arc::ptr_eq(&current.owner, &expected.owner)
            || current.profile_revision != expected.profile_revision
            || current.route != expected.route
        {
            return Err(Stale);
        }
        Ok(expected.binding)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypedPhase {
    Queued,
    Transmitted,
    SentWithoutReply,
    Matched,
    Rejected,
    Failed,
    TimedOut,
    Cancelled,
}
#[derive(Clone, Debug)]
pub struct TypedStatus {
    pub id: String,
    pub request_id: RequestId,
    pub phase: TypedPhase,
    pub elapsed_ms: u64,
    pub value: Option<Vec<u8>>,
}
#[derive(Clone, Debug)]
pub struct TypedPreview {
    binding: StreamBinding,
    session: SessionKey,
    route: String,
    revision: u64,
    owner: Arc<AtomicU64>,
    issued: Instant,
    serial: u64,
    id: String,
    kind: Option<u8>,
    invoke: u8,
    uses_rpc_invoke: bool,
    gh3220: Option<Gh3220Command>,
    gh_rpc: Option<GhRpcCommand>,
    request: TypedRequest,
}
impl TypedPreview {
    pub fn is_expired(&self) -> bool {
        self.issued.elapsed() > Duration::from_secs(30)
    }
    pub fn bytes(&self) -> &[u8] {
        &self.request.bytes
    }
    pub fn binding(&self) -> StreamBinding {
        self.binding
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn route(&self) -> &str {
        &self.route
    }
    pub fn expects_reply(&self) -> bool {
        self.request.matcher.expects_reply()
    }
    pub fn timeout_ms(&self) -> u64 {
        self.request.timeout_ms
    }
}
struct Pending {
    observed: OnceLock<DiagnosticId>,
    diagnostic: OnceLock<DiagnosticId>,
    session: SessionKey,
    route: String,
    started: Instant,
    local_disconnect: Option<Instant>,
    idle_invalidated: bool,
    sampling_change: Option<Option<u32>>,
    // Only exact start commands, never aggregate post-command masks or STOP.
    measurement_start: Option<(StreamBinding, u32)>,
    mode_change: Option<(u8, u32)>,
    factory_change: Option<bool>,
    factory_start: Option<u8>,
    factory_stop: bool,
    rpc_config_change: Option<Option<usize>>,
    request: TypedRequest,
    acquisition: Option<super::acquired::AcquiredRead>,
    status: TypedStatus,
}
impl Pending {
    fn live(&self) -> bool {
        matches!(
            self.status.phase,
            TypedPhase::Queued | TypedPhase::Transmitted
        )
    }
    fn elapsed_at(&self, at: Instant) -> u64 {
        at.saturating_duration_since(self.started).as_millis() as u64
    }
    fn elapsed(&self) -> u64 {
        self.elapsed_at(self.local_disconnect.unwrap_or_else(Instant::now))
    }
    fn status(&self) -> TypedStatus {
        self.status_at(self.local_disconnect.unwrap_or_else(Instant::now))
    }
    fn status_at(&self, at: Instant) -> TypedStatus {
        let mut s = self.status.clone();
        if self.live() {
            s.elapsed_ms = self.elapsed_at(at);
            if s.elapsed_ms >= self.request.timeout_ms {
                s.phase = TypedPhase::TimedOut;
                s.elapsed_ms = self.request.timeout_ms;
            }
        }
        s
    }
    fn finish(&mut self, phase: TypedPhase) {
        self.finish_at(phase, self.local_disconnect.unwrap_or_else(Instant::now));
    }
    fn incident(&self, operation: Operation, reason: Reason, severity: Severity) -> Incident {
        let mut incident =
            Incident::new(Domain::Protocol, operation, reason, severity).with_session(self.session);
        if self.status.request_id != 0 {
            incident = incident.with_request(self.status.request_id);
        }
        incident
    }
    fn report_observation(&self, phase: &TypedPhase) {
        // A projected timeout can still match an earlier queued reply after a
        // local close. Only log that a caller observed an outstanding request.
        if self.live() && *phase == TypedPhase::TimedOut {
            self.observed.get_or_init(|| {
                diagnostic::report(self.incident(
                    Operation::Poll,
                    Reason::AwaitingReply,
                    Severity::Warn,
                ))
            });
        }
    }
    fn report_phase(&self, phase: &TypedPhase) {
        let reason = match phase {
            TypedPhase::TimedOut => Reason::Timeout,
            TypedPhase::Rejected => Reason::ProtocolException,
            _ => return,
        };
        self.diagnostic.get_or_init(|| {
            let mut incident = self.incident(Operation::Command, reason, Severity::Error);
            if let Some(id) = self.observed.get() {
                incident.id = *id;
            }
            diagnostic::report(incident)
        });
    }
    fn finish_at(&mut self, phase: TypedPhase, at: Instant) {
        self.report_phase(&phase);
        self.status.elapsed_ms = self.elapsed_at(at);
        self.status.phase = phase;
    }
}
#[derive(Default)]
pub(in crate::app_service) struct Transactions {
    pub(in crate::app_service) modbus: super::modbus::ModbusRuntime,
    serial: u64,
    invoke: u8,
    pending: Option<Pending>,
    blocked: bool,
    sampling_mask: Option<u32>,
    gh3220_mode: Option<(u8, u32)>,
    factory_active: bool,
    pub(in crate::app_service) factory_reserved: bool,
    pub(in crate::app_service) factory_rpc_internal: bool,
    factory_item: Option<u8>,
    factory_ready: Option<Instant>,
    rpc_config_count: Option<usize>,
    rpc_config_uncertain: bool,
}
fn rpc_invoke_exhausted() -> Error {
    Error::InvalidConfiguration("RPC request numbers exhausted; reconnect the device".into())
}
fn denied() -> Error {
    Error::InvalidConfiguration(
        "protocol request expired, no longer matches the session, or the session is busy".into(),
    )
}
impl Transactions {
    pub(in crate::app_service) fn rpc_budget(&self) -> usize {
        usize::from(u8::MAX - self.invoke)
    }
    pub(super) fn reset(&mut self) {
        self.cancel();
        self.pending = None;
        self.sampling_mask = None;
        self.gh3220_mode = None;
        self.factory_active = false;
        self.factory_item = None;
        self.factory_ready = None;
        // Rebind invalidates the local workflow, not the device's partially
        // loaded transfer. Require a fresh connection if it may still be open.
        self.rpc_config_uncertain |= self.rpc_config_count.take().is_some();
    }
    pub(in crate::app_service) fn begin_local_disconnect(&mut self, requested_at: Instant) {
        self.modbus.begin_local_disconnect(requested_at);
        if let Some(p) = &mut self.pending
            && p.live()
        {
            p.local_disconnect.get_or_insert(requested_at);
        }
    }

    pub(in crate::app_service) fn cancel(&mut self) {
        self.serial += 1;
        if let Some(p) = &mut self.pending
            && p.live()
        {
            self.blocked = true;
            self.rpc_config_uncertain |= p.rpc_config_change.is_some();
            if p.status().phase == TypedPhase::TimedOut {
                p.finish(TypedPhase::TimedOut)
            } else {
                p.finish(TypedPhase::Cancelled)
            }
        }
    }
    pub(in crate::app_service) fn before_external(&mut self) -> Result<(), Error> {
        self.check_external()?;
        if let Some(p) = &mut self.pending {
            p.idle_invalidated = true;
        }
        self.serial += 1;
        Ok(())
    }
    pub(in crate::app_service) fn check_external(&self) -> Result<(), Error> {
        if self.factory_reserved
            || self.modbus.blocks_external()
            || self.factory_active
            || self.blocked
                && self
                    .pending
                    .as_ref()
                    .is_some_and(|p| p.factory_change.is_some() || p.sampling_change.is_some())
            || self.rpc_config_uncertain
            || self.rpc_config_count.is_some()
            || self.pending.as_ref().is_some_and(|p| {
                p.live()
                    && (p.elapsed() < p.request.timeout_ms
                        || p.rpc_config_change.is_some()
                        || p.factory_change.is_some())
            })
        {
            return Err(denied());
        }
        Ok(())
    }
    pub(in crate::app_service) fn busy(&self) -> bool {
        self.factory_reserved
            || self.modbus.blocks_external()
            || self.blocked
            || self.rpc_config_uncertain
            || self.pending.as_ref().is_some_and(Pending::live)
    }
    pub(in crate::app_service) fn blocks_reset(&self) -> bool {
        self.factory_reserved
            || self.modbus.blocks_external()
            || self.rpc_config_uncertain
            || self.rpc_config_count.is_some()
            || self.factory_active
            || self.sampling_mask.is_some()
            || self.pending.as_ref().is_some_and(|p| {
                (p.live() || self.blocked)
                    && (p.rpc_config_change.is_some()
                        || p.factory_change.is_some()
                        || p.sampling_change.is_some())
            })
    }
    pub(in crate::app_service) fn transport(&mut self, key: SessionKey, event: &TransportEvent) {
        self.modbus.observe(key, event, Instant::now());
        let Some(p) = &mut self.pending else { return };
        if p.session != key || !p.live() {
            return;
        }
        if p.local_disconnect.is_none() && p.status().phase == TypedPhase::TimedOut {
            self.blocked = true;
            self.rpc_config_uncertain |= p.rpc_config_change.is_some();
            p.finish(TypedPhase::TimedOut);
            return;
        }
        match event {
            TransportEvent::Data {
                packet,
                request_id: Some(id),
            } if packet.direction == Direction::Tx
                && *id == p.status.request_id
                && p.local_disconnect.is_none_or(|cutoff| {
                    packet.timestamp <= cutoff
                        && p.status_at(packet.timestamp).phase != TypedPhase::TimedOut
                }) =>
            {
                if p.request.matcher.expects_reply() {
                    p.status.phase = TypedPhase::Transmitted;
                } else {
                    p.finish(TypedPhase::SentWithoutReply);
                }
            }
            TransportEvent::SendFailed { request_id, .. } if *request_id == p.status.request_id => {
                self.blocked = true;
                self.rpc_config_uncertain |= p.rpc_config_change.is_some();
                // Session closing is emitted before synthetic cancel-on-close
                // failures, so those never reach a live pending command here.
                let phase = if p.status().phase == TypedPhase::TimedOut {
                    TypedPhase::TimedOut
                } else {
                    TypedPhase::Failed
                };
                p.finish(phase);
            }
            TransportEvent::Closing | TransportEvent::Closed { .. } | TransportEvent::Error(_) => {
                self.cancel()
            }
            _ => {}
        }
    }
    pub(super) fn observe(
        &mut self,
        route: &str,
        received: Instant,
        event: &StructuredEvent,
    ) -> Option<super::factory_ingress::StartAck> {
        if matches!(event, StructuredEvent::GhSample(_))
            && let Some(p) = &mut self.pending
        {
            p.idle_invalidated = true;
        }
        let StructuredEvent::Reply(message) = event else {
            return None;
        };
        let awaiting = self.pending.as_ref().is_some_and(Pending::live);
        self.reply(route, received, message);
        let p = self.pending.as_ref()?;
        if !awaiting
            || p.local_disconnect.is_some()
            || p.status.phase != TypedPhase::Matched
            || p.status.request_id == 0
            || p.route != route
        {
            return None;
        }
        let (binding, mask) = p.measurement_start?;
        Some(super::factory_ingress::StartAck {
            session: p.session,
            binding,
            route: p.route.clone(),
            mask,
            request: p.status.request_id,
            serial: self.serial,
        })
    }

    // Called immediately after observe() on the same received route. This
    // consumes a dashboard-specific projection exactly once. Ordinary operator,
    // factory and MCP/Lua transactions can never assign this receipt.
    pub(super) fn take_acquired_read(
        &mut self,
        route: &str,
    ) -> Option<(Vec<(String, f64)>, Vec<(String, String)>)> {
        let p = self.pending.as_mut()?;
        if p.status.phase != TypedPhase::Matched
            || p.status.request_id == 0
            || p.route != route
            || p.local_disconnect.is_some()
        {
            return None;
        }
        let read = p.acquisition.take()?;
        read.projection(p.status.value.as_deref()?)
    }

    pub(super) fn pending_measurement_start(
        &self,
        owner: &crate::factory_mpt::Owner,
        request: crate::RequestId,
    ) -> Option<u64> {
        let p = self.pending.as_ref()?;
        (request != 0
            && p.live()
            && p.local_disconnect.is_none()
            && p.status.request_id == request
            && p.session == owner.session
            && p.route == owner.route
            && p.measurement_start
                .is_some_and(|(binding, _)| binding == owner.binding))
        .then_some(self.serial)
    }
    // A newer command, cancellation, reset or local disconnect retires a fence.
    pub(super) fn current_start(&self, ack: &super::factory_ingress::StartAck) -> bool {
        self.serial == ack.serial
            && self.pending.as_ref().is_some_and(|p| {
                p.status.phase == TypedPhase::Matched
                    && p.status.request_id == ack.request
                    && p.local_disconnect.is_none()
                    && p.session == ack.session
                    && p.route == ack.route
                    && p.measurement_start == Some((ack.binding, ack.mask))
            })
    }
    fn reply(&mut self, route: &str, received: Instant, message: &BinaryMessage) {
        let Some(p) = &mut self.pending else { return };
        if !p.live() || p.route != route || received < p.started {
            return;
        }
        // Tail packets stay observable, but only a timely reply received before
        // local disconnect can complete a command after shutdown was requested.
        let observed_at = if let Some(cutoff) = p.local_disconnect {
            if received > cutoff {
                return;
            }
            received
        } else {
            Instant::now()
        };
        if p.status_at(observed_at).phase == TypedPhase::TimedOut {
            self.blocked = true;
            self.rpc_config_uncertain |= p.rpc_config_change.is_some();
            p.finish_at(TypedPhase::TimedOut, observed_at);
            return;
        }
        if let BinaryMessage::UProtocol { payload, .. } = message
            && p.request
                .matcher
                .invalid_mpt_reply(message, self.factory_item)
        {
            p.status.value = Some(payload.clone());
            p.finish_at(TypedPhase::Rejected, observed_at);
            return;
        }
        if let Some(value) = p.request.matcher.rejection(message) {
            self.rpc_config_uncertain |= p.rpc_config_change.is_some();
            p.status.value = Some(value);
            p.finish_at(TypedPhase::Rejected, observed_at);
            return;
        }
        if let Some(reply) = p.request.matcher.matches(message) {
            let phase = if p.request.matcher.is_status()
                && reply.value.first().is_some_and(|value| *value != 0)
            {
                TypedPhase::Rejected
            } else {
                TypedPhase::Matched
            };
            p.status.value = Some(reply.value);
            if phase == TypedPhase::Matched {
                if let Some(next) = p.rpc_config_change {
                    self.rpc_config_count = next;
                }
                // The SDK replaces the full registration mask and clears
                // both opened and target masks on a successful 0x10.
                if let Some(mode) = p.mode_change {
                    self.gh3220_mode = Some(mode);
                    self.sampling_mask = None;
                }
                if let Some(next) = p.sampling_change {
                    self.sampling_mask = next;
                }
                if p.factory_stop || p.factory_change.is_some() {
                    self.factory_item = None;
                } else if let Some(item) = p.factory_start {
                    self.factory_item = Some(item);
                }
                if let Some(active) = p.factory_change {
                    self.factory_active = active;
                    self.factory_ready = Some(
                        Instant::now() + Duration::from_millis(if active { 300 } else { 200 }),
                    );
                }
            }
            p.finish_at(phase, observed_at);
        }
    }
}
impl AppService {
    pub fn prepare_typed(
        &mut self,
        binding: StreamBinding,
        id: &str,
        kind: Option<u8>,
    ) -> Result<TypedPreview, Error> {
        self.prepare_command(binding, id, kind, None, None)
    }

    /// Eligibility follows the open hardware binding, never a port name.
    pub fn can_prepare_gh3220(&self, binding: StreamBinding) -> bool {
        binding.protocol.id == "gh-uprotocol" && self.open_protocol_binding(binding)
    }

    pub fn can_prepare_gh_rpc(&self, binding: StreamBinding) -> bool {
        binding.protocol.id == "gh-rpc" && self.open_protocol_binding(binding)
    }

    fn open_protocol_binding(&self, binding: StreamBinding) -> bool {
        self.mode == ServiceMode::Hardware
            && self.stream_binding(binding.device_id).ok() == Some(binding)
            && self
                .session_key(binding.device_id)
                .and_then(|key| self.live_session(key))
                .is_some_and(|s| s.state == TransportState::Open)
    }

    /// Last acknowledged 0x10 in this binding, not a device readback.
    pub fn gh3220_acknowledged_mode(&self, binding: StreamBinding) -> Option<(u8, u32)> {
        if !self.can_prepare_gh3220(binding) {
            return None;
        }
        self.protocol_history(binding)
            .ok()?
            .transactions
            .gh3220_mode
    }

    /// Only the most recent typed 25 transaction can attest to an idle mask.
    /// A sample, external write, rebind or subsequent request consumes that evidence.
    pub fn gh3220_idle_confirmed(&self, binding: StreamBinding) -> bool {
        if !self.can_prepare_gh3220(binding) {
            return false;
        }
        self.protocol_history(binding).is_ok_and(|h| {
            let tx = &h.transactions;
            !tx.busy()
                && !tx.factory_active
                && tx.sampling_mask.is_none()
                && tx.pending.as_ref().is_some_and(|p| {
                    p.status.id == "gh3220.opened_func"
                        && p.status.phase == TypedPhase::Matched
                        && p.status.value.as_deref() == Some(&[0; 5][..])
                        && !p.idle_invalidated
                        && p.local_disconnect.is_none()
                        && p.started.elapsed() < Duration::from_secs(60)
                })
        })
    }

    pub fn gh3220_started_mask(&self, binding: StreamBinding) -> Option<u32> {
        if !self.can_prepare_gh3220(binding) {
            return None;
        }
        self.protocol_history(binding)
            .ok()?
            .transactions
            .sampling_mask
    }

    // Runs use whole elapsed milliseconds. A rounded tick can reach the
    // nominal delay before the exact Instant enforced by the typed sender.
    // Defer only known time gates. Other errors must reach submission.
    pub(crate) fn factory_dispatch_ready(&self, binding: StreamBinding) -> bool {
        let Ok(h) = self.protocol_history(binding) else {
            return true;
        };
        let now = Instant::now();
        h.last_command
            .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_millis(100))
            && h.transactions
                .factory_ready
                .is_none_or(|deadline| now >= deadline)
    }
    pub fn gh3220_factory_active(&self, binding: StreamBinding) -> bool {
        self.can_prepare_gh3220(binding)
            && self
                .protocol_history(binding)
                .is_ok_and(|h| h.transactions.factory_active)
    }

    fn validate_gh3220_operation(
        &self,
        binding: StreamBinding,
        command: &Gh3220Command,
    ) -> Result<(), Error> {
        use Gh3220Command::*;
        let tx = &self.protocol_history(binding)?.transactions;
        if tx.factory_ready.is_some_and(|ready| Instant::now() < ready) {
            return Err(Error::InvalidConfiguration(
                "factory mode is settling; try again shortly".into(),
            ));
        }
        let mpt_action = matches!(
            command,
            MptExit | MptStart { .. } | MptResult | MptStop | MptStatus
        );
        if mpt_action != tx.factory_active {
            return Err(Error::InvalidConfiguration(
                if tx.factory_active {
                    "exit factory mode first"
                } else {
                    "enter factory mode first"
                }
                .into(),
            ));
        }
        if matches!(command, MptResult) && tx.factory_item.is_none() {
            return Err(denied());
        }
        if matches!(command, LinkCheck | LoadRegList { .. }) && !self.gh3220_idle_confirmed(binding)
        {
            return Err(Error::InvalidConfiguration(
                "query opened functions and confirm idle first".into(),
            ));
        }
        if matches!(command, MptEnter | ChipCtrl { .. }) && tx.sampling_mask.is_some() {
            return Err(Error::InvalidConfiguration("stop sampling first".into()));
        }
        // Devices can be sampling before the host connects. The device
        // decides which function combinations and transitions are valid.
        Ok(())
    }

    pub fn prepare_gh3220(
        &mut self,
        binding: StreamBinding,
        command: &Gh3220Command,
    ) -> Result<TypedPreview, Error> {
        if !self.can_prepare_gh3220(binding) {
            return Err(denied());
        }
        self.validate_gh3220_operation(binding, command)?;
        self.prepare_command(binding, command.id(), None, Some(command), None)
    }

    pub fn gh_rpc_config_requires_reconnect(&self, binding: StreamBinding) -> bool {
        binding.protocol.id == "gh-rpc"
            && self.protocol_history(binding).is_ok_and(|h| {
                let tx = &h.transactions;
                tx.rpc_config_uncertain
                    || tx.pending.as_ref().is_some_and(|p| {
                        p.rpc_config_change.is_some() && p.status().phase == TypedPhase::TimedOut
                    })
            })
    }

    pub fn gh_rpc_config_count(&self, binding: StreamBinding) -> Option<usize> {
        if !self.can_prepare_gh_rpc(binding) {
            return None;
        }
        let tx = &self.protocol_history(binding).ok()?.transactions;
        if tx.rpc_config_uncertain {
            return None;
        }
        tx.rpc_config_count
    }

    // None: regular command. Some(None): close the download sequence.
    // Some(Some(n)): the next acknowledged number of staged register pairs.
    fn validate_rpc_operation(
        &self,
        binding: StreamBinding,
        command: &GhRpcCommand,
    ) -> Result<Option<Option<usize>>, Error> {
        use GhRpcCommand::*;
        let tx = &self.protocol_history(binding)?.transactions;
        // The wire codec supports offline fixtures for these operations.
        // Neither bit-field semantics nor the unacknowledged power transition
        // is verified for live dispatch, even through direct Rust callers.
        if matches!(command, BitWrite { .. } | LowPower { .. })
            || matches!(command, StopAll) && !tx.factory_rpc_internal
            || matches!(command, WorkMode { mode } if !matches!(mode, 0 | 2) || tx.sampling_mask.is_some())
        {
            return Err(denied());
        }
        if matches!(command, WorkMode { .. }) {
            self.require_idle_csv(binding.device_id)?;
        }
        if tx.rpc_config_uncertain {
            return Err(Error::InvalidConfiguration(
                "configuration transfer did not finish; reconnect the device".into(),
            ));
        }
        // Consume secure SEND IDs exactly once, leaving room for completion
        // before opening a batch sequence or accepting more data.
        if matches!(command, DownloadBegin) && tx.invoke > 252
            || matches!(command, RegList { .. }) && tx.invoke > 253
        {
            return Err(rpc_invoke_exhausted());
        }
        match (command, tx.rpc_config_count) {
            (DownloadBegin, None) => Ok(Some(Some(0))),
            (RegList { regs }, Some(count))
                if (1..=50).contains(&regs.len()) && count + regs.len() <= 300 =>
            {
                Ok(Some(Some(count + regs.len())))
            }
            (DownloadEnd, Some(1..=300)) => Ok(Some(None)),
            (DownloadBegin | RegList { .. } | DownloadEnd, _) => Err(Error::InvalidConfiguration(
                "configuration requires begin, validated batches (up to 300 pairs), then end"
                    .into(),
            )),
            (_, Some(_)) => Err(Error::InvalidConfiguration(
                "finish the configuration transfer before issuing other commands".into(),
            )),
            _ => Ok(None),
        }
    }

    pub fn prepare_gh_rpc(
        &mut self,
        binding: StreamBinding,
        command: &GhRpcCommand,
    ) -> Result<TypedPreview, Error> {
        if !self.can_prepare_gh_rpc(binding) {
            return Err(denied());
        }
        self.validate_rpc_operation(binding, command)?;
        self.prepare_command(binding, command.id(), None, None, Some(command))
    }

    fn prepare_command(
        &mut self,
        binding: StreamBinding,
        id: &str,
        kind: Option<u8>,
        gh3220: Option<&Gh3220Command>,
        gh_rpc: Option<&GhRpcCommand>,
    ) -> Result<TypedPreview, Error> {
        let profile = self.bound_profile(binding)?;
        let route = self.protocol_route(binding)?;
        let session = self.session_key(binding.device_id).ok_or_else(denied)?;
        self.reject_lua_typed(session)?;
        if !self
            .live_session(session)
            .is_some_and(|v| v.state == TransportState::Open)
        {
            return Err(denied());
        }
        let tx = &mut self.checked_stream(binding)?.history.transactions;
        tx.serial += 1;
        if tx.busy() || (gh3220.is_none() && tx.factory_active) {
            return Err(denied());
        }
        let uses_rpc_invoke =
            gh_rpc.is_some_and(|command| !command.is_call() && command.expects_reply());
        let invoke = if uses_rpc_invoke {
            tx.invoke.checked_add(1).ok_or_else(rpc_invoke_exhausted)?
        } else {
            1 // Unused by CALL/publish and the four GH3220 queries.
        };
        let serial = tx.serial;
        let request = match (gh3220, gh_rpc) {
            (Some(command), None) => capabilities::preview_gh3220(&profile, command),
            (None, Some(command)) => capabilities::preview_gh_rpc(&profile, command, invoke),
            (None, None) => capabilities::preview(&profile, id, kind, invoke),
            _ => return Err(denied()),
        }
        .map_err(Error::InvalidConfiguration)?;
        Ok(TypedPreview {
            binding,
            session,
            route,
            revision: profile.revision,
            owner: self.connections[&binding.device_id].generation(),
            issued: Instant::now(),
            serial,
            id: id.into(),
            kind,
            invoke,
            uses_rpc_invoke,
            gh3220: gh3220.cloned(),
            gh_rpc: gh_rpc.cloned(),
            request,
        })
    }
    /// Dashboard read-only acquisition. This shares the existing typed
    /// transaction guard and wire matcher exactly; no new control authority.
    pub fn submit_typed_acquisition(&mut self, ticket: TypedPreview) -> Result<RequestId, Error> {
        use super::acquired::{AcquiredRead, RegisterRead};
        let read = match (&ticket.gh3220, &ticket.gh_rpc) {
            (Some(Gh3220Command::RegRead { addr, count }), None) => {
                AcquiredRead::Register(RegisterRead::Gh3220 {
                    addr: *addr,
                    count: *count,
                })
            }
            (None, Some(GhRpcCommand::RegRead { addr, count })) => {
                AcquiredRead::Register(RegisterRead::Gh3036 {
                    addr: *addr,
                    count: *count,
                })
            }
            (Some(Gh3220Command::LinkCheck), None) => AcquiredRead::Gh3220Link,
            (None, Some(GhRpcCommand::LinkStatus { kind })) => {
                AcquiredRead::Gh3036Link { kind: *kind }
            }
            (None, Some(GhRpcCommand::Version { kind })) => {
                AcquiredRead::Gh3036Version { kind: *kind }
            }
            (None, None) if ticket.id == "gh3220.opened_func" && ticket.kind.is_none() => {
                AcquiredRead::Gh3220Opened
            }
            (None, None) if ticket.id == "gh3220.version" => AcquiredRead::Gh3220Version {
                kind: ticket.kind.ok_or_else(denied)?,
            },
            _ => return Err(denied()),
        };
        let b = ticket.binding;
        let key = ticket.session;
        if self.lua_owns_session(key) {
            return Err(denied());
        }
        let request = self.submit_typed(ticket)?;
        let pending = self
            .checked_stream(b)?
            .history
            .transactions
            .pending
            .as_mut()
            .ok_or_else(denied)?;
        if pending.status.request_id != request || pending.session != key {
            return Err(denied());
        }
        pending.acquisition = Some(read);
        Ok(request)
    }

    pub fn submit_typed(&mut self, ticket: TypedPreview) -> Result<RequestId, Error> {
        self.reject_lua_typed(ticket.session)?;
        if self.automation.active(ticket.session) {
            return Err(Error::Operation("automation busy".into()));
        }
        let b = ticket.binding;
        let profile = self.bound_profile(b)?;
        let mut rpc_config_change = None;
        let expected = match (&ticket.gh3220, &ticket.gh_rpc) {
            (Some(command), None) if self.can_prepare_gh3220(b) => {
                self.validate_gh3220_operation(b, command)?;
                capabilities::preview_gh3220(&profile, command)
            }
            (None, Some(command)) if self.can_prepare_gh_rpc(b) => {
                rpc_config_change = self.validate_rpc_operation(b, command)?;
                capabilities::preview_gh_rpc(&profile, command, ticket.invoke)
            }
            (None, None) if b.protocol.id == "gh-uprotocol" => {
                capabilities::preview(&profile, &ticket.id, ticket.kind, ticket.invoke)
            }
            _ => return Err(denied()),
        }
        .map_err(Error::InvalidConfiguration)?;
        if !Arc::ptr_eq(&self.connections[&b.device_id].generation(), &ticket.owner)
            || profile.revision != ticket.revision
            || self.session_key(b.device_id) != Some(ticket.session)
            || self.protocol_route(b)? != ticket.route
            || ticket.is_expired()
            || !self
                .live_session(ticket.session)
                .is_some_and(|v| v.state == TransportState::Open)
            || expected != ticket.request
        {
            return Err(denied());
        }
        #[cfg(feature = "ble-native")]
        self.require_live_routes(b, ticket.session)?;
        let stream = self.checked_stream(b)?;
        let tx = &mut stream.history.transactions;
        if tx.serial != ticket.serial || tx.busy() || ticket.issued < stream.boundary {
            return Err(denied());
        }
        tx.serial += 1;
        if stream
            .history
            .last_command
            .is_some_and(|t| t.elapsed() < Duration::from_millis(100))
        {
            return Err(denied());
        }
        let started = Instant::now();
        stream.history.last_command = Some(started);
        if ticket.uses_rpc_invoke {
            // Do not reuse an invoke byte on one live stream, including after a
            // rebind; otherwise a late final reply could validate a newer send.
            tx.invoke = ticket.invoke;
        }
        let bytes = ticket.request.bytes.clone();

        // Register before enqueue. Transport notifications cannot be pumped until
        // this exclusive borrow returns, including a reply racing TX completion.
        tx.pending = Some(Pending {
            idle_invalidated: false,
            observed: OnceLock::new(),
            diagnostic: OnceLock::new(),
            session: ticket.session,
            route: ticket.route,
            started,
            local_disconnect: None,
            mode_change: match ticket.gh3220 {
                Some(Gh3220Command::WorkMode { mode, mask }) => Some((mode, mask)),
                _ => None,
            },
            measurement_start: match (&ticket.gh3220, &ticket.gh_rpc) {
                // F0/GH3220 and TEST1/GH3036 only, not combined sampling.
                (Some(Gh3220Command::Start { mask: 1, .. }), _) => Some((b, 1)),
                (_, Some(GhRpcCommand::Switch { mask: 64, on: true })) => Some((b, 64)),
                _ => None,
            },
            sampling_change: match ticket.gh3220 {
                Some(Gh3220Command::Start { mask, .. }) => {
                    Some(Some(tx.sampling_mask.unwrap_or_default() | mask))
                }
                Some(Gh3220Command::Stop { mask }) => {
                    Some(tx.sampling_mask.map(|m| m & !mask).filter(|&m| m != 0))
                }
                _ => match &ticket.gh_rpc {
                    Some(GhRpcCommand::Switch { mask, on: true }) => {
                        Some(Some(tx.sampling_mask.unwrap_or_default() | *mask))
                    }
                    Some(GhRpcCommand::Switch { mask, on: false }) => {
                        Some(tx.sampling_mask.map(|m| m & !*mask).filter(|&m| m != 0))
                    }
                    // A zero-mask STOP ACK does not establish that TEST1 stopped.
                    _ => None,
                },
            },
            factory_start: match ticket.gh3220 {
                Some(Gh3220Command::MptStart { item }) => Some(item),
                _ => None,
            },
            factory_stop: matches!(ticket.gh3220, Some(Gh3220Command::MptStop)),
            factory_change: match &ticket.gh3220 {
                Some(Gh3220Command::MptEnter) => Some(true),
                Some(Gh3220Command::MptExit) => Some(false),
                _ => None,
            },
            rpc_config_change,
            request: ticket.request,
            acquisition: None,
            status: TypedStatus {
                id: ticket.id,
                request_id: 0,
                phase: TypedPhase::Queued,
                elapsed_ms: 0,
                value: None,
            },
        });
        let request = self.checked_stream(b)?.protocol_request(bytes);
        let sent = self.devices.send_request(ticket.session, request);
        let tx = &mut self.checked_stream(b)?.history.transactions;
        let p = tx.pending.as_mut().ok_or_else(denied)?;
        match sent {
            Ok(id) => {
                // A rejected new attempt cannot inherit the preceding item's result.
                if p.factory_start.is_some() {
                    tx.factory_item = None;
                }
                p.status.request_id = id;
                Ok(id)
            }
            Err(e) => {
                p.finish(TypedPhase::Failed);
                // A transport error after beginning a multi-request operation
                // cannot be treated as verified device rollback.
                let config_step = p.rpc_config_change.is_some();
                if config_step {
                    self.checked_stream(b)?
                        .history
                        .transactions
                        .rpc_config_uncertain = true;
                }
                Err(e)
            }
        }
    }
    #[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
    pub fn mcp_gh_rpc_link_status_is_current(
        &self,
        binding: StreamBinding,
        key: SessionKey,
    ) -> bool {
        binding.transport == TransportType::Serial
            && binding.device_id == key.session_id
            && self.session_key(binding.device_id) == Some(key)
            && self.can_prepare_gh_rpc(binding)
    }

    #[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
    fn mcp_gh_rpc_link_status_identity(
        &self,
        binding: StreamBinding,
        key: SessionKey,
    ) -> Option<McpGhRpcQueryIdentity> {
        if !self.mcp_gh_rpc_link_status_is_current(binding, key) {
            return None;
        }
        Some(McpGhRpcQueryIdentity {
            binding,
            key,
            owner: self.connections.get(&binding.device_id)?.generation(),
            profile_revision: self.bound_profile(binding).ok()?.revision,
            route: self.protocol_route(binding).ok()?,
        })
    }

    /// Mint a one-use receipt for a local prompt, without preparing or sending a
    /// protocol command. The UI owns pairing, prompt state and pipe liveness.
    #[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
    pub fn request_mcp_gh_rpc_link_status(
        &self,
        binding: StreamBinding,
        key: SessionKey,
    ) -> Result<McpGhRpcLinkStatusConsent, McpGhRpcQueryRefusal> {
        use McpGhRpcQueryRefusal::{Expired, Stale};
        let identity = self
            .mcp_gh_rpc_link_status_identity(binding, key)
            .ok_or(Stale)?;
        let issued = Instant::now();
        Ok(McpGhRpcLinkStatusConsent {
            identity,
            issued,
            expires: issued
                .checked_add(MCP_GH_RPC_QUERY_DECISION)
                .ok_or(Expired)?,
        })
    }

    /// Only the trusted native UI calls this immediately after the operator
    /// approves an exact still-live prompt. Success is local queue admission,
    /// never proof of transmission or any device response. Denial drops the
    /// receipt; it cannot be retried after any result.
    #[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
    pub fn approve_mcp_gh_rpc_link_status(
        &mut self,
        consent: McpGhRpcLinkStatusConsent,
    ) -> Result<(), McpGhRpcQueryRefusal> {
        let binding = consent.consume(Instant::now(), |binding, key| {
            self.mcp_gh_rpc_link_status_identity(binding, key)
        })?;
        self.queue_fixed_mcp_gh_rpc_link_status(binding)
    }

    #[cfg(any(test, all(windows, feature = "mcp-local-dev")))]
    fn queue_fixed_mcp_gh_rpc_link_status(
        &mut self,
        binding: StreamBinding,
    ) -> Result<(), McpGhRpcQueryRefusal> {
        use McpGhRpcQueryRefusal::{Busy, Stale, Unavailable};
        let key = self.session_key(binding.device_id).ok_or(Stale)?;
        let history = self.protocol_history(binding).map_err(|_| Stale)?;
        let tx = &history.transactions;
        if tx.busy()
            || tx.rpc_config_count.is_some()
            || tx.factory_active
            || self.automation.active(key)
            || history
                .last_command
                .is_some_and(|t| t.elapsed() < Duration::from_millis(100))
        {
            return Err(Busy);
        }
        let prepared = self
            .prepare_gh_rpc(binding, &GhRpcCommand::LinkStatus { kind: 0 })
            .map_err(|_| Unavailable)?;
        self.submit_typed(prepared)
            .map(|_| ())
            .map_err(|_| Unavailable)
    }

    pub fn typed_status(&self, binding: StreamBinding) -> Option<TypedStatus> {
        if let Ok(history) = self.protocol_history(binding) {
            return history.transactions.pending.as_ref().map(|pending| {
                let status = pending.status();
                // This is an observed status, not a protocol-state transition.
                // A timely queued reply may still complete during local close.
                pending.report_observation(&status.phase);
                status
            });
        }
        self.retired_queries
            .iter()
            .rev()
            .find(|(b, _)| *b == binding)
            .map(|(_, s)| s.clone())
    }
    pub fn cancel_typed(&mut self, binding: StreamBinding) -> Result<(), Error> {
        if let Some(key) = self.session_key(binding.device_id) {
            self.reject_lua_typed(key)?;
        }
        self.checked_stream(binding)?.history.transactions.cancel();
        Ok(())
    }
    pub(in crate::app_service) fn retire_query(&mut self, id: DeviceId) {
        if let Ok(b) = self.stream_binding(id)
            && let Ok(stream) = self.checked_stream(b)
        {
            stream.history.transactions.cancel();
            if let Some(p) = stream.history.transactions.pending.as_ref() {
                let status = p.status();
                if self.retired_queries.len() >= 64 {
                    self.retired_queries.pop_front();
                }
                self.retired_queries.push_back((b, status));
            }
        }
    }
}

#[cfg(test)]
mod protocol_transaction {
    use super::*;
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
    };
    fn connect(protocol: &str) -> (AppService, StreamBinding, TcpStream) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let mut app = AppService::new();
        let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
        let (peer, _) = listener.accept().unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        let binding = app
            .bind_protocol(app.stream_binding(id).unwrap(), protocol, 1, None)
            .unwrap();
        (app, binding, peer)
    }
    fn wait(app: &mut AppService, until: impl Fn(&AppService) -> bool) {
        let end = Instant::now() + Duration::from_secs(3);
        while !until(app) {
            assert!(Instant::now() < end);
            app.pump();
            thread::sleep(Duration::from_millis(2));
        }
    }
    #[test]
    fn gh_acquisition_only_projects_exact_matched_register_reply() {
        use crate::dashboard::{Feed, Field, Group, Value};
        let (mut app, b, mut peer) = connect("gh-uprotocol");
        let cmd = Gh3220Command::RegRead {
            addr: 0x1234,
            count: 2,
        };
        let expected_fields = [
            Field::Signal("gh3220.reg.1234.0"),
            Field::Signal("gh3220.reg.1234.1"),
        ];
        let mut feed = Feed::attach(&app, b).unwrap();
        for dashboard in [false, true] {
            let ticket = app.prepare_gh3220(b, &cmd).unwrap();
            let wire = ticket.bytes().to_vec();
            let request = if dashboard {
                app.submit_typed_acquisition(ticket)
            } else {
                app.submit_typed(ticket)
            }
            .unwrap();
            let mut rx = vec![0; wire.len()];
            peer.read_exact(&mut rx).unwrap();
            assert_eq!(rx, wire);
            // Wrong address must not match, even if opcode and word count match.
            let wrong =
                janus_protocols::gh3220::encode_command(3, &[0, 2, 0x12, 0x35, 0xab, 0xcd, 0, 0])
                    .unwrap();
            peer.write_all(&wrong).unwrap();
            thread::sleep(Duration::from_millis(15));
            app.pump();
            assert_ne!(app.typed_status(b).unwrap().phase, TypedPhase::Matched);
            let reply =
                janus_protocols::gh3220::encode_command(3, &[0, 2, 0x12, 0x34, 0xab, 0xcd, 0, 0])
                    .unwrap();
            peer.write_all(&reply).unwrap();
            wait(&mut app, |a| {
                a.typed_status(b)
                    .is_some_and(|s| s.request_id == request && s.phase == TypedPhase::Matched)
            });
            assert!(feed.refresh(&app));
            assert_eq!(feed.rows().count(), usize::from(dashboard));
            if dashboard {
                // Duplicate wire reply is not another data sample.
                peer.write_all(&reply).unwrap();
                thread::sleep(Duration::from_millis(20));
                app.pump();
                assert!(feed.refresh(&app));
                assert_eq!(feed.rows().count(), 1);
                assert_eq!(
                    feed.recent_samples(Group::Generic, &expected_fields, 4)[0].values,
                    vec![Some(Value::Number(43981.0)), Some(Value::Number(0.0))]
                );
            }
            thread::sleep(Duration::from_millis(110));
        }
    }

    #[test]
    fn gh_rpc_acquisition_register_reply_preserves_word_endian() {
        use crate::dashboard::{Feed, Field, Group, Value};
        let (mut app, b, mut peer) = connect("gh-rpc");
        let cmd = GhRpcCommand::RegRead {
            addr: 0x1234,
            count: 2,
        };
        let ticket = app.prepare_gh_rpc(b, &cmd).unwrap();
        let wire = ticket.bytes().to_vec();
        let request = app.submit_typed_acquisition(ticket).unwrap();
        let mut rx = vec![0; wire.len()];
        peer.read_exact(&mut rx).unwrap();
        assert_eq!(rx, wire);
        let key = b"GH3X_RegsReadCmd";
        let mut frame = vec![0xaa, 0x11, 0, 0x9e, key.len() as u8];
        frame.extend(key);
        frame.extend([0x65, 2, 0xcd, 0xab, 0, 0]);
        frame[2] = (frame.len() - 3) as u8;
        frame.push(frame[3..].iter().copied().fold(0, u8::wrapping_add));
        peer.write_all(&frame).unwrap();
        wait(&mut app, |a| {
            a.typed_status(b)
                .is_some_and(|s| s.request_id == request && s.phase == TypedPhase::Matched)
        });
        let feed = Feed::attach(&app, b).unwrap();
        let fields = [
            Field::Signal("gh3036.reg.1234.0"),
            Field::Signal("gh3036.reg.1234.1"),
        ];
        assert_eq!(feed.rows().count(), 1);
        assert_eq!(
            feed.recent_samples(Group::Generic, &fields, 4)[0].values,
            vec![Some(Value::Number(43981.0)), Some(Value::Number(0.0))]
        );
    }

    #[test]
    fn gh3220_idle_required_before_link_or_load() {
        let (mut app, b, _peer) = connect("gh-uprotocol");
        for command in [
            Gh3220Command::LinkCheck,
            Gh3220Command::LoadRegList {
                regs: vec![(0x1234, 0xabcd)],
            },
        ] {
            assert!(app.prepare_gh3220(b, &command).is_err());
        }
    }
    fn confirm_idle(app: &mut AppService, b: StreamBinding, peer: &mut TcpStream) {
        let q = app.prepare_typed(b, "gh3220.opened_func", None).unwrap();
        app.submit_typed(q).unwrap();
        let mut wire = [0; 6];
        peer.read_exact(&mut wire).unwrap();
        peer.write_all(&janus_protocols::gh3220::encode_command(0x25, &[0; 5]).unwrap())
            .unwrap();
        wait(app, |a| a.gh3220_idle_confirmed(b));
        thread::sleep(Duration::from_millis(110));
    }

    #[test]
    fn gh3220_idle_snapshot_expires_and_is_revoked_before_submission() {
        for reason in ["sample", "age", "external"] {
            let (mut app, b, mut peer) = connect("gh-uprotocol");
            confirm_idle(&mut app, b, &mut peer);
            let ticket = app.prepare_gh3220(b, &Gh3220Command::LinkCheck).unwrap();
            match reason {
                "sample" => {
                    let sample = janus_protocols::gh3220::encode_command(
                        11,
                        &[1, 0, 0, 0, 0, 1, 0, 6, 7, 0, 1, 2, 3, 0],
                    )
                    .unwrap();
                    peer.write_all(&sample).unwrap();
                    wait(&mut app, |a| a.protocol_summary(b).unwrap().records == 1);
                }
                "age" => {
                    app.checked_stream(b)
                        .unwrap()
                        .history
                        .transactions
                        .pending
                        .as_mut()
                        .unwrap()
                        .started -= Duration::from_secs(60)
                }
                _ => {
                    app.send(b.device_id, b"marker").unwrap();
                }
            }
            assert!(!app.gh3220_idle_confirmed(b), "{reason}");
            assert!(app.submit_typed(ticket).is_err());
        }
    }

    #[test]
    fn gh3220_link_and_table_cannot_consume_another_sessions_success() {
        use janus_protocols::gh3220::encode_command;
        for command in [
            Gh3220Command::LinkCheck,
            Gh3220Command::LoadRegList {
                regs: vec![(0x234, 0xabcd)],
            },
        ] {
            let (mut app, b, mut peer) = connect("gh-uprotocol");
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let id = app.connect_tcp(listener.local_addr().unwrap()).unwrap();
            let (mut other, _) = listener.accept().unwrap();
            let second = app
                .bind_protocol(app.stream_binding(id).unwrap(), "gh-uprotocol", 1, None)
                .unwrap();
            confirm_idle(&mut app, b, &mut peer);
            assert!(app.prepare_gh3220(second, &command).is_err());
            let p = app.prepare_gh3220(b, &command).unwrap();
            let mut bytes = vec![0; p.bytes().len()];
            app.submit_typed(p).unwrap();
            peer.read_exact(&mut bytes).unwrap();
            // A subsequent version reply on the same second stream fences its
            // preceding status before the real target returns a rejection.
            let q = version(&mut app, second);
            app.submit_typed(q).unwrap();
            other
                .write_all(&[encode_command(bytes[2], &[0]).unwrap(), wire(1)].concat())
                .unwrap();
            wait(&mut app, |a| {
                a.typed_status(second).unwrap().phase == TypedPhase::Matched
            });
            assert!(app.typed_status(b).unwrap().value.is_none());
            peer.write_all(&encode_command(bytes[2], &[1]).unwrap())
                .unwrap();
            wait(&mut app, |a| {
                a.typed_status(b).unwrap().phase == TypedPhase::Rejected
            });
        }
    }
    #[test]
    fn gh3220_link_and_table_reject_wrong_route_echo_and_late_status() {
        for command in [
            Gh3220Command::LinkCheck,
            Gh3220Command::LoadRegList {
                regs: vec![(0x234, 0xabcd)],
            },
        ] {
            let (mut app, b, mut peer) = connect("gh-uprotocol");
            confirm_idle(&mut app, b, &mut peer);
            let ticket = app.prepare_gh3220(b, &command).unwrap();
            let cmd = ticket.bytes()[2];
            let echo = BinaryMessage::UProtocol {
                cmd,
                payload: ticket.bytes()[4..ticket.bytes().len() - 1].to_vec(),
            };
            app.submit_typed(ticket).unwrap();
            let tx = &mut app.checked_stream(b).unwrap().history.transactions;
            let msg = BinaryMessage::UProtocol {
                cmd,
                payload: vec![0],
            };
            tx.reply("other", Instant::now(), &msg);
            tx.reply("tcp/rx", Instant::now() - Duration::from_secs(1), &msg);
            tx.reply("tcp/rx", Instant::now(), &echo);
            assert!(tx.pending.as_ref().unwrap().live());
            tx.pending.as_mut().unwrap().started -= Duration::from_secs(3);
            tx.reply("tcp/rx", Instant::now(), &msg);
            assert_eq!(app.typed_status(b).unwrap().phase, TypedPhase::TimedOut);
            assert!(app.prepare_typed(b, "gh3220.opened_func", None).is_err());
        }
    }

    fn version(app: &mut AppService, b: StreamBinding) -> TypedPreview {
        app.prepare_typed(b, "gh3220.version", Some(1)).unwrap()
    }
    fn wire(kind: u8) -> Vec<u8> {
        janus_protocols::gh3220::encode_command(0x19, &[kind, 1, 42]).unwrap()
    }
    #[test]
    fn mcp_fixed_link_status_does_not_admit_actual_tcp_or_forged_uart_identity() {
        let (app, binding, peer) = connect("gh-rpc");
        let exact = app.session_key(binding.device_id).unwrap();
        assert!(matches!(
            app.request_mcp_gh_rpc_link_status(binding, exact),
            Err(McpGhRpcQueryRefusal::Stale)
        ));
        let uart_claim = StreamBinding {
            transport: TransportType::Serial,
            ..binding
        };
        assert!(matches!(
            app.request_mcp_gh_rpc_link_status(uart_claim, exact),
            Err(McpGhRpcQueryRefusal::Stale)
        ));
        let stale = SessionKey {
            epoch: exact.epoch + 1,
            ..exact
        };
        assert!(matches!(
            app.request_mcp_gh_rpc_link_status(uart_claim, stale),
            Err(McpGhRpcQueryRefusal::Stale)
        ));
        assert!(app.typed_status(binding).is_none());
        assert_eq!(app.devices_stats(binding.device_id).unwrap().1, 0);
        peer.set_nonblocking(true).unwrap();
        assert_eq!(
            (&peer).read(&mut [0]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn mcp_fixed_link_status_receipt_expires_and_matches_every_identity_part() {
        let (mut app, current, peer) = connect("gh-rpc");
        let key = app.session_key(current.device_id).unwrap();
        let owner = app.connections[&current.device_id].generation();
        let route = app.protocol_route(current).unwrap();
        let profile_revision = app.bound_profile(current).unwrap().revision;
        let issue = Instant::now();
        let expires = issue + MCP_GH_RPC_QUERY_DECISION;
        // Synthetic identity to isolate the reducer checks; never insert or
        // relabel an actual connection as UART or invoke the dispatcher here.
        let binding = StreamBinding {
            transport: TransportType::Serial,
            ..current
        };
        let identity = || McpGhRpcQueryIdentity {
            binding,
            key,
            owner: owner.clone(),
            profile_revision,
            route: route.clone(),
        };
        let receipt = || McpGhRpcLinkStatusConsent {
            identity: identity(),
            issued: issue,
            expires,
        };
        assert_eq!(
            receipt().consume(issue, |seen_binding, seen_key| {
                assert_eq!((seen_binding, seen_key), (binding, key));
                Some(identity())
            }),
            Ok(binding)
        );
        for now in [issue - Duration::from_millis(1), expires] {
            assert_eq!(
                receipt().consume(now, |_, _| panic!("expired receipt must not observe")),
                Err(McpGhRpcQueryRefusal::Expired)
            );
        }
        let stale = [
            McpGhRpcQueryIdentity {
                key: SessionKey {
                    epoch: key.epoch + 1,
                    ..key
                },
                ..identity()
            },
            McpGhRpcQueryIdentity {
                binding: StreamBinding {
                    generation: binding.generation + 1,
                    ..binding
                },
                ..identity()
            },
            McpGhRpcQueryIdentity {
                owner: Arc::new(AtomicU64::new(0)),
                ..identity()
            },
            McpGhRpcQueryIdentity {
                profile_revision: profile_revision + 1,
                ..identity()
            },
            McpGhRpcQueryIdentity {
                route: "replacement".into(),
                ..identity()
            },
        ];
        for seen in stale {
            assert_eq!(
                receipt().consume(issue, |_, _| Some(seen)),
                Err(McpGhRpcQueryRefusal::Stale)
            );
        }
        assert_eq!(
            app.approve_mcp_gh_rpc_link_status(receipt()),
            Err(McpGhRpcQueryRefusal::Stale)
        );
        assert!(app.typed_status(current).is_none());
        peer.set_nonblocking(true).unwrap();
        assert_eq!(
            (&peer).read(&mut [0]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn mcp_fixed_link_status_dispatch_emits_exactly_one_known_read_only_call() {
        // Test only the private fixed-command dispatcher over an owned loopback
        // worker. TCP never passes the production UART admission above.
        let (mut app, binding, mut peer) = connect("gh-rpc");
        assert!(app.typed_status(binding).is_none());
        let mut expected = vec![0xaa, 0x11, 0, 0x9e, 20];
        expected.extend_from_slice(b"get_chip_link_status");
        expected.extend_from_slice(&[0x59, 0]);
        expected[2] = (expected.len() - 3) as u8;
        expected.push(expected[3..].iter().copied().fold(0, u8::wrapping_add));
        assert_eq!(app.queue_fixed_mcp_gh_rpc_link_status(binding), Ok(()));
        let mut frame = vec![0; expected.len()];
        peer.read_exact(&mut frame).unwrap();
        assert_eq!(frame, expected);
        let key = app.session_key(binding.device_id).unwrap();
        assert_eq!(app.typed_status(binding).unwrap().id, "gh3036.link_status");
        // The helper returns queued, not status, and never retries an in-flight query.
        assert_eq!(
            app.queue_fixed_mcp_gh_rpc_link_status(binding),
            Err(McpGhRpcQueryRefusal::Busy)
        );
        wait(&mut app, |app| {
            app.live_session(key).unwrap().tx_bytes == expected.len() as u64
        });
        peer.set_nonblocking(true).unwrap();
        assert_eq!(
            peer.read(&mut [0]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn automation_and_protocol_transactions_exclude_each_other_before_submission() {
        let (mut app, b, mut peer) = connect("gh-uprotocol");
        let key = app.session_key(b.device_id).unwrap();
        let start = |app: &mut AppService| {
            app.automation_start(
                key,
                crate::SendRequest::bytes(b"never sent".to_vec()),
                Duration::from_millis(100),
                Some(1),
                true,
                Instant::now(),
            )
        };
        let ticket = version(&mut app, b);
        let run = start(&mut app).unwrap();
        assert!(app.submit_typed(ticket).is_err());
        assert_eq!(app.devices_stats(b.device_id).unwrap().1, 0);
        assert!(app.automation_stop(key, run, Instant::now()));
        let ticket = version(&mut app, b);
        app.submit_typed(ticket.clone()).unwrap();
        assert!(start(&mut app).is_err());
        let mut wire = [0; 6];
        peer.read_exact(&mut wire).unwrap();
        assert_eq!(wire, ticket.bytes());
    }
    #[test]
    fn tx_and_notifications_are_not_ack_and_invalid_previews_never_transmit() {
        let (mut app, b, mut peer) = connect("gh-uprotocol");
        assert!(app.prepare_typed(b, "gh3220.reg_write", None).is_err());
        assert!(app.can_prepare_gh3220(b));
        assert!(
            app.prepare_gh3220(
                b,
                &Gh3220Command::RegRead {
                    addr: 0x1234,
                    count: 1,
                }
            )
            .is_ok()
        );
        assert!(app.prepare_typed(b, "gh3220.version", Some(0xff)).is_err());
        let old = version(&mut app, b);
        let p = version(&mut app, b);
        assert!(app.submit_typed(old).is_err());
        assert_eq!(app.devices_stats(b.device_id).unwrap().1, 0);
        let request_id = app.submit_typed(p.clone()).unwrap();
        assert!(app.submit_typed(p.clone()).is_err());
        assert!(app.send(b.device_id, b"not sent").is_err());
        assert!(app.prepare_typed(b, "gh3220.version", Some(1)).is_err());
        let mut buf = [0; 6];
        peer.read_exact(&mut buf).unwrap();
        assert_eq!(buf, p.bytes());
        let sample = janus_protocols::gh3220::encode_command(
            11,
            &[1, 0, 0, 0, 0, 1, 0, 6, 7, 0, 1, 2, 3, 0],
        )
        .unwrap();
        peer.write_all(&[buf.to_vec(), wire(0xa), sample].concat())
            .unwrap();
        wait(&mut app, |app| {
            app.protocol_summary(b).unwrap().records == 1
        });
        let status = app.typed_status(b).unwrap();
        assert_eq!(status.request_id, request_id);
        assert_eq!(status.phase, TypedPhase::Transmitted);
        assert!(status.value.is_none());
        peer.write_all(&wire(1)).unwrap();
        wait(&mut app, |app| {
            app.typed_status(b).unwrap().phase == TypedPhase::Matched
        });
        assert_eq!(app.typed_status(b).unwrap().value, Some(vec![42]));
        assert_eq!(app.devices_stats(b.device_id).unwrap().1, 6);
    }
    #[test]
    fn mpt_missing_receipts_remain_pending_until_deadline() {
        for (cmd, timeout) in [
            (Gh3220Command::MptStart { item: 0 }, 10000),
            (Gh3220Command::MptStop, 2000),
        ] {
            let (mut app, b, mut peer) = connect("gh-uprotocol");
            app.checked_stream(b)
                .unwrap()
                .history
                .transactions
                .factory_active = true;
            let ticket = app.prepare_gh3220(b, &cmd).unwrap();
            let mut bytes = vec![0; ticket.bytes().len()];
            app.submit_typed(ticket).unwrap();
            peer.read_exact(&mut bytes).unwrap();
            wait(&mut app, |app| {
                app.typed_status(b).unwrap().phase == TypedPhase::Transmitted
            });
            let tx = &mut app.checked_stream(b).unwrap().history.transactions;
            let p = tx.pending.as_ref().unwrap();
            let end = p.started + Duration::from_millis(timeout);
            assert_eq!(
                p.status_at(end - Duration::from_millis(1)).phase,
                TypedPhase::Transmitted
            );
            assert_eq!(p.status_at(end).phase, TypedPhase::TimedOut);
            assert!(tx.busy());
        }
    }
    #[test]
    fn mpt_only_acknowledged_items_own_results() {
        use Gh3220Command::*;
        use TypedPhase::{Matched, Rejected};
        let (mut app, b, mut peer) = connect("gh-uprotocol");
        for (cmd, op, payload, phase, owned) in [
            (MptEnter, 16, vec![0], Matched, false),
            (MptStatus, 131, vec![255, 0], Matched, false),
            (MptStop, 130, vec![1], Rejected, false),
            (MptStart { item: 0 }, 128, vec![42], Rejected, false),
            (MptStart { item: 0 }, 128, vec![0], Matched, true),
            (MptStatus, 131, vec![255, 1], Rejected, true),
            (
                MptResult,
                129,
                vec![2, 4, 1, 0, 2, 0, 3, 0, 4, 0],
                Rejected,
                true,
            ),
            (MptResult, 129, vec![0, 1, 1, 0], Matched, true),
            (MptStart { item: 2 }, 128, vec![1], Rejected, false),
            (MptStart { item: 2 }, 128, vec![0], Matched, true),
            (MptStop, 130, vec![7], Rejected, true),
            (MptStop, 130, vec![0], Matched, false),
        ] {
            let history = &mut app.checked_stream(b).unwrap().history;
            history.last_command = None;
            history.transactions.factory_ready = None;
            let ticket = app.prepare_gh3220(b, &cmd).unwrap();
            assert!(ticket.expects_reply());
            let mut bytes = vec![0; ticket.bytes().len()];
            app.submit_typed(ticket).unwrap();
            peer.read_exact(&mut bytes).unwrap();
            assert_eq!(bytes[2], op);
            peer.write_all(&janus_protocols::gh3220::encode_command(op, &payload).unwrap())
                .unwrap();
            wait(&mut app, |app| app.typed_status(b).unwrap().phase == phase);
            assert_eq!(app.typed_status(b).unwrap().value, Some(payload));
            app.checked_stream(b)
                .unwrap()
                .history
                .transactions
                .factory_ready = None;
            assert_eq!(app.prepare_gh3220(b, &MptResult).is_ok(), owned);
        }
    }
    #[test]
    fn reserved_capture_includes_first_sample_coalesced_with_ack() {
        reserved_capture(false);
    }
    #[test]
    fn reserved_capture_deadline_is_not_an_invalid_response() {
        reserved_capture(true);
    }
    fn reserved_capture(expired: bool) {
        use crate::factory_mpt::Owner;
        use janus_tools::factory::{
            Item,
            profile::{Chip, Profile},
        };
        let profile = Profile::parse(br#"
project: lab
version: "1"
chip: gh3220
compute_mode: app
global: {default_operator: lt, fail_action: stop}
tests:
  chip_init: {mode: 1, enabled: true}
  chip_uid: {mode: 2, enabled: false}
  lpctr: {mode: 16, enabled: true, channels: 1, unit: nA/mA, compute: {min_number: 2, gain_k: 100, led_current_ma: 20}, global_threshold: {operator: present}}
"#, Chip::Gh3220).unwrap();
        let (mut app, b, mut peer) = connect("gh-uprotocol");
        let owner = Owner {
            run_id: 1,
            session: app.session_key(b.device_id).unwrap(),
            binding: b,
            route: app.protocol_route(b).unwrap(),
        };
        let ticket = app
            .prepare_gh3220(
                b,
                &Gh3220Command::Start {
                    mask: 1,
                    slot_en: 0,
                },
            )
            .unwrap();
        let request = app.submit_typed(ticket.clone()).unwrap();

        let h = &mut app.checked_stream(b).unwrap().history;
        assert!(
            h.arm_capture(&owner, Item::Lpctr, request, &profile)
                .is_err()
        );
        h.transactions.factory_reserved = true;
        h.arm_capture(&owner, Item::Lpctr, request, &profile)
            .unwrap();
        assert!(
            h.arm_capture(&owner, Item::Lpctr, request, &profile)
                .is_err()
        );
        let mut wire = vec![0; ticket.bytes().len()];
        peer.read_exact(&mut wire).unwrap();
        let sample = |n| {
            janus_protocols::gh3220::encode_command(
                11,
                &[0, 0, 0, 0, 0, 1, 0, 6, n, 0, 129, 0, 0, 0],
            )
            .unwrap()
        };
        let ack = janus_protocols::gh3220::encode_command(12, &[0]).unwrap();
        peer.write_all(
            &[
                sample(90),
                ack,
                sample(1),
                if expired { vec![] } else { sample(2) },
            ]
            .concat(),
        )
        .unwrap();
        wait(&mut app, |app| {
            app.typed_status(b).unwrap().phase == TypedPhase::Matched
        });
        let h = &mut app.checked_stream(b).unwrap().history;
        let stale = Owner {
            run_id: 2,
            ..owner.clone()
        };
        assert!(h.retire_capture(&stale).is_none());
        if expired {
            let stamp = h.ingress.stamp(b.device_id, b.generation, u64::MAX);
            let Session::Structured(mut decoder) =
                janus_protocols::session::SessionRegistry::open("gh-uprotocol", 1, None).unwrap()
            else {
                panic!()
            };
            let event = decoder
                .feed(&sample(2))
                .into_iter()
                .find(|e| matches!(e, StructuredEvent::GhSample(_)))
                .unwrap();
            h.capture_raw(stamp, &owner.route, &event);
            assert_eq!(h.capture_ready(&owner, Item::Lpctr), Ok(false));
            assert!(h.retire_capture(&owner).unwrap().finish().is_err());
            return;
        }
        assert_eq!(h.capture_ready(&owner, Item::Lpctr), Ok(true));
        let analysis = h.retire_capture(&owner).unwrap().finish().unwrap();
        assert_eq!(analysis.analysis.frames, 2);
        assert!(h.retire_capture(&owner).is_none());
    }
    #[test]
    fn factory_ingress_fence_requires_matched_start_and_preprojection_order() {
        use crate::factory_mpt::Owner;
        use janus_tools::factory::{
            Item,
            capture::Admission,
            profile::{Chip, Profile},
        };
        let profile = Profile::parse(br#"
project: lab
version: "1"
chip: gh3220
compute_mode: app
global: {default_operator: lt, fail_action: stop}
tests:
  chip_init: {mode: 1, enabled: true}
  chip_uid: {mode: 2, enabled: false}
  lpctr: {mode: 16, enabled: true, channels: 1, unit: nA/mA, compute: {min_number: 2, gain_k: 100, led_current_ma: 20}, global_threshold: {operator: present}}
"#, Chip::Gh3220).unwrap();
        let (mut app, b, mut peer) = connect("gh-uprotocol");
        let owner = Owner {
            run_id: 1,
            session: app.session_key(b.device_id).unwrap(),
            binding: b,
            route: app.protocol_route(b).unwrap(),
        };
        let ticket = app
            .prepare_gh3220(
                b,
                &Gh3220Command::Start {
                    mask: 1,
                    slot_en: 0,
                },
            )
            .unwrap();
        let request = app.submit_typed(ticket.clone()).unwrap();
        {
            let h = &mut app.checked_stream(b).unwrap().history;
            h.ingress
                .arm(&h.transactions, &owner, Item::Lpctr, request)
                .unwrap();
        }
        let mut wire = vec![0; ticket.bytes().len()];
        peer.read_exact(&mut wire).unwrap();
        peer.write_all(&wire).unwrap(); // serial/TCP echo is not ACK
        wait(&mut app, |app| {
            app.typed_status(b).unwrap().phase == TypedPhase::Transmitted
        });
        let sample = |n: u8| {
            let bytes = janus_protocols::gh3220::encode_command(
                11,
                &[0, 0, 0, 0, 0, 1, 0, 6, n, 0, 129, 0, 0, 0],
            )
            .unwrap();
            let Session::Structured(mut decoder) =
                janus_protocols::session::SessionRegistry::open("gh-uprotocol", 1, None).unwrap()
            else {
                panic!("structured protocol")
            };
            decoder
                .feed(&bytes)
                .into_iter()
                .find(|event| matches!(event, StructuredEvent::GhSample(_)))
                .unwrap()
        };
        let before = {
            let stream = app.checked_stream(b).unwrap();
            let h = &mut stream.history;
            let before = h
                .observe_raw(
                    b.device_id,
                    b.generation,
                    &owner.route,
                    stream.started.elapsed().as_millis() as u64,
                    Instant::now(),
                    &sample(254),
                )
                .unwrap();
            assert!(
                h.ingress
                    .take(&h.transactions, &owner, request, &profile, Item::Lpctr)
                    .is_err()
            );
            before
        };
        peer.write_all(&janus_protocols::gh3220::encode_command(0x0c, &[0]).unwrap())
            .unwrap();
        wait(&mut app, |app| {
            app.typed_status(b).unwrap().phase == TypedPhase::Matched
        });
        let mut adapter = {
            let h = &mut app.checked_stream(b).unwrap().history;
            let stale = Owner {
                session: SessionKey {
                    epoch: owner.session.epoch + 1,
                    ..owner.session
                },
                ..owner.clone()
            };
            assert!(
                h.ingress
                    .take(&h.transactions, &stale, request, &profile, Item::Lpctr)
                    .is_err()
            );
            assert!(
                h.ingress
                    .take(&h.transactions, &owner, request + 1, &profile, Item::Lpctr)
                    .is_err()
            );
            let wrong_run = Owner {
                run_id: owner.run_id + 1,
                ..owner.clone()
            };
            assert!(
                h.ingress
                    .take(&h.transactions, &wrong_run, request, &profile, Item::Lpctr)
                    .is_err()
            );
            assert!(
                h.ingress
                    .take(&h.transactions, &owner, request, &profile, Item::PpgNoise)
                    .is_err()
            );
            let a = h
                .ingress
                .take(&h.transactions, &owner, request, &profile, Item::Lpctr)
                .unwrap();
            assert!(
                h.ingress
                    .take(&h.transactions, &owner, request, &profile, Item::Lpctr)
                    .is_err()
            );
            a
        };
        assert_eq!(
            adapter
                .offer(&owner, Item::Lpctr, before, &owner.route, &sample(254))
                .unwrap(),
            Admission::BeforeStart
        );
        for (frame, expected) in [
            (255, Admission::Accepted),
            (255, Admission::Duplicate),
            (0, Admission::Ready),
        ] {
            let stream = app.checked_stream(b).unwrap();
            let e = sample(frame);
            let stamp = stream
                .history
                .observe_raw(
                    b.device_id,
                    b.generation,
                    &owner.route,
                    stream.started.elapsed().as_millis() as u64,
                    Instant::now(),
                    &e,
                )
                .unwrap();
            // Existing current-owner guard includes generation, epoch, route, run & step
            let wrong_generation = Owner {
                binding: StreamBinding {
                    generation: b.generation + 1,
                    ..b
                },
                ..owner.clone()
            };
            assert_eq!(
                adapter
                    .offer(&wrong_generation, Item::Lpctr, stamp, &owner.route, &e)
                    .unwrap(),
                Admission::OtherSource
            );
            assert_eq!(
                adapter
                    .offer(&owner, Item::Lpctr, stamp, "wrong-route", &e)
                    .unwrap(),
                Admission::OtherSource
            );
            assert_eq!(
                adapter
                    .offer(&owner, Item::PpgNoise, stamp, &owner.route, &e)
                    .unwrap(),
                Admission::OtherSource
            );
            assert_eq!(
                adapter
                    .offer(&owner, Item::Lpctr, stamp, &owner.route, &e)
                    .unwrap(),
                expected
            );
        }
        let r = adapter.finish().unwrap();
        assert_eq!(r.analysis.frames, 2);
        assert_eq!(r.discarded.duplicate, 1);
        assert_eq!(r.analysis.gaps, 0);
    }

    #[test]
    fn factory_ingress_secure_start_fence_rejects_wrong_invoke_stop_and_rebind() {
        use crate::factory_mpt::Owner;
        use janus_tools::factory::{
            Item,
            profile::{Chip, Profile},
        };
        let profile = Profile::parse(br#"
project: lab
version: "1"
chip: gh3036
compute_mode: probe
global: {default_operator: lt, fail_action: stop}
tests:
  chip_init: {mode: 1, enabled: true}
  chip_uid: {mode: 2, enabled: true}
  lpctr: {mode: 16, enabled: true, channels: 1, unit: nA/mA, compute: {min_number: 2, gain_k: 100, led_current_ma: 20}, global_threshold: {operator: present}}
"#, Chip::Gh3036).unwrap();
        let (mut app, b, mut peer) = connect("gh-rpc");
        let owner = Owner {
            run_id: 1,
            session: app.session_key(b.device_id).unwrap(),
            binding: b,
            route: app.protocol_route(b).unwrap(),
        };
        let ack = |invoke: u8, status: u8| {
            let key = b"GH3X_SwFunctionCmd";
            let mut wire = vec![0xaa, 0x11, 0, 0x9e, key.len() as u8];
            wire.extend_from_slice(key);
            wire.extend([25, status, 25, invoke]);
            wire[2] = (wire.len() - 3) as u8;
            wire.push(wire[3..].iter().copied().fold(0u8, u8::wrapping_add));
            wire
        };
        for (on, status, armed, expected) in [
            (true, 3, true, TypedPhase::Rejected),
            (true, 2, false, TypedPhase::Matched),
            (false, 2, false, TypedPhase::Matched),
            (true, 2, true, TypedPhase::Matched),
            (false, 2, false, TypedPhase::Matched),
        ] {
            app.checked_stream(b).unwrap().history.last_command = None;
            let ticket = app
                .prepare_gh_rpc(b, &GhRpcCommand::Switch { mask: 64, on })
                .unwrap();
            let invoke = ticket.invoke;
            let request = app.submit_typed(ticket.clone()).unwrap();
            if armed {
                let h = &mut app.checked_stream(b).unwrap().history;
                h.ingress
                    .arm(&h.transactions, &owner, Item::Lpctr, request)
                    .unwrap();
            }
            let mut wire = vec![0; ticket.bytes().len()];
            peer.read_exact(&mut wire).unwrap();
            peer.write_all(&ack(invoke.wrapping_add(1), 2)).unwrap();
            wait(&mut app, |app| {
                app.typed_status(b).unwrap().phase == TypedPhase::Transmitted
            });
            {
                let h = &mut app.checked_stream(b).unwrap().history;
                assert!(
                    h.ingress
                        .take(&h.transactions, &owner, request, &profile, Item::Lpctr)
                        .is_err()
                );
            }
            peer.write_all(&ack(invoke, status)).unwrap();
            wait(&mut app, |app| {
                app.typed_status(b).unwrap().phase == expected
            });
            let h = &mut app.checked_stream(b).unwrap().history;
            let wrong_binding = Owner {
                binding: StreamBinding {
                    generation: b.generation + 1,
                    ..b
                },
                ..owner.clone()
            };
            assert!(
                h.ingress
                    .take(
                        &h.transactions,
                        &wrong_binding,
                        request,
                        &profile,
                        Item::Lpctr
                    )
                    .is_err()
            );
            assert_eq!(
                h.ingress
                    .take(&h.transactions, &owner, request, &profile, Item::Lpctr)
                    .is_ok(),
                armed && on && status == 2
            );
        }
        let next = app.bind_protocol(b, "gh-rpc", 1, None).unwrap();
        assert!(app.protocol_history(b).is_err());
        let h = &mut app.checked_stream(next).unwrap().history;
        assert!(
            h.ingress
                .take(&h.transactions, &owner, 2, &profile, Item::Lpctr)
                .is_err()
        );
    }

    #[test]
    fn mode_ack_replaces_registration_and_clears_opened_functions_only_on_success() {
        use Gh3220Command::{Start, WorkMode};
        let (mut app, b, mut peer) = connect("gh-uprotocol");
        assert_eq!(app.gh3220_acknowledged_mode(b), None);
        for (command, opcode, status, mode, running) in [
            (WorkMode { mode: 1, mask: 3 }, 0x10, 0, (1, 3), None),
            (
                Start {
                    mask: 2,
                    slot_en: 0,
                },
                0x0c,
                0,
                (1, 3),
                Some(2),
            ),
            (WorkMode { mode: 1, mask: 67 }, 0x10, 1, (1, 3), Some(2)),
            (WorkMode { mode: 1, mask: 67 }, 0x10, 0, (1, 67), None),
        ] {
            app.checked_stream(b).unwrap().history.last_command = None;
            let old = app.gh3220_acknowledged_mode(b);
            let ticket = app.prepare_gh3220(b, &command).unwrap();
            app.submit_typed(ticket.clone()).unwrap();
            let mut received = vec![0; ticket.bytes().len()];
            peer.read_exact(&mut received).unwrap();
            assert_eq!(received, ticket.bytes());
            assert_eq!(app.gh3220_acknowledged_mode(b), old);
            peer.write_all(&janus_protocols::gh3220::encode_command(opcode, &[status]).unwrap())
                .unwrap();
            wait(&mut app, |app| {
                app.typed_status(b).unwrap().phase
                    == if status == 0 {
                        TypedPhase::Matched
                    } else {
                        TypedPhase::Rejected
                    }
            });
            assert_eq!(app.gh3220_acknowledged_mode(b), Some(mode));
            assert_eq!(app.gh3220_started_mask(b), running);
        }
    }

    #[test]
    fn active_binding_allows_external_stop_and_tracks_only_acknowledged_masks() {
        use Gh3220Command::{Start, Stop};
        let (mut app, b, mut peer) = connect("gh-uprotocol");
        for (command, status, expected) in [
            (Stop { mask: 2 }, 0, None),
            (
                Start {
                    mask: 2,
                    slot_en: 0,
                },
                0,
                Some(2),
            ),
            (
                Start {
                    mask: 64,
                    slot_en: 0,
                },
                0,
                Some(66),
            ),
            (Stop { mask: 64 }, 1, Some(66)),
            (Stop { mask: 64 }, 0, Some(2)),
            (Stop { mask: 2 }, 0, None),
        ] {
            app.checked_stream(b).unwrap().history.last_command = None;
            let ticket = app.prepare_gh3220(b, &command).unwrap();
            app.submit_typed(ticket.clone()).unwrap();
            let mut received = vec![0; ticket.bytes().len()];
            peer.read_exact(&mut received).unwrap();
            assert_eq!(received, ticket.bytes());
            peer.write_all(&janus_protocols::gh3220::encode_command(0x0c, &[status]).unwrap())
                .unwrap();
            wait(&mut app, |app| {
                app.typed_status(b).unwrap().phase
                    == if status == 0 {
                        TypedPhase::Matched
                    } else {
                        TypedPhase::Rejected
                    }
            });
            assert_eq!(app.gh3220_started_mask(b), expected);
        }
    }

    #[test]
    fn timeout_then_late_reply_quarantines_even_after_rebind() {
        let (mut app, b, _peer) = connect("gh-uprotocol");
        let p = version(&mut app, b);
        app.submit_typed(p).unwrap();
        let tx = &mut app.checked_stream(b).unwrap().history.transactions;
        let message = BinaryMessage::UProtocol {
            cmd: 0x19,
            payload: vec![1, 1, 42],
        };
        tx.reply("other", Instant::now(), &message);
        tx.reply("tcp/rx", Instant::now() - Duration::from_secs(3), &message);
        assert_eq!(
            tx.pending.as_ref().unwrap().status.phase,
            TypedPhase::Queued
        );
        tx.pending.as_mut().unwrap().started -= Duration::from_secs(3);
        tx.reply("tcp/rx", Instant::now(), &message);
        assert_eq!(app.typed_status(b).unwrap().phase, TypedPhase::TimedOut);
        let next = app.bind_protocol(b, "gh-uprotocol", 1, None).unwrap();
        assert!(app.prepare_typed(next, "gh3220.version", Some(1)).is_err());
        assert_eq!(app.typed_status(b).unwrap().phase, TypedPhase::TimedOut);
    }
    #[test]
    fn typed_timeout_observation_reports_once_without_mutating_phase() {
        let (mut app, b, _peer) = connect("gh-uprotocol");
        let p = version(&mut app, b);
        app.submit_typed(p).unwrap();
        app.checked_stream(b)
            .unwrap()
            .history
            .transactions
            .pending
            .as_mut()
            .unwrap()
            .started -= Duration::from_secs(3);
        assert_eq!(app.typed_status(b).unwrap().phase, TypedPhase::TimedOut);
        let pending = app
            .checked_stream(b)
            .unwrap()
            .history
            .transactions
            .pending
            .as_ref()
            .unwrap();
        assert_eq!(pending.status.phase, TypedPhase::Queued);
        let first = *pending
            .observed
            .get()
            .expect("observed awaiting-reply incident");
        assert!(pending.diagnostic.get().is_none());
        assert_eq!(app.typed_status(b).unwrap().phase, TypedPhase::TimedOut);
        app.cancel_typed(b).unwrap();
        let pending = app
            .checked_stream(b)
            .unwrap()
            .history
            .transactions
            .pending
            .as_ref()
            .unwrap();
        assert_eq!(pending.status.phase, TypedPhase::TimedOut);
        assert_eq!(pending.observed.get(), Some(&first));
        assert_eq!(pending.diagnostic.get(), Some(&first));
    }

    #[test]
    fn function_selection_uses_the_current_protocol_and_never_writes() {
        let (mut app, b, _peer) = connect("gh-uprotocol");
        assert_eq!(app.protocol_function_mask(b, &[1, 6]).unwrap(), 0x42);
        assert_eq!(app.protocol_function_mask(b, &[]).unwrap(), 0);
        assert!(app.protocol_function_mask(b, &[16]).is_err());
        let next = app.bind_protocol(b, "gh-rpc", 1, None).unwrap();
        assert!(app.protocol_function_mask(b, &[1]).is_err());
        assert_eq!(app.protocol_function_mask(next, &[2, 8]).unwrap(), 0x104);
        assert_eq!(app.devices_stats(next.device_id).unwrap().1, 0);
    }

    #[test]
    fn restricted_rpc_writes_are_not_dispatchable_by_direct_service_call() {
        use GhRpcCommand::*;
        let (mut app, binding, peer) = connect("gh-rpc");
        for id in ["bit_write", "low_power", "timestamp", "time"] {
            let id = format!("gh3036.{id}");
            assert!(app.prepare_typed(binding, &id, None).is_err(), "{id}");
            assert!(app.prepare_typed(binding, &id, Some(0)).is_err(), "{id}");
        }
        let cmds = [
            BitWrite {
                addr: 0x1234,
                lsb: 3,
                msb: 4,
                value: 3,
            },
            LowPower { mask: 2, ctrl: 1 },
        ];
        let allowed = cmds
            .iter()
            .filter(|cmd| app.prepare_gh_rpc(binding, cmd).is_ok())
            .map(GhRpcCommand::id)
            .collect::<Vec<_>>();
        assert!(
            allowed.is_empty(),
            "unexpected direct commands: {allowed:?}"
        );
        for cmd in cmds {
            // Exercise the submission guard independently of public ticket creation.
            let mut ticket = app.prepare_gh_rpc(binding, &Version { kind: 1 }).unwrap();
            let profile = app.bound_profile(binding).unwrap();
            ticket.request = capabilities::preview_gh_rpc(&profile, &cmd, ticket.invoke).unwrap();
            ticket.id = cmd.id().into();
            ticket.uses_rpc_invoke = cmd.expects_reply();
            ticket.gh_rpc = Some(cmd);
            assert!(app.submit_typed(ticket).is_err());
        }
        assert!(app.typed_status(binding).is_none());
        assert_eq!(app.devices_stats(binding.device_id).unwrap().1, 0);
        peer.set_nonblocking(true).unwrap();
        assert_eq!(
            (&peer).read(&mut [0]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn factory_rpc_controls_are_rechecked_at_submission() {
        use GhRpcCommand::*;
        let (mut app, b, _peer) = connect("gh-rpc");
        assert!(app.prepare_gh_rpc(b, &StopAll).is_err());
        assert!(app.prepare_gh_rpc(b, &WorkMode { mode: 1 }).is_err());
        let tx = &mut app.checked_stream(b).unwrap().history.transactions;
        tx.factory_rpc_internal = true;
        let ticket = app.prepare_gh_rpc(b, &StopAll).unwrap();
        app.checked_stream(b)
            .unwrap()
            .history
            .transactions
            .factory_rpc_internal = false;
        assert!(app.submit_typed(ticket).is_err());
        let ticket = app.prepare_gh_rpc(b, &WorkMode { mode: 2 }).unwrap();
        app.checked_stream(b)
            .unwrap()
            .history
            .transactions
            .sampling_mask = Some(64);
        assert!(app.submit_typed(ticket).is_err());
        assert!(app.prepare_gh_rpc(b, &WorkMode { mode: 0 }).is_err());
        assert!(
            app.prepare_gh_rpc(
                b,
                &Switch {
                    mask: 64,
                    on: false
                }
            )
            .is_ok()
        );
        assert_eq!(app.devices_stats(b.device_id).unwrap().1, 0);
    }
    #[test]
    fn rpc_config_reserves_completion_and_quarantines_an_interrupted_begin() {
        let (mut app, b, _peer) = connect("gh-rpc");
        app.checked_stream(b).unwrap().history.transactions.invoke = 253;
        assert!(app.prepare_gh_rpc(b, &GhRpcCommand::DownloadBegin).is_err());
        let read = app
            .prepare_gh_rpc(b, &GhRpcCommand::Version { kind: 1 })
            .unwrap();
        assert!(!read.uses_rpc_invoke);
        app.checked_stream(b).unwrap().history.transactions.invoke = 0;

        let begin = app.prepare_gh_rpc(b, &GhRpcCommand::DownloadBegin).unwrap();
        assert!(begin.uses_rpc_invoke);
        app.submit_typed(begin).unwrap();
        app.checked_stream(b)
            .unwrap()
            .history
            .transactions
            .pending
            .as_mut()
            .unwrap()
            .started -= Duration::from_secs(4);
        assert!(app.gh_rpc_config_requires_reconnect(b));
        assert!(
            app.send(b.device_id, b"no raw while the result is uncertain")
                .is_err()
        );
        assert!(app.clear_plot(b.device_id).is_err());
        assert!(app.bind_protocol(b, "gh-uprotocol", 1, None).is_err());
        app.cancel_typed(b).unwrap();
        assert!(app.gh_rpc_config_requires_reconnect(b));
        assert!(app.prepare_gh_rpc(b, &GhRpcCommand::DownloadEnd).is_err());
    }

    #[test]
    fn local_disconnect_cancels_at_request_time_not_delayed_close_time() {
        let (mut app, binding, _peer) = connect("gh-uprotocol");
        let request = version(&mut app, binding);
        app.submit_typed(request).unwrap();

        // Model a close worker whose completion is handled only after the deadline.
        let tx = &mut app.checked_stream(binding).unwrap().history.transactions;
        let pending = tx.pending.as_mut().unwrap();
        pending.started -= Duration::from_secs(3);
        let requested_at = pending.started + Duration::from_millis(500);
        assert_eq!(
            app.typed_status(binding).unwrap().phase,
            TypedPhase::TimedOut
        );

        app.disconnect_at(binding.device_id, requested_at).unwrap();
        let cancelled = app.typed_status(binding).unwrap();
        assert_eq!(cancelled.phase, TypedPhase::Cancelled);
        assert_eq!(cancelled.elapsed_ms, 500);
        // The earlier user observation was provisional; cancellation at the
        // actual close cutoff is not a definitive timeout.
    }

    #[test]
    fn observed_timeout_can_match_a_queued_reply_during_close() {
        let (mut app, b, _peer) = connect("gh-uprotocol");
        let request = version(&mut app, b);
        app.submit_typed(request).unwrap();
        app.checked_stream(b)
            .unwrap()
            .history
            .transactions
            .pending
            .as_mut()
            .unwrap()
            .started -= Duration::from_secs(3);
        assert_eq!(app.typed_status(b).unwrap().phase, TypedPhase::TimedOut);
        let tx = &mut app.checked_stream(b).unwrap().history.transactions;
        let pending = tx.pending.as_ref().unwrap();
        let observed = *pending.observed.get().unwrap();
        let started = pending.started;
        tx.begin_local_disconnect(started + Duration::from_millis(2200));
        tx.reply(
            "tcp/rx",
            started + Duration::from_millis(1900),
            &BinaryMessage::UProtocol {
                cmd: 0x19,
                payload: vec![1, 1, 42],
            },
        );
        let pending = tx.pending.as_ref().unwrap();
        assert_eq!(pending.status.phase, TypedPhase::Matched);
        assert_eq!(pending.observed.get(), Some(&observed));
        assert!(pending.diagnostic.get().is_none());
        assert_eq!(app.typed_status(b).unwrap().phase, TypedPhase::Matched);
    }

    #[test]
    fn local_disconnect_preserves_only_timely_queued_acknowledgements() {
        for (stop, reply, wanted) in [
            (500, None, TypedPhase::Cancelled),
            (2200, None, TypedPhase::TimedOut),
            (500, Some(250), TypedPhase::Matched),
            (2200, Some(1900), TypedPhase::Matched),
            (500, Some(600), TypedPhase::Cancelled),
            (2200, Some(2050), TypedPhase::TimedOut),
        ] {
            let (mut app, binding, _peer) = connect("gh-uprotocol");
            let request = version(&mut app, binding);
            let request_id = app.submit_typed(request).unwrap();
            let key = app.session_key(binding.device_id).unwrap();
            let tx = &mut app.checked_stream(binding).unwrap().history.transactions;
            let pending = tx.pending.as_mut().unwrap();
            pending.started -= Duration::from_secs(3);
            let started = pending.started;
            tx.begin_local_disconnect(started + Duration::from_millis(stop));
            // The queue may still contain an unrelated transport event.
            tx.transport(key, &TransportEvent::Opened);
            let ack = BinaryMessage::UProtocol {
                cmd: 0x19,
                payload: vec![1, 1, 42],
            };
            if let Some(ms) = reply {
                tx.reply("tcp/rx", started + Duration::from_millis(ms), &ack);
            }
            tx.transport(key, &TransportEvent::Closing);
            tx.transport(
                key,
                &TransportEvent::SendFailed {
                    request_id,
                    error: janus_transports::TransportError::Operation("cancelled on close".into()),
                },
            );
            // A final late notification cannot change the terminal state.
            tx.reply("tcp/rx", started + Duration::from_millis(stop + 1), &ack);
            let pending = tx.pending.as_ref().unwrap();
            assert_eq!(
                pending.diagnostic.get().is_some(),
                wanted == TypedPhase::TimedOut,
                "only an observed timeout before disconnect or a definitive transition may report"
            );
            let status = app.typed_status(binding).unwrap();
            assert_eq!(status.phase, wanted, "request={stop}, reply={reply:?}");
            if wanted == TypedPhase::Matched {
                assert_eq!(status.elapsed_ms, reply.unwrap());
            }
        }
    }

    #[test]
    fn disconnect_retires_pending_and_legacy_rpc_preview_cannot_bypass_typed_path() {
        let (mut app, b, _peer) = connect("gh-rpc");
        assert!(app.can_prepare_gh_rpc(b));
        assert!(
            app.prepare_gh_rpc(b, &GhRpcCommand::Version { kind: 1 })
                .is_ok()
        );
        let rpc = app.prepare_typed(b, "gh3036.version", Some(1)).unwrap();
        assert!(app.submit_typed(rpc).is_err());
        assert_eq!(app.devices_stats(b.device_id).unwrap().1, 0);
        let next = app.bind_protocol(b, "gh-uprotocol", 1, None).unwrap();
        assert!(!app.can_prepare_gh_rpc(b));
        assert!(!app.can_prepare_gh3220(b));
        assert!(
            app.prepare_gh3220(next, &Gh3220Command::Stop { mask: 2 })
                .is_ok()
        );
        let stale = version(&mut app, next);
        let next = app.bind_protocol(next, "gh-uprotocol", 1, None).unwrap();
        assert!(app.submit_typed(stale).is_err());
        let p = version(&mut app, next);
        app.submit_typed(p).unwrap();
        app.disconnect(next.device_id).unwrap();
        assert_eq!(app.typed_status(next).unwrap().phase, TypedPhase::Cancelled);
    }
}
