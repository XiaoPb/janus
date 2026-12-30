//! Read-only XYZ trajectory from explicit position fields in exact records.
//! This fixed isometric view shares one physical scale across all three axes;
//! it neither integrates motion sensors nor guesses or converts units.
use super::*;
use gpui_kit::{Bounds, PathBuilder, canvas, component::tooltip::Tooltip, fill, point, size};
use janus_services::dashboard::SampleRow;

const HISTORY_LIMIT: usize = 128;
const LINE_H: f32 = 20.;
const MIN_GRAPH: f32 = 88.;
const READOUT_H: f32 = 44.;

pub(super) fn units_match(units: &[&str]) -> bool {
    units.len() == 3 && units.iter().all(|u| u.trim() == units[0].trim())
}

fn same_source([x, y, z]: [&Line; 3]) -> bool {
    x.slot == y.slot
        && x.slot == z.slot
        && x.group == y.group
        && x.group == z.group
        && x.field != y.field
        && x.field != z.field
        && y.field != z.field
}
fn coordinates(row: &SampleRow<'_>) -> Option<[f64; 3]> {
    let [x, y, z] = row.values.as_slice() else {
        return None;
    };
    Some([
        fields::numeric(*x)?,
        fields::numeric(*y)?,
        fields::numeric(*z)?,
    ])
}

#[derive(Clone, Copy, Debug)]
struct Domain {
    center: [f64; 3],
    half_extent: f64,
}

impl Domain {
    fn from_points(points: impl Iterator<Item = [f64; 3]>) -> Option<Self> {
        let mut lows = [f64::INFINITY; 3];
        let mut highs = [f64::NEG_INFINITY; 3];
        for p in points {
            for i in 0..3 {
                lows[i] = lows[i].min(p[i]);
                highs[i] = highs[i].max(p[i]);
            }
        }
        if !lows.iter().chain(&highs).all(|v| v.is_finite()) {
            return None;
        }
        // Use a midpoint formula that avoids summing same-sign large numbers
        // or subtracting opposite-sign extremes. Close subnormals retain their
        // representable differences, including a constant exact coordinate.
        let center = std::array::from_fn(|i| {
            let span = highs[i] - lows[i];
            if span.is_finite() {
                lows[i] + span * 0.5
            } else {
                lows[i] * 0.5 + highs[i] * 0.5
            }
        });
        let half_extent = (0..3)
            .map(|i| {
                (highs[i] - center[i])
                    .abs()
                    .max((lows[i] - center[i]).abs())
            })
            .fold(0., f64::max);
        if !half_extent.is_finite() {
            return None;
        }
        Some(Self {
            center,
            half_extent,
        })
    }

    fn normalize(self, xyz: [f64; 3]) -> [f32; 3] {
        if self.half_extent == 0. {
            [0.; 3]
        } else {
            std::array::from_fn(|i| {
                // Only the actual finite points used to compute the domain are
                // mapped; no extrapolation or per-axis stretch is performed.
                ((xyz[i] - self.center[i]) / self.half_extent) as f32
            })
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Position {
    xyz: [f32; 3],
    connected: bool,
    latest: bool,
}
#[derive(Debug)]
struct Trace {
    positions: Vec<Position>,
    domain: Domain,
    records: usize,
}
fn collect(rows: &[SampleRow<'_>]) -> Option<Trace> {
    let tail = &rows[rows.len().saturating_sub(HISTORY_LIMIT)..];
    let domain = Domain::from_points(tail.iter().filter_map(coordinates))?;
    let mut positions = Vec::with_capacity(tail.len());
    let mut previous_record = None;
    for (i, row) in tail.iter().enumerate() {
        let Some(xyz) = coordinates(row) else {
            previous_record = None;
            continue;
        };
        // Exact-group feeds legitimately skip global sequence numbers when
        // records for another group are interleaved. Their authoritative gap
        // flag distinguishes real loss; non-increasing sequence or backwards
        // host time must still break the path. Equal ms timestamps are valid.
        let connected = !row.gap_before
            && previous_record
                .is_some_and(|(seq, time_ms)| row.seq > seq && row.time_ms >= time_ms);
        positions.push(Position {
            xyz: domain.normalize(xyz),
            connected,
            latest: i + 1 == tail.len(),
        });
        previous_record = Some((row.seq, row.time_ms));
    }
    Some(Trace {
        positions,
        domain,
        records: tail.len(),
    })
}

// Camera looks along the same weight of the three coordinates. Orthographic
// isometric basis: X to lower-right, Y lower-left, Z up. No GPU interaction.
fn project([x, y, z]: [f32; 3]) -> (f32, f32) {
    ((x - y) * 0.866_025_4, (x + y) * 0.5 - z)
}

fn graph(positions: Vec<Position>, graph_h: f32, t: Tokens) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |b, _, win, _| {
            let scale = f32::from(b.size.width.min(b.size.height)) * 0.225;
            if !scale.is_finite() || scale < 2. {
                return;
            }
            let center = point(
                b.origin.x + b.size.width * 0.5,
                b.origin.y + b.size.height * 0.5,
            );
            let screen = |xyz| {
                let (u, v) = project(xyz);
                point(center.x + px(u * scale), center.y + px(v * scale))
            };
            // Wireframe bounding cube. Positive coordinate directions start
            // at its common minimum corner, not a fabricated world origin.
            let mut edges = PathBuilder::stroke(px(space::HAIRLINE));
            for axis in 0..3 {
                for a in [-1., 1.] {
                    for z in [-1., 1.] {
                        let mut p = [-1.; 3];
                        p[(axis + 1) % 3] = a;
                        p[(axis + 2) % 3] = z;
                        let mut q = p;
                        q[axis] = 1.;
                        edges.move_to(screen(p));
                        edges.line_to(screen(q));
                    }
                }
            }
            if let Ok(path) = edges.build() {
                win.paint_path(path, rgb(t.line));
            }
            let palette = t.channel_palette();
            for (axis, &(color, _)) in palette.iter().take(3).enumerate() {
                let mut line = PathBuilder::stroke(px(1.5));
                let mut end = [-1.; 3];
                end[axis] = 1.;
                line.move_to(screen([-1.; 3]));
                line.line_to(screen(end));
                if let Ok(path) = line.build() {
                    win.paint_path(path, rgb(color));
                }
            }
            let mut trace = PathBuilder::stroke(px(2.));
            let mut has_edges = false;
            for p in &positions {
                if p.connected {
                    trace.line_to(screen(p.xyz));
                    has_edges = true;
                } else {
                    trace.move_to(screen(p.xyz));
                }
            }
            if has_edges {
                if let Ok(path) = trace.build() {
                    win.paint_path(path, rgb(t.ink));
                }
            }
            // Singletons remain visible; the current marker is never copied
            // from an earlier frame when the latest XYZ tuple is incomplete.
            for p in &positions {
                let d = if p.latest { space::SM } else { space::XXS };
                let pos = screen(p.xyz);
                win.paint_quad(fill(
                    Bounds::new(
                        point(pos.x - px(d * 0.5), pos.y - px(d * 0.5)),
                        size(px(d), px(d)),
                    ),
                    rgb(if p.latest { t.accent } else { t.ink_muted }),
                ));
            }
        },
    )
    .w_full()
    .h(px(graph_h))
}

pub(super) fn waiting(t: Tokens, en: bool) -> Div {
    stack()
        .size_full()
        .items_center()
        .justify_center()
        .child(hint(
            word(
                en,
                "选择同一数据源的 X、Y、Z 位置字段",
                "Select X, Y and Z position fields from one source",
            ),
            t,
        ))
}

pub(super) fn render(
    rows: &[SampleRow<'_>],
    widget: &Widget,
    t: Tokens,
    en: bool,
    width: f32,
    height: f32,
) -> Div {
    let [x, y, z] = widget.series.as_slice() else {
        return waiting(t, en);
    };
    if !same_source([x, y, z]) {
        return waiting(t, en);
    }
    if !units_match(&[&x.unit, &y.unit, &z.unit]) {
        return stack()
            .size_full()
            .items_center()
            .justify_center()
            .child(hint(
                word(
                    en,
                    "X/Y/Z 单位必须相同或均为空",
                    "X/Y/Z units must match or all be blank",
                ),
                t,
            ));
    }
    let trace = collect(rows);
    let latest = rows.last();
    let latest_complete = latest.and_then(coordinates).is_some();
    let plot_h = (height - 2. * LINE_H - READOUT_H - 3. * space::XS)
        .min(width.max(MIN_GRAPH))
        .max(MIN_GRAPH);
    let counts = trace
        .as_ref()
        .map(|v| (v.positions.len(), v.records))
        .unwrap_or((0, rows.len().min(HISTORY_LIMIT)));
    let scale_text = trace.as_ref().map_or_else(
        || word(en, "无有效位置", "No valid position").into(),
        |trace| {
            if trace.domain.half_extent == 0. {
                word(en, "位置恒定", "Constant position").into()
            } else {
                let unit = x.unit.trim();
                format!(
                    "{} {}{}",
                    word(en, "统一半跨度", "Shared half-span"),
                    format::compact(trace.domain.half_extent),
                    if unit.is_empty() {
                        String::new()
                    } else {
                        format!(" {unit}")
                    }
                )
            }
        },
    );
    let status = if latest_complete {
        word(en, "当前 XYZ 完整", "Latest XYZ complete")
    } else {
        word(en, "当前 XYZ 缺测或无效", "Latest XYZ missing or invalid")
    };
    let positions = trace.map_or_else(Vec::new, |v| v.positions);
    let mut readout = row()
        .w(px(width.min(360.).max(0.)))
        .h(px(READOUT_H))
        .flex_none()
        .gap(px(space::XS));
    for (i, line) in [x, y, z].into_iter().enumerate() {
        let axis = ["X", "Y", "Z"][i];
        let name = format!("{axis} · {}", line.field.label());
        let value = latest
            .and_then(|r| r.values.get(i).copied().flatten())
            .filter(|v| fields::numeric(Some(*v)).is_some());
        readout = readout.child(
            stack()
                .h(px(READOUT_H))
                .flex_1()
                .min_w_0()
                .items_center()
                .justify_center()
                .gap(px(space::XXS))
                .child(
                    div()
                        .id(("trajectory-axis", i))
                        .w_full()
                        .text_center()
                        .truncate()
                        .text_size(px(crate::theme::typography::FONT_SIZE_SM))
                        .text_color(rgb(t.channel_palette()[i].0))
                        .child(name.clone())
                        .tooltip(move |w, cx| Tooltip::new(name.clone()).build(w, cx)),
                )
                .child(div().w_full().min_w_0().text_center().child(format::value(
                    value,
                    ("trajectory-value", i),
                    t,
                    en,
                    crate::theme::typography::FONT_SIZE_LG,
                ))),
        );
    }
    stack()
        .w_full()
        .flex_none()
        .items_center()
        .gap(px(space::XS))
        .child(
            hint(
                word(
                    en,
                    "等距投影 · 位置轨迹",
                    "Isometric projection · position trace",
                ),
                t,
            )
            .w_full()
            .h(px(LINE_H))
            .text_center()
            .truncate(),
        )
        .child(graph(positions, plot_h, t))
        .child(readout)
        .child(
            hint(
                format!("{status} · {}/{} · {scale_text}", counts.0, counts.1),
                t,
            )
            .w_full()
            .h(px(LINE_H))
            .text_center()
            .truncate(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(seq: u64, gap: bool, xyz: [f64; 3]) -> SampleRow<'static> {
        SampleRow {
            seq,
            time_ms: seq,
            gap_before: gap,
            values: xyz.map(|v| Some(Value::Number(v))).to_vec(),
        }
    }

    #[test]
    fn common_scale_does_not_distort_shorter_axis() {
        let trace = collect(&[
            sample(1, false, [0., 0., 0.]),
            sample(2, false, [4., 2., 0.]),
        ])
        .unwrap();
        assert_eq!(trace.domain.half_extent, 2.);
        assert_eq!(trace.positions[0].xyz, [-1., -0.5, 0.]);
        assert_eq!(trace.positions[1].xyz, [1., 0.5, 0.]);
        assert!(trace.positions[1].connected);
        assert!(trace.positions[1].latest);
        assert_eq!(project([0., 0., 0.]), (0., 0.));
        assert!(units_match(&["", "", ""]));
        assert!(units_match(&["m", "m", "m"]));
        assert!(!units_match(&["m", "cm", "m"]));
        assert!(!units_match(&["m", "", "m"]));
    }

    #[test]
    fn missing_gaps_and_sequence_breaks_never_bridge() {
        let mut missing = sample(2, false, [0., 0., 0.]);
        missing.values[0] = None;
        let mut bad = sample(8, false, [0., 0., 0.]);
        bad.values[2] = Some(Value::Text("4"));
        let rows = [
            sample(1, false, [0., 1., 2.]),
            missing,
            sample(3, false, [0., 1., 2.]),
            sample(4, true, [0., 1., 2.]),
            sample(6, false, [0., 1., 2.]),
            sample(7, false, [0., 1., 2.]),
            bad,
        ];
        let trace = collect(&rows).unwrap();
        assert_eq!(
            trace
                .positions
                .iter()
                .map(|p| p.connected)
                .collect::<Vec<_>>(),
            [false, false, false, true, true]
        );
        assert!(trace.positions.iter().all(|p| !p.latest));
    }

    #[test]
    fn exact_source_group_and_three_distinct_fields_are_required() {
        use super::super::super::fields::Source;
        use super::super::super::model::Channel;
        let x = Line {
            slot: 1,
            group: Channel::Generic,
            field: Source::Signal("x".into()),
            axis: None,
            unit: "m".into(),
        };
        let mut y = Line {
            field: Source::Signal("y".into()),
            ..x.clone()
        };
        let z = Line {
            field: Source::Signal("z".into()),
            ..x.clone()
        };
        assert!(same_source([&x, &y, &z]));
        y.slot = 2;
        assert!(!same_source([&x, &y, &z]));
        y.slot = 1;
        y.group = Channel::Rpc(Some(2));
        assert!(!same_source([&x, &y, &z]));
        y.group = Channel::Generic;
        y.field = x.field.clone();
        assert!(!same_source([&x, &y, &z]));
    }
    #[test]
    fn monotonic_filtered_group_sequences_connect_and_regressions_split() {
        let xyz = [1., 2., 3.];
        let mut equal_ms = sample(5, false, xyz);
        equal_ms.time_ms = 4;
        let mut backwards_time = sample(7, false, xyz);
        backwards_time.time_ms = 3;
        let rows = [
            sample(1, false, xyz),
            sample(4, false, xyz), // Interleaved groups can consume seq 2 and 3.
            equal_ms,              // Same millisecond is valid.
            sample(5, false, xyz), // Duplicate sequence.
            sample(4, false, xyz), // Regressed sequence.
            backwards_time,        // Sequence advanced but time regressed.
            sample(8, true, xyz),  // Explicit gap.
            sample(11, false, xyz), // Normal filtered-group sequence.
        ];
        assert_eq!(
            collect(&rows)
                .unwrap()
                .positions
                .iter()
                .map(|p| p.connected)
                .collect::<Vec<_>>(),
            [false, true, true, false, false, false, false, true],
        );
    }
    #[test]
    fn finite_extremes_constants_and_bounded_history() {
        let trace = collect(&[
            sample(1, false, [-f64::MAX, 0., f64::MIN_POSITIVE]),
            sample(2, false, [f64::MAX, f64::MAX, f64::MIN_POSITIVE]),
        ])
        .unwrap();
        assert_eq!(trace.domain.half_extent, f64::MAX);
        assert!(
            trace
                .positions
                .iter()
                .flat_map(|p| p.xyz)
                .all(|v| v.is_finite())
        );
        let n = f64::from_bits(1);
        let trace =
            collect(&[sample(1, false, [0., n, 0.]), sample(2, false, [n, n, 0.])]).unwrap();
        assert_eq!(trace.domain.half_extent, n);
        assert!(
            trace
                .positions
                .iter()
                .flat_map(|p| p.xyz)
                .all(|v| v.is_finite())
        );
        let rows = (0..256)
            .map(|i| sample(i, false, [1., 2., 3.]))
            .collect::<Vec<_>>();
        let trace = collect(&rows).unwrap();
        assert_eq!(trace.records, HISTORY_LIMIT);
        assert_eq!(trace.domain.half_extent, 0.);
        assert!(trace.positions.iter().all(|p| p.xyz == [0.; 3]));
        assert!(!trace.positions[0].connected);
        assert!(collect(&[sample(1, false, [f64::NAN, 0., 0.])]).is_none());
    }
}
