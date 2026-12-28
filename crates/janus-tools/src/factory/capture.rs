//! Pure App measurement admission boundary. The service must supply the
//! exact run/step/session/binding/route token and decoded event RX ordinal
//! and monotonic arrival time. This module does not authorize or send commands.
//! A fresh start boundary is required after each acknowledged start; the caller
//! must still confirm stop and cleanup before releasing a factory job.
use super::{
    Item,
    compute::{Analysis, Window},
    profile::{Chip, Profile},
};
use janus_protocols::session::StructuredEvent;

const DEFAULT_TIMEOUT_MS: u32 = 10_000;
const MAX_TIMEOUT_MS: u32 = 600_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    Accepted,
    Ready,
    OtherSource,
    BeforeStart,
    StaleOrdinal,
    NotMeasurement,
    Duplicate,
    OldCounter,
}

/// Counters of rejected input from the caller's delivery stream. None of
/// these observations contribute to readiness or calibration.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Discarded {
    pub other_source: usize,
    pub before_start: usize,
    pub stale_ordinal: usize,
    pub not_measurement: usize,
    pub duplicate: usize,
    pub old_counter: usize,
}
#[derive(Debug, serde::Serialize)]
pub struct CaptureAnalysis {
    pub analysis: Analysis,
    pub discarded: Discarded,
}

/// One already-delimited App measurement. It owns no device or clock.
/// The opaque scope must contain the complete service binding identity; equality
/// is not a replacement for the service's exclusive transaction ownership.
pub struct Capture<'a, S> {
    scope: S,
    chip: Chip,
    window: Window<'a>,
    start_ms: u64,
    deadline_ms: u64,
    boundary: u64,
    last_ordinal: u64,
    last_ms: u64,
    last_seq: Option<u32>,
    discarded: Discarded,
    failed: bool,
}
impl<'a, S: Eq> Capture<'a, S> {
    pub fn new(
        profile: &'a Profile,
        item: Item,
        scope: S,
        start_ms: u64,
        boundary: u64,
    ) -> Result<Self, String> {
        let step = profile
            .steps
            .iter()
            .find(|s| s.item == item)
            .ok_or("disabled item")?;
        let timeout = step.compute.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS);
        if !(1..=MAX_TIMEOUT_MS).contains(&timeout) {
            return Err("invalid capture timeout".into());
        }
        let deadline_ms = start_ms
            .checked_add(u64::from(timeout))
            .ok_or("capture deadline overflow")?;
        Ok(Self {
            scope,
            chip: profile.chip,
            window: Window::new(profile, item)?,
            start_ms,
            deadline_ms,
            boundary,
            last_ordinal: boundary,
            last_ms: start_ms,
            last_seq: None,
            discarded: Discarded::default(),
            failed: false,
        })
    }
    pub fn deadline_ms(&self) -> u64 {
        self.deadline_ms
    }
    pub fn ready(&self) -> bool {
        !self.failed && self.window.ready()
    }
    fn fail<T>(&mut self, reason: &str) -> Result<T, String> {
        self.failed = true;
        Err(reason.into())
    }

    /// Accept a decoded event tagged at ingress. Ordinals must be strictly
    /// increasing per measurement source, not per packet or per plot point.
    /// The deadline is exclusive. Once ready the data window is frozen.
    pub fn push(
        &mut self,
        scope: &S,
        ordinal: u64,
        at_ms: u64,
        event: &StructuredEvent,
    ) -> Result<Admission, String> {
        if self.failed {
            return Err("capture invalidated".into());
        }
        if scope != &self.scope {
            self.discarded.other_source = self.discarded.other_source.saturating_add(1);
            return Ok(Admission::OtherSource);
        }
        if ordinal <= self.boundary || at_ms < self.start_ms {
            self.discarded.before_start = self.discarded.before_start.saturating_add(1);
            return Ok(Admission::BeforeStart);
        }
        if self.ready() {
            return Ok(Admission::Ready);
        }
        if ordinal <= self.last_ordinal {
            self.discarded.stale_ordinal = self.discarded.stale_ordinal.saturating_add(1);
            return Ok(Admission::StaleOrdinal);
        }
        if at_ms < self.last_ms {
            return self.fail("capture arrival clock regressed");
        }
        if at_ms >= self.deadline_ms {
            return self.fail("capture deadline exceeded");
        }
        self.last_ordinal = ordinal;
        self.last_ms = at_ms;
        let seq = match (self.chip, event) {
            (_, StructuredEvent::Diagnostic(_)) => return self.fail("decoder error"),
            (Chip::Gh3036, StructuredEvent::RpcSample(s)) if s.id == Some(6) => s.frame_cnt,
            (Chip::Gh3220, StructuredEvent::GhSample(s)) if s.function_id == 0 => {
                u32::from(s.frame_id)
            }
            _ => {
                self.discarded.not_measurement = self.discarded.not_measurement.saturating_add(1);
                return Ok(Admission::NotMeasurement);
            }
        };
        if let Some(last) = self.last_seq {
            let (delta, half) = match self.chip {
                Chip::Gh3036 => (seq.wrapping_sub(last), 1 << 31),
                Chip::Gh3220 => (u32::from((seq as u8).wrapping_sub(last as u8)), 128),
            };
            // Equal is a duplicate. Half-range and beyond are ambiguous/old;
            // never let them satisfy the sample count. Crossing the counter
            // modulus by a small forward delta remains valid.
            if delta == 0 {
                self.discarded.duplicate = self.discarded.duplicate.saturating_add(1);
                return Ok(Admission::Duplicate);
            }
            if delta >= half {
                self.discarded.old_counter = self.discarded.old_counter.saturating_add(1);
                return Ok(Admission::OldCounter);
            }
        }
        if let Err(e) = self.window.push(event) {
            self.failed = true;
            return Err(e);
        }
        self.last_seq = Some(seq);
        Ok(if self.ready() {
            Admission::Ready
        } else {
            Admission::Accepted
        })
    }

    /// Consumes this capture; a later caller cannot append to its results.
    /// A timely complete window may be evaluated after the stop ACK. A partial
    /// or invalid one is never reported as a successful calculation.
    pub fn finish(self) -> Result<CaptureAnalysis, String> {
        if !self.ready() {
            return Err("incomplete or invalid capture".into());
        }
        Ok(CaptureAnalysis {
            analysis: self.window.finish()?,
            discarded: self.discarded,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use janus_protocols::{
        gh_rpc::Sample,
        session::{Session, SessionRegistry},
    };

    fn profile(chip: Chip) -> Profile {
        let (name, mode, uid) = match chip {
            Chip::Gh3036 => ("gh3036", "probe", true),
            Chip::Gh3220 => ("gh3220", "app", false),
        };
        let yaml = format!(
            r#"
project: lab
version: "1"
chip: {name}
compute_mode: {mode}
global: {{default_operator: lt, fail_action: stop}}
tests:
  chip_init: {{mode: 1, enabled: true}}
  chip_uid: {{mode: 2, enabled: {uid}}}
  lpctr: {{mode: 16, enabled: true, channels: 1, unit: nA/mA, compute: {{min_number: 2, timeout_ms: 10, gain_k: 100, led_current_ma: 20}}, global_threshold: {{operator: present}}}}
"#
        );
        Profile::parse(yaml.as_bytes(), chip).unwrap()
    }

    fn rpc(frame_cnt: u32, id: u8) -> StructuredEvent {
        StructuredEvent::RpcSample(Sample {
            id: Some(id),
            frame_cnt,
            rawdata: vec![100],
            ipd_pa: vec![20_000],
            ..Default::default()
        })
    }
    fn gh(frame: u8, function: u8) -> StructuredEvent {
        let bytes = janus_protocols::gh3220::encode_command(
            11,
            &[function, 0, 0, 0, 0, 1, 0, 6, frame, 0, 129, 0, 0, 0],
        )
        .unwrap();
        let Session::Structured(mut decoder) =
            SessionRegistry::open("gh-uprotocol", 1, None).unwrap()
        else {
            panic!("structured protocol")
        };
        decoder
            .feed(&bytes)
            .into_iter()
            .find(|e| matches!(e, StructuredEvent::GhSample(_)))
            .unwrap()
    }

    #[test]
    fn rpc_scope_boundary_duplicate_old_wrap_and_frozen_ready() {
        let p = profile(Chip::Gh3036);
        // Test scope uses distinct session, generation and step values.
        let scope = (1u64, 2u64, 3u64);
        let mut c = Capture::new(&p, Item::Lpctr, scope, 100, 30).unwrap();
        assert_eq!(
            c.push(&(2, 2, 3), 31, 101, &rpc(u32::MAX, 6)).unwrap(),
            Admission::OtherSource
        );
        assert_eq!(
            c.push(&scope, 30, 101, &rpc(u32::MAX, 6)).unwrap(),
            Admission::BeforeStart
        );
        assert_eq!(
            c.push(&scope, 31, 99, &rpc(u32::MAX, 6)).unwrap(),
            Admission::BeforeStart
        );
        assert_eq!(
            c.push(&scope, 31, 101, &rpc(u32::MAX, 1)).unwrap(),
            Admission::NotMeasurement
        );
        assert_eq!(
            c.push(&scope, 32, 102, &rpc(u32::MAX, 6)).unwrap(),
            Admission::Accepted
        );
        assert_eq!(
            c.push(&scope, 32, 102, &rpc(0, 6)).unwrap(),
            Admission::StaleOrdinal
        );
        assert_eq!(
            c.push(&scope, 33, 103, &rpc(u32::MAX, 6)).unwrap(),
            Admission::Duplicate
        );
        assert_eq!(
            c.push(&scope, 34, 104, &rpc(u32::MAX - 1, 6)).unwrap(),
            Admission::OldCounter
        );
        assert!(!c.ready());
        assert_eq!(
            c.push(&scope, 35, 105, &rpc(0, 6)).unwrap(),
            Admission::Ready
        );
        assert_eq!(
            c.push(&scope, 36, 1000, &rpc(1, 6)).unwrap(),
            Admission::Ready
        );
        let result = c.finish().unwrap();
        assert_eq!((result.analysis.frames, result.analysis.gaps), (2, 0));
        assert_eq!(result.analysis.channels[0].value, Some(1.));
        assert_eq!(
            result.discarded,
            Discarded {
                other_source: 1,
                before_start: 2,
                stale_ordinal: 1,
                not_measurement: 1,
                duplicate: 1,
                old_counter: 1,
            }
        );
    }

    #[test]
    fn gh3220_function_zero_wrap_and_duplicate() {
        let p = profile(Chip::Gh3220);
        let mut c = Capture::new(&p, Item::Lpctr, 1, 100, 0).unwrap();
        assert_eq!(
            c.push(&1, 1, 100, &gh(254, 1)).unwrap(),
            Admission::NotMeasurement
        );
        assert_eq!(
            c.push(&1, 2, 101, &gh(255, 0)).unwrap(),
            Admission::Accepted
        );
        assert_eq!(
            c.push(&1, 3, 102, &gh(255, 0)).unwrap(),
            Admission::Duplicate
        );
        assert_eq!(
            c.push(&1, 4, 103, &gh(254, 0)).unwrap(),
            Admission::OldCounter
        );
        assert_eq!(c.push(&1, 5, 104, &gh(0, 0)).unwrap(), Admission::Ready);
        let result = c.finish().unwrap();
        assert_eq!(result.analysis.frames, 2);
        assert_eq!(result.discarded.duplicate, 1);
        assert_eq!(result.discarded.old_counter, 1);
    }

    #[test]
    fn gaps_reset_continuous_readiness_and_missing_channels_are_not_zero() {
        let mut p = profile(Chip::Gh3036);
        p.steps.last_mut().unwrap().compute.is_continuous = Some(true);
        let mut c = Capture::new(&p, Item::Lpctr, 1, 100, 0).unwrap();
        c.push(&1, 1, 101, &rpc(1, 6)).unwrap();
        assert_eq!(c.push(&1, 2, 102, &rpc(3, 6)).unwrap(), Admission::Accepted);
        assert!(!c.ready());
        let missing = StructuredEvent::RpcSample(Sample {
            id: Some(6),
            frame_cnt: 4,
            ..Default::default()
        });
        assert_eq!(c.push(&1, 3, 103, &missing).unwrap(), Admission::Ready);
        let r = c.finish().unwrap();
        assert_eq!((r.analysis.frames, r.analysis.gaps), (3, 1));
        assert_eq!(r.analysis.channels[0].value, None);
        assert!(!r.analysis.channels[0].passed);
    }

    #[test]
    fn incomplete_deadline_and_regressing_clock_fail_closed() {
        let p = profile(Chip::Gh3036);
        let mut c = Capture::new(&p, Item::Lpctr, 1, 100, 0).unwrap();
        assert_eq!(c.deadline_ms(), 110);
        c.push(&1, 1, 109, &rpc(8, 6)).unwrap();
        assert!(c.push(&1, 2, 110, &rpc(9, 6)).is_err());
        assert!(c.push(&1, 3, 109, &rpc(9, 6)).is_err());
        assert!(c.finish().is_err());
        let mut c = Capture::new(&p, Item::Lpctr, 1, 100, 0).unwrap();
        c.push(&1, 1, 105, &rpc(8, 6)).unwrap();
        assert!(c.push(&1, 2, 104, &rpc(9, 6)).is_err());
        assert!(c.finish().is_err());
        assert!(Capture::new(&p, Item::Lpctr, 1, u64::MAX, 0).is_err());
    }
}
