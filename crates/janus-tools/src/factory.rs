//! Bounded GH3220 MCU factory rehearsal. It accepts synthetic values only.
//!
//! The runner owns no device, transport, files or clock. Time is supplied as
//! monotonic milliseconds by its caller, and cleanup only retires offline state.
//! Thresholds come from the plan; none are asserted to be calibrated limits.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub mod archive;
pub mod capture;
pub mod compute;
pub mod profile;
pub mod reference;
pub mod registers;
pub mod threshold_edit;

pub const SCHEMA_VERSION: u16 = 1;
pub const MAX_CHANNELS: usize = 64;
pub const MAX_INPUT_BYTES: usize = 128 * 1024;
const MAX_WAIT_MS: u32 = 600_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Model {
    Gh3220,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub enum Protocol {
    #[serde(rename = "gh-uprotocol")]
    GhUprotocol,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub model: Model,
    pub protocol: Protocol,
    pub firmware: String,
}
impl Identity {
    fn valid(&self) -> bool {
        !self.firmware.trim().is_empty()
            && self.firmware.len() <= 96
            && !self.firmware.chars().any(char::is_control)
    }
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Item {
    ChipInit,
    ChipUid,
    BaseNoise,
    PpgNoise,
    Lpctr,
    Lplctr,
}
const ITEMS: [Item; 6] = [
    Item::ChipInit,
    Item::ChipUid,
    Item::BaseNoise,
    Item::PpgNoise,
    Item::Lpctr,
    Item::Lplctr,
];

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(
    tag = "operator",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Threshold {
    Lt(f64),
    Le(f64),
    Gt(f64),
    Ge(f64),
    Eq(f64),
    Ne(f64),
    Range([f64; 2]),
    Present,
}
impl Threshold {
    fn valid(self) -> bool {
        match self {
            Self::Lt(v) | Self::Le(v) | Self::Gt(v) | Self::Ge(v) | Self::Eq(v) | Self::Ne(v) => {
                v.is_finite()
            }
            Self::Range([low, high]) => low.is_finite() && high.is_finite() && low <= high,
            Self::Present => true,
        }
    }
    fn accepts(self, raw: u16) -> bool {
        self.evaluate(f64::from(raw))
    }
    fn evaluate(self, value: f64) -> bool {
        if !value.is_finite() {
            return false;
        }
        match self {
            Self::Lt(v) => value < v,
            Self::Le(v) => value <= v,
            Self::Gt(v) => value > v,
            Self::Ge(v) => value >= v,
            Self::Eq(v) => value == v,
            Self::Ne(v) => value != v,
            Self::Range([low, high]) => (low..=high).contains(&value),
            Self::Present => true,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FailAction {
    Stop,
    Continue,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Measurement {
    pub item: Item,
    /// One configured rule per channel; Present still requires a raw reading.
    pub thresholds: Vec<Threshold>,
    pub timeout_ms: u32,
}
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub version: u16,
    pub expected: Identity,
    pub fail_action: FailAction,
    pub environment_timeout_ms: u32,
    pub measurements: Vec<Measurement>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    content = "values",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Observation {
    Values(Vec<u16>),
    Disconnected,
}
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FixtureReading {
    pub item: Item,
    pub delay_ms: u32,
    pub observation: Observation,
}
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Fixture {
    pub version: u16,
    pub synthetic: bool,
    pub observed: Identity,
    pub readings: Vec<FixtureReading>,
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum InputError {
    #[error("factory JSON exceeds the size limit")]
    TooLarge,
    #[error("invalid factory JSON")]
    InvalidJson,
    #[error("unsupported factory schema version")]
    Version,
    #[error("factory fixture is not synthetic")]
    NotSynthetic,
    #[error("invalid factory identity")]
    Identity,
    #[error("fixture identity does not match the plan")]
    WrongIdentity,
    #[error("invalid or duplicate factory plan measurement")]
    Plan,
    #[error("invalid or duplicate fixture reading")]
    Fixture,
}

fn decode<T: serde::de::DeserializeOwned>(json: &[u8]) -> Result<T, InputError> {
    if json.len() > MAX_INPUT_BYTES {
        return Err(InputError::TooLarge);
    }
    serde_json::from_slice(json).map_err(|_| InputError::InvalidJson)
}

impl Plan {
    /// Canonical order for the offline UI preview, including local cleanup.
    pub fn preview_steps(&self) -> Vec<Step> {
        let items: Vec<_> = self.measurements.iter().map(|m| m.item).collect();
        let mut steps = fixture_steps(&items);
        steps.push(Step::Cleanup);
        steps
    }

    pub fn parse_json(json: &[u8]) -> Result<Self, InputError> {
        let plan: Self = decode(json)?;
        plan.validate()?;
        Ok(plan)
    }

    fn validate(&self) -> Result<(), InputError> {
        if self.version != SCHEMA_VERSION {
            return Err(InputError::Version);
        }
        if !self.expected.valid() {
            return Err(InputError::Identity);
        }
        if !(1..=MAX_WAIT_MS).contains(&self.environment_timeout_ms)
            || self.measurements.len() > ITEMS.len()
        {
            return Err(InputError::Plan);
        }
        let mut seen = std::collections::BTreeSet::new();
        for s in &self.measurements {
            if !seen.insert(s.item)
                || !(1..=MAX_WAIT_MS).contains(&s.timeout_ms)
                || s.thresholds.is_empty()
                || s.thresholds.len() > MAX_CHANNELS
                || !s.thresholds.iter().copied().all(Threshold::valid)
            {
                return Err(InputError::Plan);
            }
        }
        if !seen.contains(&Item::ChipInit) || !seen.contains(&Item::ChipUid) {
            return Err(InputError::Plan);
        }
        Ok(())
    }
}
impl Fixture {
    pub fn parse_json(json: &[u8]) -> Result<Self, InputError> {
        let fixture: Self = decode(json)?;
        fixture.validate()?;
        Ok(fixture)
    }

    fn validate(&self) -> Result<(), InputError> {
        if self.version != SCHEMA_VERSION {
            return Err(InputError::Version);
        }
        if !self.synthetic {
            return Err(InputError::NotSynthetic);
        }
        if !self.observed.valid() {
            return Err(InputError::Identity);
        }
        if self.readings.len() > ITEMS.len() {
            return Err(InputError::Fixture);
        }
        let mut seen = std::collections::BTreeSet::new();
        for reading in &self.readings {
            if !seen.insert(reading.item)
                || reading.delay_ms > MAX_WAIT_MS
                || matches!(&reading.observation, Observation::Values(v) if v.len() > MAX_CHANNELS)
            {
                return Err(InputError::Fixture);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    Prepare,
    Measure(Item),
    EnvironmentSwitch,
    Cleanup,
}

fn fixture_steps(items: &[Item]) -> Vec<Step> {
    let mut steps = vec![Step::Prepare];
    for item in ITEMS.into_iter().filter(|item| items.contains(item)) {
        if item == Item::Lplctr {
            steps.push(Step::EnvironmentSwitch);
        }
        steps.push(Step::Measure(item));
    }
    steps
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Pass,
    Fail,
    Error,
    Cancel,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Fault {
    Timeout,
    MissingReading,
    WrongChannelCount,
    Disconnected,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StepResult {
    Passed,
    Failed,
    Error(Fault),
    Cancelled,
    RehearsalCleanup,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct StepReport {
    pub step: Step,
    pub elapsed_ms: u64,
    pub result: StepResult,
    pub raw: Vec<u16>,
    pub channels_passed: Vec<bool>,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Report {
    pub version: u16,
    pub synthetic: bool,
    pub identity: Identity,
    pub outcome: Option<Outcome>,
    pub steps: Vec<StepReport>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Progress {
    Running(Step),
    WaitingForReading(Item),
    WaitingForEnvironment,
    Finished(Outcome),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ActionError {
    #[error("factory time moved backward")]
    TimeReversed,
    #[error("factory rehearsal is not waiting for an environment change")]
    NotWaitingForEnvironment,
}

pub struct Rehearsal {
    plan: Plan,
    observations: BTreeMap<Item, FixtureReading>,
    steps: std::vec::IntoIter<Step>,
    step: Step,
    step_start: Option<u64>,
    first: Option<u64>,
    last: Option<u64>,
    had_failed_threshold: bool,
    report: Report,
}

impl Rehearsal {
    pub fn new(plan: Plan, fixture: Fixture) -> Result<Self, InputError> {
        plan.validate()?;
        fixture.validate()?;
        if plan.expected != fixture.observed {
            return Err(InputError::WrongIdentity);
        }
        let items: Vec<_> = plan.measurements.iter().map(|s| s.item).collect();
        let mut steps = fixture_steps(&items).into_iter();
        let step = steps.next().expect("prepare always exists");
        let report = Report {
            version: SCHEMA_VERSION,
            synthetic: true,
            identity: fixture.observed,
            outcome: None,
            steps: Vec::with_capacity(ITEMS.len() + 3),
        };
        Ok(Self {
            plan,
            observations: fixture.readings.into_iter().map(|r| (r.item, r)).collect(),
            steps,
            step,
            step_start: None,
            first: None,
            last: None,
            had_failed_threshold: false,
            report,
        })
    }

    pub fn report(&self) -> &Report {
        &self.report
    }

    pub fn progress(&self) -> Progress {
        if let Some(outcome) = self.report.outcome {
            return Progress::Finished(outcome);
        }
        match (self.step, self.step_start) {
            (Step::EnvironmentSwitch, Some(_)) => Progress::WaitingForEnvironment,
            (Step::Measure(item), Some(_)) => Progress::WaitingForReading(item),
            _ => Progress::Running(self.step),
        }
    }

    fn time(&mut self, now_ms: u64) -> Result<u64, ActionError> {
        if self.last.is_some_and(|previous| now_ms < previous) {
            return Err(ActionError::TimeReversed);
        }
        self.last = Some(now_ms);
        Ok(now_ms - *self.first.get_or_insert(now_ms))
    }
    fn note(
        &mut self,
        elapsed_ms: u64,
        result: StepResult,
        raw: Vec<u16>,
        channels_passed: Vec<bool>,
    ) {
        self.report.steps.push(StepReport {
            step: self.step,
            elapsed_ms,
            result,
            raw,
            channels_passed,
        });
    }
    fn close(&mut self, elapsed_ms: u64, outcome: Outcome) -> Progress {
        if let Some(outcome) = self.report.outcome {
            return Progress::Finished(outcome);
        }
        self.step = Step::Cleanup;
        self.note(elapsed_ms, StepResult::RehearsalCleanup, vec![], vec![]);
        self.report.outcome = Some(outcome);
        Progress::Finished(outcome)
    }
    fn move_next(&mut self, elapsed_ms: u64) -> Progress {
        self.step_start = None;
        if let Some(next) = self.steps.next() {
            self.step = next;
            return self.progress();
        }
        let outcome = if self.had_failed_threshold {
            Outcome::Fail
        } else {
            Outcome::Pass
        };
        self.close(elapsed_ms, outcome)
    }
    fn fail(&mut self, elapsed_ms: u64, fault: Fault, raw: Vec<u16>) -> Progress {
        self.note(elapsed_ms, StepResult::Error(fault), raw, vec![]);
        self.close(elapsed_ms, Outcome::Error)
    }

    /// Advance at most one scheduled step. Does not auto-confirm a fixture change.
    pub fn advance(&mut self, now_ms: u64) -> Result<Progress, ActionError> {
        if self.report.outcome.is_some() {
            return Ok(self.progress());
        }
        let elapsed = self.time(now_ms)?;
        let waited = elapsed - *self.step_start.get_or_insert(elapsed);
        Ok(match self.step {
            Step::Prepare => {
                self.note(elapsed, StepResult::Passed, vec![], vec![]);
                self.move_next(elapsed)
            }
            Step::EnvironmentSwitch => {
                if waited >= u64::from(self.plan.environment_timeout_ms) {
                    self.fail(elapsed, Fault::Timeout, vec![])
                } else {
                    self.progress()
                }
            }
            Step::Measure(item) => {
                let plan = self
                    .plan
                    .measurements
                    .iter()
                    .find(|s| s.item == item)
                    .expect("selected item");
                let timeout = u64::from(plan.timeout_ms);
                let Some(reading) = self.observations.get(&item) else {
                    return Ok(self.fail(elapsed, Fault::MissingReading, vec![]));
                };
                let delay = u64::from(reading.delay_ms);
                if delay > timeout && waited >= timeout {
                    self.fail(elapsed, Fault::Timeout, vec![])
                } else if waited < delay {
                    self.progress()
                } else {
                    match &reading.observation {
                        Observation::Disconnected => {
                            self.fail(elapsed, Fault::Disconnected, vec![])
                        }
                        Observation::Values(raw) if raw.len() != plan.thresholds.len() => {
                            self.fail(elapsed, Fault::WrongChannelCount, raw.clone())
                        }
                        Observation::Values(raw) => {
                            let channels: Vec<_> = raw
                                .iter()
                                .zip(&plan.thresholds)
                                .map(|(&raw, rule)| rule.accepts(raw))
                                .collect();
                            let passed = channels.iter().all(|pass| *pass);
                            self.had_failed_threshold |= !passed;
                            self.note(
                                elapsed,
                                if passed {
                                    StepResult::Passed
                                } else {
                                    StepResult::Failed
                                },
                                raw.clone(),
                                channels,
                            );
                            if !passed && self.plan.fail_action == FailAction::Stop {
                                self.close(elapsed, Outcome::Fail)
                            } else {
                                self.move_next(elapsed)
                            }
                        }
                    }
                }
            }
            Step::Cleanup => unreachable!("cleanup is final"),
        })
    }

    pub fn confirm_environment(&mut self, now_ms: u64) -> Result<Progress, ActionError> {
        if self.progress() != Progress::WaitingForEnvironment {
            return Err(ActionError::NotWaitingForEnvironment);
        }
        let elapsed = self.time(now_ms)?;
        if elapsed - self.step_start.expect("environment wait")
            >= u64::from(self.plan.environment_timeout_ms)
        {
            return Ok(self.fail(elapsed, Fault::Timeout, vec![]));
        }
        self.note(elapsed, StepResult::Passed, vec![], vec![]);
        Ok(self.move_next(elapsed))
    }

    pub fn cancel(&mut self, now_ms: u64) -> Result<Progress, ActionError> {
        if self.report.outcome.is_some() {
            return Ok(self.progress());
        }
        let elapsed = self.time(now_ms)?;
        self.note(elapsed, StepResult::Cancelled, vec![], vec![]);
        Ok(self.close(elapsed, Outcome::Cancel))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn identity() -> Identity {
        Identity {
            model: Model::Gh3220,
            protocol: Protocol::GhUprotocol,
            firmware: "synthetic-firmware-v1".into(),
        }
    }
    fn inputs(items: &[(Item, u16, Threshold)]) -> (Plan, Fixture) {
        let plan = Plan {
            version: SCHEMA_VERSION,
            expected: identity(),
            fail_action: FailAction::Stop,
            environment_timeout_ms: 100,
            measurements: items
                .iter()
                .map(|&(item, _, threshold)| Measurement {
                    item,
                    thresholds: vec![threshold],
                    timeout_ms: 10,
                })
                .collect(),
        };
        let fixture = Fixture {
            version: SCHEMA_VERSION,
            synthetic: true,
            observed: identity(),
            readings: items
                .iter()
                .map(|&(item, raw, _)| FixtureReading {
                    item,
                    delay_ms: 0,
                    observation: Observation::Values(vec![raw]),
                })
                .collect(),
        };
        (plan, fixture)
    }
    fn base() -> [(Item, u16, Threshold); 2] {
        [
            (Item::ChipInit, 1, Threshold::Eq(1.)),
            (Item::ChipUid, 99, Threshold::Present),
        ]
    }

    #[test]
    fn lplctr_never_runs_before_explicit_environment_change_even_on_its_own() {
        let mut items = base().to_vec();
        items.push((Item::Lplctr, 32, Threshold::Range([30., 35.])));
        items.reverse();
        let (plan, fixture) = inputs(&items);
        let mut run = Rehearsal::new(plan, fixture).unwrap();
        assert_eq!(
            run.confirm_environment(0),
            Err(ActionError::NotWaitingForEnvironment)
        );
        for step in [
            Step::Measure(Item::ChipInit),
            Step::Measure(Item::ChipUid),
            Step::EnvironmentSwitch,
        ] {
            assert_eq!(run.advance(1), Ok(Progress::Running(step)));
        }
        assert_eq!(run.advance(2), Ok(Progress::WaitingForEnvironment));
        assert_eq!(run.advance(23), Ok(Progress::WaitingForEnvironment));
        assert_eq!(run.report().steps.len(), 3);
        assert_eq!(
            run.confirm_environment(24),
            Ok(Progress::Running(Step::Measure(Item::Lplctr)))
        );
        assert_eq!(run.advance(25), Ok(Progress::Finished(Outcome::Pass)));
        let report = run.report();
        assert!(report.synthetic);
        assert_eq!(report.steps[4].raw, [32]);
        assert_eq!(report.steps[4].channels_passed, [true]);
        assert_eq!(
            report.steps.last().unwrap().result,
            StepResult::RehearsalCleanup
        );
    }

    #[test]
    fn bounded_program_and_fixture_reject_wrong_or_malformed_inputs() {
        let (mut plan, mut fixture) = inputs(&base());
        assert_eq!(
            Plan::parse_json(&serde_json::to_vec(&plan).unwrap()),
            Ok(plan.clone())
        );
        assert_eq!(
            Fixture::parse_json(&serde_json::to_vec(&fixture).unwrap()),
            Ok(fixture.clone())
        );
        assert_eq!(
            Plan::parse_json(&[b' '; MAX_INPUT_BYTES + 1]),
            Err(InputError::TooLarge)
        );
        let mut other = serde_json::to_value(&fixture).unwrap();
        other["observed"]["model"] = "gh3036".into();
        assert_eq!(
            Fixture::parse_json(&serde_json::to_vec(&other).unwrap()),
            Err(InputError::InvalidJson)
        );
        other["observed"]["model"] = "gh3220".into();
        other["observed"]["protocol"] = "gh-rpc".into();
        assert_eq!(
            Fixture::parse_json(&serde_json::to_vec(&other).unwrap()),
            Err(InputError::InvalidJson)
        );
        fixture.observed.firmware = "other".into();
        assert!(matches!(
            Rehearsal::new(plan.clone(), fixture.clone()),
            Err(InputError::WrongIdentity)
        ));
        fixture.observed = identity();
        fixture.synthetic = false;
        assert!(matches!(
            Rehearsal::new(plan.clone(), fixture.clone()),
            Err(InputError::NotSynthetic)
        ));
        fixture.synthetic = true;
        fixture.readings.push(fixture.readings[0].clone());
        assert!(matches!(
            Rehearsal::new(plan.clone(), fixture),
            Err(InputError::Fixture)
        ));
        plan.measurements[0].thresholds = vec![Threshold::Range([2., 1.])];
        assert_eq!(plan.validate(), Err(InputError::Plan));
        plan.measurements[0].thresholds = vec![Threshold::Lt(f64::NAN)];
        assert_eq!(plan.validate(), Err(InputError::Plan));
    }

    #[test]
    fn independent_runs_keep_fail_stop_continue_error_cancel_and_cleanup_distinct() {
        let mut items = base().to_vec();
        items.push((Item::Lpctr, 0, Threshold::Ge(1.)));
        items.push((Item::Lplctr, 42, Threshold::Present));
        let (mut plan, fixture) = inputs(&items);
        let mut stop = Rehearsal::new(plan.clone(), fixture.clone()).unwrap();
        plan.fail_action = FailAction::Continue;
        let mut keep_going = Rehearsal::new(plan.clone(), fixture.clone()).unwrap();
        for time in 0..=3 {
            stop.advance(time).unwrap();
            keep_going.advance(time).unwrap();
        }
        assert_eq!(stop.progress(), Progress::Finished(Outcome::Fail));
        assert_eq!(
            keep_going.progress(),
            Progress::Running(Step::EnvironmentSwitch)
        );
        keep_going.advance(4).unwrap();
        assert_eq!(keep_going.advance(3), Err(ActionError::TimeReversed));
        assert_eq!(
            keep_going.cancel(5),
            Ok(Progress::Finished(Outcome::Cancel))
        );
        for _ in 0..2 {
            keep_going.cancel(6).unwrap();
        }
        assert_eq!(
            keep_going
                .report
                .steps
                .iter()
                .filter(|s| s.step == Step::Cleanup)
                .count(),
            1
        );

        let mut error_fixture = fixture;
        error_fixture.readings[0].observation = Observation::Values(vec![1, 2]);
        let mut malformed = Rehearsal::new(plan, error_fixture).unwrap();
        malformed.advance(0).unwrap();
        assert_eq!(malformed.advance(1), Ok(Progress::Finished(Outcome::Error)));
        assert_eq!(malformed.report.steps[1].raw, [1, 2]);
        assert_eq!(
            malformed.report.steps[1].result,
            StepResult::Error(Fault::WrongChannelCount)
        );
    }

    #[test]
    fn environmental_deadline_cannot_be_skipped_or_revived() {
        let mut items = base().to_vec();
        items.push((Item::Lplctr, 7, Threshold::Present));
        let (plan, fixture) = inputs(&items);
        let mut run = Rehearsal::new(plan, fixture).unwrap();
        for time in 10..=13 {
            run.advance(time).unwrap();
        }
        assert_eq!(run.progress(), Progress::WaitingForEnvironment);
        assert_eq!(
            run.confirm_environment(113),
            Ok(Progress::Finished(Outcome::Error))
        );
        assert_eq!(
            run.confirm_environment(114),
            Err(ActionError::NotWaitingForEnvironment)
        );
        assert!(
            !run.report()
                .steps
                .iter()
                .any(|s| s.step == Step::Measure(Item::Lplctr))
        );
        assert_eq!(
            run.report().steps[3].result,
            StepResult::Error(Fault::Timeout)
        );
        assert_eq!(run.report().steps.last().unwrap().step, Step::Cleanup);
    }

    #[test]
    fn all_threshold_operators_preserve_boundary_and_remember_continued_failure() {
        let table = [
            (Threshold::Lt(50.), false),
            (Threshold::Le(50.), true),
            (Threshold::Gt(50.), false),
            (Threshold::Ge(50.), true),
            (Threshold::Eq(50.), true),
            (Threshold::Ne(50.), false),
            (Threshold::Range([50., 52.]), true),
            (Threshold::Range([48., 49.]), false),
            (Threshold::Present, true),
        ];
        for (operator, passed) in table {
            assert_eq!(operator.accepts(50), passed);
        }
        let mut items = base().to_vec();
        items.push((Item::BaseNoise, 50, Threshold::Lt(50.)));
        items.push((Item::PpgNoise, 25, Threshold::Present));
        let (mut plan, fixture) = inputs(&items);
        plan.fail_action = FailAction::Continue;
        let mut run = Rehearsal::new(plan, fixture).unwrap();
        for time in 0..=4 {
            run.advance(time).unwrap();
        }
        assert_eq!(run.progress(), Progress::Finished(Outcome::Fail));
        assert_eq!(run.report().steps[3].result, StepResult::Failed);
        assert_eq!(run.report().steps[4].result, StepResult::Passed);
        assert_eq!(run.report().steps[5].result, StepResult::RehearsalCleanup);
    }

    #[test]
    fn fixture_timeout_and_disconnection_do_not_pass_or_skip_cleanup() {
        let (plan, mut fixture) = inputs(&base());
        fixture.readings[0].delay_ms = 11;
        let mut timeout = Rehearsal::new(plan.clone(), fixture.clone()).unwrap();
        timeout.advance(0).unwrap();
        assert_eq!(
            timeout.advance(1),
            Ok(Progress::WaitingForReading(Item::ChipInit))
        );
        assert_eq!(timeout.advance(11), Ok(Progress::Finished(Outcome::Error)));
        assert_eq!(
            timeout.report.steps[1].result,
            StepResult::Error(Fault::Timeout)
        );
        fixture.readings[0].delay_ms = 0;
        fixture.readings[0].observation = Observation::Disconnected;
        let mut offline = Rehearsal::new(plan.clone(), fixture.clone()).unwrap();
        offline.advance(0).unwrap();
        assert_eq!(offline.advance(1), Ok(Progress::Finished(Outcome::Error)));
        assert_eq!(
            offline.report.steps[1].result,
            StepResult::Error(Fault::Disconnected)
        );
        fixture.readings.remove(0);
        let mut missing = Rehearsal::new(plan, fixture).unwrap();
        missing.advance(0).unwrap();
        assert_eq!(missing.advance(1), Ok(Progress::Finished(Outcome::Error)));
        assert_eq!(
            missing.report.steps[1].result,
            StepResult::Error(Fault::MissingReading)
        );
    }
}
