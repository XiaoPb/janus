//! Read-only DUT/reference alignment on one caller-supplied monotonic host
//! clock. This module owns no device, clock, permissions or commands. It
//! never computes factory PASS or converts units.
use std::{cmp::Reverse, collections::VecDeque};

/// A resource limit, not a supported device rate or a calibration setting.
pub const MAX_REFERENCE_CAPACITY: usize = 4096;

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub struct Limits {
    pub max_pair_ms: u64,
    pub max_age_ms: u64,
    pub reference_capacity: usize,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Error {
    SameSource,
    Unit,
    Limits,
    ClockRegression,
    GenerationExhausted,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Admission {
    Accepted,
    WrongGeneration,
    OtherSource,
    BeforeStart,
    OldOrdinal,
    ClockRegression,
}

#[derive(Debug, Copy, Clone, PartialEq)]
pub enum Value {
    Finite(f64),
    Missing,
    NonFinite,
}

#[derive(Debug, Copy, Clone, PartialEq)]
pub struct Reading {
    pub ordinal: u64,
    pub at_ms: u64,
    pub value: Value,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Status {
    NoDut,
    StaleDut,
    MissingDut,
    InvalidDut,
    NoReference,
    Unmatched,
    StaleReference,
    MissingReference,
    InvalidReference,
    DeltaOverflow,
    Paired,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Comparison<'a> {
    pub generation: u64,
    pub unit: &'a str,
    pub dut: Option<Reading>,
    pub reference: Option<Reading>,
    pub status: Status,
    /// DUT minus reference, only when both values and their difference are
    /// finite and both age and skew limits are met.
    pub delta: Option<f64>,
}

/// Source equality must encode the full binding (session, generation,
/// route, field identity); equal display names are not source identity.
pub struct Monitor<S> {
    dut: S,
    reference: S,
    unit: String,
    limits: Limits,
    generation: u64,
    start_ms: u64,
    last_snapshot_ms: u64,
    latest_dut: Option<Reading>,
    references: VecDeque<Reading>,
    evicted: u64,
}

impl<S: Eq> Monitor<S> {
    fn check_sources(dut: &S, reference: &S, du: &str, ru: &str) -> Result<(), Error> {
        if dut == reference {
            return Err(Error::SameSource);
        }
        if du != ru || du.trim().is_empty() || du.len() > 64 || du.chars().any(char::is_control) {
            return Err(Error::Unit);
        }
        Ok(())
    }

    pub fn new(
        dut: S,
        reference: S,
        dut_unit: &str,
        reference_unit: &str,
        limits: Limits,
        start_ms: u64,
    ) -> Result<Self, Error> {
        Self::check_sources(&dut, &reference, dut_unit, reference_unit)?;
        if !(1..=MAX_REFERENCE_CAPACITY).contains(&limits.reference_capacity) {
            return Err(Error::Limits);
        }
        Ok(Self {
            dut,
            reference,
            unit: dut_unit.to_owned(),
            limits,
            generation: 1,
            start_ms,
            last_snapshot_ms: start_ms,
            latest_dut: None,
            references: VecDeque::with_capacity(limits.reference_capacity),
            evicted: 0,
        })
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn reference_count(&self) -> usize {
        self.references.len()
    }

    pub fn reference_evicted(&self) -> u64 {
        self.evicted
    }

    fn newest_ms(&self) -> u64 {
        self.last_snapshot_ms
            .max(self.latest_dut.map_or(0, |r| r.at_ms))
            .max(self.references.back().map_or(0, |r| r.at_ms))
    }

    /// Clear retires the old delivery generation. Capture the generation
    /// when observing the data, not when an asynchronous consumer receives
    /// it; otherwise an old queued sample cannot be identified.
    pub fn clear(&mut self, at_ms: u64) -> Result<(), Error> {
        if at_ms < self.newest_ms() {
            return Err(Error::ClockRegression);
        }
        self.generation = self
            .generation
            .checked_add(1)
            .ok_or(Error::GenerationExhausted)?;
        self.start_ms = at_ms;
        self.last_snapshot_ms = at_ms;
        self.latest_dut = None;
        self.references.clear();
        self.evicted = 0;
        Ok(())
    }

    pub fn rebind(
        &mut self,
        dut: S,
        reference: S,
        dut_unit: &str,
        reference_unit: &str,
        at_ms: u64,
    ) -> Result<(), Error> {
        Self::check_sources(&dut, &reference, dut_unit, reference_unit)?;
        self.clear(at_ms)?;
        self.dut = dut;
        self.reference = reference;
        self.unit = dut_unit.to_owned();
        Ok(())
    }

    /// Order is strict per source by host ingress ordinal and nondecreasing
    /// host observation time. Cross-source arrival order may differ.
    /// Missing/nonfinite observations participate in alignment rather than
    /// being silently substituted with an earlier valid number.
    pub fn push(
        &mut self,
        source: &S,
        generation: u64,
        ordinal: u64,
        at_ms: u64,
        value: Option<f64>,
    ) -> Admission {
        if generation != self.generation {
            return Admission::WrongGeneration;
        }
        let is_dut = if source == &self.dut {
            true
        } else if source == &self.reference {
            false
        } else {
            return Admission::OtherSource;
        };
        if at_ms < self.start_ms {
            return Admission::BeforeStart;
        }
        let prior = if is_dut {
            self.latest_dut.as_ref()
        } else {
            self.references.back()
        };
        if let Some(prior) = prior {
            if ordinal <= prior.ordinal {
                return Admission::OldOrdinal;
            }
            if at_ms < prior.at_ms {
                return Admission::ClockRegression;
            }
        }
        let reading = Reading {
            ordinal,
            at_ms,
            value: match value {
                Some(v) if v.is_finite() => Value::Finite(v),
                Some(_) => Value::NonFinite,
                None => Value::Missing,
            },
        };
        if is_dut {
            self.latest_dut = Some(reading);
        } else {
            if self.references.len() == self.limits.reference_capacity {
                self.references.pop_front();
                self.evicted = self.evicted.saturating_add(1);
            }
            self.references.push_back(reading);
        }
        Admission::Accepted
    }

    /// Compare the latest DUT observation with the closest retained
    /// reference observation (including missing observations). Equal
    /// distance chooses the newer host time, then newer ordinal. Thus a
    /// later reference observation can revise the displayed pairing;
    /// this is a display snapshot, not a finalized measurement report.
    pub fn snapshot(&mut self, now_ms: u64) -> Result<Comparison<'_>, Error> {
        if now_ms < self.newest_ms() {
            return Err(Error::ClockRegression);
        }
        self.last_snapshot_ms = now_ms;
        let dut = self.latest_dut;
        let reference = dut.and_then(|d| {
            self.references
                .iter()
                .min_by_key(|r| {
                    (
                        d.at_ms.abs_diff(r.at_ms),
                        Reverse(r.at_ms),
                        Reverse(r.ordinal),
                    )
                })
                .copied()
        });
        let (status, delta) = self.compare(now_ms, dut, reference);
        Ok(Comparison {
            generation: self.generation,
            unit: &self.unit,
            dut,
            reference,
            status,
            delta,
        })
    }

    fn compare(
        &self,
        now_ms: u64,
        dut: Option<Reading>,
        reference: Option<Reading>,
    ) -> (Status, Option<f64>) {
        let Some(d) = dut else {
            return (Status::NoDut, None);
        };
        if now_ms - d.at_ms > self.limits.max_age_ms {
            return (Status::StaleDut, None);
        }
        let dv = match d.value {
            Value::Finite(v) => v,
            Value::Missing => return (Status::MissingDut, None),
            Value::NonFinite => return (Status::InvalidDut, None),
        };
        let Some(r) = reference else {
            return (Status::NoReference, None);
        };
        if d.at_ms.abs_diff(r.at_ms) > self.limits.max_pair_ms {
            return (Status::Unmatched, None);
        }
        if now_ms - r.at_ms > self.limits.max_age_ms {
            return (Status::StaleReference, None);
        }
        let rv = match r.value {
            Value::Finite(v) => v,
            Value::Missing => return (Status::MissingReference, None),
            Value::NonFinite => return (Status::InvalidReference, None),
        };
        let delta = dv - rv;
        if delta.is_finite() {
            (Status::Paired, Some(delta))
        } else {
            (Status::DeltaOverflow, None)
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Eq)]
    struct Source(u8, u64, &'static str);
    fn dut() -> Source {
        Source(1, 4, "HR")
    }
    fn reference() -> Source {
        Source(2, 6, "HR")
    }
    fn limits() -> Limits {
        Limits {
            max_pair_ms: 20,
            max_age_ms: 50,
            reference_capacity: 4,
        }
    }
    fn monitor() -> Monitor<Source> {
        Monitor::new(dut(), reference(), "bpm", "bpm", limits(), 100).unwrap()
    }
    fn push(
        m: &mut Monitor<Source>,
        s: Source,
        ordinal: u64,
        at: u64,
        value: Option<f64>,
    ) -> Admission {
        m.push(&s, m.generation(), ordinal, at, value)
    }
    #[test]
    fn explicit_identity_and_nearest_with_inclusive_bounds() {
        let mut m = monitor();
        assert_eq!(
            push(&mut m, Source(3, 4, "HR"), 1, 109, Some(99.)),
            Admission::OtherSource
        );
        assert_eq!(
            push(&mut m, reference(), 1, 100, Some(70.)),
            Admission::Accepted
        );
        assert_eq!(push(&mut m, dut(), 1, 120, Some(75.)), Admission::Accepted);
        assert_eq!(m.snapshot(150).unwrap().delta, Some(5.));
        assert_eq!(
            push(&mut m, reference(), 2, 125, Some(72.)),
            Admission::Accepted
        );
        let pair = m.snapshot(155).unwrap();
        assert_eq!(pair.status, Status::Paired);
        assert_eq!(pair.delta, Some(3.));
        assert_eq!(pair.reference.unwrap().at_ms, 125);
        assert_eq!(pair.unit, "bpm");
    }
    #[test]
    fn duplicate_ordinal_regression_and_clear_rebind_are_fenced() {
        let mut m = monitor();
        let old = m.generation();
        assert_eq!(push(&mut m, dut(), 5, 110, Some(1.)), Admission::Accepted);
        assert_eq!(push(&mut m, dut(), 5, 111, Some(8.)), Admission::OldOrdinal);
        assert_eq!(
            push(&mut m, dut(), 6, 109, Some(8.)),
            Admission::ClockRegression
        );
        assert_eq!(m.clear(109), Err(Error::ClockRegression));
        m.clear(111).unwrap();
        assert_eq!(
            m.push(&dut(), old, 7, 112, Some(8.)),
            Admission::WrongGeneration
        );
        assert_eq!(
            push(&mut m, dut(), 8, 110, Some(8.)),
            Admission::BeforeStart
        );
        assert_eq!(m.snapshot(112).unwrap().status, Status::NoDut);
        let prior = m.generation();
        m.rebind(Source(1, 5, "HR"), reference(), "bpm", "bpm", 112)
            .unwrap();
        assert_eq!(
            m.push(&Source(1, 5, "HR"), prior, 1, 113, Some(7.)),
            Admission::WrongGeneration
        );
        assert_eq!(
            push(&mut m, dut(), 9, 113, Some(6.)),
            Admission::OtherSource
        );
        assert_eq!(
            push(&mut m, Source(1, 5, "HR"), 1, 113, Some(7.)),
            Admission::Accepted
        );
        assert_eq!(m.snapshot(113).unwrap().status, Status::NoReference);
    }
    #[test]
    fn missing_invalid_unmatched_stale_and_overflow_are_not_zero() {
        let mut m = monitor();
        push(&mut m, dut(), 1, 130, Some(2.));
        push(&mut m, reference(), 1, 109, Some(1.));
        assert_eq!(m.snapshot(130).unwrap().status, Status::Unmatched);
        push(&mut m, reference(), 2, 130, None);
        assert_eq!(m.snapshot(130).unwrap().status, Status::MissingReference);
        push(&mut m, reference(), 3, 130, Some(f64::INFINITY));
        assert_eq!(m.snapshot(130).unwrap().status, Status::InvalidReference);
        push(&mut m, reference(), 4, 130, Some(-f64::MAX));
        push(&mut m, dut(), 2, 130, Some(f64::MAX));
        assert_eq!(m.snapshot(130).unwrap().status, Status::DeltaOverflow);
        push(&mut m, dut(), 3, 135, None);
        assert_eq!(m.snapshot(135).unwrap().status, Status::MissingDut);
        push(&mut m, dut(), 4, 135, Some(f64::NAN));
        assert_eq!(m.snapshot(135).unwrap().status, Status::InvalidDut);
        push(&mut m, dut(), 5, 145, Some(0.));
        assert_eq!(m.snapshot(181).unwrap().status, Status::StaleReference);
        assert_eq!(m.snapshot(196).unwrap().status, Status::StaleDut);
        assert_eq!(m.snapshot(195).unwrap_err(), Error::ClockRegression);
    }
    #[test]
    fn bounded_reference_queue_and_nearest_ties() {
        let mut m = monitor();
        for i in 0..5 {
            push(&mut m, reference(), i, 100 + i * 10, Some(i as f64));
        }
        assert_eq!(m.reference_count(), 4);
        assert_eq!(m.reference_evicted(), 1);
        push(&mut m, dut(), 1, 125, Some(10.));
        let pair = m.snapshot(140).unwrap();
        assert_eq!(pair.reference.unwrap().at_ms, 130);
        assert_eq!(pair.delta, Some(7.));
        m.clear(140).unwrap();
        assert_eq!(m.reference_count(), 0);
        assert_eq!(m.reference_evicted(), 0);
    }
    #[test]
    fn zero_limits_exact_observation_and_snapshot_clock_checked() {
        let mut limits = limits();
        limits.max_pair_ms = 0;
        limits.max_age_ms = 0;
        let mut m = Monitor::new(dut(), reference(), "bpm", "bpm", limits, u64::MAX - 2).unwrap();
        push(&mut m, reference(), 1, u64::MAX - 1, Some(0.));
        push(&mut m, dut(), 1, u64::MAX, Some(0.));
        assert_eq!(
            m.snapshot(u64::MAX - 1).unwrap_err(),
            Error::ClockRegression
        );
        assert_eq!(m.snapshot(u64::MAX).unwrap().status, Status::Unmatched);
        push(&mut m, reference(), 2, u64::MAX, Some(0.));
        assert_eq!(m.snapshot(u64::MAX).unwrap().delta, Some(0.));
        m.clear(u64::MAX).unwrap();
        assert_eq!(m.snapshot(u64::MAX).unwrap().status, Status::NoDut);
    }

    #[test]
    fn missing_nearest_does_not_fall_back_to_valid_older_sample() {
        let mut m = monitor();
        push(&mut m, reference(), 1, 100, Some(71.));
        push(&mut m, reference(), 2, 110, None);
        push(&mut m, dut(), 1, 108, Some(75.));
        let comparison = m.snapshot(110).unwrap();
        assert_eq!(comparison.reference.unwrap().value, Value::Missing);
        assert_eq!(comparison.delta, None);
        assert_eq!(comparison.status, Status::MissingReference);
    }

    #[test]
    fn invalid_configuration_is_rejected_before_state_changes() {
        assert_eq!(
            Monitor::new(dut(), reference(), "bpm", "Hz", limits(), 100).err(),
            Some(Error::Unit)
        );
        assert_eq!(
            Monitor::new(dut(), dut(), "bpm", "bpm", limits(), 100).err(),
            Some(Error::SameSource)
        );
        let mut l = limits();
        l.reference_capacity = 0;
        assert_eq!(
            Monitor::new(dut(), reference(), "bpm", "bpm", l, 100).err(),
            Some(Error::Limits)
        );
        let mut m = monitor();
        let generation = m.generation();
        assert_eq!(m.rebind(dut(), reference(), "", "", 101), Err(Error::Unit));
        assert_eq!(m.generation(), generation);
    }
}
