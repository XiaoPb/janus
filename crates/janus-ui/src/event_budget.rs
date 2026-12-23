//! Cooperative UI consumption policy. No queue is replaced or reordered here:
//! callers retain FIFO ownership and arrange a continuation if the slice ends.
//! Only visual refreshes are coalesced; reliable event ingestion is not.
use std::time::{Duration, Instant};

pub(super) const MAX_EVENTS_PER_SLICE: usize = 512;
pub(super) const MAX_SLICE_DURATION: Duration = Duration::from_millis(2);
pub(super) const SAMPLE_REFRESH_INTERVAL: Duration = Duration::from_millis(16);

/// One cooperative drain slice, shared by all entry points. The first event
/// is always admitted, even if scheduling delay has already used the budget.
pub(super) struct DrainBudget {
    started: Instant,
    processed: usize,
}

impl DrainBudget {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            started: now,
            processed: 0,
        }
    }

    /// Check before popping the next event, never after taking ownership of
    /// one that might otherwise be abandoned. One expensive handler may
    /// overrun the wall-clock budget; it is still processed in full.
    pub(super) fn can_take(&self, now: Instant) -> bool {
        self.processed == 0
            || (self.processed < MAX_EVENTS_PER_SLICE
                && now.saturating_duration_since(self.started) < MAX_SLICE_DURATION)
    }

    pub(super) fn record(&mut self) {
        self.processed += 1;
    }

    pub(super) fn processed(&self) -> usize {
        self.processed
    }

    /// If a slice stops at a limit, schedule the next slice independently
    /// of transport readiness: FIFO events may remain even with no L0 wake.
    /// A conservative extra empty slice is safe (zero work cannot exhaust
    /// the budget), and avoids popping a speculative event.
    pub(super) fn needs_continuation(&self, now: Instant) -> bool {
        !self.can_take(now)
    }
}

/// When a long stream of GUI slices leaves ordinary L0 work deferred,
/// permit one ordinary L0 record after every eight completed busy slices.
/// The transport dispatcher owns the round-robin identity and raw records.
#[derive(Default)]
pub(super) struct DeferredFairness {
    busy_slices: u8,
}
impl DeferredFairness {
    pub(super) fn observe_slice(&mut self, pending: bool, processed: usize) {
        if !pending {
            self.busy_slices = 0;
        } else if processed != 0 {
            self.busy_slices = self.busy_slices.saturating_add(1);
        }
    }

    pub(super) fn take_turn(&mut self) -> bool {
        if self.busy_slices < 8 {
            return false;
        }
        self.busy_slices = 0;
        true
    }
}

/// Visual refresh only. Samples mark one fixed deadline, so continuous
/// ingress cannot indefinitely postpone a paint. Control notifications are
/// immediate but never clear a pending sample projection.
#[derive(Default)]
pub(super) struct RefreshGate {
    sample_deadline: Option<Instant>,
    control_dirty: bool,
}

impl RefreshGate {
    pub(super) fn mark_samples(&mut self, now: Instant) {
        self.sample_deadline
            .get_or_insert_with(|| now.checked_add(SAMPLE_REFRESH_INTERVAL).unwrap_or(now));
    }

    pub(super) fn sample_due(&self, now: Instant) -> bool {
        self.sample_deadline.is_some_and(|deadline| now >= deadline)
    }

    /// Consume a due sample notification once. The caller must complete the
    /// pending projection before publishing this refresh.
    pub(super) fn take_due(&mut self, now: Instant) -> bool {
        if !self.sample_due(now) {
            return false;
        }
        self.sample_deadline.take();
        true
    }

    pub(super) fn next_deadline(&self) -> Option<Instant> {
        self.sample_deadline
    }

    pub(super) fn mark_control(&mut self) {
        self.control_dirty = true;
    }

    pub(super) fn take_control(&mut self) -> bool {
        std::mem::take(&mut self.control_dirty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[test]
    fn count_budget_stops_at_exact_limit_without_popping_next() {
        let now = Instant::now();
        let mut budget = DrainBudget::new(now);
        for _ in 0..MAX_EVENTS_PER_SLICE {
            assert!(budget.can_take(now));
            budget.record();
        }
        assert_eq!(budget.processed(), 512);
        assert!(!budget.can_take(now));
        assert!(budget.needs_continuation(now));
    }

    #[test]
    fn time_budget_at_exact_limit_always_allows_first_event() {
        let start = Instant::now();
        let deadline = start + MAX_SLICE_DURATION;
        let mut budget = DrainBudget::new(start);
        assert!(budget.can_take(deadline + Duration::from_secs(1)));
        budget.record();
        assert!(budget.can_take(deadline - Duration::from_nanos(1)));
        assert!(!budget.can_take(deadline));
        assert!(budget.needs_continuation(deadline));
    }

    #[test]
    fn backlog_continues_fifo_without_any_further_l0_wake() {
        let now = Instant::now();
        let expected = MAX_EVENTS_PER_SLICE * 2 + 13;
        let mut queued: VecDeque<_> = (0..expected).collect();
        let mut consumed = Vec::new();
        // Simulate precisely one original readiness signal. Further entries
        // are driven by the independent continuation decision, not by L0.
        let mut continuation = true;
        let mut callbacks = 0;
        while continuation {
            callbacks += 1;
            assert!(callbacks <= 3);
            let mut budget = DrainBudget::new(now);
            while budget.can_take(now) {
                let Some(event) = queued.pop_front() else {
                    break;
                };
                consumed.push(event);
                budget.record();
            }
            continuation = budget.needs_continuation(now);
        }
        assert!(queued.is_empty());
        assert_eq!(consumed, (0..expected).collect::<Vec<_>>());
        assert_eq!(callbacks, 3);
        // Even if an empty extra wake is delivered, it cannot request another.
        assert!(!DrainBudget::new(now).needs_continuation(now + Duration::from_secs(1)));
    }

    #[test]
    fn fair_turn_only_after_eight_busy_slices_and_resets_when_clear() {
        let mut fairness = DeferredFairness::default();
        for _ in 0..7 {
            fairness.observe_slice(true, 512);
            assert!(!fairness.take_turn());
        }
        fairness.observe_slice(true, 0);
        assert!(!fairness.take_turn());
        fairness.observe_slice(true, 1);
        assert!(fairness.take_turn());
        assert!(!fairness.take_turn());
        for _ in 0..7 {
            fairness.observe_slice(true, 1);
        }
        fairness.observe_slice(false, 511);
        fairness.observe_slice(true, 1);
        assert!(!fairness.take_turn());
    }

    #[test]
    fn continuous_samples_do_not_postpone_and_deadline_is_inclusive() {
        let start = Instant::now();
        let deadline = start + SAMPLE_REFRESH_INTERVAL;
        let mut refresh = RefreshGate::default();
        assert_eq!(refresh.next_deadline(), None);
        refresh.mark_samples(start);
        refresh.mark_samples(start + Duration::from_millis(15));
        assert_eq!(refresh.next_deadline(), Some(deadline));
        assert!(!refresh.take_due(deadline - Duration::from_nanos(1)));
        assert!(refresh.take_due(deadline));
        assert!(!refresh.take_due(deadline));
        refresh.mark_samples(deadline);
        assert_eq!(
            refresh.next_deadline(),
            Some(deadline + SAMPLE_REFRESH_INTERVAL)
        );
    }

    #[test]
    fn immediate_controls_preserve_pending_sample_projection() {
        let start = Instant::now();
        let deadline = start + SAMPLE_REFRESH_INTERVAL;
        let mut refresh = RefreshGate::default();
        refresh.mark_samples(start);
        refresh.mark_control();
        assert!(refresh.take_control());
        assert!(!refresh.take_control());
        assert_eq!(refresh.next_deadline(), Some(deadline));
        refresh.mark_control();
        assert!(refresh.take_due(deadline));
        assert!(refresh.take_control());
        assert_eq!(refresh.next_deadline(), None);
    }
}
