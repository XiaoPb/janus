//! Offline trajectory view. Ordered latitude/longitude from one exact row
//! only; no geocoder, map tiles, network, location inference or write actions.
use super::*;
use gpui_kit::{Bounds, PathBuilder, canvas, component::tooltip::Tooltip, fill, point, size};
use janus_services::dashboard::SampleRow;

const LIMIT: usize = 128;
const LABEL_H: f32 = space::MD + space::XS;
const GRAPH_MIN: f32 = 64.;
const GRAPH_PAD: f32 = space::MD;

#[derive(Debug, Clone, Copy, PartialEq)]
struct Coord {
    lat: f64,
    lon: f64,
}
impl Coord {
    fn from_row(row: &SampleRow<'_>) -> Option<Self> {
        let [lat, lon] = row.values.as_slice() else {
            return None;
        };
        let lat = fields::numeric(*lat)?;
        let lon = fields::numeric(*lon)?;
        if (-90. ..=90.).contains(&lat) && (-180. ..=180.).contains(&lon) {
            Some(Self { lat, lon })
        } else {
            None
        }
    }
}

pub(super) fn degree_unit(unit: &str) -> bool {
    matches!(
        unit.trim().to_ascii_lowercase().as_str(),
        "deg" | "degree" | "degrees" | "°" | "度"
    )
}

#[derive(Debug, Clone, Copy)]
struct TrackPoint {
    seq: u64,
    time_ms: u64,
    coord: Coord,
    lon_unwrapped: f64,
    segment_start: bool,
}
#[derive(Debug)]
struct Track {
    points: Vec<TrackPoint>,
    current: Option<Coord>,
    current_seq: Option<u64>,
    segments: usize,
}

// Shortest displacement across +/-180°, rather than a globe-spanning line.
// At a 180° tie the choice is deterministic; no direction is inferred.
fn unwrap(prev: TrackPoint, lon: f64) -> f64 {
    prev.lon_unwrapped + (lon - prev.coord.lon + 180.).rem_euclid(360.) - 180.
}
fn collect(rows: &[SampleRow<'_>]) -> Track {
    let mut points: Vec<TrackPoint> = Vec::with_capacity(rows.len().min(LIMIT));
    let mut split = true;
    let mut segments = 0;
    for row in rows.iter().skip(rows.len().saturating_sub(LIMIT)) {
        let Some(coord) = Coord::from_row(row) else {
            split = true;
            continue;
        };
        let previous = points.last().copied();
        // Records are already selected from the exact source/group. Global
        // sequence numbers may skip other groups: only regressions, explicit
        // gaps and unavailable coordinate pairs are discontinuities.
        let start = split
            || row.gap_before
            || previous.is_none_or(|p| row.seq <= p.seq || row.time_ms < p.time_ms);
        if start {
            segments += 1;
        }
        points.push(TrackPoint {
            seq: row.seq,
            time_ms: row.time_ms,
            coord,
            lon_unwrapped: previous.map_or(coord.lon, |p| unwrap(p, coord.lon)),
            segment_start: start,
        });
        split = false;
    }
    let current = rows.last().and_then(Coord::from_row);
    Track {
        points,
        current,
        current_seq: rows.last().map(|r| r.seq),
        segments,
    }
}

#[derive(Debug, Clone, Copy)]
struct Extents {
    x_min: f64,
    x_max: f64,
    y_min: f64,
    y_max: f64,
    lon_origin: f64,
    longitude_factor: f64,
}
impl Extents {
    fn from_points(points: &[TrackPoint]) -> Option<Self> {
        let first = points.first()?;
        let (lat_min, lat_max, lon_min, lon_max) = points.iter().fold(
            (
                first.coord.lat,
                first.coord.lat,
                first.lon_unwrapped,
                first.lon_unwrapped,
            ),
            |(a, b, c, d), p| {
                (
                    a.min(p.coord.lat),
                    b.max(p.coord.lat),
                    c.min(p.lon_unwrapped),
                    d.max(p.lon_unwrapped),
                )
            },
        );
        // Equirectangular LOCAL approximation. The view intentionally does
        // not claim a geodesic distance, navigation accuracy or map scale.
        let longitude_factor = ((lat_min + lat_max) * 0.5).to_radians().cos().max(0.);
        let lon_origin = (lon_min + lon_max) * 0.5;
        Some(Self {
            x_min: (lon_min - lon_origin) * longitude_factor,
            x_max: (lon_max - lon_origin) * longitude_factor,
            y_min: lat_min,
            y_max: lat_max,
            lon_origin,
            longitude_factor,
        })
    }
    fn project(self, p: TrackPoint, width: f64, height: f64) -> (f32, f32) {
        let x_span = self.x_max - self.x_min;
        let y_span = self.y_max - self.y_min;
        let scale = match (x_span > 0., y_span > 0.) {
            (true, true) => (width / x_span).min(height / y_span),
            (true, false) => width / x_span,
            (false, true) => height / y_span,
            (false, false) => 0.,
        };
        let x_mid = (self.x_min + self.x_max) * 0.5;
        let y_mid = (self.y_min + self.y_max) * 0.5;
        let x = (p.lon_unwrapped - self.lon_origin) * self.longitude_factor;
        let scaled = |delta: f64| if delta == 0. { 0. } else { delta * scale };
        // For subnormal coordinate differences, division could overflow:
        // fall back to bounded fractions on the dominant axis.
        let (dx, dy) = if scale.is_finite() {
            (scaled(x - x_mid), scaled(p.coord.lat - y_mid))
        } else {
            let safe_fraction = |value: f64, lo: f64, hi: f64| {
                if hi > lo {
                    (value - lo) / (hi - lo) - 0.5
                } else {
                    0.
                }
            };
            (
                safe_fraction(x, self.x_min, self.x_max) * width,
                safe_fraction(p.coord.lat, self.y_min, self.y_max) * height,
            )
        };
        (
            (width * 0.5 + dx).clamp(0., width) as f32,
            (height * 0.5 - dy).clamp(0., height) as f32,
        )
    }
}

pub(super) fn waiting(t: Tokens, en: bool) -> Div {
    stack()
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(space::XS))
        .child(hint("—", t))
        .child(hint(
            word(
                en,
                "按顺序选择纬度、经度（度）",
                "Select latitude, longitude in degrees",
            ),
            t,
        ))
}

pub(super) fn render(
    rows: &[SampleRow<'_>],
    widget: &Widget,
    t: Tokens,
    en: bool,
    _width: f32,
    height: f32,
) -> Div {
    let [lat_line, lon_line] = widget.series.as_slice() else {
        return waiting(t, en);
    };
    if !degree_unit(&lat_line.unit) || !degree_unit(&lon_line.unit) {
        return waiting(t, en);
    }
    let track = collect(rows);
    let count = track.points.len();
    let segments = track.segments;
    let current = track.current;
    let latest_seq = track.current_seq;
    let graph_h = (height - LABEL_H * 3. - space::XS * 3.).max(GRAPH_MIN);
    let extents = Extents::from_points(&track.points);
    let graph = canvas(
        |_, _, _| (),
        move |b, _, win, _| {
            let w = (f32::from(b.size.width) - GRAPH_PAD * 2.).max(0.);
            let h = (f32::from(b.size.height) - GRAPH_PAD * 2.).max(0.);
            if w < 1. || h < 1. {
                return;
            }
            let left = b.origin.x + px(GRAPH_PAD);
            let top = b.origin.y + px(GRAPH_PAD);
            // Material-friendly reference grid only, not a basemap.
            for i in 0..=4 {
                let f = i as f32 / 4.;
                win.paint_quad(fill(
                    Bounds {
                        origin: point(left + px(w * f), top),
                        size: size(px(space::HAIRLINE), px(h)),
                    },
                    rgb(t.line),
                ));
                win.paint_quad(fill(
                    Bounds {
                        origin: point(left, top + px(h * f)),
                        size: size(px(w), px(space::HAIRLINE)),
                    },
                    rgb(t.line),
                ));
            }
            let Some(extents) = extents else {
                return;
            };
            let at = |p| {
                let (x, y) = extents.project(p, f64::from(w), f64::from(h));
                point(left + px(x), top + px(y))
            };
            let mut lines = PathBuilder::stroke(px(2.));
            let mut has_segment = false;
            for (i, &p) in track.points.iter().enumerate() {
                if i == 0 || p.segment_start {
                    lines.move_to(at(p));
                } else {
                    lines.line_to(at(p));
                    has_segment = true;
                }
            }
            if has_segment {
                if let Ok(path) = lines.build() {
                    win.paint_path(path, rgb(t.accent));
                }
            }
            for (i, &p) in track.points.iter().enumerate() {
                // Retain segment starts and single-point segments. Latest
                // marker exists only for a valid newest record.
                let is_current = current.is_some() && i + 1 == count;
                if p.segment_start || is_current {
                    let d = if is_current { space::SM } else { space::XS };
                    let q = at(p);
                    win.paint_quad(
                        fill(
                            Bounds {
                                origin: point(q.x - px(d * 0.5), q.y - px(d * 0.5)),
                                size: size(px(d), px(d)),
                            },
                            rgb(if is_current { t.accent } else { t.ink_muted }),
                        )
                        .corner_radii(px(d * 0.5)),
                    );
                }
            }
        },
    )
    .w_full()
    .h(px(graph_h))
    .flex_none();
    let current_lat = current
        .map(|p| format!("{:.6}°", p.lat))
        .unwrap_or_else(|| "—".into());
    let current_lon = current
        .map(|p| format!("{:.6}°", p.lon))
        .unwrap_or_else(|| "—".into());
    let coords = row()
        .w_full()
        .h(px(LABEL_H))
        .items_center()
        .gap(px(space::SM))
        .child(
            hint(format!("{} {current_lat}", word(en, "纬度", "Lat")), t)
                .flex_1()
                .min_w_0()
                .truncate(),
        )
        .child(
            hint(format!("{} {current_lon}", word(en, "经度", "Lon")), t)
                .flex_1()
                .min_w_0()
                .text_right()
                .truncate(),
        );
    let tip = match current {
        Some(p) => format!(
            "{} · {}\n{}: {}°\n{}: {}°",
            word(en, "帧", "Frame"),
            latest_seq.unwrap_or_default(),
            lat_line.field.label(),
            p.lat,
            lon_line.field.label(),
            p.lon
        ),
        None => word(
            en,
            "最新坐标缺失或超出地理范围",
            "Latest coordinates missing or out of geographic range",
        )
        .into(),
    };
    let status = if current.is_some() {
        format!(
            "{} {} · {} {}",
            count,
            word(en, "点", "pts"),
            segments,
            word(en, "段", "segments")
        )
    } else {
        format!(
            "{} · {}",
            count,
            word(en, "最新坐标无效", "Latest unavailable")
        )
    };
    let content = stack()
        .w_full()
        .gap(px(space::XS))
        .child(
            row()
                .w_full()
                .h(px(LABEL_H))
                .items_center()
                .gap(px(space::XS))
                .child(
                    hint(
                        word(en, "离线路径 · 无底图", "Offline track · no basemap"),
                        t,
                    )
                    .flex_1()
                    .min_w_0()
                    .truncate(),
                )
                .child(hint("N ↑   E →", t).flex_none()),
        )
        .child(graph)
        .child(
            coords
                .id("gps-coordinates")
                .tooltip(move |win, cx| Tooltip::new(tip.clone()).build(win, cx)),
        )
        .child(hint(status, t).h(px(LABEL_H)).truncate());
    stack().size_full().justify_center().child(
        div()
            .id("gps-track-scroll")
            .w_full()
            .min_h_0()
            .max_h(px(height.max(0.)))
            .overflow_y_scroll()
            .child(content),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(
        seq: u64,
        lat: Option<f64>,
        lon: Option<f64>,
        gap_before: bool,
    ) -> SampleRow<'static> {
        SampleRow {
            seq,
            time_ms: seq,
            gap_before,
            values: vec![lat.map(Value::Number), lon.map(Value::Number)],
        }
    }
    #[test]
    fn antimeridian_unwrap_and_gap_separation() {
        let rows = [
            sample(1, Some(39.), Some(179.8), false),
            sample(2, Some(39.1), Some(-179.9), false),
            sample(3, None, Some(-179.8), false),
            sample(4, Some(39.2), Some(-179.7), false),
            sample(5, Some(39.3), Some(-179.6), true),
            sample(6, Some(91.), Some(-179.5), false),
        ];
        let path = collect(&rows);
        assert_eq!(path.points.len(), 4);
        assert_eq!(path.segments, 3);
        assert!(path.points[0].segment_start);
        assert!(!path.points[1].segment_start);
        assert!((path.points[1].lon_unwrapped - 180.1).abs() < 1e-8);
        assert!(path.points[2].segment_start);
        assert!(path.points[3].segment_start);
        assert!(path.current.is_none());
    }
    #[test]
    fn finite_explicit_coordinates_and_bounded_history() {
        for row in [
            sample(1, Some(f64::NAN), Some(0.), false),
            sample(2, Some(1.), Some(181.), false),
            sample(3, Some(-91.), Some(1.), false),
            sample(4, Some(1.), Some(f64::INFINITY), false),
        ] {
            assert!(Coord::from_row(&row).is_none());
        }
        assert!(degree_unit("degrees") && degree_unit("°") && degree_unit("DEG"));
        assert!(!degree_unit("") && !degree_unit("rad") && !degree_unit("512LSB/deg"));
        let rows = (0..200)
            .map(|i| sample(i, Some(0.), Some(0.), false))
            .collect::<Vec<_>>();
        let track = collect(&rows);
        assert_eq!(track.points.len(), LIMIT);
        assert_eq!(track.points[0].seq, 72);
        assert!(track.points[0].segment_start);
        assert!(track.current.is_some());
        let extents = Extents::from_points(&track.points).unwrap();
        assert_eq!(extents.project(track.points[0], 160., 80.), (80., 40.));
    }
    #[test]
    fn north_up_and_aspect_preserving_local_projection() {
        let rows = [
            sample(1, Some(-0.5), Some(-0.5), false),
            sample(2, Some(0.5), Some(0.5), false),
        ];
        let track = collect(&rows);
        let extents = Extents::from_points(&track.points).unwrap();
        assert_eq!(extents.project(track.points[0], 200., 100.), (50., 100.));
        assert_eq!(extents.project(track.points[1], 200., 100.), (150., 0.));
    }
}
