use super::*;
use crate::{SessionKey, TransportEvent, TransportState};
pub use janus_transports::session::RttResetMethod;
use janus_transports::{
    rtt,
    session::{RequestId, RttResetOutcome, RttResetWitness},
};
use std::io;

pub type RttResetId = u64;
const PREVIEW_TTL: Duration = Duration::from_secs(30);
const DEFAULT_RECONNECT_DELAY: Duration = Duration::from_millis(1500);
const MAX_RECONNECT_DELAY: Duration = Duration::from_millis(60_000);
const RECONNECT_WAIT_SLICE: Duration = Duration::from_millis(20);
const MAX_RESETS: usize = 16;

#[derive(Clone, Debug)]
pub struct RttResetPreview {
    pub id: RttResetId,
    pub session: SessionKey,
    pub chip: String,
    /// Local UI only; full serial remains inside the exact opaque witness.
    pub probe_label: String,
    pub core: usize,
    pub address: u64,
    /// Exact method choices captured from the current L0 attachment.
    pub methods: Vec<RttResetMethod>,
    pub reconnect_delay: Duration,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RttResetStatus {
    Pending,
    Closing,
    ReadyToReconnect,
    Reconnecting,
    FailedNotIssued,
    FailedUnknown,
    Cancelled,
    Completed,
}

impl RttResetStatus {
    fn terminal(self) -> bool {
        matches!(
            self,
            Self::FailedNotIssued | Self::FailedUnknown | Self::Cancelled | Self::Completed
        )
    }
}

#[derive(Default)]
pub(super) struct Resets {
    next: RttResetId,
    items: HashMap<RttResetId, Reset>,
}

impl Resets {
    /// Observe after the service diagnostic projector assigns the causal ID;
    /// even an undiagnosed L0 error now shares the log receipt's ID.
    pub(super) fn observe(&mut self, key: SessionKey, event: &TransportEvent) {
        for reset in self.items.values_mut() {
            reset.observe(key, event);
        }
    }
}

struct Reset {
    key: SessionKey,
    deadline: Instant,
    witnesses: Vec<RttResetWitness>,
    config: Option<rtt::Config>,
    reconnect_delay: Duration,
    reconnect_not_before: Option<Instant>,
    request: Option<RequestId>,
    acknowledged: bool,
    closed: bool,
    status: RttResetStatus,
    // A cancelled reconnect must not leave an untracked opening/closing probe.
    reconnect_cancel: Arc<AtomicBool>,
    forgotten: bool,
    failure_id: Option<janus_core::diagnostic::DiagnosticId>,
}

impl Reset {
    fn observe(&mut self, key: SessionKey, event: &TransportEvent) {
        if self.key != key || self.status != RttResetStatus::Closing {
            return;
        }
        match event {
            TransportEvent::RttResetFinished {
                request_id,
                outcome,
            } if self.request == Some(*request_id) => match outcome {
                RttResetOutcome::Confirmed => self.acknowledged = true,
                RttResetOutcome::NotIssued => self.status = RttResetStatus::FailedNotIssued,
                RttResetOutcome::Unknown(error) | RttResetOutcome::NotIssuedWithError(error) => {
                    self.status = if matches!(outcome, RttResetOutcome::NotIssuedWithError(_)) {
                        RttResetStatus::FailedNotIssued
                    } else {
                        RttResetStatus::FailedUnknown
                    };
                    if let janus_transports::TransportError::Diagnosed { incident, .. } = error {
                        self.failure_id = Some(incident.id);
                    }
                }
            },
            TransportEvent::Closed { .. } => {
                self.closed = true;
                if !self.acknowledged {
                    self.status = RttResetStatus::FailedUnknown;
                }
            }
            _ => {}
        }
    }

    fn disconnected(&mut self, gone: bool) {
        self.disconnected_at(gone, Instant::now());
    }

    fn disconnected_at(&mut self, gone: bool, now: Instant) {
        if self.status == RttResetStatus::Closing {
            self.status = if gone && self.closed && self.acknowledged {
                // L0 receipt and Closed follow the actual driver/claim release.
                // Conservatively start the boot settle clock at observed retirement,
                // never at preview, confirmation or SDK-reset invocation.
                self.reconnect_not_before = now.checked_add(self.reconnect_delay);
                if self.reconnect_not_before.is_some() {
                    RttResetStatus::ReadyToReconnect
                } else {
                    RttResetStatus::FailedUnknown
                }
            } else {
                RttResetStatus::FailedUnknown
            };
        } else if self.status == RttResetStatus::Pending {
            self.status = RttResetStatus::Cancelled;
            self.witnesses.clear();
        }
    }
}

/// Unforgeable, once-taken reconnect intent. Neither the UI form nor another
/// session supplies a destination or changes the already resolved backend.
pub struct PinnedRttReconnect {
    id: RttResetId,
    config: rtt::Config,
    not_before: Instant,
    cancelled: Arc<AtomicBool>,
}

/// Pair the opened handle with its originating reconnect intent.
pub struct PreparedRttReconnect {
    id: RttResetId,
    ready: Option<PreparedNetwork>,
    cancelled: Arc<AtomicBool>,
}

impl PreparedRttReconnect {
    pub fn network(&self) -> &PreparedNetwork {
        self.ready.as_ref().expect("prepared RTT reconnect")
    }
}

/// Cancel-aware deadline wait with injectable monotonic time for deterministic
/// tests. This is independent of the fresh connection's own readiness budget.
fn wait_reconnect_delay(
    not_before: Instant,
    cancelled: &AtomicBool,
    mut now: impl FnMut() -> Instant,
    mut sleep: impl FnMut(Duration),
) -> io::Result<()> {
    loop {
        if cancelled.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "RTT reconnect cancelled",
            ));
        }
        let Some(remaining) = not_before.checked_duration_since(now()) else {
            break;
        };
        if remaining.is_zero() {
            break;
        }
        sleep(remaining.min(RECONNECT_WAIT_SLICE));
    }
    if cancelled.load(Ordering::Acquire) {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "RTT reconnect cancelled",
        ));
    }
    Ok(())
}

impl PinnedRttReconnect {
    pub fn open(self) -> io::Result<PreparedRttReconnect> {
        wait_reconnect_delay(
            self.not_before,
            &self.cancelled,
            Instant::now,
            thread::sleep,
        )?;
        let ready = NetworkTarget::open_rtt_reconnect(self.config, self.cancelled.clone())?;
        let opened = PreparedRttReconnect {
            id: self.id,
            ready: Some(ready),
            cancelled: self.cancelled,
        };
        if opened.cancelled.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "RTT reconnect cancelled",
            ));
        }
        Ok(opened)
    }
}

impl Drop for PreparedRttReconnect {
    fn drop(&mut self) {
        if let Some(ready) = self.ready.take() {
            // Do not hold the GUI event loop while the driver releases a probe.
            ready.discard_rtt_reconnect(self.cancelled.clone());
        }
    }
}

fn refused(message: &'static str) -> Error {
    Error::Operation(message.into())
}

impl AppService {
    /// Availability is tied to a live transport-issued witness, not the form,
    /// display route or a requested Auto backend.
    pub fn rtt_reset_available(&self, key: SessionKey) -> bool {
        !self.rtt_reset_methods(key).is_empty()
    }

    pub fn rtt_reset_methods(&self, key: SessionKey) -> Vec<RttResetMethod> {
        if self.mode != ServiceMode::Hardware || self.lua_owns_session(key) {
            return Vec::new();
        }
        [RttResetMethod::System, RttResetMethod::HardwarePin]
            .into_iter()
            .filter(|method| self.devices.rtt_reset_witness(key, *method).is_some())
            .collect()
    }

    fn require_idle_rtt_reset(&self, key: SessionKey, method: RttResetMethod) -> Result<(), Error> {
        if !self.rtt_reset_methods(key).contains(&method) {
            return Err(refused("This exact RTT session cannot reset"));
        }
        if self.automation.active(key)
            || self
                .recordings
                .get(&key.session_id)
                .is_some_and(|r| !r.done())
        {
            return Err(refused("Stop automation and recording before RTT reset"));
        }
        self.require_idle_csv(key.session_id)?;
        let Some(Connection::Hardware { stream, .. }) = self.connections.get(&key.session_id)
        else {
            return Err(Error::Disconnected(key.session_id));
        };
        if stream.history.transactions.busy()
            || stream.history.transactions.blocks_reset()
            || !self.devices.protocol_admission_idle(key, false)
            || self
                .live_session(key)
                .is_none_or(|s| s.state != TransportState::Open)
        {
            return Err(refused("Wait for all pending operations before RTT reset"));
        }
        Ok(())
    }

    /// Local UI only; this method is not exposed to MCP or Lua.
    pub fn rtt_prepare_reset(&mut self, key: SessionKey) -> Result<RttResetPreview, Error> {
        self.rtt_prepare_reset_with_delay(key, DEFAULT_RECONNECT_DELAY)
    }

    pub fn rtt_prepare_reset_with_delay(
        &mut self,
        key: SessionKey,
        reconnect_delay: Duration,
    ) -> Result<RttResetPreview, Error> {
        let methods = self.rtt_reset_methods(key);
        self.rtt_prepare_reset_methods(key, &methods, reconnect_delay)
    }

    pub fn rtt_prepare_reset_for(
        &mut self,
        key: SessionKey,
        method: RttResetMethod,
    ) -> Result<RttResetPreview, Error> {
        self.rtt_prepare_reset_for_with_delay(key, method, DEFAULT_RECONNECT_DELAY)
    }

    pub fn rtt_prepare_reset_for_with_delay(
        &mut self,
        key: SessionKey,
        method: RttResetMethod,
        reconnect_delay: Duration,
    ) -> Result<RttResetPreview, Error> {
        self.rtt_prepare_reset_methods(key, &[method], reconnect_delay)
    }

    fn rtt_prepare_reset_methods(
        &mut self,
        key: SessionKey,
        methods: &[RttResetMethod],
        reconnect_delay: Duration,
    ) -> Result<RttResetPreview, Error> {
        if reconnect_delay > MAX_RECONNECT_DELAY {
            return Err(Error::InvalidConfiguration(
                "RTT reconnect delay must be 0-60000 ms".into(),
            ));
        }
        let first_method = methods
            .first()
            .copied()
            .ok_or_else(|| refused("This exact RTT session cannot reset"))?;
        self.require_idle_rtt_reset(key, first_method)?;
        let now = Instant::now();
        // A forgotten cancelled background open can still be closing its
        // driver. Reclaim only after its actual release guard has dropped.
        self.rtt_resets.items.retain(|_, r| {
            !r.forgotten
                || Arc::strong_count(&r.reconnect_cancel) > 1
                || (r.request.is_some() && self.devices.key(r.key.session_id) == Some(r.key))
        });
        if self.rtt_resets.items.len() >= MAX_RESETS
            || self.rtt_resets.items.values().any(|r| {
                r.key == key
                    && !r.status.terminal()
                    && !(r.status == RttResetStatus::Pending && now >= r.deadline)
            })
        {
            return Err(refused("RTT reset already pending or too many operations"));
        }
        let witnesses = methods
            .iter()
            .map(|method| {
                self.devices
                    .rtt_reset_witness(key, *method)
                    .ok_or_else(|| refused("RTT reset capability changed"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let config = witnesses
            .first()
            .expect("nonempty reset methods")
            .reconnect_config()
            .clone();
        let rtt::Location::Address(address) = config.location else {
            return Err(refused("RTT reconnect address unavailable"));
        };
        let id = self
            .rtt_resets
            .next
            .checked_add(1)
            .ok_or_else(|| refused("RTT reset IDs exhausted"))?;
        self.rtt_resets.next = id;
        let preview = RttResetPreview {
            id,
            session: key,
            chip: config.chip.clone(),
            probe_label: config.probe.reset_preview_label(),
            core: config.core,
            address,
            methods: witnesses.iter().map(RttResetWitness::method).collect(),
            reconnect_delay,
        };
        self.rtt_resets.items.insert(
            id,
            Reset {
                key,
                deadline: now + PREVIEW_TTL,
                witnesses,
                config: Some(config),
                reconnect_delay,
                reconnect_not_before: None,
                request: None,
                acknowledged: false,
                closed: false,
                status: RttResetStatus::Pending,
                reconnect_cancel: Arc::new(AtomicBool::new(false)),
                forgotten: false,
                failure_id: None,
            },
        );
        Ok(preview)
    }

    /// Consume the exact preview once. L0 checks the same idle/cycle witness
    /// under its admission lock and freezes all new commands atomically.
    pub fn rtt_confirm_reset(&mut self, key: SessionKey, id: RttResetId) -> Result<(), Error> {
        self.rtt_confirm_reset_for(key, id, RttResetMethod::System)
    }

    pub fn rtt_confirm_reset_for(
        &mut self,
        key: SessionKey,
        id: RttResetId,
        method: RttResetMethod,
    ) -> Result<(), Error> {
        let delay = self
            .rtt_resets
            .items
            .get(&id)
            .filter(|r| r.key == key)
            .map(|r| r.reconnect_delay)
            .ok_or_else(|| refused("RTT reset confirmation is stale"))?;
        self.rtt_confirm_reset_for_with_delay(key, id, method, delay)
    }

    /// Local confirmation may supply the final delay selected in the same
    /// human dialog as the method. After admission the delay is immutable.
    pub fn rtt_confirm_reset_for_with_delay(
        &mut self,
        key: SessionKey,
        id: RttResetId,
        method: RttResetMethod,
        reconnect_delay: Duration,
    ) -> Result<(), Error> {
        let reset = self
            .rtt_resets
            .items
            .get_mut(&id)
            .filter(|r| r.key == key && r.status == RttResetStatus::Pending)
            .ok_or_else(|| refused("RTT reset confirmation is stale"))?;
        let deadline = reset.deadline;
        // Consume *all* captured choices before validating the selected one.
        // A rejected/expired confirmation can never become a second action.
        reset.status = RttResetStatus::FailedNotIssued;
        if reconnect_delay > MAX_RECONNECT_DELAY {
            reset.witnesses.clear();
            return Err(Error::InvalidConfiguration(
                "RTT reconnect delay must be 0-60000 ms".into(),
            ));
        }
        let witness = std::mem::take(&mut reset.witnesses)
            .into_iter()
            .find(|witness| witness.method() == method)
            .ok_or_else(|| refused("RTT reset method was not offered or already consumed"))?;
        if Instant::now() >= deadline {
            return Err(refused("RTT reset confirmation expired"));
        }
        for event in self.devices.drain_ready_snapshot(key.session_id) {
            self.handle_device_event(key.session_id, event);
        }
        self.require_idle_rtt_reset(key, method)?;
        let config = witness.reconnect_config().clone();
        let request = self.devices.reset_rtt_if_idle(key, witness, deadline)?;
        let reset = self
            .rtt_resets
            .items
            .get_mut(&id)
            .expect("local confirmation owns ticket");
        reset.config = Some(config);
        reset.reconnect_delay = reconnect_delay;
        reset.request = Some(request);
        reset.status = RttResetStatus::Closing;
        Ok(())
    }

    pub fn rtt_reset_status(&self, id: RttResetId) -> Option<RttResetStatus> {
        self.rtt_resets
            .items
            .get(&id)
            .filter(|r| !r.forgotten)
            .map(|r| {
                if r.status == RttResetStatus::Pending && Instant::now() >= r.deadline {
                    RttResetStatus::FailedNotIssued
                } else {
                    r.status
                }
            })
    }

    pub fn rtt_reset_failure_id(
        &self,
        id: RttResetId,
    ) -> Option<janus_core::diagnostic::DiagnosticId> {
        self.rtt_resets.items.get(&id).and_then(|r| r.failure_id)
    }

    pub fn rtt_take_reconnect(&mut self, id: RttResetId) -> Option<PinnedRttReconnect> {
        let reset = self.rtt_resets.items.get_mut(&id)?;
        if reset.status != RttResetStatus::ReadyToReconnect
            || self.devices.key(reset.key.session_id).is_some()
            || self.connections.contains_key(&reset.key.session_id)
        {
            return None;
        }
        let not_before = reset.reconnect_not_before?;
        let config = reset.config.take()?;
        reset.status = RttResetStatus::Reconnecting;
        Some(PinnedRttReconnect {
            id,
            config,
            not_before,
            cancelled: reset.reconnect_cancel.clone(),
        })
    }

    pub fn rtt_attach_reconnect(
        &mut self,
        id: RttResetId,
        mut ready: PreparedRttReconnect,
    ) -> Result<SessionKey, Error> {
        if id != ready.id
            || self.rtt_reset_status(id) != Some(RttResetStatus::Reconnecting)
            || self
                .rtt_resets
                .items
                .get(&id)
                .is_none_or(|r| !Arc::ptr_eq(&r.reconnect_cancel, &ready.cancelled))
        {
            return Err(refused("RTT reconnect cancelled or stale"));
        }
        let result = self.attach_network(ready.ready.take().expect("prepared RTT reconnect"));
        if let Some(reset) = self.rtt_resets.items.get_mut(&id) {
            reset.status = if result.is_ok() {
                RttResetStatus::Completed
            } else {
                RttResetStatus::FailedUnknown
            };
        }
        result
    }

    pub fn rtt_fail_reconnect(&mut self, id: RttResetId) {
        if let Some(reset) = self.rtt_resets.items.get_mut(&id)
            && reset.status == RttResetStatus::Reconnecting
        {
            reset.status = RttResetStatus::FailedUnknown;
        }
    }

    pub fn rtt_cancel_reset(&mut self, id: RttResetId) {
        if let Some(reset) = self.rtt_resets.items.get_mut(&id)
            && !reset.status.terminal()
        {
            if reset.status == RttResetStatus::Closing {
                // Closing and issuance serialize on the same L0 admission lock.
                // A reset that already began cannot be undone; never reopen.
                let _ = self.devices.cancel_rtt_reset(reset.key);
            }
            reset.reconnect_cancel.store(true, Ordering::Release);
            reset.status = RttResetStatus::Cancelled;
            reset.config = None;
            reset.witnesses.clear();
        }
    }

    pub fn rtt_forget_reset(&mut self, id: RttResetId) {
        if self
            .rtt_reset_status(id)
            .is_some_and(RttResetStatus::terminal)
        {
            if self.rtt_resets.items.get(&id).is_some_and(|r| {
                Arc::strong_count(&r.reconnect_cancel) == 1
                    && !(r.request.is_some() && self.devices.key(r.key.session_id) == Some(r.key))
            }) {
                self.rtt_resets.items.remove(&id);
            } else if let Some(reset) = self.rtt_resets.items.get_mut(&id) {
                reset.forgotten = true;
            }
        }
    }

    /// Test-only synthetic waiting receipt. Never supplies a device config,
    /// witness, command, or physical opener, and only works in Mock mode.
    #[cfg(feature = "test-fixtures")]
    #[doc(hidden)]
    pub fn fixture_rtt_reconnect_wait(&mut self, key: SessionKey) -> (RttResetId, Arc<AtomicBool>) {
        assert_eq!(self.mode, ServiceMode::Mock);
        let now = Instant::now();
        let id = self.rtt_resets.next.checked_add(1).expect("fixture id");
        self.rtt_resets.next = id;
        let cancelled = Arc::new(AtomicBool::new(false));
        self.rtt_resets.items.insert(
            id,
            Reset {
                key,
                deadline: now + PREVIEW_TTL,
                witnesses: Vec::new(),
                config: None,
                reconnect_delay: MAX_RECONNECT_DELAY,
                reconnect_not_before: Some(now + MAX_RECONNECT_DELAY),
                request: None,
                acknowledged: true,
                closed: true,
                status: RttResetStatus::Reconnecting,
                reconnect_cancel: cancelled.clone(),
                forgotten: false,
                failure_id: None,
            },
        );
        (id, cancelled)
    }

    /// Exercise the actual wait gate with a fake instantaneous monotonic clock;
    /// no hardware configuration or opener exists in the fixture.
    #[cfg(feature = "test-fixtures")]
    #[doc(hidden)]
    pub fn fixture_rtt_reconnect_would_open(cancelled: &AtomicBool) -> bool {
        let start = Instant::now();
        let deadline = start + MAX_RECONNECT_DELAY;
        let now = std::cell::Cell::new(start);
        wait_reconnect_delay(
            deadline,
            cancelled,
            || now.get(),
            |step| now.set(now.get() + step),
        )
        .is_ok()
    }

    pub(super) fn cancel_rtt_reset_for(&mut self, key: SessionKey) {
        let ids: Vec<_> = self
            .rtt_resets
            .items
            .iter()
            .filter(|(_, r)| r.key == key)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.rtt_cancel_reset(id);
        }
    }

    pub(super) fn finish_rtt_disconnect(&mut self, device_id: DeviceId) {
        let gone =
            !self.connections.contains_key(&device_id) && self.devices.key(device_id).is_none();
        for reset in self
            .rtt_resets
            .items
            .values_mut()
            .filter(|r| r.key.session_id == device_id)
        {
            reset.disconnected(gone);
        }
    }

    pub(super) fn rtt_reset_admitted_for(&self, key: SessionKey) -> bool {
        self.rtt_resets
            .items
            .values()
            .any(|r| r.key == key && r.request.is_some())
    }

    pub(super) fn rtt_resets_idle(&self) -> bool {
        self.rtt_resets.items.values().all(|r| {
            Arc::strong_count(&r.reconnect_cancel) == 1
                && (r.status.terminal()
                    || (r.status == RttResetStatus::Pending && Instant::now() >= r.deadline))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: SessionKey = SessionKey {
        session_id: 42,
        epoch: 7,
    };
    fn reset(status: RttResetStatus) -> Reset {
        Reset {
            key: KEY,
            deadline: Instant::now() + PREVIEW_TTL,
            witnesses: Vec::new(),
            config: None,
            reconnect_delay: DEFAULT_RECONNECT_DELAY,
            reconnect_not_before: None,
            request: Some(4),
            acknowledged: false,
            closed: false,
            status,
            reconnect_cancel: Arc::new(AtomicBool::new(false)),
            forgotten: false,
            failure_id: None,
        }
    }
    fn confirmed(request_id: RequestId) -> TransportEvent {
        TransportEvent::RttResetFinished {
            request_id,
            outcome: RttResetOutcome::Confirmed,
        }
    }
    fn closed() -> TransportEvent {
        TransportEvent::Closed {
            reason: "closed".into(),
        }
    }

    #[test]
    fn exact_receipt_and_actual_retirement_are_required_for_reopen() {
        let mut r = reset(RttResetStatus::Closing);
        r.observe(
            SessionKey {
                epoch: KEY.epoch - 1,
                ..KEY
            },
            &confirmed(4),
        );
        r.observe(KEY, &confirmed(3));
        assert!(!r.acknowledged);
        r.observe(KEY, &confirmed(4));
        assert_eq!(r.status, RttResetStatus::Closing);
        r.observe(KEY, &closed());
        r.disconnected(false);
        assert_eq!(r.status, RttResetStatus::FailedUnknown);
        // A late or duplicate receipt can never resurrect a failed intent.
        r.observe(KEY, &confirmed(4));
        r.disconnected(true);
        assert_eq!(r.status, RttResetStatus::FailedUnknown);

        let mut r = reset(RttResetStatus::Closing);
        r.observe(KEY, &confirmed(4));
        r.observe(KEY, &closed());
        r.disconnected(true);
        assert_eq!(r.status, RttResetStatus::ReadyToReconnect);
    }

    #[test]
    fn unknown_cancelled_and_unissued_never_reopen() {
        for (outcome, expected) in [
            (
                RttResetOutcome::Unknown(janus_transports::TransportError::Operation(
                    "test".into(),
                )),
                RttResetStatus::FailedUnknown,
            ),
            (RttResetOutcome::NotIssued, RttResetStatus::FailedNotIssued),
            (
                RttResetOutcome::NotIssuedWithError(janus_transports::TransportError::Operation(
                    "probe preparation failed".into(),
                )),
                RttResetStatus::FailedNotIssued,
            ),
        ] {
            let mut r = reset(RttResetStatus::Closing);
            r.observe(
                KEY,
                &TransportEvent::RttResetFinished {
                    request_id: 4,
                    outcome,
                },
            );
            r.observe(KEY, &closed());
            r.disconnected(true);
            assert_eq!(r.status, expected);
        }
        let mut r = reset(RttResetStatus::Cancelled);
        r.observe(KEY, &confirmed(4));
        r.observe(KEY, &closed());
        r.disconnected(true);
        assert_eq!(r.status, RttResetStatus::Cancelled);
    }

    #[test]
    fn failed_preparation_uses_exact_reset_diagnostic_receipt_and_never_reopens() {
        use janus_core::diagnostic::{Domain, Operation};
        use janus_transports::TransportError;

        let mut r = reset(RttResetStatus::Closing);
        let mut stream = PlainStream::new("rtt", Instant::now());
        stream.diagnostic_domain = Domain::Rtt;
        let mut event = TransportEvent::RttResetFinished {
            request_id: 4,
            outcome: RttResetOutcome::NotIssuedWithError(TransportError::Operation(
                "fixture preparation failure".into(),
            )),
        };
        stream.diagnose_event(KEY, &mut event);
        let TransportEvent::RttResetFinished {
            outcome: RttResetOutcome::NotIssuedWithError(TransportError::Diagnosed { incident, .. }),
            ..
        } = &event
        else {
            panic!("reset error was not diagnosed")
        };
        assert_eq!(incident.operation, Operation::Reset);
        assert_eq!(incident.session, Some(KEY));
        assert_eq!(incident.request, Some(4));
        assert_eq!(stream.diagnostic_receipts.back(), Some(incident));

        r.observe(
            SessionKey {
                epoch: KEY.epoch - 1,
                ..KEY
            },
            &event,
        );
        assert_eq!(r.status, RttResetStatus::Closing);
        assert_eq!(r.failure_id, None);
        r.observe(KEY, &event);
        assert_eq!(r.status, RttResetStatus::FailedNotIssued);
        assert_eq!(r.failure_id, Some(incident.id));
        r.observe(KEY, &confirmed(4));
        r.observe(KEY, &closed());
        r.disconnected(true);
        assert_eq!(r.status, RttResetStatus::FailedNotIssued);
    }

    #[test]
    fn explicit_receipt_removal_is_exact_and_old_key_does_not_resolve_again() {
        let mut app = AppService::with_mode(ServiceMode::Mock);
        assert!(!app.rtt_reset_available(KEY));
        assert!(app.rtt_prepare_reset(KEY).is_err());
        app.rtt_resets
            .items
            .insert(1, reset(RttResetStatus::FailedUnknown));
        app.rtt_resets
            .items
            .insert(2, reset(RttResetStatus::Closing));
        assert!(app.rtt_confirm_reset(KEY, 1).is_err());
        app.rtt_forget_reset(1);
        assert_eq!(app.rtt_reset_status(1), None);
        assert_eq!(app.rtt_reset_status(2), Some(RttResetStatus::Closing));
        assert!(app.rtt_take_reconnect(2).is_none());
        app.rtt_cancel_reset(2);
        assert!(app.rtt_take_reconnect(2).is_none());
        assert_eq!(app.rtt_reset_status(2), Some(RttResetStatus::Cancelled));
    }

    #[test]
    fn abandoned_background_reconnect_retains_restart_guard_until_discard_finishes() {
        let mut app = AppService::with_mode(ServiceMode::Mock);
        let r = reset(RttResetStatus::Reconnecting);
        let guard = r.reconnect_cancel.clone();
        app.rtt_resets.items.insert(1, r);
        app.rtt_cancel_reset(1);
        assert!(guard.load(Ordering::Acquire));
        app.rtt_forget_reset(1);
        assert!(!app.rtt_resets_idle());
        drop(guard);
        assert!(app.rtt_resets_idle());
    }

    #[test]
    fn unsupported_methods_and_unoffered_confirmation_never_admit_or_fall_back() {
        let mut app = AppService::with_mode(ServiceMode::Mock);
        assert!(app.rtt_reset_methods(KEY).is_empty());
        for method in [RttResetMethod::System, RttResetMethod::HardwarePin] {
            assert!(app.rtt_prepare_reset_for(KEY, method).is_err());
        }

        // An offer lacking the selected method cannot submit another method.
        let mut r = reset(RttResetStatus::Pending);
        r.request = None;
        app.rtt_resets.items.insert(1, r);
        assert!(
            app.rtt_confirm_reset_for(KEY, 1, RttResetMethod::HardwarePin)
                .is_err()
        );
        assert_eq!(
            app.rtt_reset_status(1),
            Some(RttResetStatus::FailedNotIssued)
        );
        assert!(
            app.rtt_confirm_reset_for(KEY, 1, RttResetMethod::System)
                .is_err()
        );
        assert_eq!(app.rtt_resets.items[&1].request, None);
        assert!(app.rtt_take_reconnect(1).is_none());
    }

    #[test]
    fn wrong_epoch_and_cancelled_method_choice_leave_no_reset_admission() {
        let mut app = AppService::with_mode(ServiceMode::Mock);
        let mut r = reset(RttResetStatus::Pending);
        r.request = None;
        app.rtt_resets.items.insert(1, r);
        assert!(
            app.rtt_confirm_reset_for(
                SessionKey {
                    epoch: KEY.epoch + 1,
                    ..KEY
                },
                1,
                RttResetMethod::HardwarePin,
            )
            .is_err()
        );
        assert_eq!(app.rtt_reset_status(1), Some(RttResetStatus::Pending));
        app.rtt_cancel_reset(1);
        for method in [RttResetMethod::System, RttResetMethod::HardwarePin] {
            assert!(app.rtt_confirm_reset_for(KEY, 1, method).is_err());
        }
        assert_eq!(app.rtt_reset_status(1), Some(RttResetStatus::Cancelled));
        assert_eq!(app.rtt_resets.items[&1].request, None);
        assert!(app.rtt_take_reconnect(1).is_none());
    }

    #[test]
    fn settle_delay_starts_at_clean_retirement_and_ignores_preview_expiry_after_admission() {
        let mut r = reset(RttResetStatus::Closing);
        let before = Instant::now();
        r.deadline = before - Duration::from_secs(1);
        assert_eq!(r.reconnect_delay, Duration::from_millis(1500));
        r.reconnect_delay = Duration::from_millis(2750);
        r.observe(KEY, &confirmed(4));
        assert_eq!(r.reconnect_not_before, None);
        r.observe(KEY, &closed());
        assert_eq!(r.reconnect_not_before, None);
        let retired = before + Duration::from_secs(2);
        r.disconnected_at(true, retired);
        assert_eq!(r.status, RttResetStatus::ReadyToReconnect);
        assert_eq!(
            r.reconnect_not_before,
            Some(retired + Duration::from_millis(2750))
        );
        // Duplicate late retirement cannot re-arm the waiting clock.
        r.disconnected_at(true, retired + Duration::from_secs(5));
        assert_eq!(
            r.reconnect_not_before,
            Some(retired + Duration::from_millis(2750))
        );
    }

    #[test]
    fn reconnect_wait_uses_absolute_deadline_and_bounded_cancel_slices() {
        use std::cell::{Cell, RefCell};

        let start = Instant::now();
        let current = Cell::new(start + Duration::from_millis(10));
        let wait_slices = RefCell::new(Vec::new());
        let cancel = AtomicBool::new(false);
        let until = start + Duration::from_millis(55);
        wait_reconnect_delay(
            until,
            &cancel,
            || current.get(),
            |step| {
                wait_slices.borrow_mut().push(step);
                current.set(current.get() + step);
            },
        )
        .unwrap();
        assert_eq!(current.get(), until);
        assert_eq!(
            *wait_slices.borrow(),
            [
                Duration::from_millis(20),
                Duration::from_millis(20),
                Duration::from_millis(5),
            ]
        );

        // Scheduler arrived after settle time; no repeated wait.
        wait_reconnect_delay(
            until,
            &cancel,
            || until + Duration::from_secs(1),
            |_| panic!("late worker must not wait again"),
        )
        .unwrap();

        let current = Cell::new(start);
        let error = wait_reconnect_delay(
            until,
            &cancel,
            || current.get(),
            |step| {
                assert_eq!(step, Duration::from_millis(20));
                current.set(current.get() + step);
                cancel.store(true, Ordering::Release);
            },
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(current.get(), start + Duration::from_millis(20));

        assert_eq!(
            wait_reconnect_delay(start, &cancel, || start, |_| panic!("already cancelled"))
                .unwrap_err()
                .kind(),
            io::ErrorKind::Interrupted
        );
        cancel.store(false, Ordering::Release);
        wait_reconnect_delay(start, &cancel, || start, |_| panic!("zero delay")).unwrap();
    }

    #[test]
    fn delay_limits_checked_before_any_exact_reset_admission() {
        let mut app = AppService::with_mode(ServiceMode::Mock);
        let excess = Duration::from_millis(60_001);
        assert!(matches!(
            app.rtt_prepare_reset_with_delay(KEY, excess),
            Err(Error::InvalidConfiguration(_))
        ));
        for accepted in [Duration::ZERO, MAX_RECONNECT_DELAY] {
            assert!(
                matches!(
                    app.rtt_prepare_reset_with_delay(KEY, accepted),
                    Err(Error::Operation(_))
                ),
                "valid delay reaches unsupported-session check"
            );
        }
        let mut r = reset(RttResetStatus::Pending);
        r.request = None;
        app.rtt_resets.items.insert(1, r);
        assert!(matches!(
            app.rtt_confirm_reset_for_with_delay(KEY, 1, RttResetMethod::System, excess),
            Err(Error::InvalidConfiguration(_))
        ));
        assert_eq!(
            app.rtt_reset_status(1),
            Some(RttResetStatus::FailedNotIssued)
        );
        assert_eq!(app.rtt_resets.items[&1].request, None);
        assert!(app.rtt_take_reconnect(1).is_none());
    }

    #[test]
    fn expired_pending_receipt_is_not_confirmable() {
        let mut app = AppService::with_mode(ServiceMode::Mock);
        let mut r = reset(RttResetStatus::Pending);
        r.deadline = Instant::now() - Duration::from_secs(1);
        r.request = None;
        app.rtt_resets.items.insert(1, r);
        assert_eq!(
            app.rtt_reset_status(1),
            Some(RttResetStatus::FailedNotIssued)
        );
        assert!(app.rtt_confirm_reset(KEY, 1).is_err());
        app.rtt_forget_reset(1);
        assert_eq!(app.rtt_reset_status(1), None);
    }
}
