//! Test-gated policy only. Returns instructions for a future integration; no I/O,
//! paths, device commands, recorder mutation or MCP exposure are implemented.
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
