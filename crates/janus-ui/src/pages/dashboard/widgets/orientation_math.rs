//! Orientation math independent of GPUI and transport. All rotations are
//! right-handed, active body-to-world. Caller supplies an explicit axis map,
//! calibrated acceleration in m/s², angular velocity in rad/s, and seconds.
//! No magnetometer exists here: yaw is relative and will drift.

pub type Vec3 = [f64; 3];
pub const G0: f64 = 9.80665;

// Explicit sensitivity: <positive finite number> LSB / <physical unit>.
// Convert a raw numeric count into the declared physical quantity. Parentheses
// around compound denominators are optional; raw counts alone remain unknown.
fn sensitivity_factor(unit: &str, physical: impl Fn(&str) -> Option<f64>) -> Option<f64> {
    let unit = unit.trim().to_ascii_lowercase();
    if let Some((prefix, suffix)) = unit.split_once("lsb") {
        let sensitivity = prefix.trim().parse::<f64>().ok()?;
        if !sensitivity.is_finite() || sensitivity <= 0. {
            return None;
        }
        let rest = suffix.trim().strip_prefix('/')?.trim();
        let denominator = match (rest.strip_prefix('('), rest.strip_suffix(')')) {
            (Some(_), Some(_)) => rest.get(1..rest.len() - 1)?.trim(),
            (None, None) => rest,
            _ => return None,
        };
        let factor = physical(denominator)? / sensitivity;
        (factor.is_finite() && factor > 0.).then_some(factor)
    } else {
        physical(unit.as_str())
    }
}
pub fn is_lsb_unit(unit: &str) -> bool {
    unit.to_ascii_lowercase().contains("lsb")
}
pub fn angle_per_unit(unit: &str) -> Option<f64> {
    sensitivity_factor(unit, |unit| match unit {
        "°" | "deg" | "degree" | "degrees" => Some(1.),
        _ => None,
    })
}
pub fn radians_per_unit(unit: &str) -> Option<f64> {
    sensitivity_factor(unit, |unit| match unit {
        "°/s" | "dps" | "deg/s" | "degree/s" | "degrees/s" => Some(std::f64::consts::PI / 180.),
        "rad/s" => Some(1.),
        "mdps" | "mdeg/s" | "m°/s" => Some(std::f64::consts::PI / 180_000.),
        _ => None,
    })
}
pub fn acceleration_per_unit(unit: &str) -> Option<f64> {
    sensitivity_factor(unit, |unit| match unit {
        "g" => Some(G0),
        "mg" => Some(G0 / 1000.),
        "m/s²" | "m/s^2" => Some(1.),
        _ => None,
    })
}
pub fn convert(value: f64, factor: f64) -> Option<f64> {
    let result = value * factor;
    result.is_finite().then_some(result)
}
pub fn magnitude(v: Vec3) -> Option<f64> {
    if !v.iter().all(|x| x.is_finite()) {
        return None;
    }
    let result = v[0].hypot(v[1]).hypot(v[2]);
    result.is_finite().then_some(result)
}
pub fn direction(v: Vec3) -> Option<Vec3> {
    // Divide by maximum component before normalization to avoid overflow
    // and underflow, even if the dimensional magnitude is unrepresentable.
    if !v.iter().all(|x| x.is_finite()) {
        return None;
    }
    let scale = v.iter().map(|x| x.abs()).fold(0., f64::max);
    if scale == 0. {
        return None;
    }
    let normalized = v.map(|x| x / scale);
    let length = magnitude(normalized)?;
    Some(normalized.map(|x| x / length))
}
fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn dot(a: Vec3, b: Vec3) -> f64 {
    a.into_iter().zip(b).map(|(x, y)| x * y).sum()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quaternion {
    pub w: f64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
}
impl Quaternion {
    #[cfg(test)]
    pub const IDENTITY: Self = Self {
        w: 1.,
        x: 0.,
        y: 0.,
        z: 0.,
    };
    fn axis_angle(axis: Vec3, angle: f64) -> Option<Self> {
        if !angle.is_finite() {
            return None;
        }
        let axis = direction(axis)?;
        let (sin, cos) = (angle * 0.5).sin_cos();
        Self {
            w: cos,
            x: sin * axis[0],
            y: sin * axis[1],
            z: sin * axis[2],
        }
        .normalized()
    }
    fn normalized(self) -> Option<Self> {
        let length = self.w.hypot(self.x).hypot(self.y).hypot(self.z);
        if !length.is_finite() || length == 0. {
            return None;
        }
        Some(Self {
            w: self.w / length,
            x: self.x / length,
            y: self.y / length,
            z: self.z / length,
        })
    }
    fn mul(self, b: Self) -> Self {
        Self {
            w: self.w * b.w - self.x * b.x - self.y * b.y - self.z * b.z,
            x: self.w * b.x + self.x * b.w + self.y * b.z - self.z * b.y,
            y: self.w * b.y - self.x * b.z + self.y * b.w + self.z * b.x,
            z: self.w * b.z + self.x * b.y - self.y * b.x + self.z * b.w,
        }
    }
    /// Explicit Rz(yaw) · Ry(pitch) · Rx(roll), degrees, right-hand rule.
    pub fn euler_deg(roll: f64, pitch: f64, yaw: f64) -> Option<Self> {
        if ![roll, pitch, yaw].iter().all(|x| x.is_finite()) {
            return None;
        }
        let rad = |a: f64| a.rem_euclid(360.).to_radians();
        let r = Self::axis_angle([1., 0., 0.], rad(roll))?;
        let p = Self::axis_angle([0., 1., 0.], rad(pitch))?;
        let y = Self::axis_angle([0., 0., 1.], rad(yaw))?;
        y.mul(p).mul(r).normalized()
    }
    /// Rotate a body-frame vector into the fixed world coordinate frame.
    pub fn rotate(self, v: Vec3) -> Vec3 {
        let q = [self.x, self.y, self.z];
        let t = cross(q, v).map(|x| 2. * x);
        let r = cross(q, t);
        std::array::from_fn(|i| v[i] + self.w * t[i] + r[i])
    }
    pub fn valid(self) -> bool {
        self.normalized().is_some_and(|n| {
            [n.w - self.w, n.x - self.x, n.y - self.y, n.z - self.z]
                .iter()
                .all(|x| x.abs() <= 1e-9)
        })
    }
    pub fn euler_angles_deg(self) -> Vec3 {
        let roll = (2. * (self.w * self.x + self.y * self.z))
            .atan2(1. - 2. * (self.x * self.x + self.y * self.y));
        let pitch = (2. * (self.w * self.y - self.z * self.x))
            .clamp(-1., 1.)
            .asin();
        let yaw = (2. * (self.w * self.z + self.x * self.y))
            .atan2(1. - 2. * (self.y * self.y + self.z * self.z));
        [roll.to_degrees(), pitch.to_degrees(), yaw.to_degrees()]
    }
}

// Static gravity-derived tilt only. A valid quaternion uses the arbitrary
// zero yaw reference; its yaw is not measured. Magnitude near 1g is only a
// plausibility check, and cannot prove absence of translational acceleration.
pub fn static_tilt(acc: Vec3, config: Config) -> Option<Quaternion> {
    if !config.valid() {
        return None;
    }
    let norm = magnitude(acc)?;
    if (norm / config.gravity - 1.).abs() > config.gravity_tolerance {
        return None;
    }
    let [x, y, z] = direction(acc)?;
    Quaternion::euler_deg(
        y.atan2(z).to_degrees(),
        (-x).atan2(y.hypot(z)).to_degrees(),
        0.,
    )
}
#[derive(Debug, Clone, Copy)]
pub struct Config {
    /// Calibrated reference acceleration in m/s² (e.g. G0).
    pub gravity: f64,
    /// Relative deviation from gravity beyond which no tilt correction is
    /// attempted (dynamic movement, possible gravity-sign ambiguity).
    pub gravity_tolerance: f64,
    /// Maximum credible interval between consecutive samples, seconds.
    pub max_dt_s: f64,
    /// Tilt correction time constant; yaw is never magnetically corrected.
    pub tilt_tau_s: f64,
}
impl Config {
    pub fn valid(self) -> bool {
        self.gravity.is_finite()
            && self.gravity > 0.
            && self.gravity_tolerance.is_finite()
            && (0.0..1.0).contains(&self.gravity_tolerance)
            && self.max_dt_s.is_finite()
            && self.max_dt_s > 0.
            && self.tilt_tau_s.is_finite()
            && self.tilt_tau_s > 0.
    }
}
impl Default for Config {
    fn default() -> Self {
        // Conservative presentation defaults, NOT hardware limits. The
        // caller may explicitly configure these after its sampling setup.
        Self {
            gravity: G0,
            gravity_tolerance: 0.20,
            max_dt_s: 0.25,
            tilt_tau_s: 0.50,
        }
    }
}
#[derive(Debug, Clone, Copy)]
pub struct Estimate {
    pub orientation: Quaternion,
    pub gravity_corrected: bool,
}
#[derive(Debug, Clone)]
pub struct Estimator {
    config: Config,
    orientation: Option<Quaternion>,
}
impl Estimator {
    pub fn new(config: Config) -> Option<Self> {
        config.valid().then_some(Self {
            config,
            orientation: None,
        })
    }
    pub fn reset(&mut self) {
        self.orientation = None;
    }
    /// Call in original-record order with verified dt > 0, distinct from
    /// render cadence. Before calling for a new binding, a discontinuity, or
    /// an invalid/missing record, reset. Invalid input/dt also clears state.
    /// Acceleration and gyro must be calibrated in declared SI units with
    /// matching axes and positive +g along world Z when stationary.
    pub fn update(&mut self, acc: Vec3, gyro: Vec3, dt: f64) -> Option<Estimate> {
        let result = self.compute(acc, gyro, dt);
        self.orientation = result.map(|r| r.orientation);
        result
    }
    fn compute(&self, acc: Vec3, gyro: Vec3, dt: f64) -> Option<Estimate> {
        if !dt.is_finite() || dt <= 0. || dt > self.config.max_dt_s {
            return None;
        }
        let acc_norm = magnitude(acc)?;
        let rate = magnitude(gyro)?;
        let trusted = (acc_norm / self.config.gravity - 1.).abs() <= self.config.gravity_tolerance;
        let measured = direction(acc);
        let mut q = if let Some(q) = self.orientation {
            // Body-frame angular velocity: right-multiply the delta rotation.
            if rate == 0. {
                q
            } else {
                q.mul(Quaternion::axis_angle(gyro, rate * dt)?)
                    .normalized()?
            }
        } else {
            // No valid absolute yaw exists. Choose zero as the initial
            // relative yaw reference, and initialize tilt only from gravity.
            if !trusted {
                return None;
            }
            let [x, y, z] = measured?;
            let roll = y.atan2(z).to_degrees();
            let pitch = (-x).atan2(y.hypot(z)).to_degrees();
            return Some(Estimate {
                orientation: Quaternion::euler_deg(roll, pitch, 0.)?,
                gravity_corrected: true,
            });
        };
        if trusted {
            // Move the measured body gravity vector into world coordinates.
            // Correct the tilt error in the horizontal world plane only.
            let v = direction(q.rotate(measured?))?;
            let target = [0., 0., 1.];
            let angle = dot(v, target).clamp(-1., 1.).acos();
            let alpha = 1. - (-dt / self.config.tilt_tau_s).exp();
            if angle.abs() > 1e-12 {
                let axis = direction(cross(v, target)).unwrap_or([1., 0., 0.]);
                q = Quaternion::axis_angle(axis, angle * alpha)?
                    .mul(q)
                    .normalized()?;
            }
        }
        Some(Estimate {
            orientation: q,
            gravity_corrected: trusted,
        })
    }
}

/// Fixed 3D orthographic view. Returns screen horizontal/up and depth,
/// without depending on a projection framework or graphics backend.
pub fn project([x, y, z]: Vec3) -> (f64, f64, f64) {
    const A: f64 = std::f64::consts::FRAC_1_SQRT_2;
    let b = 1. / 6f64.sqrt();
    let c = 1. / 3f64.sqrt();
    ((x - y) * A, (-x - y + 2. * z) * b, (x + y + z) * c)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn near(v: Vec3, expected: Vec3, eps: f64) {
        assert!(
            v.into_iter()
                .zip(expected)
                .all(|(x, y)| (x - y).abs() <= eps),
            "{v:?} != {expected:?}"
        );
    }
    #[test]
    fn euler_rotation_matches_right_handed_axes() {
        near(
            Quaternion::euler_deg(0., 0., 90.)
                .unwrap()
                .rotate([1., 0., 0.]),
            [0., 1., 0.],
            1e-9,
        );
        near(
            Quaternion::euler_deg(0., 90., 0.)
                .unwrap()
                .rotate([1., 0., 0.]),
            [0., 0., -1.],
            1e-9,
        );
        near(
            Quaternion::euler_deg(90., 0., 0.)
                .unwrap()
                .rotate([0., 1., 0.]),
            [0., 0., 1.],
            1e-9,
        );
        let q = Quaternion::euler_deg(25., -40., 130.).unwrap();
        assert!(q.valid());
        assert!(
            (magnitude(q.rotate([1., 2., 3.])).unwrap() - magnitude([1., 2., 3.]).unwrap()).abs()
                < 1e-9
        );
        near(q.euler_angles_deg(), [25., -40., 130.], 1e-9);
        assert!(Quaternion::euler_deg(f64::NAN, 0., 0.).is_none());
        assert_eq!(
            Quaternion::euler_deg(360., 0., 0.).unwrap(),
            Quaternion::IDENTITY
        );
    }
    #[test]
    fn units_and_vectors_are_explicit() {
        assert_eq!(acceleration_per_unit("g"), Some(G0));
        assert_eq!(acceleration_per_unit("m/s²"), Some(1.));
        assert_eq!(radians_per_unit("rad/s"), Some(1.));
        assert_eq!(radians_per_unit("deg/s"), Some(std::f64::consts::PI / 180.));
        assert_eq!(
            radians_per_unit("mdps"),
            Some(std::f64::consts::PI / 180_000.)
        );
        assert_eq!(radians_per_unit("mdeg/s"), radians_per_unit("mdps"));
        assert_eq!(acceleration_per_unit("mg"), Some(G0 / 1000.));
        assert_eq!(radians_per_unit(""), None);
        assert_eq!(radians_per_unit("deg"), None);
        assert_eq!(acceleration_per_unit("rad/s"), None);
        assert!(direction([0., 0., 0.]).is_none());
        assert!(direction([f64::MAX, f64::MAX, f64::MAX]).is_some());
        assert!(convert(f64::MAX, G0).is_none());
    }
    #[test]
    fn lsb_sensitivities_are_explicit_finite_and_dimensionally_correct() {
        for unit in ["512LSB/G", "512 LSB/g", "512 lsb / (g)"] {
            assert!(
                (convert(512., acceleration_per_unit(unit).unwrap()).unwrap() - G0).abs() < 1e-12
            );
        }
        assert_eq!(
            convert(1000., acceleration_per_unit("1000LSB/(m/s²)").unwrap()),
            Some(1.)
        );
        assert_eq!(
            convert(2., acceleration_per_unit("2LSB/mg").unwrap()),
            Some(G0 / 1000.)
        );
        for unit in ["16LSB/(°/s)", "16LSB/dps", "16LSB/deg/s"] {
            assert!(
                (convert(16., radians_per_unit(unit).unwrap()).unwrap()
                    - std::f64::consts::PI / 180.)
                    .abs()
                    < 1e-12
            );
        }
        assert_eq!(
            convert(32., radians_per_unit("32LSB/(rad/s)").unwrap()),
            Some(1.)
        );
        assert_eq!(
            convert(512., angle_per_unit("512LSB/deg").unwrap()),
            Some(1.)
        );
        for unit in [
            "0LSB/g",
            "-1LSB/g",
            "NaNLSB/g",
            "infLSB/g",
            "512LSB",
            "LSB/g",
            "512LSB/",
            "512LSB/(g",
            "512LSB/g)",
            "512LSB/foo",
            "1e-320LSB/g",
        ] {
            assert!(acceleration_per_unit(unit).is_none(), "{unit}");
        }
        assert!(angle_per_unit("512LSB/g").is_none());
        assert!(radians_per_unit("512LSB/deg").is_none());
        assert!(convert(f64::MAX, acceleration_per_unit("1LSB/g").unwrap()).is_none());
    }
    #[test]
    fn static_tilt_has_no_measured_yaw_and_rejects_bad_gravity() {
        let q = static_tilt([0., G0, 0.], Config::default()).unwrap();
        near(q.rotate([0., 1., 0.]), [0., 0., 1.], 1e-9);
        assert!(static_tilt([0., 0., G0 * 2.], Config::default()).is_none());
        assert!(static_tilt([0.; 3], Config::default()).is_none());
        assert!(static_tilt([f64::NAN, 0., G0], Config::default()).is_none());
    }
    #[test]
    fn gyro_yaw_is_relative_and_not_inferred_from_acceleration() {
        let mut filter = Estimator::new(Config::default()).unwrap();
        let first = filter.update([0., 0., G0], [0.; 3], 0.01).unwrap();
        assert_eq!(first.orientation, Quaternion::IDENTITY);
        let mut last = first;
        for _ in 0..100 {
            last = filter
                .update([0., 0., G0], [0., 0., std::f64::consts::FRAC_PI_2], 0.01)
                .unwrap();
        }
        near(last.orientation.rotate([1., 0., 0.]), [0., 1., 0.], 1e-8);
        for _ in 0..50 {
            last = filter.update([0., 0., G0], [0.; 3], 0.01).unwrap();
        }
        near(last.orientation.euler_angles_deg(), [0., 0., 90.], 1e-8);
        filter.reset();
        assert_eq!(
            filter
                .update([0., 0., G0], [0.; 3], 0.01)
                .unwrap()
                .orientation,
            Quaternion::IDENTITY
        );
    }
    #[test]
    fn gravity_initializes_tilt_and_corrects_drift_but_not_dynamic_motion() {
        let mut filter = Estimator::new(Config::default()).unwrap();
        let first = filter.update([0., G0, 0.], [0.; 3], 0.01).unwrap();
        near(first.orientation.rotate([0., 1., 0.]), [0., 0., 1.], 1e-8);
        filter.reset();
        assert!(filter.update([0., 0., G0 * 3.], [0.; 3], 0.01).is_none());
        let mut last = filter.update([0., 0., G0], [0.; 3], 0.01).unwrap();
        for _ in 0..100 {
            last = filter
                .update([0., 0., G0 * 3.], [1., 0., 0.], 0.01)
                .unwrap();
        }
        assert!(!last.gravity_corrected);
        assert!(last.orientation.euler_angles_deg()[0].abs() > 45.);
        for _ in 0..500 {
            last = filter.update([0., 0., G0], [0.; 3], 0.01).unwrap();
        }
        assert!(last.gravity_corrected);
        near(last.orientation.rotate([0., 0., 1.]), [0., 0., 1.], 0.001);
    }
    #[test]
    fn invalid_input_or_interval_retires_orientation() {
        let mut filter = Estimator::new(Config::default()).unwrap();
        assert!(filter.update([0., 0., G0], [0.; 3], 0.01).is_some());
        for dt in [0., -1., 1., f64::NAN, f64::INFINITY] {
            assert!(filter.update([0., 0., G0], [0.; 3], dt).is_none());
            // Dynamic acceleration cannot silently reuse retired tilt.
            assert!(filter.update([0., 0., G0 * 3.], [0.; 3], 0.01).is_none());
            assert!(filter.update([0., 0., G0], [0.; 3], 0.01).is_some());
        }
        assert!(filter.update([f64::NAN, 0., G0], [0.; 3], 0.01).is_none());
        assert!(
            filter
                .update([0., 0., G0], [0., f64::INFINITY, 0.], 0.01)
                .is_none()
        );
        assert!(
            Estimator::new(Config {
                gravity: 0.,
                ..Config::default()
            })
            .is_none()
        );
    }
    #[test]
    fn projection_keeps_all_three_dimensions() {
        for v in [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [1., 2., 3.]] {
            let (u, w, d) = project(v);
            assert!((magnitude([u, w, d]).unwrap() - magnitude(v).unwrap()).abs() < 1e-9);
        }
    }
}
