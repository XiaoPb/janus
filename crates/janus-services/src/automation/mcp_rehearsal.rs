//! Opt-in local authority around the real executor, not an editable or imported plan.
use super::{AppService, AutomationState, Route, RunId, SendRequest, SessionKey, Step};
use crate::{ServiceMode, StreamBinding, TransportState, TransportType};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const PLAN: [Step; 2] = [Step::Wait(10000), Step::Wait(10000)];
const APPROVAL_TIME: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RehearsalAction {
    Start,
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RehearsalStatus {
    Idle,
    Running,
    Paused,
    Stopping,
    Completed,
    Stopped,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RehearsalRefusal {
    Stale,
    Busy,
    Cancelled,
}

/// The desktop owns the grant. Dropping it also retires the active run on the next
/// automation tick. A grant is not transferable to another AppService instance.
pub struct McpAutomationRehearsal {
    session: SessionKey,
    binding: StreamBinding,
    identity: Arc<()>,
    run: Option<(RunId, Arc<()>)>,
    decision: Option<(u64, RehearsalAction, Instant)>,
    next_decision: u64,
    observed: Instant,
    revoked: bool,
}

#[derive(Clone, Copy)]
struct Current {
    session: SessionKey,
    binding: StreamBinding,
}

pub struct RehearsalConsent {
    owner: std::sync::Weak<()>,
    ticket: u64,
}

impl McpAutomationRehearsal {
    fn revoke(&mut self) {
        self.revoked = true;
        self.decision = None;
    }

    fn observe(&mut self, now: Instant) -> Result<(), RehearsalRefusal> {
        if self.revoked || now < self.observed {
            self.revoke();
            return Err(RehearsalRefusal::Stale);
        }
        self.observed = now;
        Ok(())
    }

    fn consume(
        &mut self,
        consent: RehearsalConsent,
        now: Instant,
    ) -> Result<RehearsalAction, RehearsalRefusal> {
        if !consent.owner.ptr_eq(&Arc::downgrade(&self.identity))
            || self
                .decision
                .is_none_or(|(ticket, _, _)| ticket != consent.ticket)
        {
            return Err(RehearsalRefusal::Stale);
        }
        let (_, action, deadline) = self.decision.take().expect("verified current consent");
        if now >= deadline {
            return Err(RehearsalRefusal::Cancelled);
        }
        Ok(action)
    }
}

impl AppService {
    fn current_rehearsal_source(
        &self,
        session: SessionKey,
        binding: StreamBinding,
    ) -> Option<Current> {
        (self.mode() == ServiceMode::Hardware
            && session.session_id == binding.device_id
            && binding.transport == TransportType::Serial
            && self
                .live_session(session)
                .is_some_and(|live| live.state == TransportState::Open)
            && self.stream_binding(session.session_id).ok() == Some(binding))
        .then_some(Current { session, binding })
    }

    pub fn grant_mcp_automation_rehearsal(
        &mut self,
        binding: StreamBinding,
        session: SessionKey,
        now: Instant,
    ) -> Result<McpAutomationRehearsal, RehearsalRefusal> {
        let source = self
            .current_rehearsal_source(session, binding)
            .ok_or(RehearsalRefusal::Stale)?;
        if self
            .automation
            .rehearsal_owner
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .is_some()
        {
            return Err(RehearsalRefusal::Busy);
        }
        let identity = Arc::new(());
        self.automation.rehearsal_owner = Some(Arc::downgrade(&identity));
        Ok(McpAutomationRehearsal {
            session: source.session,
            binding: source.binding,
            identity,
            run: None,
            decision: None,
            next_decision: 0,
            observed: now,
            revoked: false,
        })
    }

    fn owns_rehearsal(&self, grant: &McpAutomationRehearsal) -> bool {
        self.automation
            .rehearsal_owner
            .as_ref()
            .is_some_and(|owner| owner.ptr_eq(&Arc::downgrade(&grant.identity)))
    }

    fn check_rehearsal(
        &mut self,
        grant: &mut McpAutomationRehearsal,
        now: Instant,
    ) -> Result<(), RehearsalRefusal> {
        if !self.owns_rehearsal(grant) {
            return Err(RehearsalRefusal::Stale);
        }
        if grant.observe(now).is_err()
            || self
                .current_rehearsal_source(grant.session, grant.binding)
                .is_none()
        {
            self.revoke_mcp_automation_rehearsal(grant, now);
            return Err(RehearsalRefusal::Stale);
        }
        Ok(())
    }

    pub fn mcp_automation_rehearsal_status(
        &mut self,
        grant: &mut McpAutomationRehearsal,
        now: Instant,
    ) -> Result<RehearsalStatus, RehearsalRefusal> {
        self.check_rehearsal(grant, now)?;
        let Some((id, _)) = &grant.run else {
            return Ok(RehearsalStatus::Idle);
        };
        self.automation_snapshot(grant.session)
            .filter(|snap| snap.id == *id)
            .map(|snap| match snap.state {
                AutomationState::Running => RehearsalStatus::Running,
                AutomationState::Paused => RehearsalStatus::Paused,
                AutomationState::Stopping => RehearsalStatus::Stopping,
                AutomationState::Completed => RehearsalStatus::Completed,
                AutomationState::Stopped => RehearsalStatus::Stopped,
                AutomationState::Failed => RehearsalStatus::Failed,
            })
            .ok_or(RehearsalRefusal::Stale)
    }

    /// Prepare one prompt; the desktop must only redeem after a real local approval.
    pub fn prepare_mcp_automation_rehearsal(
        &mut self,
        grant: &mut McpAutomationRehearsal,
        action: RehearsalAction,
        now: Instant,
    ) -> Result<RehearsalConsent, RehearsalRefusal> {
        let status = self.mcp_automation_rehearsal_status(grant, now)?;
        match (action, status) {
            (RehearsalAction::Start, RehearsalStatus::Idle) => {}
            (RehearsalAction::Stop, RehearsalStatus::Running | RehearsalStatus::Paused) => {}
            _ => return Err(RehearsalRefusal::Busy),
        }
        if grant.decision.is_some_and(|(_, _, end)| now < end) {
            return Err(RehearsalRefusal::Busy);
        }
        let end = now
            .checked_add(APPROVAL_TIME)
            .ok_or(RehearsalRefusal::Stale)?;
        grant.next_decision = grant
            .next_decision
            .checked_add(1)
            .ok_or(RehearsalRefusal::Stale)?;
        grant.decision = Some((grant.next_decision, action, end));
        Ok(RehearsalConsent {
            owner: Arc::downgrade(&grant.identity),
            ticket: grant.next_decision,
        })
    }

    pub fn finish_mcp_automation_rehearsal(
        &mut self,
        grant: &mut McpAutomationRehearsal,
        consent: RehearsalConsent,
        approved: bool,
        live: impl FnOnce() -> bool,
        now: Instant,
    ) -> Result<RehearsalStatus, RehearsalRefusal> {
        self.check_rehearsal(grant, now)?;
        let action = grant.consume(consent, now)?;
        if !approved {
            return Err(RehearsalRefusal::Cancelled);
        }
        if !live() {
            self.revoke_mcp_automation_rehearsal(grant, now);
            return Err(RehearsalRefusal::Cancelled);
        }
        match action {
            RehearsalAction::Start if grant.run.is_none() => {
                let run = self
                    .automation_sequence(
                        grant.session,
                        SendRequest::bytes(Vec::new()),
                        Route::Default,
                        &PLAN,
                        now,
                    )
                    .map_err(|_| RehearsalRefusal::Busy)?;
                let Some(owner) = self.automation_quick_owner(grant.session, run) else {
                    self.automation_stop(grant.session, run, now);
                    return Err(RehearsalRefusal::Stale);
                };
                grant.run = Some((run, owner));
            }
            RehearsalAction::Stop => {
                let (run, _) = grant.run.as_ref().ok_or(RehearsalRefusal::Stale)?;
                if !self.automation_stop(grant.session, *run, now) {
                    return Err(RehearsalRefusal::Stale);
                }
            }
            _ => return Err(RehearsalRefusal::Stale),
        }
        self.mcp_automation_rehearsal_status(grant, now)
    }

    pub fn revoke_mcp_automation_rehearsal(
        &mut self,
        grant: &mut McpAutomationRehearsal,
        now: Instant,
    ) {
        if self.owns_rehearsal(grant) {
            if let Some((id, _)) = grant.run.take() {
                self.automation_stop(grant.session, id, now);
            }
            self.automation.rehearsal_owner = None;
            grant.revoke();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn internal_grant(app: &mut AppService, now: Instant) -> McpAutomationRehearsal {
        let identity = Arc::new(());
        app.automation.rehearsal_owner = Some(Arc::downgrade(&identity));
        McpAutomationRehearsal {
            session: SessionKey {
                session_id: 3,
                epoch: 1,
            },
            binding: StreamBinding {
                device_id: 3,
                transport: TransportType::Serial,
                generation: 0,
                protocol: janus_protocols::ProtocolDescriptor {
                    id: "fixture",
                    name: "fixture",
                    version: 1,
                    max_frame_bytes: 0,
                },
            },
            identity,
            run: None,
            decision: None,
            next_decision: 0,
            observed: now,
            revoked: false,
        }
    }

    #[test]
    fn absent_uart_and_cross_app_authority_fail_closed() {
        let now = Instant::now();
        let mut app = AppService::new();
        let mut grant = internal_grant(&mut app, now);
        let mut other = AppService::new();
        assert_eq!(
            other.mcp_automation_rehearsal_status(&mut grant, now),
            Err(RehearsalRefusal::Stale)
        );
        assert!(!grant.revoked);
        assert_eq!(
            app.mcp_automation_rehearsal_status(&mut grant, now),
            Err(RehearsalRefusal::Stale)
        );
        assert!(grant.revoked);
        assert!(app.automation.rehearsal_owner.is_none());
        assert!(matches!(
            app.grant_mcp_automation_rehearsal(grant.binding, grant.session, now),
            Err(RehearsalRefusal::Stale)
        ));
    }

    #[test]
    fn one_shot_consent_uses_exact_opaque_owner_and_monotonic_time() {
        let now = Instant::now();
        let mut app = AppService::new();
        let mut first = internal_grant(&mut app, now);
        let mut second = internal_grant(&mut app, now);
        let end = now + APPROVAL_TIME;
        let make = |g: &McpAutomationRehearsal| RehearsalConsent {
            owner: Arc::downgrade(&g.identity),
            ticket: 1,
        };
        first.decision = Some((1, RehearsalAction::Start, end));
        second.decision = Some((1, RehearsalAction::Stop, end));
        assert_eq!(
            first.consume(make(&second), now),
            Err(RehearsalRefusal::Stale)
        );
        assert_eq!(first.consume(make(&first), now), Ok(RehearsalAction::Start));
        assert_eq!(
            first.consume(make(&first), now),
            Err(RehearsalRefusal::Stale)
        );
        assert_eq!(second.observe(end), Ok(()));
        assert_eq!(
            second.consume(make(&second), end),
            Err(RehearsalRefusal::Cancelled)
        );
        assert_eq!(second.observe(now), Err(RehearsalRefusal::Stale));
        assert!(second.revoked);
    }

    #[test]
    fn fixed_executor_waits_without_writes_and_drop_only_stops_own_id() {
        use super::super::{AutomationSnapshot, Op, Plan, Run};
        let now = Instant::now();
        let mut app = AppService::new();
        let mut grant = internal_grant(&mut app, now);
        let make = |id| Run {
            key: grant.session,
            diagnostic: None,
            snap: AutomationSnapshot {
                id,
                state: AutomationState::Running,
                submitted: 0,
                written: 0,
                matched: 0,
                step: 0,
                started_at: now,
                error: None,
                pending: None,
            },
            request: SendRequest::bytes(Vec::new()),
            rx: None,
            plan: Plan::Sequence(
                super::super::compile_sequence(&PLAN)
                    .unwrap()
                    .into_iter()
                    .map(|step| {
                        let Step::Wait(ms) = step else {
                            panic!("non-wait step")
                        };
                        Op::Wait(Duration::from_millis(ms))
                    })
                    .collect(),
            ),
            due: now,
            paused: None,
            owner: None,
            resident_deadline: None,
            #[cfg(feature = "ble-native")]
            resident_gatt_mode: None,
            sequence: None,
            watermark: now,
            inbox: Default::default(),
            expect_until: None,
            last_sent: None,
            binding: Some(grant.binding),
        };
        let mut actual = make(9);
        for tick in [0, 9999, 10000, 19999, 20000] {
            assert!(!actual.poll(now + Duration::from_millis(tick)).unwrap());
        }
        assert_eq!(actual.snap.state, AutomationState::Completed);
        assert_eq!(
            (
                actual.snap.submitted,
                actual.snap.written,
                actual.snap.matched
            ),
            (0, 0, 0)
        );
        let key = grant.session;
        app.automation.runs.insert(key, make(10));
        let owner = app.automation_quick_owner(key, 10).unwrap();
        grant.run = Some((9, Arc::new(()))); // The previous rehearsal is no longer the slot owner.
        app.revoke_mcp_automation_rehearsal(&mut grant, now);
        assert_eq!(
            app.automation_snapshot(key).unwrap().state,
            AutomationState::Running
        );
        drop(owner);
        let actual = app.automation.runs.get_mut(&key).unwrap();
        assert!(!actual.poll(now).unwrap());
        assert_eq!(actual.snap.state, AutomationState::Stopped);
        assert_eq!(actual.snap.written, 0);
    }

    #[test]
    fn fixed_plan_is_only_bounded_waits() {
        assert_eq!(
            super::super::compile_sequence(&PLAN).unwrap(),
            [Step::Wait(10000), Step::Wait(10000)]
        );
    }
}
