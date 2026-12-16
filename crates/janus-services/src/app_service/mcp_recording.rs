//! Test-gated reducer and isolated Windows recorder proofs. The reducer has no
//! I/O, and fixtures use synthetic provenance-bearing events and scratch storage.
//! No MCP endpoint, real-device access, or production action is implemented.
//! The trusted app supplies current authorized exact source/owner/root identity
//! and one monotonic clock sampled on dispatch. An authenticated admission layer
//! must never present a previously retired epoch as current. Before opening any
//! file, future integration must atomically acquire the real writer for the
//! exact CaptureId and recheck source and root within that same acquisition.
//! Neither a snapshot nor Start is an exclusive writer reservation. Enforce
//! limits on actual output bytes (including metadata), consume Drain immediately,
//! and acknowledge terminal outcome only after writer cleanup releases ownership.
use super::StreamBinding;
use crate::SessionKey;
use janus_core::TransportType;
use std::time::Duration;

#[cfg(windows)]
mod writer;

const CONSENT_TTL: Duration = Duration::from_secs(10);
const LIMITS: Limits = Limits {
    max_bytes: 32 * 1024 * 1024,
    max_duration: Duration::from_secs(300),
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct OwnerEpoch(u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CaptureId(u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Ticket(u64);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Scope {
    owner: OwnerEpoch,
    source: SessionKey,
    binding: StreamBinding,
    root_revision: u64,
}

#[derive(Clone, Copy)]
struct Current {
    scope: Scope,
    // Assembled by trusted local UI from active hardware, open terminal,
    // suitable route (not RFC forwarding or a transfer task), and root usability.
    eligible: bool,
    // Any other writer, including a manually opened or draining recorder.
    writer_busy: bool,
}

impl Current {
    fn matches(self, expected: Scope) -> bool {
        self.eligible
            && self.scope == expected
            && expected.source.session_id == expected.binding.device_id
            && matches!(
                expected.binding.transport,
                TransportType::Serial | TransportType::BleNative | TransportType::Tcp
            )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Start,
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Starting,
    Active,
    Draining,
    Finished,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    Finished,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reject {
    Mismatch,
    Busy,
    Denied,
    Exhausted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Limits {
    max_bytes: u64,
    max_duration: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Directive {
    Start(CaptureId, Limits),
    Drain(CaptureId),
}

struct Decision {
    scope: Scope,
    ticket: Ticket,
    intent: Option<CaptureId>, // None is start; Some is stop for exactly this capture.
    expires: Duration,
}

struct Capture {
    scope: Scope,
    id: CaptureId,
    status: Status,
    expires: Duration,
    revoked: bool,
}

impl Capture {
    fn pending(&self) -> bool {
        matches!(
            self.status,
            Status::Starting | Status::Active | Status::Draining
        )
    }

    fn drain(&mut self) -> Option<Directive> {
        if matches!(self.status, Status::Starting | Status::Active) {
            self.status = Status::Draining;
            Some(Directive::Drain(self.id))
        } else {
            None
        }
    }
}

#[derive(Default)]
struct Policy {
    serial: u64,
    latest: Duration,
    retired_owner: Option<OwnerEpoch>,
    decision: Option<Decision>,
    recording: Option<Capture>,
}

impl Policy {
    fn allocate(&mut self) -> Result<u64, Reject> {
        self.serial = self.serial.checked_add(1).ok_or(Reject::Exhausted)?;
        Ok(self.serial)
    }

    fn clock(&mut self, now: Duration) -> bool {
        if now < self.latest {
            return false;
        }
        self.latest = now;
        if self.decision.as_ref().is_some_and(|d| now >= d.expires) {
            self.decision = None;
        }
        true
    }

    // Only callable from the approved surface with a fresh current snapshot.
    fn request(
        &mut self,
        scope: Scope,
        action: Action,
        current: Current,
        now: Duration,
    ) -> Result<Ticket, Reject> {
        if scope.owner.0 == 0
            || self.retired_owner == Some(scope.owner)
            || !current.matches(scope)
            || !self.clock(now)
        {
            return Err(Reject::Mismatch);
        }
        if self.decision.is_some() {
            return Err(Reject::Busy);
        }
        let intent = match action {
            Action::Start
                if !current.writer_busy
                    && !self.recording.as_ref().is_some_and(Capture::pending) =>
            {
                None
            }
            Action::Start => return Err(Reject::Busy),
            Action::Stop => Some(
                self.recording
                    .as_ref()
                    .filter(|r| {
                        r.scope == scope
                            && !r.revoked
                            && now < r.expires
                            && matches!(r.status, Status::Starting | Status::Active)
                    })
                    .ok_or(Reject::Mismatch)?
                    .id,
            ),
        };
        let expires = now.checked_add(CONSENT_TTL).ok_or(Reject::Exhausted)?;
        let ticket = Ticket(self.allocate()?);
        self.decision = Some(Decision {
            scope,
            ticket,
            intent,
            expires,
        });
        Ok(ticket)
    }

    // Local accept/deny. Every matching ticket is consumed, even on refusal.
    fn decide(
        &mut self,
        scope: Scope,
        ticket: Ticket,
        allow: bool,
        current: Current,
        now: Duration,
    ) -> Result<Directive, Reject> {
        if !self
            .decision
            .as_ref()
            .is_some_and(|d| d.scope == scope && d.ticket == ticket)
        {
            return Err(Reject::Mismatch);
        }
        let decision = self.decision.take().ok_or(Reject::Mismatch)?;
        if scope.owner.0 == 0
            || self.retired_owner == Some(scope.owner)
            || !self.clock(now)
            || now >= decision.expires
            || !current.matches(scope)
        {
            return Err(Reject::Mismatch);
        }
        if !allow {
            return Err(Reject::Denied);
        }
        if let Some(id) = decision.intent {
            let recorder = self
                .recording
                .as_mut()
                .filter(|r| r.id == id && r.scope == scope && !r.revoked && now < r.expires)
                .ok_or(Reject::Mismatch)?;
            return recorder.drain().ok_or(Reject::Mismatch);
        }
        if current.writer_busy || self.recording.as_ref().is_some_and(Capture::pending) {
            return Err(Reject::Busy);
        }
        let expires = now
            .checked_add(LIMITS.max_duration)
            .ok_or(Reject::Exhausted)?;
        let id = CaptureId(self.allocate()?);
        self.recording = Some(Capture {
            id,
            scope,
            status: Status::Starting,
            expires,
            revoked: false,
        });
        Ok(Directive::Start(id, LIMITS))
    }

    fn refresh(&mut self, current: Option<Current>, now: Duration) -> Option<Directive> {
        let clock_ok = self.clock(now);
        if self
            .decision
            .as_ref()
            .is_some_and(|d| !clock_ok || !current.is_some_and(|c| c.matches(d.scope)))
        {
            self.decision = None;
        }
        let r = self.recording.as_mut()?;
        if !clock_ok
            || !current.is_some_and(|c| c.matches(r.scope))
            || (r.pending() && now >= r.expires)
        {
            r.revoked = true;
            return r.drain();
        }
        None
    }

    fn revoke(&mut self, owner: OwnerEpoch) -> Option<Directive> {
        // Not a time observation: a foreign epoch has no effect on consent,
        // publication, or the active writer, regardless of numeric ordering.
        let has_decision = self
            .decision
            .as_ref()
            .is_some_and(|d| d.scope.owner == owner);
        let has_capture = self
            .recording
            .as_ref()
            .is_some_and(|r| r.scope.owner == owner);
        if has_decision || has_capture {
            self.retired_owner = Some(owner);
        }
        if has_decision {
            self.decision = None;
        }
        if has_capture {
            let r = self.recording.as_mut()?;
            r.revoked = true;
            return r.drain();
        }
        None
    }

    fn writer_opened(
        &mut self,
        id: CaptureId,
        current: Option<Current>,
        now: Duration,
    ) -> Option<Directive> {
        // An unrelated/delayed notification cannot advance time or stop another run.
        if !self
            .recording
            .as_ref()
            .is_some_and(|r| r.id == id && r.pending())
        {
            return None;
        }
        if let Some(drain) = self.refresh(current, now) {
            return Some(drain);
        }
        let r = self.recording.as_mut()?;
        match r.status {
            Status::Starting => r.status = Status::Active,
            // Ensure a late successful open is cancelled even if a previous
            // drain action was already sent before the worker acquired resources.
            Status::Draining => return Some(Directive::Drain(id)),
            _ => {}
        }
        None
    }

    fn writer_finished(&mut self, id: CaptureId, outcome: Outcome, now: Duration) -> bool {
        if !self.recording.as_ref().is_some_and(|r| {
            r.id == id
                && r.pending()
                && (r.status != Status::Starting || outcome == Outcome::Failed)
        }) || !self.clock(now)
        {
            return false;
        }
        let Some(r) = &mut self.recording else {
            return false;
        };
        r.status = match outcome {
            Outcome::Finished => Status::Finished,
            Outcome::Failed => Status::Failed,
        };
        if self.decision.as_ref().is_some_and(|d| d.intent == Some(id)) {
            self.decision = None;
        }
        true
    }

    // Caller must refresh against trusted current identity before exposing status.
    fn status(&self, scope: Scope) -> Option<Status> {
        self.recording
            .as_ref()
            .filter(|r| r.scope == scope && !r.revoked)
            .map(|r| r.status)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn seconds(value: u64) -> Duration {
        Duration::from_secs(value)
    }

    fn scope(owner: u64, session_epoch: u64, binding_gen: u64, root_revision: u64) -> Scope {
        Scope {
            owner: OwnerEpoch(owner),
            source: SessionKey {
                session_id: 9,
                epoch: session_epoch,
            },
            binding: StreamBinding {
                device_id: 9,
                generation: binding_gen,
                transport: TransportType::Serial,
                protocol: crate::ProtocolDescriptor {
                    id: "plain-text",
                    version: 1,
                    name: "PlainText",
                    max_frame_bytes: 4096,
                },
            },
            root_revision,
        }
    }

    fn open(scope: Scope) -> Current {
        Current {
            scope,
            eligible: true,
            writer_busy: false,
        }
    }

    #[test]
    fn approved_exact_target_only_and_terminal_state_belong_to_owner() {
        let expected = scope(3, 7, 4, 1);
        let mut recorder = Policy::default();
        let ticket = recorder
            .request(expected, Action::Start, open(expected), seconds(1))
            .unwrap();
        let foreign = scope(4, 7, 4, 1);
        assert_eq!(
            recorder.decide(foreign, ticket, true, open(expected), seconds(2)),
            Err(Reject::Mismatch)
        );
        let Directive::Start(id, limits) = recorder
            .decide(expected, ticket, true, open(expected), seconds(2))
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(limits.max_bytes, 32 * 1024 * 1024);
        assert_eq!(recorder.status(expected), Some(Status::Starting));
        assert_eq!(recorder.status(foreign), None);
        assert_eq!(
            recorder.decide(expected, ticket, true, open(expected), seconds(2)),
            Err(Reject::Mismatch)
        );
        assert_eq!(
            recorder.writer_opened(id, Some(open(expected)), seconds(3)),
            None
        );
        assert_eq!(recorder.status(expected), Some(Status::Active));
        let stop = recorder
            .request(expected, Action::Stop, open(expected), seconds(4))
            .unwrap();
        assert_eq!(
            recorder.decide(expected, stop, true, open(expected), seconds(4)),
            Ok(Directive::Drain(id))
        );
        assert_eq!(recorder.status(expected), Some(Status::Draining));
        assert!(recorder.writer_finished(id, Outcome::Finished, seconds(5)));
        assert_eq!(recorder.status(expected), Some(Status::Finished));
    }

    #[test]
    fn opening_revocation_drains_exact_capture_and_ignores_delayed_events() {
        let expected = scope(1, 1, 1, 1);
        let mut recorder = Policy::default();
        let ticket = recorder
            .request(expected, Action::Start, open(expected), seconds(1))
            .unwrap();
        let Directive::Start(old, _) = recorder
            .decide(expected, ticket, true, open(expected), seconds(1))
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(recorder.revoke(expected.owner), Some(Directive::Drain(old)));
        assert_eq!(
            recorder.writer_opened(old, Some(open(expected)), seconds(3)),
            Some(Directive::Drain(old))
        );
        assert_eq!(recorder.status(expected), None);
        assert!(recorder.writer_finished(old, Outcome::Failed, seconds(4)));
        let other = scope(2, 1, 1, 1);
        let ticket = recorder
            .request(other, Action::Start, open(other), seconds(5))
            .unwrap();
        let Directive::Start(new, _) = recorder
            .decide(other, ticket, true, open(other), seconds(5))
            .unwrap()
        else {
            panic!()
        };
        assert_ne!(old, new);
        assert!(!recorder.writer_finished(old, Outcome::Finished, seconds(6)));
        assert_eq!(recorder.status(other), Some(Status::Starting));
    }

    #[test]
    fn no_reservation_on_busy_changed_or_expired_approval() {
        let mut recorder = Policy::default();
        let expected = scope(1, 1, 1, 1);
        let manual = Current {
            writer_busy: true,
            ..open(expected)
        };
        assert_eq!(
            recorder.request(expected, Action::Start, manual, seconds(0)),
            Err(Reject::Busy)
        );
        for (now, changed) in [
            (0, scope(1, 2, 1, 1)),
            (1, scope(1, 1, 2, 1)),
            (2, scope(1, 1, 1, 2)),
        ] {
            let ticket = recorder
                .request(expected, Action::Start, open(expected), seconds(now))
                .unwrap();
            assert_eq!(
                recorder.decide(expected, ticket, true, open(changed), seconds(now)),
                Err(Reject::Mismatch)
            );
            assert_eq!(recorder.status(expected), None);
        }
        let ticket = recorder
            .request(expected, Action::Start, open(expected), seconds(3))
            .unwrap();
        assert_eq!(
            recorder.decide(expected, ticket, true, open(expected), seconds(13)),
            Err(Reject::Mismatch)
        );
        let ticket = recorder
            .request(expected, Action::Start, open(expected), seconds(14))
            .unwrap();
        assert_eq!(
            recorder.decide(expected, ticket, true, manual, seconds(14)),
            Err(Reject::Busy)
        );
    }

    #[test]
    fn source_disappearance_and_timeout_drain_same_owner_never_reopen() {
        for reason_time in [2, 301] {
            let mut recorder = Policy::default();
            let expected = scope(1, 1, 1, 1);
            let ticket = recorder
                .request(expected, Action::Start, open(expected), seconds(1))
                .unwrap();
            let Directive::Start(id, _) = recorder
                .decide(expected, ticket, true, open(expected), seconds(1))
                .unwrap()
            else {
                panic!()
            };
            recorder.writer_opened(id, Some(open(expected)), seconds(1));
            let current = (reason_time > 2).then_some(open(expected));
            assert_eq!(
                recorder.refresh(current, seconds(reason_time)),
                Some(Directive::Drain(id))
            );
            assert_eq!(recorder.refresh(current, seconds(reason_time)), None);
            assert_eq!(recorder.status(expected), None);
        }
    }
    #[test]
    fn denial_rewind_revoked_owner_and_wrong_transport_cannot_reactivate() {
        let expected = scope(1, 1, 1, 1);
        let mut recorder = Policy::default();
        let mut wrong = expected;
        wrong.binding.transport = TransportType::Mqtt;
        assert_eq!(
            recorder.request(wrong, Action::Start, open(wrong), seconds(1)),
            Err(Reject::Mismatch)
        );
        let denied = recorder
            .request(expected, Action::Start, open(expected), seconds(1))
            .unwrap();
        assert_eq!(
            recorder.decide(expected, denied, false, open(expected), seconds(1)),
            Err(Reject::Denied)
        );
        assert_eq!(
            recorder.decide(expected, denied, true, open(expected), seconds(1)),
            Err(Reject::Mismatch)
        );
        let permit = recorder
            .request(expected, Action::Start, open(expected), seconds(2))
            .unwrap();
        let Ok(Directive::Start(id, _)) =
            recorder.decide(expected, permit, true, open(expected), seconds(2))
        else {
            panic!()
        };
        assert!(!recorder.writer_finished(id, Outcome::Finished, seconds(2)));
        recorder.writer_opened(id, Some(open(expected)), seconds(3));
        assert_eq!(
            recorder.refresh(Some(open(expected)), seconds(2)),
            Some(Directive::Drain(id))
        );
        assert!(recorder.writer_finished(id, Outcome::Failed, seconds(4)));
        assert_eq!(recorder.revoke(expected.owner), None);
        assert_eq!(
            recorder.request(expected, Action::Start, open(expected), seconds(5)),
            Err(Reject::Mismatch)
        );
        let next = scope(2, 1, 1, 1);
        let consent = recorder
            .request(next, Action::Start, open(next), seconds(5))
            .unwrap();
        let Ok(Directive::Start(id, _)) =
            recorder.decide(next, consent, true, open(next), seconds(5))
        else {
            panic!()
        };
        assert!(recorder.writer_finished(id, Outcome::Failed, seconds(6)));
        assert_eq!(recorder.status(next), Some(Status::Failed));
    }
    #[test]
    fn foreign_revokes_do_not_cancel_pending_or_owned_capture() {
        let expected = scope(5, 1, 1, 1);
        let mut recorder = Policy::default();
        let ticket = recorder
            .request(expected, Action::Start, open(expected), seconds(1))
            .unwrap();
        assert_eq!(recorder.revoke(OwnerEpoch(4)), None);
        assert_eq!(recorder.revoke(OwnerEpoch(6)), None);
        let Ok(Directive::Start(id, _)) =
            recorder.decide(expected, ticket, true, open(expected), seconds(2))
        else {
            panic!("foreign revokes must not affect consent")
        };
        recorder.writer_opened(id, Some(open(expected)), seconds(2));
        assert_eq!(recorder.revoke(OwnerEpoch(4)), None);
        assert_eq!(recorder.revoke(OwnerEpoch(6)), None);
        assert_eq!(recorder.status(expected), Some(Status::Active));
        let stop = recorder
            .request(expected, Action::Stop, open(expected), seconds(3))
            .unwrap();
        assert_eq!(recorder.revoke(OwnerEpoch(6)), None);
        assert_eq!(
            recorder.decide(expected, stop, true, open(expected), seconds(3)),
            Ok(Directive::Drain(id))
        );
    }
}

#[cfg(windows)]
#[derive(Clone, Copy)]
struct FixtureAdmission<'a> {
    // Synthetic open snapshot: real integration must derive it from the
    // already-authorized actual live session, not wire data or a button event.
    open: SessionKey,
    root_revision: u64,
    root: &'a std::path::Path,
    origin: std::time::Instant,
}

#[cfg(windows)]
impl super::AppService {
    pub(super) fn fixture_uart_witness(
        &self,
        key: SessionKey,
    ) -> Option<&std::sync::Arc<std::sync::atomic::AtomicBool>> {
        // Only a registered, explicitly owned test route is eligible. Do not
        // attempt to fall back to DeviceId or to any actual L0 session.
        let (registered, live) = self.fixture_uart_registry.get(&key.session_id)?;
        (*registered == key && live.load(std::sync::atomic::Ordering::Acquire)).then_some(live)
    }

    fn fixture_retire_uart(&mut self, key: SessionKey) {
        if let Some(live) = self.fixture_uart_witness(key) {
            // Disable the independently held worker witness before removing
            // its registry entry; a late packet may never recreate it.
            live.store(false, std::sync::atomic::Ordering::Release);
            self.fixture_uart_registry.remove(&key.session_id);
        }
    }

    fn fixture_record_current(&self, scope: Scope, open: SessionKey, root_rev: u64) -> Current {
        Current {
            scope: Scope {
                source: open,
                root_revision: root_rev,
                ..scope
            },
            eligible: self.fixture_uart_witness(open).is_some()
                && open == scope.source
                && self.mode() == super::ServiceMode::Hardware
                && scope.binding.transport == TransportType::Serial
                && self.stream_binding(open.session_id).ok() == Some(scope.binding),
            writer_busy: self
                .recordings
                .get(&open.session_id)
                .is_some_and(|writer| !writer.done() || writer.fixture_owner().is_some()),
        }
    }

    fn fixture_accept_record_start(
        &mut self,
        policy: &mut Policy,
        scope: Scope,
        ticket: Ticket,
        admission: FixtureAdmission<'_>,
        limits: Limits,
    ) -> std::io::Result<CaptureId> {
        use std::io::ErrorKind;
        let current = self.fixture_record_current(scope, admission.open, admission.root_revision);
        let now = admission.origin.elapsed();
        let Decision { intent: None, .. } = policy
            .decision
            .as_ref()
            .ok_or(ErrorKind::PermissionDenied)?
        else {
            return Err(ErrorKind::PermissionDenied.into());
        };
        let Ok(Directive::Start(id, accepted)) = policy.decide(scope, ticket, true, current, now)
        else {
            return Err(ErrorKind::PermissionDenied.into());
        };
        // This AppService owner is exclusive between fresh shared-slot check,
        // permit consumption above and insertion below; no event can interleave.
        let result = (|| {
            if limits.max_bytes > accepted.max_bytes
                || limits.max_duration > accepted.max_duration
                || limits.max_duration.is_zero()
            {
                return Err(ErrorKind::PermissionDenied.into());
            }
            let deadline = std::time::Instant::now()
                .checked_add(limits.max_duration)
                .ok_or(ErrorKind::InvalidInput)?;
            let next = self
                .recording_epoch
                .checked_add(1)
                .ok_or(ErrorKind::InvalidData)?;
            let writer_key = SessionKey {
                session_id: scope.source.session_id,
                epoch: next,
            };
            let witness = self
                .fixture_uart_witness(scope.source)
                .ok_or(ErrorKind::PermissionDenied)?
                .clone();
            let mut writer = crate::recorder::Recorder::start_bounded_raw(
                admission.root,
                writer_key,
                id.0,
                limits.max_bytes,
                deadline,
                witness,
            )?;
            writer.bind_fixture_source(scope.source, scope.binding);
            self.recording_epoch = next;
            self.recordings.insert(scope.source.session_id, writer);
            Ok(id)
        })();
        if result.is_err() {
            policy.writer_finished(id, Outcome::Failed, admission.origin.elapsed());
        }
        result
    }

    fn fixture_drain_owned(&mut self, policy: &Policy, directive: Directive) -> bool {
        let Directive::Drain(id) = directive else {
            return false;
        };
        let Some(record) = policy
            .recording
            .as_ref()
            .filter(|r| r.id == id && r.status == Status::Draining)
        else {
            return false;
        };
        if let Some(writer) = self.recordings.get_mut(&record.scope.source.session_id)
            && writer.fixture_owner() == Some(id.0)
        {
            writer.stop();
            true
        } else {
            false
        }
    }

    fn fixture_accept_record_stop(
        &mut self,
        policy: &mut Policy,
        scope: Scope,
        ticket: Ticket,
        admission: FixtureAdmission<'_>,
    ) -> bool {
        if !policy.decision.as_ref().is_some_and(|d| d.intent.is_some()) {
            return false;
        }
        let current = self.fixture_record_current(scope, admission.open, admission.root_revision);
        policy
            .decide(scope, ticket, true, current, admission.origin.elapsed())
            .is_ok_and(|directive| self.fixture_drain_owned(policy, directive))
    }

    fn fixture_record_tick(
        &mut self,
        policy: &mut Policy,
        admission: Option<FixtureAdmission<'_>>,
        now: Duration,
    ) {
        let Some(record) = policy.recording.as_ref().filter(|record| record.pending()) else {
            return;
        };
        let scope = record.scope;
        let id = record.id;
        let current =
            admission.map(|v| self.fixture_record_current(scope, v.open, v.root_revision));
        if let Some(drain) = policy.refresh(current, now) {
            self.fixture_drain_owned(policy, drain);
        }
        let Some(writer) = self
            .recordings
            .get(&scope.source.session_id)
            .filter(|w| w.fixture_owner() == Some(id.0))
        else {
            policy.writer_finished(id, Outcome::Failed, now);
            return;
        };
        let (opened, done, status) = (writer.fixture_opened(), writer.done(), writer.status());
        if opened && let Some(drain) = policy.writer_opened(id, current, now) {
            self.fixture_drain_owned(policy, drain);
        }
        if done {
            // Publication does not release the shared slot before this
            // exact terminal acknowledgement. No file/handle is still open.
            let outcome = if status == crate::RecordingStatus::Finished
                && (opened
                    || policy
                        .recording
                        .as_ref()
                        .is_some_and(|r| r.status == Status::Draining))
            {
                Outcome::Finished
            } else {
                Outcome::Failed
            };
            if policy.writer_finished(id, outcome, now) {
                self.recordings.remove(&scope.source.session_id);
            }
        }
    }
}

#[cfg(windows)]
#[test]
fn real_recorder_respects_shared_slot_and_counts_both_raw_files() -> std::io::Result<()> {
    use super::{AppService, Connection, DataPacket, DeviceEvent, Direction, PlainStream};
    use std::{
        io,
        sync::{Arc, atomic::AtomicU64},
        time::Instant,
    };
    fn typed(key: SessionKey, seq: u64, payload: &'static [u8]) -> DeviceEvent {
        DeviceEvent::Transport(
            key,
            seq,
            crate::TransportEvent::Data {
                packet: crate::Packet {
                    timestamp: Instant::now(),
                    direction: Direction::Rx,
                    route: crate::Route::Default,
                    boundary: crate::Boundary::Stream,
                    payload: Arc::from(payload),
                    retain: false,
                    mqtt_qos: None,
                },
                request_id: None,
            },
        )
    }
    let home = std::env::temp_dir().join(format!(
        "janus-mcp-raw-proof-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&home)?;
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            if self.0.parent() == Some(std::env::temp_dir().as_path()) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }
    let home = Cleanup(home);
    let mut app = AppService::new();
    let key = SessionKey {
        session_id: 9,
        epoch: 1,
    };
    app.connections.insert(
        9,
        Connection::Hardware {
            stream: PlainStream::new("serial", Instant::now()),
            generation: Arc::new(AtomicU64::new(0)),
        },
    );
    app.fixture_uart_registry
        .insert(9, (key, Arc::new(std::sync::atomic::AtomicBool::new(true))));
    let selected = Scope {
        owner: OwnerEpoch(5),
        source: key,
        binding: app.stream_binding(9).unwrap(),
        root_revision: 7,
    };
    let mut policy = Policy::default();
    let now = Instant::now();
    let cap = Limits {
        max_bytes: 70,
        max_duration: Duration::from_secs(2),
    };

    let manual = home.0.join("manual");
    app.start_recording(9, &manual, true, false)?;
    assert_eq!(
        policy.request(
            selected,
            Action::Start,
            app.fixture_record_current(selected, key, 7),
            Duration::ZERO
        ),
        Err(Reject::Busy)
    );
    app.stop_recording(9)?;
    while !app.recordings.get(&9).unwrap().done() {
        assert!(now.elapsed() < Duration::from_secs(1));
        std::thread::sleep(Duration::from_millis(2));
    }
    let current = app.fixture_record_current(selected, key, 7);
    let ticket = policy
        .request(selected, Action::Start, current, Duration::ZERO)
        .unwrap();
    let admission = FixtureAdmission {
        open: key,
        root_revision: 7,
        root: &home.0,
        origin: now,
    };
    let _ = app.fixture_accept_record_start(&mut policy, selected, ticket, admission, cap)?;
    assert_eq!(
        app.fixture_accept_record_start(&mut policy, selected, ticket, admission, cap)
            .unwrap_err()
            .kind(),
        io::ErrorKind::PermissionDenied
    );
    assert!(
        app.start_recording(9, &home.0.join("second"), true, false)
            .is_err()
    );
    assert_eq!(
        app.stop_recording(9).unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    app.handle_device_event(
        9,
        DeviceEvent::Packet(DataPacket {
            payload: b"untagged mirror".to_vec(),
            direction: Direction::Rx,
            timestamp: Instant::now(),
        }),
    );
    app.handle_device_event(
        9,
        typed(SessionKey { epoch: 2, ..key }, 99, b"stale foreign epoch"),
    );
    app.handle_device_event(9, typed(key, 1, b"first packet"));
    app.handle_device_event(9, typed(key, 1, b"duplicate replay"));
    app.handle_device_event(9, typed(key, 2, b"second packet"));
    app.handle_device_event(9, typed(key, 3, b"last packet"));
    while !app.recordings.get(&9).unwrap().done() {
        assert!(now.elapsed() < Duration::from_secs(3));
        std::thread::sleep(Duration::from_millis(2));
    }
    let family = home.0.join("log/uart/mcp");
    let paths = std::fs::read_dir(&family)?
        .map(|e| e.map(|e| e.path()))
        .collect::<io::Result<Vec<_>>>()?;
    assert_eq!(paths.len(), 2);
    let used = paths
        .iter()
        .map(|p| std::fs::metadata(p).unwrap().len())
        .sum::<u64>();
    assert!(used <= cap.max_bytes);
    let payload = paths
        .iter()
        .find(|path| path.extension().is_some_and(|ext| ext == "dat"))
        .unwrap();
    assert_eq!(std::fs::read(payload)?, b"first packetsecond packet");
    assert_eq!(
        app.recording_status(9),
        Some(crate::RecordingStatus::Finished)
    );
    assert!(
        app.start_recording(9, &home.0.join("still-held"), true, false)
            .is_err()
    );
    app.fixture_record_tick(&mut policy, Some(admission), now.elapsed());
    assert_eq!(policy.status(selected), Some(Status::Finished));
    assert!(!app.recordings.contains_key(&9));
    let stop_case = policy
        .request(
            selected,
            Action::Start,
            app.fixture_record_current(selected, key, 7),
            now.elapsed(),
        )
        .unwrap();
    app.fixture_accept_record_start(&mut policy, selected, stop_case, admission, LIMITS)?;
    let stop = policy
        .request(
            selected,
            Action::Stop,
            app.fixture_record_current(selected, key, 7),
            now.elapsed(),
        )
        .unwrap();
    let foreign = Scope {
        owner: OwnerEpoch(6),
        ..selected
    };
    assert!(!app.fixture_accept_record_stop(&mut policy, foreign, stop, admission));
    assert!(app.fixture_accept_record_stop(&mut policy, selected, stop, admission));
    assert_eq!(policy.status(selected), Some(Status::Draining));
    let drain_by = Instant::now() + Duration::from_secs(2);
    while policy.status(selected) == Some(Status::Draining) {
        assert!(Instant::now() < drain_by);
        app.fixture_record_tick(&mut policy, Some(admission), now.elapsed());
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(policy.status(selected), Some(Status::Finished));
    assert!(!app.recordings.contains_key(&9));

    let permit = policy
        .request(
            selected,
            Action::Start,
            app.fixture_record_current(selected, key, 7),
            now.elapsed(),
        )
        .unwrap();
    let id = app.fixture_accept_record_start(&mut policy, selected, permit, admission, LIMITS)?;
    let until = Instant::now() + Duration::from_secs(2);
    while !app.recordings.get(&9).unwrap().fixture_opened() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(2));
    }
    app.bind_protocol(
        selected.binding,
        "json-lines",
        1,
        Some(crate::NumericMapping {
            pointer: "/x",
            channel: "x",
        }),
    )
    .map_err(io::Error::other)?;
    app.handle_device_event(9, typed(key, 4, b"replacement packet must stay out"));
    while !app.recordings.get(&9).unwrap().done() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(2));
    }
    let exact_file = family.join(format!("capture-{:016x}.dat", id.0));
    assert_eq!(std::fs::metadata(&exact_file)?.len(), 0);
    app.fixture_record_tick(&mut policy, Some(admission), now.elapsed());
    assert!(!app.recordings.contains_key(&9));
    assert_eq!(policy.status(selected), None);

    // A revoked/removed exact live registry entry must stop dispatch even
    // while the old connection and the matching typed packet still exist.
    let rebound = Scope {
        binding: app.stream_binding(9).unwrap(),
        ..selected
    };
    let ticket = policy
        .request(
            rebound,
            Action::Start,
            app.fixture_record_current(rebound, key, 7),
            now.elapsed(),
        )
        .unwrap();
    let id = app.fixture_accept_record_start(&mut policy, rebound, ticket, admission, LIMITS)?;
    let until = Instant::now() + Duration::from_secs(2);
    while !app.recordings.get(&9).unwrap().fixture_opened() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(2));
    }
    app.fixture_retire_uart(key);
    assert!(!app.fixture_record_current(rebound, key, 7).eligible);
    app.handle_device_event(9, typed(key, 5, b"removed registry sentinel"));
    while !app.recordings.get(&9).unwrap().done() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(
        std::fs::metadata(family.join(format!("capture-{:016x}.dat", id.0)))?.len(),
        0
    );
    app.fixture_record_tick(&mut policy, Some(admission), now.elapsed());
    assert!(!app.recordings.contains_key(&9));
    assert_eq!(policy.status(rebound), None);

    // If the registered witness is lost before worker dispatch, even its
    // fixed namespace and header must not be created.
    let unopened = home.0.join("withdrawn");
    std::fs::create_dir(&unopened)?;
    let worker = crate::recorder::Recorder::start_bounded_raw(
        &unopened,
        key,
        117,
        LIMITS.max_bytes,
        Instant::now() + Duration::from_secs(2),
        Arc::new(std::sync::atomic::AtomicBool::new(false)),
    )?;
    let until = Instant::now() + Duration::from_secs(2);
    while !worker.done() {
        assert!(Instant::now() < until);
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(!worker.fixture_opened());
    assert!(!unopened.join("log").exists());

    // Reparse destination is another empty directory under this isolated
    // test root, never a user directory or a remote target.
    let sandbox = home.0.join("reparse-check");
    let plain = sandbox.join("unrelated");
    std::fs::create_dir_all(&plain)?;
    let filter = sandbox.join("log");
    match std::os::windows::fs::symlink_dir(&plain, &filter) {
        Ok(()) => {
            let mut writer = crate::recorder::Recorder::start_bounded_raw(
                &sandbox,
                key,
                118,
                LIMITS.max_bytes,
                Instant::now() + Duration::from_secs(2),
                Arc::new(std::sync::atomic::AtomicBool::new(true)),
            )?;
            let until = Instant::now() + Duration::from_secs(2);
            while !writer.done() {
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(2));
            }
            assert!(!writer.fixture_opened());
            assert!(matches!(writer.status(), crate::RecordingStatus::Failed(_)));
            assert!(std::fs::read_dir(&plain)?.next().is_none());
            writer.stop();
            std::fs::remove_dir(&filter)?;
        }
        Err(error) if matches!(error.raw_os_error(), Some(1314 | 5)) => {
            eprintln!("isolated Windows symbolic-link assertion unavailable: {error}");
            std::fs::write(&filter, b"untouched")?;
            let writer = crate::recorder::Recorder::start_bounded_raw(
                &sandbox,
                key,
                118,
                LIMITS.max_bytes,
                Instant::now() + Duration::from_secs(2),
                Arc::new(std::sync::atomic::AtomicBool::new(true)),
            )?;
            let until = Instant::now() + Duration::from_secs(2);
            while !writer.done() {
                assert!(Instant::now() < until);
                std::thread::sleep(Duration::from_millis(2));
            }
            assert!(!writer.fixture_opened());
            assert!(matches!(writer.status(), crate::RecordingStatus::Failed(_)));
            assert_eq!(std::fs::read(filter)?, b"untouched");
        }
        Err(error) => return Err(error),
    }
    Ok(())
}
