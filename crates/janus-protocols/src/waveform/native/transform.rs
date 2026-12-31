//! Bounded, per-output history. Native transformations emit separately named
//! fields; input values, source columns and other bindings are never rewritten.
use std::collections::VecDeque;

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Affine,
    Difference,
    Mean(usize),
}

pub(super) const MAX_MEAN_WINDOW: usize = 256;

pub(super) struct State {
    previous: Option<f64>,
    samples: VecDeque<f64>,
}

impl State {
    pub(super) fn new(op: Operation) -> Self {
        Self {
            previous: None,
            samples: match op {
                Operation::Mean(n) => VecDeque::with_capacity(n),
                _ => VecDeque::new(),
            },
        }
    }

    pub(super) fn reset(&mut self) {
        self.previous = None;
        self.samples.clear();
    }

    pub(super) fn apply(&mut self, op: Operation, current: Option<f64>) -> Option<f64> {
        let Some(value) = current.filter(|v| v.is_finite()) else {
            self.reset();
            return None;
        };
        match op {
            Operation::Affine => Some(value),
            Operation::Difference => {
                let previous = self.previous.replace(value);
                // Keep the existing difference behavior: an unrepresentable
                // difference is missing, but the finite input is the new anchor.
                previous.map(|v| value - v).filter(|v| v.is_finite())
            }
            Operation::Mean(n) => {
                if self.samples.len() == n {
                    self.samples.pop_front();
                }
                self.samples.push_back(value);
                if self.samples.len() < n {
                    return None;
                }
                // Normalize to avoid overflow, then use Neumaier summation
                // to recover small terms when large opposite values cancel.
                let scale = self.samples.iter().map(|v| v.abs()).fold(0.0_f64, f64::max);
                if scale == 0.0 {
                    return Some(0.0);
                }
                let mut sum = 0.0_f64;
                let mut correction = 0.0;
                for sample in &self.samples {
                    let term = sample / scale;
                    let next = sum + term;
                    correction += if sum.abs() >= term.abs() {
                        (sum - next) + term
                    } else {
                        (term - next) + sum
                    };
                    sum = next;
                }
                let average = (sum + correction) / n as f64;
                // Mathematically bounded by [-1,1]; a rounding overshoot is
                // not a reason to manufacture an out-of-range infinity.
                let result = average.clamp(-1., 1.) * scale;
                if result.is_finite() {
                    Some(result)
                } else {
                    self.reset();
                    None
                }
            }
        }
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Dimension {
    Voltage,
    Current,
    Time,
    Frequency,
    Length,
    Speed,
    Acceleration,
    Angle,
    AngularSpeed,
    Temperature,
    Pressure,
}

fn unit(name: &str) -> Option<(Dimension, f64, f64)> {
    use Dimension::*;
    let base = match name {
        "V" => (Voltage, 1.),
        "mV" => (Voltage, 1e-3),
        "uV" => (Voltage, 1e-6),
        "A" => (Current, 1.),
        "mA" => (Current, 1e-3),
        "uA" => (Current, 1e-6),
        "s" => (Time, 1.),
        "ms" => (Time, 1e-3),
        "us" => (Time, 1e-6),
        "Hz" => (Frequency, 1.),
        "kHz" => (Frequency, 1e3),
        "MHz" => (Frequency, 1e6),
        "m" => (Length, 1.),
        "cm" => (Length, 1e-2),
        "mm" => (Length, 1e-3),
        "km" => (Length, 1e3),
        "m/s" => (Speed, 1.),
        "km/h" => (Speed, 1. / 3.6),
        "m/s^2" => (Acceleration, 1.),
        "g" => (Acceleration, 9.80665),
        "rad" => (Angle, 1.),
        "deg" => (Angle, std::f64::consts::PI / 180.),
        "rad/s" => (AngularSpeed, 1.),
        "deg/s" => (AngularSpeed, std::f64::consts::PI / 180.),
        "K" => (Temperature, 1.),
        "C" => return Some((Temperature, 1., 273.15)),
        "F" => return Some((Temperature, 5. / 9., 459.67 * 5. / 9.)),
        "Pa" => (Pressure, 1.),
        "hPa" => (Pressure, 100.),
        "kPa" => (Pressure, 1000.),
        _ => return None,
    };
    Some((base.0, base.1, 0.))
}

/// Explicit affine conversion through one shared physical base unit. No
/// inferred suffixes, cross-dimension conversion or calibration defaults.
pub(super) fn conversion(from: &str, to: &str) -> Option<(f64, f64)> {
    let (a, gain_a, offset_a) = unit(from)?;
    let (b, gain_b, offset_b) = unit(to)?;
    if a != b {
        return None;
    }
    Some((gain_a / gain_b, (offset_a - offset_b) / gain_b))
}
