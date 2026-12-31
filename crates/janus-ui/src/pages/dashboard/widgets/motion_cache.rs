//! Per-widget six-axis relative orientation, one update per original sample.
//! This estimator uses an explicitly configured nominal sample interval; it
//! does not equate host packet delivery time with the device sampling clock.
use super::orientation::math::{self, Config, Estimate, Estimator};
use super::*;
use janus_services::dashboard::{FeedOrigin, Group, SampleRow};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Identity {
    owner: uuid::Uuid,
    revision: u64,
    target: FeedOrigin,
    group: Group,
    error_epoch: (u64, u64),
    series: Vec<Line>,
    rate: String,
}

struct Entry {
    identity: Identity,
    last: Option<u64>,
    mark: Option<(u64, u64, u64)>,
    estimator: Estimator,
    estimate: Option<Estimate>,
}

#[derive(Default)]
pub(crate) struct MotionCache {
    entries: HashMap<u32, Entry>,
}
impl MotionCache {
    #[cfg(test)]
    pub fn test_angles(&self, id: u32) -> Option<(u64, [f64; 3])> {
        let e = self.entries.get(&id)?;
        Some((e.last?, e.estimate?.orientation.euler_angles_deg()))
    }
    pub fn clear(&mut self) {
        self.entries.clear();
    }
    pub fn forget(&mut self, id: u32) {
        self.entries.remove(&id);
    }
    pub fn view(
        &mut self,
        w: &Workspace,
        widget: &Widget,
        feed: &Feed,
        card: &Card,
        t: Tokens,
        en: bool,
        width: f32,
        height: f32,
    ) -> Div {
        let expanded = w.enlarged == Some(widget.id) && !w.editing;
        let units = widget
            .series
            .iter()
            .map(|line| line.unit.as_str())
            .collect::<Vec<_>>();
        let keys = widget
            .series
            .iter()
            .map(|line| line.field.key())
            .collect::<Vec<_>>();
        if !current(feed, card) || keys.len() != 6 {
            self.forget(widget.id);
            return orientation::render_motion6(&[], &units, t, en, width, height, expanded);
        }
        let latest = feed.recent_samples(card.group, &keys, 1);
        let values = latest.last().map(|r| r.values.as_slice()).unwrap_or(&[]);
        let Some(rate) = motion_rate(&widget.motion_rate_hz) else {
            self.forget(widget.id);
            return orientation::render_motion6(values, &units, t, en, width, height, expanded);
        };
        let Some(factors) = factors(&units) else {
            self.forget(widget.id);
            return orientation::render_motion6(values, &units, t, en, width, height, expanded);
        };
        let mark = feed.watermark();
        let identity = Identity {
            owner: w.doc.board_id,
            revision: w.revision,
            target: feed.origin().clone(),
            group: card.group,
            error_epoch: (mark.1, mark.2),
            series: widget.series.clone(),
            rate: widget.motion_rate_hz.clone(),
        };
        let dt = 1. / rate;
        let create = || Entry {
            identity: identity.clone(),
            last: None,
            mark: None,
            estimate: None,
            estimator: Estimator::new(Config {
                max_dt_s: dt.max(Config::default().max_dt_s),
                ..Config::default()
            })
            .expect("validated sample interval"),
        };
        let e = self.entries.entry(widget.id).or_insert_with(|| create());
        if e.identity != identity {
            *e = create();
        }
        if e.mark != Some(mark) {
            let rows = feed.recent_samples(card.group, &keys, 128);
            // Cursor must exist in the bounded same-group history. If it was
            // evicted, or a gap is explicitly recorded, reset relative yaw.
            let start = e
                .last
                .and_then(|last| rows.iter().position(|r| r.seq == last).map(|i| i + 1));
            if start.is_none() {
                e.estimator.reset();
                e.estimate = None;
                e.last = None;
            }
            for row in &rows[start.unwrap_or(0)..] {
                if row.gap_before {
                    e.estimator.reset();
                    e.estimate = None;
                }
                e.last = Some(row.seq);
                if let Some((acc, gyro)) = convert_record(row, &factors) {
                    e.estimate = e.estimator.update(acc, gyro, dt);
                } else {
                    e.estimator.reset();
                    e.estimate = None;
                }
            }
            e.mark = Some(mark);
        }
        orientation::render_estimated(
            e.estimate,
            values,
            &units,
            &widget.orientation_model,
            t,
            en,
            width,
            height,
            expanded,
        )
    }
}

pub(crate) fn motion_rate(text: &str) -> Option<f64> {
    if text.len() > 32 {
        return None;
    }
    let rate = text.parse::<f64>().ok()?;
    let dt = 1. / rate;
    (rate.is_finite() && rate > 0. && dt.is_finite() && dt > 0.).then_some(rate)
}

fn factors(units: &[&str]) -> Option<[f64; 6]> {
    let [a, b, c, x, y, z] = units else {
        return None;
    };
    Some([
        math::acceleration_per_unit(a)?,
        math::acceleration_per_unit(b)?,
        math::acceleration_per_unit(c)?,
        math::radians_per_unit(x)?,
        math::radians_per_unit(y)?,
        math::radians_per_unit(z)?,
    ])
}

fn convert_record(row: &SampleRow<'_>, factors: &[f64; 6]) -> Option<([f64; 3], [f64; 3])> {
    let mut values = [0.; 6];
    if row.values.len() != 6 {
        return None;
    }
    for (i, cell) in row.values.iter().enumerate() {
        values[i] = math::convert(fields::numeric(*cell)?, factors[i])?;
    }
    Some((
        [values[0], values[1], values[2]],
        [values[3], values[4], values[5]],
    ))
}

#[test]
fn motion_requires_real_six_numeric_fields_and_declared_units() {
    assert!(motion_rate("").is_none());
    assert!(motion_rate("NaN").is_none());
    assert_eq!(motion_rate("25"), Some(25.));
    assert!(factors(&["g", "g", "g", "deg/s", "deg/s", "raw"]).is_none());
    let f = factors(&["g", "g", "g", "deg/s", "deg/s", "deg/s"]).unwrap();
    let mut row = SampleRow {
        seq: 1,
        time_ms: 0,
        gap_before: true,
        values: vec![Some(Value::Number(0.)); 6],
    };
    row.values[2] = Some(Value::Number(1.));
    row.values[5] = Some(Value::Number(90.));
    let (acc, gyro) = convert_record(&row, &f).unwrap();
    assert!((acc[2] - math::G0).abs() < 1e-9);
    assert!((gyro[2] - std::f64::consts::FRAC_PI_2).abs() < 1e-9);
    let f = factors(&[
        "512LSB/G",
        "512 LSB/g",
        "512LSB/G",
        "16LSB/(deg/s)",
        "16LSB/dps",
        "16LSB/°/s",
    ])
    .unwrap();
    row.values[2] = Some(Value::Number(512.));
    row.values[5] = Some(Value::Number(1440.));
    let (acc, gyro) = convert_record(&row, &f).unwrap();
    assert!((acc[2] - math::G0).abs() < 1e-9);
    assert!((gyro[2] - std::f64::consts::FRAC_PI_2).abs() < 1e-9);

    row.values[1] = None;
    assert!(convert_record(&row, &f).is_none());
}
