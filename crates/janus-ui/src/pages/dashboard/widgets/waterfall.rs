//! Time-frequency view of the *completed* spectrum worker snapshots. A cell
//! represents a measured FFT bin, not an interpolated time-series value.
use super::{
    spectrum::math::{Error, Mode, Spectrum},
    *,
};
use gpui_kit::{Bounds, Pixels, canvas, component::tooltip::Tooltip, fill, point, size};
use std::{cell::Cell, collections::VecDeque, rc::Rc};

const MAX_COLUMNS: usize = 64;
const MAX_BINS: usize = 65; // the shared dashboard FFT is bounded at N=128
const SNAPSHOT_MS: u64 = super::spectrum::CADENCE.as_millis() as u64;
const HORIZON_MS: u64 = SNAPSHOT_MS * MAX_COLUMNS as u64;
const LABEL_HEIGHT: f32 = 20.;
const AXIS_WIDTH: f32 = 52.;

#[derive(Clone, Debug)]
struct Column {
    seq: u64,
    time_ms: u64,
    bins: Result<Vec<f64>, Error>,
}

// Sharing an immutable snapshot between prepaint/paint/tooltip avoids cloning
// all bins on every frame. Copy-on-write happens only when a worker finishes.
#[derive(Clone, Default)]
pub(super) struct History {
    columns: Rc<VecDeque<Column>>,
    shape: Option<(usize, f64)>,
    max: f64,
}

impl History {
    pub(super) fn has_valid_snapshot(&self) -> bool {
        self.columns.iter().any(|c| c.bins.is_ok())
    }

    #[cfg(test)]
    pub(super) fn test_cursor(&self) -> Option<(usize, u64)> {
        self.columns.back().map(|c| (self.columns.len(), c.seq))
    }

    pub(super) fn push(
        &mut self,
        seq: Option<u64>,
        time_ms: Option<u64>,
        result: &Result<Spectrum, Error>,
    ) {
        let (Some(seq), Some(time_ms)) = (seq, time_ms) else {
            return;
        };
        // Paused/repainted and stale completed snapshots must not append cells.
        if self.columns.back().is_some_and(|last| seq <= last.seq) {
            return;
        }
        let bins = match result {
            Ok(s)
                if !s.bins.is_empty()
                    && s.bins.len() <= MAX_BINS
                    && s.bins.len() == s.samples / 2 + 1
                    && s.rate_hz.is_finite()
                    && s.rate_hz > 0.
                    && s.bins.iter().all(|b| b.value.is_finite() && b.value >= 0.) =>
            {
                let shape = (s.samples, s.rate_hz);
                if self.shape.is_some_and(|old| old != shape) {
                    self.columns = Default::default();
                }
                self.shape = Some(shape);
                Ok(s.bins.iter().map(|b| b.value).collect())
            }
            Ok(_) => Err(Error::InvalidConfig),
            Err(e) => Err(*e),
        };
        let columns = Rc::make_mut(&mut self.columns);
        if columns.back().is_some_and(|last| last.time_ms > time_ms) {
            columns.clear(); // host clock domain changed; never draw reversed time
        }
        while columns.len() >= MAX_COLUMNS
            || columns
                .front()
                .is_some_and(|first| time_ms.saturating_sub(first.time_ms) >= HORIZON_MS)
        {
            columns.pop_front();
        }
        columns.push_back(Column { seq, time_ms, bins });
        self.max = columns
            .iter()
            .filter_map(|c| c.bins.as_ref().ok())
            .flatten()
            .copied()
            .fold(0., f64::max);
    }

    fn maximum(&self) -> f64 {
        self.max
    }

    /// Normalized interval of a snapshot glyph, ending at its actual host
    /// receive time. Never stretch across unobserved time or a pause. A glyph
    /// is at most one worker cadence wide (not the duration of the FFT window).
    fn interval(&self, index: usize) -> Option<(f32, f32)> {
        let end = self.columns.back()?.time_ms;
        let c = self.columns.get(index)?;
        let age = end.saturating_sub(c.time_ms).min(HORIZON_MS);
        let available = if index == 0 {
            SNAPSHOT_MS
        } else {
            c.time_ms
                .saturating_sub(self.columns[index - 1].time_ms)
                .min(SNAPSHOT_MS)
        };
        let right = 1. - age as f32 / HORIZON_MS as f32;
        let left = (right - available as f32 / HORIZON_MS as f32).max(0.);
        (right > left).then_some((left, right))
    }
}

fn color(value: f64, max: f64, t: Tokens) -> u32 {
    let amount = if max > 0. {
        (value / max).clamp(0., 1.)
    } else {
        0.
    };
    ui::mix_rgb(t.accent_soft, t.accent, (amount * 100.).round() as u32)
}

// Group only adjacent bins of this completed snapshot, after palette
// quantization. The original bin values stay available for exact hover.
fn column_quads(
    bounds: Bounds<Pixels>,
    values: &[f64],
    max: f64,
    t: Tokens,
    mut paint: impl FnMut(Bounds<Pixels>, u32),
) {
    let n = values.len();
    let dy = bounds.size.height / n as f32;
    let y = |k: usize| bounds.origin.y + dy * (n - 1 - k) as f32;
    let mut bins = values
        .iter()
        .map(|&v| color(v, max, t))
        .enumerate()
        .peekable();
    while let Some((lo, shade)) = bins.next() {
        let mut hi = lo;
        while let Some((k, _)) = bins.next_if(|&(_, c)| c == shade) {
            hi = k;
        }
        // Use the old outer cell edges before GPUI snaps to device pixels.
        let top = y(hi);
        let height = if lo == hi { dy } else { y(lo) + dy - top };
        paint(
            Bounds {
                origin: point(bounds.origin.x, top),
                size: size(bounds.size.width, height),
            },
            shade,
        );
    }
}

fn reason(error: Error, en: bool) -> &'static str {
    match error {
        Error::InvalidConfig => word(en, "参数无效", "Invalid configuration"),
        Error::Insufficient => word(en, "窗口样本不足", "Insufficient samples"),
        Error::Missing => word(en, "窗口数据缺失", "Missing samples"),
        Error::Gap => word(en, "窗口有中断", "Gap in window"),
        Error::Overflow => word(en, "频谱溢出", "Spectrum overflow"),
    }
}

pub(super) fn render(
    history: &History,
    mode: Mode,
    unit: &str,
    t: Tokens,
    en: bool,
    height: f32,
) -> Div {
    let Some((samples, rate)) = history.shape else {
        let message = history
            .columns
            .back()
            .and_then(|c| c.bins.as_ref().err())
            .map_or(
                word(en, "等待有效频谱窗口", "Waiting for a valid FFT window"),
                |e| reason(*e, en),
            );
        return stack()
            .size_full()
            .items_center()
            .justify_center()
            .child(hint(message, t));
    };
    let n = samples / 2 + 1;
    let snapshot = history.clone();
    let hover = history.clone();
    let max = history.maximum();
    let unit = match mode {
        Mode::Amplitude => unit.to_owned(),
        Mode::PowerDensity if unit.is_empty() => word(en, "数值²/Hz", "value²/Hz").to_owned(),
        Mode::PowerDensity => format!("{unit}²/Hz"),
    };
    let hover_unit = unit.clone();
    let plot_height = (height - 4. * LABEL_HEIGHT - 4. * space::XS).max(0.);
    let bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
    let pre = bounds.clone();
    let chart = canvas(
        move |b, _, _| pre.set(Some(b)),
        move |b, _, win, _| {
            if b.size.width <= px(0.) || b.size.height <= px(0.) {
                return;
            }
            // Background marks time with no computed snapshot; it is distinct
            // from both zero spectral power and a rejected (patterned) window.
            win.paint_quad(fill(b, rgb(t.surface_hover)));
            for (i, c) in snapshot.columns.iter().enumerate() {
                let Some((l, r)) = snapshot.interval(i) else {
                    continue;
                };
                let x = b.origin.x + b.size.width * l;
                let width = b.size.width * (r - l);
                if let Ok(values) = &c.bins {
                    let column = Bounds {
                        origin: point(x, b.origin.y),
                        size: size(width, b.size.height),
                    };
                    column_quads(column, values, max, t, |rect, shade| {
                        win.paint_quad(fill(rect, rgb(shade)));
                    });
                } else {
                    win.paint_quad(fill(
                        Bounds {
                            origin: point(x, b.origin.y),
                            size: size(width, b.size.height),
                        },
                        rgb(t.line),
                    ));
                    for stripe in 0..8 {
                        win.paint_quad(fill(
                            Bounds {
                                origin: point(x, b.origin.y + b.size.height * (stripe as f32 / 8.)),
                                size: size(width, px(space::HAIRLINE).min(b.size.height / 8.)),
                            },
                            rgb(t.ink_muted),
                        ));
                    }
                }
            }
        },
    )
    .w_full()
    .h(px(plot_height))
    .flex_none();
    let tooltip = move |win: &mut Window, cx: &mut gpui_kit::App| {
        let text = bounds
            .get()
            .and_then(|b| {
                let p = win.mouse_position();
                if !b.contains(&p) || b.size.width <= px(0.) || b.size.height <= px(0.) {
                    return None;
                }
                let x = f32::from(p.x - b.origin.x) / f32::from(b.size.width);
                let y = f32::from(p.y - b.origin.y) / f32::from(b.size.height);
                let k = n - 1 - ((y * n as f32).floor() as usize).min(n - 1);
                let c = hover
                    .columns
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(i, _)| hover.interval(*i).is_some_and(|(l, r)| x >= l && x <= r))?
                    .1;
                let stamp = format!("#{} · {} ms", c.seq, c.time_ms);
                Some(match &c.bins {
                    Ok(v) => format!(
                        "{stamp} · {} Hz · {} {}",
                        rate * (k as f64 / samples as f64),
                        v[k],
                        hover_unit
                    ),
                    Err(e) => format!("{stamp} · {}", reason(*e, en)),
                })
            })
            .unwrap_or_else(|| {
                word(
                    en,
                    "此时段无频谱快照",
                    "No spectrum snapshot in this interval",
                )
                .to_owned()
            });
        Tooltip::new(text).build(win, cx)
    };
    let mode_label = match mode {
        Mode::Amplitude => word(en, "幅值", "Amplitude"),
        Mode::PowerDensity => word(en, "功率谱密度", "PSD"),
    };
    let mut gradient = row().min_w_0().flex_1().gap_0();
    for i in 0..16 {
        gradient = gradient.child(
            div()
                .flex_1()
                .h(px(space::SM))
                .bg(rgb(color(i as f64, 15., t))),
        );
    }
    stack()
        .w_full()
        .gap(px(space::XS))
        .line_height(px(LABEL_HEIGHT))
        .child(
            hint(
                format!(
                    "{} · N={} · Fs={} Hz",
                    mode_label,
                    samples,
                    format::compact(rate)
                ),
                t,
            )
            .h(px(LABEL_HEIGHT))
            .flex_none()
            .truncate(),
        )
        .child(
            row()
                .items_start()
                .gap(px(space::XS))
                .child(
                    stack()
                        .w(px(AXIS_WIDTH))
                        .h(px(plot_height))
                        .flex_none()
                        .justify_between()
                        .child(hint(format!("{} Hz", format::compact(rate / 2.)), t).truncate())
                        .child(hint(format!("{}", format::compact(rate / 4.)), t).truncate())
                        .child(hint("0 Hz", t)),
                )
                .child(
                    div()
                        .id("dashboard-waterfall-plot")
                        .flex_1()
                        .min_w_0()
                        .tooltip(tooltip)
                        .child(chart),
                ),
        )
        .child(
            row()
                .items_center()
                .gap(px(space::XS))
                .h(px(LABEL_HEIGHT))
                .flex_none()
                .child(div().w(px(AXIS_WIDTH)).flex_none())
                .child(
                    row()
                        .flex_1()
                        .min_w_0()
                        .justify_between()
                        .child(hint(format!("−{} s", HORIZON_MS / 1000), t))
                        .child(hint(word(en, "最新快照", "Latest snapshot"), t)),
                ),
        )
        .child(
            row()
                .items_center()
                .gap(px(space::XS))
                .h(px(LABEL_HEIGHT))
                .flex_none()
                .child(hint("0", t))
                .child(gradient)
                .child(hint(format!("{} {}", format::compact(max), unit), t).truncate()),
        )
        .child(
            row()
                .items_center()
                .gap(px(space::XS))
                .h(px(LABEL_HEIGHT))
                .flex_none()
                .child(div().size(px(space::SM)).bg(rgb(t.line)))
                .child(hint(word(en, "无效 / 中断", "Invalid / gap"), t))
                .child(div().size(px(space::SM)).bg(rgb(t.surface_hover)))
                .child(hint(word(en, "未采样", "No snapshot"), t)),
        )
}

#[cfg(test)]
mod tests {
    use super::super::spectrum::math::{self, Sample, Window};
    use super::*;

    fn tone(bin: usize) -> Result<Spectrum, Error> {
        let samples = (0..128)
            .map(|k| Sample {
                value: Some(7.5 * (std::f64::consts::TAU * bin as f64 * k as f64 / 128.).sin()),
                gap_before: false,
            })
            .collect::<Vec<_>>();
        math::compute(&samples, 128, 25., Window::Rectangular, Mode::Amplitude)
    }

    #[test]
    fn column_quads_match_every_bin_and_merge_only_adjacent_equal_colors() {
        let column = Bounds {
            origin: point(px(3.25), px(7.5)),
            size: size(px(2.75), px(31.25)),
        };
        let check = |values: &[f64], max: f64, t: Tokens| {
            let dy = column.size.height / values.len() as f32;
            let mut quads = Vec::new();
            column_quads(column, values, max, t, |rect, shade| {
                assert_eq!(rect.origin.x, column.origin.x);
                assert_eq!(rect.size.width, column.size.width);
                quads.push((rect, shade));
            });
            let expected = values.iter().map(|&v| color(v, max, t)).collect::<Vec<_>>();
            assert_eq!(
                quads.len(),
                1 + expected.windows(2).filter(|w| w[0] != w[1]).count()
            );
            for (k, shade) in expected.into_iter().enumerate() {
                let y = column.origin.y + dy * (values.len() - 1 - k) as f32 + dy / 2.;
                let mut hits = quads.iter().filter(|(r, _)| r.top() <= y && y < r.bottom());
                assert_eq!(hits.next().map(|q| q.1), Some(shade), "bin {k}");
                assert!(hits.next().is_none());
            }
            quads.len()
        };
        let fft = tone(8).unwrap();
        let values = fft.bins.iter().map(|b| b.value).collect::<Vec<_>>();
        assert_eq!(values.len(), 65);
        for t in [Tokens::LIGHT, Tokens::DARK] {
            assert_eq!(check(&values, values[8], t), 3);
            assert_eq!(check(&[0.; MAX_BINS], 0., t), 1);
            let edge = [1., 0., 0.0049, 0.005, 0.0051, 1., 0., 1.];
            check(&edge, 1., t);
            check(&edge, 2., t);
        }
    }

    #[test]
    fn retains_actual_fft_bins_and_frequency_hops() {
        let mut h = History::default();
        h.push(Some(128), Some(1000), &tone(8));
        h.push(Some(144), Some(1250), &tone(16));
        assert_eq!(h.shape, Some((128, 25.)));
        for (idx, bin) in [8, 16].into_iter().enumerate() {
            let v = h.columns[idx].bins.as_ref().unwrap();
            assert!((v[bin] - 7.5).abs() < 1e-10);
            assert_eq!(
                v.iter()
                    .enumerate()
                    .max_by(|a, b| a.1.total_cmp(b.1))
                    .unwrap()
                    .0,
                bin
            );
        }
    }

    #[test]
    fn bounded_deduplicated_snapshots_with_pause_and_explicit_gap() {
        let mut h = History::default();
        let fft = tone(8);
        h.push(None, None, &Err(Error::Insufficient));
        for i in 0..100 {
            h.push(Some(i), Some(i * SNAPSHOT_MS), &fft);
        }
        assert_eq!(h.columns.len(), MAX_COLUMNS);
        assert_eq!(h.columns.front().unwrap().seq, 36);
        h.push(Some(99), Some(99 * SNAPSHOT_MS), &fft); // repaint/pause
        h.push(Some(90), Some(90 * SNAPSHOT_MS), &fft); // stale
        assert_eq!(h.columns.back().unwrap().seq, 99);
        h.push(Some(100), Some(99 * SNAPSHOT_MS + 2000), &Err(Error::Gap));
        assert_eq!(h.columns.back().unwrap().bins, Err(Error::Gap));
        let previous = h.interval(h.columns.len() - 2).unwrap();
        let latest = h.interval(h.columns.len() - 1).unwrap();
        assert!(previous.1 < latest.0); // absent host-time interval is never filled
        assert_eq!(latest.1, 1.);
        h.push(Some(101), Some(200_000), &fft);
        assert_eq!(h.columns.len(), 1);
    }

    #[test]
    fn zero_spectrum_is_not_missing_and_configuration_fences_history() {
        let mut h = History::default();
        let zeros = vec![
            Sample {
                value: Some(0.),
                gap_before: false
            };
            128
        ];
        let fft = math::compute(&zeros, 128, 25., Window::Hann, Mode::Amplitude);
        h.push(Some(1), Some(250), &fft);
        assert_eq!(h.maximum(), 0.);
        assert!(h.columns[0].bins.as_ref().unwrap().iter().all(|v| *v == 0.));
        h.push(Some(2), Some(500), &Err(Error::Missing));
        assert!(h.columns[1].bins.is_err());
        let changed = math::compute(&zeros, 64, 50., Window::Hann, Mode::Amplitude);
        h.push(Some(3), Some(750), &changed);
        assert_eq!(h.columns.len(), 1);
        assert_eq!(h.shape, Some((64, 50.)));
    }
}
