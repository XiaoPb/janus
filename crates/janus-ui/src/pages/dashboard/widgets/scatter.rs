//! Synchronized, display-only XY scatter. One source/group and original record
//! sequence define each pair. Never interpolate or match separate observations.
use super::*;
use gpui_kit::{Bounds, Pixels, canvas, component::tooltip::Tooltip, fill, point, size};
use janus_services::dashboard::SampleRow;
use std::{cell::Cell, rc::Rc};

const LABEL_HEIGHT: f32 = 16.;
const MIN_GRAPH: f32 = 64.;
const DOT: f32 = 4.;
const PAD: f32 = 4.;

#[derive(Debug)]
struct ScatterPoint {
    seq: u64,
    time_ms: u64,
    x: String,
    y: String,
    u: f32,
    v: f32,
    current: bool,
}
#[derive(Debug)]
struct Scatter {
    points: Vec<ScatterPoint>,
    x_range: (f64, f64),
    y_range: (f64, f64),
}

fn collect(rows: &[SampleRow<'_>]) -> Option<Scatter> {
    let samples = rows
        .iter()
        .filter_map(|row| {
            let [x, y] = row.values.as_slice() else {
                return None;
            };
            let (x, y) = (fields::numeric(*x)?, fields::numeric(*y)?);
            Some((row, x, y))
        })
        .collect::<Vec<_>>();
    if samples.is_empty() {
        return None;
    }
    let (x_min, x_max, y_min, y_max) = samples.iter().fold(
        (
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ),
        |(xl, xh, yl, yh), (_, x, y)| (xl.min(*x), xh.max(*x), yl.min(*y), yh.max(*y)),
    );
    let tail = rows.last()?.seq;
    let points = samples
        .into_iter()
        .map(|(row, x, y)| ScatterPoint {
            seq: row.seq,
            time_ms: row.time_ms,
            // Numeric formatting in the plot is compact; hover retains exact
            // integer or float representation from the record, never projection.
            x: format::raw(row.values[0].unwrap()),
            y: format::raw(row.values[1].unwrap()),
            u: fields::normalized(x, x_min, x_max).unwrap_or(0.5),
            v: fields::normalized(y, y_min, y_max).unwrap_or(0.5),
            current: row.seq == tail,
        })
        .collect();
    Some(Scatter {
        points,
        x_range: (x_min, x_max),
        y_range: (y_min, y_max),
    })
}

fn graph_height(height: f32) -> f32 {
    (height - 4. * LABEL_HEIGHT - 4. * space::XS).max(MIN_GRAPH)
}

pub(super) fn waiting(t: Tokens, en: bool) -> Div {
    stack()
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(space::XS))
        .child(hint("—", t))
        .child(hint(
            word(en, "需要两个数值字段", "Two numeric fields required"),
            t,
        ))
}

pub(super) fn render(
    rows: &[SampleRow<'_>],
    widget: &Widget,
    t: Tokens,
    en: bool,
    height: f32,
) -> Div {
    let [x_line, y_line] = widget.series.as_slice() else {
        return waiting(t, en);
    };
    let x_name = x_line.field.label();
    let y_name = y_line.field.label();
    let axis = |role, label: String, unit: &str| {
        if unit.is_empty() {
            format!("{role} · {label}")
        } else {
            format!("{role} · {label} [{unit}]")
        }
    };
    let x_axis = axis("X", x_name, &x_line.unit);
    let y_axis = axis("Y", y_name, &y_line.unit);
    let Some(scatter) = collect(rows) else {
        return empty(t, en);
    };
    let num = scatter.points.len();
    let latest = rows
        .last()
        .and_then(|r| r.values.first().copied())
        .flatten();
    let latest_y = rows.last().and_then(|r| r.values.get(1).copied()).flatten();
    let bounds = Rc::new(Cell::new(None::<Bounds<Pixels>>));
    let pre = bounds.clone();
    let hover_bounds = bounds.clone();
    let samples: Rc<[ScatterPoint]> = Rc::from(scatter.points);
    let painter_points = samples.clone();
    let hover_points = samples;
    let x_hover = x_axis.clone();
    let y_hover = y_axis.clone();
    let graph = canvas(
        move |b, _, _| pre.set(Some(b)),
        move |b, _, win, _| {
            let w = (b.size.width - px(2. * PAD)).max(px(0.));
            let h = (b.size.height - px(2. * PAD)).max(px(0.));
            if w <= px(0.) || h <= px(0.) {
                return;
            }
            let left = b.origin.x + px(PAD);
            let top = b.origin.y + px(PAD);
            for k in 0..=4 {
                let c = k as f32 / 4.;
                win.paint_quad(fill(
                    Bounds {
                        origin: point(left + w * c, top),
                        size: size(px(space::HAIRLINE), h),
                    },
                    rgb(t.line),
                ));
                win.paint_quad(fill(
                    Bounds {
                        origin: point(left, top + h * c),
                        size: size(w, px(space::HAIRLINE)),
                    },
                    rgb(t.line),
                ));
            }
            for sample in painter_points.iter() {
                let d = if sample.current { DOT + 2. } else { DOT };
                let center = point(left + w * sample.u, top + h * (1. - sample.v));
                win.paint_quad(
                    fill(
                        Bounds {
                            origin: point(center.x - px(d / 2.), center.y - px(d / 2.)),
                            size: size(px(d), px(d)),
                        },
                        rgb(if sample.current { t.ink } else { t.accent }),
                    )
                    .corner_radii(px(d / 2.)),
                );
            }
        },
    )
    .w_full()
    .h(px(graph_height(height)))
    .flex_none();
    let hover = move |win: &mut Window, cx: &mut gpui_kit::App| {
        let label = hover_bounds
            .get()
            .and_then(|b| {
                let cursor = win.mouse_position();
                if !b.contains(&cursor) {
                    return None;
                }
                let w = f32::from(b.size.width) - 2. * PAD;
                let h = f32::from(b.size.height) - 2. * PAD;
                if w <= 0. || h <= 0. {
                    return None;
                }
                let (u, v) = (
                    f32::from(cursor.x - b.origin.x) - PAD,
                    f32::from(cursor.y - b.origin.y) - PAD,
                );
                let distance = |p: &ScatterPoint| (w * p.u - u).hypot(h * (1. - p.v) - v);
                let closest = hover_points
                    .iter()
                    .rev()
                    .min_by(|a, b| distance(a).total_cmp(&distance(b)))?;
                if distance(closest) > 12. {
                    return None;
                }
                Some(format!(
                    "{} {} · {} ms\n{}: {}\n{}: {}",
                    word(en, "序号", "Seq"),
                    closest.seq,
                    closest.time_ms,
                    x_hover,
                    closest.x,
                    y_hover,
                    closest.y
                ))
            })
            .unwrap_or_else(|| word(en, "XY 散点", "XY scatter").to_owned());
        Tooltip::new(label).build(win, cx)
    };
    let range_text = |range: (f64, f64)| {
        format!(
            "{} … {}",
            format::compact(range.0),
            format::compact(range.1)
        )
    };
    let labels = |name: String, range: (f64, f64), role| {
        row()
            .h(px(LABEL_HEIGHT))
            .flex_none()
            .justify_between()
            .gap(px(space::SM))
            .child(hint(name, t).id(role).flex_1().min_w_0().truncate())
            .child(hint(range_text(range), t).truncate())
    };
    stack()
        .w_full()
        .gap(px(space::XS))
        .child(labels(y_axis, scatter.y_range, "scatter-y"))
        .child(
            div()
                .id(("scatter-plot", u64::from(widget.id)))
                .w_full()
                .child(graph)
                .tooltip(hover),
        )
        .child(labels(x_axis, scatter.x_range, "scatter-x"))
        .child(
            row()
                .h(px(LABEL_HEIGHT))
                .flex_none()
                .gap(px(space::SM))
                .child(hint("X", t))
                .child(div().flex_1().min_w_0().child(format::value(
                    latest,
                    "scatter-current-x",
                    t,
                    en,
                    crate::theme::typography::FONT_SIZE_SM,
                )))
                .child(hint("Y", t))
                .child(div().flex_1().min_w_0().child(format::value(
                    latest_y,
                    "scatter-current-y",
                    t,
                    en,
                    crate::theme::typography::FONT_SIZE_SM,
                ))),
        )
        .child(
            row()
                .h(px(LABEL_HEIGHT))
                .flex_none()
                .justify_between()
                .child(hint(
                    format!("{} {num}/{}", word(en, "有效", "Valid"), rows.len()),
                    t,
                ))
                .when(latest.is_none() || latest_y.is_none(), |d| {
                    d.child(hint(word(en, "当前缺测", "Current missing"), t))
                }),
        )
}

#[test]
fn scatter_pairs_only_complete_records_and_preserves_constant_extremes() {
    let row = |seq, x, y| SampleRow {
        seq,
        time_ms: 10,
        gap_before: false,
        values: vec![x, y],
    };
    let rows = [
        row(
            1,
            Some(Value::Number(-f64::MAX)),
            Some(Value::Unsigned(u64::MAX)),
        ),
        row(2, Some(Value::Number(0.)), None),
        row(
            3,
            Some(Value::Number(f64::MAX)),
            Some(Value::Unsigned(u64::MAX)),
        ),
        row(4, None, Some(Value::Number(9.))),
    ];
    let data = collect(&rows).unwrap();
    assert_eq!(data.points.len(), 2);
    assert_eq!((data.points[0].u, data.points[1].u), (0., 1.));
    assert_eq!(data.points[0].v, 0.5);
    assert_eq!(data.points[0].y, u64::MAX.to_string());
    assert!(data.points.iter().all(|p| !p.current));
    assert!(collect(&rows[3..]).is_none());
    assert!(collect(&rows[..3]).unwrap().points[1].current);
}

#[test]
fn scatter_reserves_labels() {
    assert!(graph_height(168.) + 4. * LABEL_HEIGHT + 4. * space::XS <= 168.);
}
