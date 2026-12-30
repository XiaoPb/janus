//! Current value with a bounded read-only sample-index trend. Original record
//! gaps, missing and nonfinite values interrupt the curve; no interpolation.
use super::*;
use gpui_kit::{Bounds, PathBuilder, canvas, fill, point, size};

const HISTORY: usize = 128;

#[derive(Debug, PartialEq)]
struct Trend {
    segments: Vec<Vec<(f32, f32)>>,
    range: (f64, f64),
}

fn collect(points: &VecDeque<Point<'_>>) -> Option<Trend> {
    let records = points.len().min(HISTORY);
    let points = points.iter().skip(points.len() - records);
    let (min, max) = points
        .clone()
        .filter_map(|p| fields::numeric(p.value))
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), n| {
            (lo.min(n), hi.max(n))
        });
    if !min.is_finite() || !max.is_finite() {
        return None;
    }
    let denominator = records.saturating_sub(1).max(1) as f32;
    let mut segments: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut active = Vec::new();
    for (i, p) in points.enumerate() {
        if p.gap_before && !active.is_empty() {
            segments.push(std::mem::take(&mut active));
        }
        let Some(n) = fields::numeric(p.value) else {
            if !active.is_empty() {
                segments.push(std::mem::take(&mut active));
            }
            continue;
        };
        // Align the latest record to the right end, even for a one-point feed.
        let x = if records == 1 {
            1.
        } else {
            i as f32 / denominator
        };
        let y = fields::normalized(n, min, max).unwrap_or(0.5);
        active.push((x, y));
    }
    if !active.is_empty() {
        segments.push(active);
    }
    Some(Trend {
        segments,
        range: (min, max),
    })
}

pub(super) fn render(
    points: &VecDeque<Point<'_>>,
    unit: &str,
    t: Tokens,
    en: bool,
    width: f32,
    height: f32,
) -> Div {
    let latest = points.back().and_then(|p| p.value);
    let label_height = 16.;
    let value_height = 40.;
    let graph_height = (height - value_height - 2. * label_height - 3. * space::XS).max(34.);
    // Choose type scale from card width (not changing digit count). Unit
    // and current value are distinct fixed line boxes to avoid jitter.
    let value_size = (width * 0.15).clamp(18., 32.);
    let status = if fields::numeric(latest).is_none() {
        word(en, "当前缺测", "Current missing")
    } else {
        ""
    };
    let mut body = stack()
        .w_full()
        .flex_none()
        .gap(px(space::XS))
        .child(
            div()
                .w_full()
                .flex_none()
                .h(px(value_height))
                .line_height(px(value_height))
                .text_center()
                .child(format::value(latest, "spark-current", t, en, value_size)),
        )
        .child(
            row()
                .w_full()
                .flex_none()
                .h(px(label_height))
                .justify_center()
                .gap(px(space::XS))
                .when(!unit.is_empty(), |d| {
                    d.child(hint(unit.to_owned(), t).truncate())
                })
                .when(!status.is_empty(), |d| d.child(hint(status, t).truncate())),
        );
    let Some(trend) = collect(points) else {
        return body.child(empty(t, en).h(px(graph_height)).flex_none());
    };
    // Range labels remain in their own constant geometry; no moving axis or
    // legend allocates width based on changing values.
    let range = trend.range;
    let graph = canvas(
        |_, _, _| (),
        move |b, _, win, _| {
            let pad = px(space::XXS);
            let w = (b.size.width - pad * 2.).max(px(1.));
            let h = (b.size.height - pad * 2.).max(px(1.));
            let x = b.origin.x + pad;
            let y = b.origin.y + pad;
            let map = |(fra_x, fra_y): (f32, f32)| point(x + w * fra_x, y + h * (1. - fra_y));
            for fraction in [0., 0.5, 1.] {
                win.paint_quad(fill(
                    Bounds {
                        origin: point(x, y + h * fraction),
                        size: size(w, px(1.)),
                    },
                    rgb(t.line),
                ));
            }
            for segment in &trend.segments {
                if segment.len() == 1 {
                    let pos = map(segment[0]);
                    win.paint_quad(
                        fill(
                            Bounds {
                                origin: point(pos.x - px(1.5), pos.y - px(1.5)),
                                size: size(px(3.), px(3.)),
                            },
                            rgb(t.accent),
                        )
                        .corner_radii(px(1.5)),
                    );
                    continue;
                }
                let mut path = PathBuilder::stroke(px(1.5));
                path.move_to(map(segment[0]));
                for p in &segment[1..] {
                    path.line_to(map(*p));
                }
                if let Ok(path) = path.build() {
                    win.paint_path(path, rgb(t.accent));
                }
            }
        },
    )
    .w_full()
    .h(px(graph_height))
    .flex_none();
    body = body.child(graph);
    body.child(
        row()
            .w_full()
            .flex_none()
            .h(px(label_height))
            .gap(px(space::XS))
            .child(div().flex_1().min_w_0().child(format::finite(
                Some(range.0),
                "spark-min",
                t,
                en,
                crate::theme::typography::FONT_SIZE_SM,
            )))
            .child(div().flex_1().min_w_0().text_right().child(format::finite(
                Some(range.1),
                "spark-max",
                t,
                en,
                crate::theme::typography::FONT_SIZE_SM,
            ))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn point(seq: u64, value: Option<f64>, gap: bool) -> Point<'static> {
        Point {
            seq,
            time_ms: seq,
            gap_before: gap,
            value: value.map(Value::Number),
        }
    }
    #[test]
    fn gaps_never_bridge_and_missing_latest_is_not_substituted() {
        let p = VecDeque::from([
            point(1, Some(0.), false),
            point(2, Some(1.), false),
            point(3, None, false),
            point(4, Some(2.), false),
            point(5, Some(3.), true),
            point(6, Some(f64::NAN), false),
            point(7, None, false),
        ]);
        let data = collect(&p).unwrap();
        assert_eq!(
            data.segments.iter().map(Vec::len).collect::<Vec<_>>(),
            vec![2, 1, 1]
        );
        assert_eq!(data.segments[1][0].0, 0.5);
        assert_eq!(p.back().unwrap().value, None);
        assert_eq!(data.range, (0., 3.));
    }
    #[test]
    fn constant_single_sample_and_extreme_domain() {
        let data = collect(&VecDeque::from([point(1, Some(4.), false)])).unwrap();
        assert_eq!(data.segments, vec![vec![(1., 0.5)]]);
        let data = collect(&VecDeque::from([
            point(1, Some(-f64::MAX), false),
            point(2, Some(f64::MAX), false),
        ]))
        .unwrap();
        assert_eq!(data.segments, vec![vec![(0., 0.), (1., 1.)]]);
        assert!(collect(&VecDeque::from([point(1, None, false)])).is_none());
    }
    #[test]
    fn bounded_tail() {
        let points = (0..200).map(|n| point(n, Some(n as f64), false)).collect();
        let data = collect(&points).unwrap();
        assert_eq!(data.range, (72., 199.));
        assert_eq!(data.segments[0].len(), HISTORY);
    }
}
