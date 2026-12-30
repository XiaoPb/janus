//! Frequency distribution of actual numeric observations in a bounded window.
use super::*;
use gpui_kit::{Bounds, canvas, fill, point, size};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    pub bins: u16,
    pub history: u16,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            bins: 16,
            history: 128,
        }
    }
}
impl Settings {
    pub fn valid(&self) -> bool {
        (4..=64).contains(&self.bins) && (16..=256).contains(&self.history)
    }
    pub fn history_limit(&self) -> usize {
        usize::from(self.history.clamp(16, 256))
    }
}

#[derive(Debug, PartialEq)]
struct Distribution {
    counts: Vec<usize>,
    range: Option<(f64, f64)>,
    records: usize,
    valid: usize,
}

fn collect(points: &VecDeque<Point<'_>>, settings: Settings) -> Distribution {
    // Apply defensive bounds even if invoked before template validation.
    let count = usize::from(settings.bins.clamp(4, 64));
    let records = points.len().min(settings.history_limit());
    let values = points
        .iter()
        .skip(points.len() - records)
        .filter_map(|p| fields::numeric(p.value))
        .collect::<Vec<_>>();
    let range = values.iter().copied().fold(None, |range, n| {
        Some(match range {
            None => (n, n),
            Some((lo, hi)) => (f64::min(lo, n), f64::max(hi, n)),
        })
    });
    let mut counts = vec![0; count];
    if let Some((min, max)) = range {
        for &n in &values {
            // Do not synthesize a nonzero domain around a constant, and do
            // not round through f32 before assigning observations to bins.
            let i = if max == min {
                count / 2
            } else {
                let width = max - min;
                let u = if width.is_finite() {
                    (n - min) / width
                } else {
                    (n * 0.5 - min * 0.5) / (max * 0.5 - min * 0.5)
                };
                ((u.clamp(0., 1.) * count as f64) as usize).min(count - 1)
            };
            counts[i] += 1;
        }
    }
    Distribution {
        counts,
        range,
        records,
        valid: values.len(),
    }
}

pub(super) fn render(
    points: &VecDeque<Point<'_>>,
    unit: &str,
    settings: Settings,
    t: Tokens,
    en: bool,
    _width: f32,
    height: f32,
) -> Div {
    let distribution = collect(points, settings);
    let Some((min, max)) = distribution.range else {
        return empty(t, en);
    };
    let peak = distribution
        .counts
        .iter()
        .copied()
        .max()
        .unwrap_or(1)
        .max(1);
    let missing = distribution.records - distribution.valid;
    let label_height = 16.;
    let graph_height = (height - 2. * label_height - 2. * space::XS).max(50.);
    let graph = canvas(
        |_, _, _| (),
        move |b, _, win, _| {
            let pad = px(space::XXS);
            let w = (b.size.width - pad * 2.).max(px(1.));
            let h = (b.size.height - pad * 2.).max(px(1.));
            let x = b.origin.x + pad;
            let top = b.origin.y + pad;
            // Horizontal frequency grid at 0, 50%, 100% of observed maximum.
            for fraction in [0., 0.5, 1.] {
                win.paint_quad(fill(
                    Bounds {
                        origin: point(x, top + h * fraction),
                        size: size(w, px(1.)),
                    },
                    rgb(t.line),
                ));
            }
            let step = w / distribution.counts.len() as f32;
            let inset = px(1.).min(step * 0.15);
            for (i, &n) in distribution.counts.iter().enumerate() {
                if n == 0 {
                    continue;
                }
                let bar_h = (h * (n as f32 / peak as f32)).max(px(1.));
                win.paint_quad(fill(
                    Bounds {
                        origin: point(x + step * i as f32 + inset, top + h - bar_h),
                        size: size((step - inset * 2.).max(px(0.5)), bar_h),
                    },
                    rgb(t.accent),
                ));
            }
        },
    )
    .w_full()
    .h(px(graph_height))
    .flex_none();
    stack()
        .w_full()
        .flex_none()
        .gap(px(space::XS))
        .child(
            row()
                .w_full()
                .flex_none()
                .h(px(label_height))
                .justify_between()
                .child(hint(format!("{} {peak}", word(en, "频数", "Frequency")), t).truncate())
                .child(hint(
                    format!("{}/{}", distribution.valid, distribution.records),
                    t,
                ))
                .when(missing > 0, |d| {
                    d.child(
                        hint(format!("{} {missing}", word(en, "缺失", "Missing")), t).truncate(),
                    )
                }),
        )
        .child(graph)
        .child(
            row()
                .w_full()
                .flex_none()
                .h(px(label_height))
                .gap(px(space::XS))
                .child(div().flex_1().min_w_0().child(format::finite(
                    Some(min),
                    "hist-min",
                    t,
                    en,
                    crate::theme::typography::FONT_SIZE_SM,
                )))
                .when(!unit.is_empty(), |d| {
                    d.child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_center()
                            .child(hint(unit.to_owned(), t).truncate()),
                    )
                })
                .child(div().flex_1().min_w_0().text_right().child(format::finite(
                    Some(max),
                    "hist-max",
                    t,
                    en,
                    crate::theme::typography::FONT_SIZE_SM,
                ))),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn points(values: &[Option<f64>]) -> VecDeque<Point<'static>> {
        values
            .iter()
            .enumerate()
            .map(|(i, v)| Point {
                seq: i as u64,
                time_ms: i as u64,
                gap_before: i == 3,
                value: v.map(Value::Number),
            })
            .collect()
    }

    #[test]
    fn edges_constant_extremes_and_missing() {
        let settings = Settings {
            bins: 4,
            history: 16,
        };
        assert!(settings.valid());
        let d = collect(
            &points(&[
                Some(0.),
                Some(1.),
                Some(2.),
                Some(3.),
                Some(4.),
                None,
                Some(f64::NAN),
            ]),
            settings,
        );
        assert_eq!(d.counts, vec![1, 1, 1, 2]);
        assert_eq!((d.records, d.valid), (7, 5));
        let d = collect(&points(&[Some(2.), Some(2.)]), settings);
        assert_eq!(d.range, Some((2., 2.)));
        assert_eq!(d.counts, vec![0, 0, 2, 0]);
        let d = collect(
            &points(&[Some(-f64::MAX), Some(0.), Some(f64::MAX)]),
            settings,
        );
        assert_eq!(d.counts, vec![1, 0, 1, 1]);
        let d = collect(&points(&[None, Some(f64::INFINITY)]), settings);
        assert_eq!(d.range, None);
        assert_eq!(d.valid, 0);
    }

    #[test]
    fn tail_window_and_defensive_limits() {
        let mut values = vec![Some(42.); 300];
        values[0] = Some(100.);
        let settings = Settings {
            bins: 0,
            history: u16::MAX,
        };
        assert!(!settings.valid());
        let d = collect(&points(&values), settings);
        assert_eq!(d.records, 256);
        assert_eq!(d.counts.len(), 4);
        assert_eq!(d.range, Some((42., 42.)));
        assert_eq!(d.counts.iter().sum::<usize>(), 256);
    }
}
