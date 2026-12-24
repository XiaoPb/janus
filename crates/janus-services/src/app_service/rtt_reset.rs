use super::*;
use crate::{SessionKey, TransportEvent, TransportState};
use janus_transports::{
    rtt,
    session::{RequestId, RttResetOutcome, RttResetWitness},
};
use std::io;

pub type RttResetId = u64;
const PREVIEW_TTL: Duration = Duration::from_secs(30);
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

struct Reset {
    key: SessionKey,
    deadline: Instant,
    witness: Option<RttResetWitness>,
    config: Option<rtt::Config>,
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
                RttResetOutcome::Unknown(error) => {
                    self.status = RttResetStatus::FailedUnknown;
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
        if self.status == RttResetStatus::Closing {
            self.status = if gone && self.closed && self.acknowledged {
                RttResetStatus::ReadyToReconnect
            } else {
                RttResetStatus::FailedUnknown
            };
        } else if self.status == RttResetStatus::Pending {
            self.status = RttResetStatus::Cancelled;
            self.witness = None;
        }
    }
}

/// Unforgeable, once-taken reconnect intent. Neither the UI form nor another
/// session supplies a destination or changes the already resolved backend.
pub struct PinnedRttReconnect {
    id: RttResetId,
    config: rtt::Config,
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

impl PinnedRttReconnect {
    pub fn open(self) -> io::Result<PreparedRttReconnect> {
        if self.cancelled.load(Ordering::Acquire) {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "RTT reconnect cancelled",
            ));
        }
        let ready = NetworkTarget::RttUsb(self.config).open()?;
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
        self.mode == ServiceMode::Hardware
            && !self.lua_owns_session(key)
            && self.devices.rtt_reset_witness(key).is_some()
    }

    fn require_idle_rtt_reset(&self, key: SessionKey) -> Result<(), Error> {
        if !self.rtt_reset_available(key) {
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
        self.require_idle_rtt_reset(key)?;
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
        let witness = self
            .devices
            .rtt_reset_witness(key)
            .ok_or_else(|| refused("RTT reset capability changed"))?;
        let config = witness.reconnect_config().clone();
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
        };
        self.rtt_resets.items.insert(
            id,
            Reset {
                key,
                deadline: now + PREVIEW_TTL,
                witness: Some(witness),
                config: Some(config),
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
        let reset = self
            .rtt_resets
            .items
            .get_mut(&id)
            .filter(|r| r.key == key && r.status == RttResetStatus::Pending)
            .ok_or_else(|| refused("RTT reset confirmation is stale"))?;
        let witness = reset
            .witness
            .take()
            .ok_or_else(|| refused("RTT reset already consumed"))?;
        let deadline = reset.deadline;
        // A rejected confirmation may never be submitted again.
        reset.status = RttResetStatus::FailedNotIssued;
        if Instant::now() >= deadline {
            return Err(refused("RTT reset confirmation expired"));
        }
        for event in self.devices.drain_ready_snapshot(key.session_id) {
            self.handle_device_event(key.session_id, event);
        }
        self.require_idle_rtt_reset(key)?;
        let request = self.devices.reset_rtt_if_idle(key, witness, deadline)?;
        let reset = self
            .rtt_resets
            .items
            .get_mut(&id)
            .expect("local confirmation owns ticket");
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
        let config = reset.config.take()?;
        reset.status = RttResetStatus::Reconnecting;
        Some(PinnedRttReconnect {
            id,
            config,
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
            reset.witness = None;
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

    pub(super) fn observe_rtt_reset(&mut self, key: SessionKey, event: &TransportEvent) {
        for reset in self.rtt_resets.items.values_mut() {
            reset.observe(key, event);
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
            witness: None,
            config: None,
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
