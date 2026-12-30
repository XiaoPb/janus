//! Pure bounded one-sided spectrum. No transport, clock inference or I/O.
//! The caller supplies the nominal uniform sample rate. Incomplete windows
//! are rejected instead of zero-filled, interpolated or skipping samples.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Window {
    Rectangular,
    Hann,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Amplitude,
    PowerDensity,
}
#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub value: Option<f64>,
    pub gap_before: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidConfig,
    Insufficient,
    Missing,
    Gap,
    Overflow,
}
#[derive(Clone, Copy, Debug)]
pub struct Bin {
    pub hz: f64,
    pub value: f64,
}
#[derive(Debug)]
pub struct Spectrum {
    pub bins: Vec<Bin>,
    pub peak: Option<Bin>,
    pub rate_hz: f64,
    pub samples: usize,
}

pub fn compute(
    samples: &[Sample],
    n: usize,
    rate_hz: f64,
    window: Window,
    mode: Mode,
) -> Result<Spectrum, Error> {
    // Bound render-side allocation/work. The power-of-two transform is
    // O(n log n), and callers may choose only these explicitly supported sizes.
    if !(16..=2048).contains(&n)
        || !n.is_power_of_two()
        || !rate_hz.is_finite()
        || rate_hz <= 0.
        || rate_hz / (n as f64) == 0.
    {
        return Err(Error::InvalidConfig);
    }
    let start = samples.len().checked_sub(n).ok_or(Error::Insufficient)?;
    let samples = &samples[start..];
    if samples.iter().any(|s| !s.value.is_some_and(f64::is_finite)) {
        return Err(Error::Missing);
    }
    // A gap before the first sample is outside this window; a gap before any
    // later sample must invalidate it, including a filtered-out record.
    if samples[1..].iter().any(|s| s.gap_before) {
        return Err(Error::Gap);
    }
    let scale = samples
        .iter()
        .map(|s| s.value.unwrap().abs())
        .fold(0., f64::max);
    let first = samples[0].value.unwrap();
    let constant = samples.iter().all(|s| s.value == Some(first));
    let mut weights = (0., 0.);
    let mut values = Vec::with_capacity(n);
    for (i, s) in samples.iter().enumerate() {
        let w = match window {
            Window::Rectangular => 1.,
            // Periodic Hann, appropriate for an FFT of a sampled window.
            Window::Hann => 0.5 - 0.5 * (std::f64::consts::TAU * i as f64 / n as f64).cos(),
        };
        weights.0 += w;
        weights.1 += w * w;
        let x = if scale == 0. {
            0.
        } else {
            s.value.unwrap() / scale
        };
        values.push([x * w, 0.]);
    }
    fft(&mut values);
    let mut bins = Vec::with_capacity(n / 2 + 1);
    for (k, [re, im]) in values.into_iter().take(n / 2 + 1).enumerate() {
        let magnitude = re.hypot(im);
        let one_sided: f64 = if k == 0 || k == n / 2 { 1. } else { 2. };
        let value = match mode {
            // Coherent gain makes a bin-centered sine's peak amplitude
            // independent of the selected window and sample count.
            Mode::Amplitude => (magnitude * one_sided / weights.0) * scale,
            // A one-sided periodogram, units input^2/Hz. Take square roots of
            // the factors before multiplying so huge finite data does not
            // overflow intermediate complex products.
            Mode::PowerDensity => {
                let factor = (magnitude / weights.1.sqrt()) * one_sided.sqrt();
                let root = if factor == 0. || scale == 0. {
                    0.
                } else if rate_hz >= 1. {
                    (scale / rate_hz.sqrt()) * factor
                } else {
                    (scale * factor) / rate_hz.sqrt()
                };
                root * root
            }
        };
        if !value.is_finite() {
            return Err(Error::Overflow);
        }
        bins.push(Bin {
            hz: rate_hz * (k as f64 / n as f64),
            value,
        });
    }
    // A constant signal is not evidence of any nonzero frequency, including
    // the leakage into bin 1 caused by a Hann window.
    let peak = (!constant)
        .then(|| {
            bins[1..]
                .iter()
                .copied()
                .filter(|b| b.value > 0.)
                .max_by(|a, b| a.value.total_cmp(&b.value))
        })
        .flatten();
    Ok(Spectrum {
        bins,
        peak,
        rate_hz,
        samples: n,
    })
}

// In-place iterative radix-2 Cooley–Tukey FFT, forward transform. The input
// is normalized to magnitude <= 1 before this function, so butterflies
// remain finite with the bounded FFT size. No hidden sample interpolation.
fn fft(values: &mut [[f64; 2]]) {
    let n = values.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            values.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let angle = -std::f64::consts::TAU / len as f64;
        let (sin, cos) = angle.sin_cos();
        for chunk in values.chunks_exact_mut(len) {
            let mut w = [1., 0.];
            let (a, b) = chunk.split_at_mut(len / 2);
            for (u, v) in a.iter_mut().zip(b) {
                let t = [v[0] * w[0] - v[1] * w[1], v[0] * w[1] + v[1] * w[0]];
                let x = *u;
                *u = [x[0] + t[0], x[1] + t[1]];
                *v = [x[0] - t[0], x[1] - t[1]];
                w = [w[0] * cos - w[1] * sin, w[0] * sin + w[1] * cos];
            }
        }
        len *= 2;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn sine(n: usize, k: usize, amplitude: f64) -> Vec<Sample> {
        (0..n)
            .map(|i| Sample {
                value: Some(
                    amplitude * (std::f64::consts::TAU * k as f64 * i as f64 / n as f64).sin(),
                ),
                gap_before: i == 0,
            })
            .collect()
    }
    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9 * b.abs().max(1.), "{a} != {b}");
    }
    #[test]
    fn hann_bin_frequency_and_peak_amplitude() {
        let s = compute(&sine(128, 8, 3.), 128, 256., Window::Hann, Mode::Amplitude).unwrap();
        assert_eq!(s.bins.len(), 65);
        let p = s.peak.unwrap();
        near(p.hz, 16.);
        near(p.value, 3.);
        near(s.bins[64].hz, 128.);
    }
    #[test]
    fn dc_and_nyquist_are_not_doubled() {
        let dc = vec![
            Sample {
                value: Some(2.),
                gap_before: false
            };
            128
        ];
        let s = compute(&dc, 128, 128., Window::Rectangular, Mode::Amplitude).unwrap();
        near(s.bins[0].value, 2.);
        assert!(s.peak.is_none());
        let wave = (0..128)
            .map(|i| Sample {
                value: Some(if i % 2 == 0 { 3. } else { -3. }),
                gap_before: false,
            })
            .collect::<Vec<_>>();
        let s = compute(&wave, 128, 128., Window::Rectangular, Mode::Amplitude).unwrap();
        near(s.bins[64].value, 3.);
        near(s.peak.unwrap().hz, 64.);
    }
    #[test]
    fn density_integrates_to_mean_square_for_bin_centered_tone() {
        for window in [Window::Rectangular, Window::Hann] {
            let s = compute(&sine(256, 16, 2.), 256, 512., window, Mode::PowerDensity).unwrap();
            let power = s.bins.iter().map(|b| b.value).sum::<f64>() * (512. / 256.);
            near(power, 2.);
        }
    }
    #[test]
    fn incomplete_windows_fail_closed_and_latest_window_can_recover() {
        let mut x = sine(128, 8, 1.);
        assert_eq!(
            compute(&x[..127], 128, 128., Window::Hann, Mode::Amplitude).unwrap_err(),
            Error::Insufficient
        );
        x[30].value = None;
        assert_eq!(
            compute(&x, 128, 128., Window::Hann, Mode::Amplitude).unwrap_err(),
            Error::Missing
        );
        x[30].value = Some(0.);
        x[30].gap_before = true;
        assert_eq!(
            compute(&x, 128, 128., Window::Hann, Mode::Amplitude).unwrap_err(),
            Error::Gap
        );
        x.extend(sine(128, 8, 1.));
        assert!(compute(&x, 128, 128., Window::Hann, Mode::Amplitude).is_ok());
    }
    #[test]
    fn direct_dft_oracle_matches_non_bin_centered_signal() {
        for n in [16, 32, 128, 512] {
            let rate = 25.;
            let input = (0..n)
                .map(|i| {
                    let t = i as f64 / n as f64;
                    Sample {
                        value: Some(
                            0.4 + 1.7 * (std::f64::consts::TAU * 3.25 * t).sin()
                                - 0.2 * (std::f64::consts::TAU * 1.75 * t).cos(),
                        ),
                        gap_before: i == 0,
                    }
                })
                .collect::<Vec<_>>();
            for window in [Window::Rectangular, Window::Hann] {
                let spectrum = compute(&input, n, rate, window, Mode::Amplitude).unwrap();
                for (k, bin) in spectrum.bins.iter().enumerate() {
                    let mut re = 0.;
                    let mut im = 0.;
                    let mut gain = 0.;
                    for (i, s) in input.iter().enumerate() {
                        let t = i as f64 / n as f64;
                        let w = if window == Window::Hann {
                            0.5 - 0.5 * (std::f64::consts::TAU * t).cos()
                        } else {
                            1.
                        };
                        let angle = -std::f64::consts::TAU * k as f64 * t;
                        re += s.value.unwrap() * w * angle.cos();
                        im += s.value.unwrap() * w * angle.sin();
                        gain += w;
                    }
                    let scale = if k == 0 || k == n / 2 { 1. } else { 2. };
                    near(bin.value, re.hypot(im) * scale / gain);
                    near(bin.hz, rate * k as f64 / n as f64);
                }
            }
        }
    }
    #[test]
    fn silence_has_no_peak_and_maximum_window_is_bounded() {
        let x = vec![
            Sample {
                value: Some(0.),
                gap_before: false
            };
            4096
        ];
        let s = compute(&x, 2048, 25., Window::Hann, Mode::PowerDensity).unwrap();
        assert_eq!(s.bins.len(), 1025);
        assert!(s.peak.is_none());
        assert!(s.bins.iter().all(|b| b.value == 0.));
        assert_eq!(
            compute(&x, 4096, 25., Window::Hann, Mode::Amplitude).unwrap_err(),
            Error::InvalidConfig
        );
    }
    #[test]
    fn invalid_config_nonfinite_and_unrepresentable_density() {
        for rate in [0., -1., f64::NAN, f64::INFINITY] {
            assert_eq!(
                compute(&sine(128, 1, 1.), 128, rate, Window::Hann, Mode::Amplitude).unwrap_err(),
                Error::InvalidConfig
            );
        }
        assert_eq!(
            compute(&[], 127, 128., Window::Hann, Mode::Amplitude).unwrap_err(),
            Error::InvalidConfig
        );
        let mut x = sine(128, 8, 1.);
        x[0].value = Some(f64::NAN);
        assert_eq!(
            compute(&x, 128, 128., Window::Hann, Mode::Amplitude).unwrap_err(),
            Error::Missing
        );
        let x = sine(128, 8, 1e200);
        assert_eq!(
            compute(&x, 128, 128., Window::Hann, Mode::PowerDensity).unwrap_err(),
            Error::Overflow
        );
        let amp = compute(&x, 128, 128., Window::Hann, Mode::Amplitude).unwrap();
        assert!((amp.peak.unwrap().value / 1e200 - 1.).abs() < 1e-10);
    }
}
