//! Dedicated preview lane; never reads or edits the operator's Toolbox draft.

use janus_core::mcp_bridge::{FactoryOfflineStatus as Status, FactoryPhase};
use janus_services::factory::{Outcome, Progress, Rehearsal, Step, StepResult};
use std::time::{Duration, Instant};

pub(crate) const RUN_DECISION: Duration = Duration::from_secs(10);
const MEASUREMENTS: u8 = Status::BUNDLED_MEASUREMENTS;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RunTicket(u64);

#[derive(Default)]
pub(crate) struct Factory {
    prepared: Option<Rehearsal>,
    started: Option<Instant>,
    terminal: Option<Status>,
    completed: bool,
    latest: Option<Instant>,
    waiting: Option<(RunTicket, Instant)>,
    next_ticket: u64,
}

impl Factory {
    pub(crate) fn open(&mut self) -> Option<Status> {
        if self.prepared.is_none() && !self.completed {
            self.prepared = Some(crate::pages::tools::mcp_synthetic_factory()?);
        }
        self.status()
    }

    pub(crate) fn status(&self) -> Option<Status> {
        if let Some(terminal) = self.terminal {
            return Some(terminal);
        }
        if self.completed {
            return None;
        }
        match (&self.prepared, self.started) {
            (None, None) => Status::new(FactoryPhase::NotOpen, 0, 0, 0, 0, false),
            (Some(_), None) => Status::new(FactoryPhase::Ready, MEASUREMENTS, 0, 0, 0, false),
            (Some(run), Some(_)) => project(run),
            (None, Some(_)) => None,
        }
    }

    pub(crate) fn pending(&self) -> Option<(RunTicket, Instant)> {
        self.waiting
    }

    pub(crate) fn request(&mut self, now: Instant) -> Option<RunTicket> {
        if self.waiting.is_some() || self.prepared.is_none() || self.started.is_some() {
            return None;
        }
        let deadline = now.checked_add(RUN_DECISION)?;
        self.next_ticket = self.next_ticket.checked_add(1)?;
        let ticket = RunTicket(self.next_ticket);
        self.waiting = Some((ticket, deadline));
        Some(ticket)
    }

    pub(crate) fn decide(
        &mut self,
        ticket: RunTicket,
        allow: bool,
        now: Instant,
    ) -> Option<Status> {
        let (_, deadline) = self.waiting.filter(|(wanted, _)| *wanted == ticket)?;
        self.waiting = None;
        if !allow || now >= deadline || self.prepared.is_none() || self.started.is_some() {
            return None;
        }
        self.started = Some(now);
        self.status()
    }

    fn age(&mut self, now: Instant) -> Option<u64> {
        if self.latest.is_some_and(|latest| now < latest) {
            return None;
        }
        let age = u64::try_from(now.checked_duration_since(self.started?)?.as_millis()).ok()?;
        self.latest = Some(now);
        Some(age)
    }

    pub(crate) fn waiting_for_environment(&self) -> bool {
        self.started.is_some()
            && self
                .prepared
                .as_ref()
                .is_some_and(|run| run.progress() == Progress::WaitingForEnvironment)
    }

    pub(crate) fn tick(&mut self, now: Instant) -> bool {
        let before = self.status();
        if let Some(age) = self.age(now)
            && let Some(run) = self.prepared.as_mut()
            && let Ok(progress) = run.advance(age)
        {
            self.finish(progress);
        }
        before != self.status()
    }

    pub(crate) fn confirm_environment(&mut self, now: Instant) -> Option<Status> {
        if !self.waiting_for_environment() {
            return None;
        }
        let age = self.age(now)?;
        let progress = self.prepared.as_mut()?.confirm_environment(age).ok()?;
        self.finish(progress);
        self.status()
    }

    pub(crate) fn cancel(&mut self, now: Instant) -> Option<Status> {
        let age = self.age(now)?;
        let progress = self.prepared.as_mut()?.cancel(age).ok()?;
        self.finish(progress);
        self.terminal
    }

    pub(crate) fn retire(&mut self, now: Instant) {
        if let Some(started) = self.started {
            let _ = self.cancel(now.max(started).max(self.latest.unwrap_or(started)));
        }
        *self = Self::default();
    }

    fn finish(&mut self, progress: Progress) {
        if matches!(progress, Progress::Finished(_))
            && let Some(run) = self.prepared.take()
        {
            self.terminal = project(&run);
            self.completed = true;
            self.started = None;
        }
    }
}

impl Drop for Factory {
    fn drop(&mut self) {
        if let Some(started) = self.started {
            let close = Instant::now()
                .max(started)
                .max(self.latest.unwrap_or(started));
            let _ = self.cancel(close);
        }
    }
}

fn project(run: &Rehearsal) -> Option<Status> {
    let phase = match run.progress() {
        Progress::Running(_) | Progress::WaitingForReading(_) => FactoryPhase::Running,
        Progress::WaitingForEnvironment => FactoryPhase::AwaitingEnvironment,
        Progress::Finished(Outcome::Pass) => FactoryPhase::Pass,
        Progress::Finished(Outcome::Fail) => FactoryPhase::Fail,
        Progress::Finished(Outcome::Error) => FactoryPhase::Error,
        Progress::Finished(Outcome::Cancel) => FactoryPhase::Cancelled,
    };
    let report = run.report();
    let mut passed = 0;
    let mut failed = 0;
    let mut errors = 0;
    let mut cleanup = false;
    for item in &report.steps {
        match (&item.step, &item.result) {
            (Step::Measure(_), StepResult::Passed) => passed += 1,
            (Step::Measure(_), StepResult::Failed) => failed += 1,
            (Step::Measure(_), StepResult::Error(_)) => errors += 1,
            (Step::Cleanup, StepResult::RehearsalCleanup) => cleanup = true,
            _ => {}
        }
    }
    Status::new(phase, MEASUREMENTS, passed, failed, errors, cleanup)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_factory_waits_for_both_local_decisions_and_cancels_once() {
        let now = Instant::now();
        let mut run = Factory::default();
        assert_eq!(run.status().unwrap().phase(), FactoryPhase::NotOpen);
        assert!(run.request(now).is_none());
        assert_eq!(run.open().unwrap().phase(), FactoryPhase::Ready);
        let denied = run.request(now).unwrap();
        assert!(run.decide(denied, false, now).is_none());
        let allowed = run.request(now).unwrap();
        assert_ne!(denied, allowed);
        assert!(run.decide(denied, true, now).is_none());
        assert_eq!(run.status().unwrap().phase(), FactoryPhase::Ready);
        assert_eq!(
            run.decide(allowed, true, now).unwrap().phase(),
            FactoryPhase::Running
        );
        for ms in (0..1600).step_by(80) {
            run.tick(now + Duration::from_millis(ms));
            if run.waiting_for_environment() {
                break;
            }
        }
        assert!(run.waiting_for_environment());
        assert!(run.request(now).is_none());
        let end = now + Duration::from_millis(1600);
        let cancelled = run.cancel(end).unwrap();
        assert_eq!(cancelled.phase(), FactoryPhase::Cancelled);
        assert!(cancelled.cleanup_complete());
        assert!(run.confirm_environment(end).is_none());
        assert!(run.cancel(end).is_none());
        run.retire(end);
        assert_eq!(run.status().unwrap().phase(), FactoryPhase::NotOpen);
    }
}
