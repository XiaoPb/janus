//! Offline trajectory view. Ordered latitude/longitude from one exact row
//! only; physical Natural Earth geography embedded locally, no network.
use super::*;
use gpui_kit::{
    Bounds, PathBuilder, Pixels, canvas, component::tooltip::Tooltip, fill, point, rgba, size,
};
#[path = "gps_basemap.rs"]
mod basemap;
use basemap::{Geo, Viewport, VisibleLand};
use janus_services::dashboard::SampleRow;
use std::rc::Rc;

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

const CONTEXT_MIN_W: f32 = 300.;
const CONTEXT_MIN_H: f32 = 96.;

fn geographic(p: TrackPoint) -> Geo {
    (p.lon_unwrapped, p.coord.lat)
}

// One entry per visible canvas layer (main or inset). GPUI drops it when
// the element leaves the window. Larger shapes still draw in full.
const MAX_CACHED_VERTICES: usize = 1024;

#[derive(Default)]
struct MapLayer(Option<(Viewport, Bounds<Pixels>, Rc<LandPaths>)>);

struct LandPaths {
    land: Option<gpui_kit::Path>,
    coast: Option<gpui_kit::Path>,
}

fn project(view: Viewport, b: Bounds<Pixels>, coord: Geo) -> gpui_kit::Point<Pixels> {
    let (x, y) = view
        .rect
        .screen(coord, f32::from(b.size.width), f32::from(b.size.height));
    point(b.origin.x + px(x), b.origin.y + px(y))
}

impl MapLayer {
    fn resolve(&mut self, view: Viewport, b: Bounds<Pixels>) -> Rc<LandPaths> {
        // Paths use absolute logical pixels. Moving the card (including a
        // scroll) changes the projection even when its size is unchanged.
        if let Some((previous, bounds, paths)) = &self.0
            && *previous == view
            && *bounds == b
        {
            return paths.clone();
        }
        let geo = VisibleLand::collect(view);
        let at = |p| project(view, b, p);
        let mut vertices = 0;
        let mut land = PathBuilder::fill();
        for ring in geo.polygons.iter().flatten() {
            vertices += ring.len();
            for (i, &p) in ring.iter().enumerate() {
                if i == 0 {
                    land.move_to(at(p));
                } else {
                    land.line_to(at(p));
                }
            }
            land.close();
        }
        let mut coast = PathBuilder::stroke(px(space::HAIRLINE));
        for &(a, b) in &geo.coast {
            coast.move_to(at(a));
            coast.line_to(at(b));
        }
        let paths = Rc::new(LandPaths {
            land: (vertices > 0).then(|| land.build().ok()).flatten(),
            coast: (!geo.coast.is_empty())
                .then(|| coast.build().ok())
                .flatten(),
        });
        let cacheable = vertices + 2 * geo.coast.len() <= MAX_CACHED_VERTICES
            && (vertices == 0 || paths.land.is_some())
            && (geo.coast.is_empty() || paths.coast.is_some());
        self.0 = cacheable.then(|| (view, b, paths.clone()));
        paths
    }
}

impl LandPaths {
    fn paint(&self, t: Tokens, mut emit: impl FnMut(gpui_kit::Path, gpui_kit::Rgba)) {
        if let Some(path) = &self.land {
            emit(path.clone(), rgb(t.surface));
        }
        if let Some(path) = &self.coast {
            emit(path.clone(), rgba((t.ink_muted << 8) | 0x99));
        }
    }
}

fn draw_map(
    layer: &'static str,
    b: Bounds<Pixels>,
    view: Viewport,
    points: &[TrackPoint],
    current: bool,
    t: Tokens,
    win: &mut Window,
) {
    let (left, top, w, h) = view.plot_box(f32::from(b.size.width), f32::from(b.size.height));

    if w <= 0. || h <= 0. {
        return;
    }
    let b = Bounds {
        origin: point(b.origin.x + px(left), b.origin.y + px(top)),
        size: size(px(w), px(h)),
    };
    let at = |coord| project(view, b, coord);
    win.paint_quad(fill(b, rgb(t.accent_soft)));
    // The parent board-body ID scopes both layers to this exact card.
    win.with_global_id(layer.into(), |id, win| {
        win.with_element_state(id, |state: Option<MapLayer>, win| {
            let mut cache = state.unwrap_or_default();
            cache
                .resolve(view, b)
                .paint(t, |path, color| win.paint_path(path, color));
            ((), cache)
        })
    });
    for i in 0..=4 {
        let f = i as f32 / 4.;
        win.paint_quad(fill(
            Bounds {
                origin: point(b.origin.x + b.size.width * f, b.origin.y),
                size: size(px(space::HAIRLINE), b.size.height),
            },
            rgba((t.ink_muted << 8) | 0x20),
        ));
        win.paint_quad(fill(
            Bounds {
                origin: point(b.origin.x, b.origin.y + b.size.height * f),
                size: size(b.size.width, px(space::HAIRLINE)),
            },
            rgba((t.ink_muted << 8) | 0x20),
        ));
    }
    let mut route = PathBuilder::stroke(px(2.));
    let mut halo = PathBuilder::stroke(px(4.));
    let mut has_route = false;
    for pair in points.windows(2) {
        if pair[1].segment_start {
            continue;
        }
        for (a, b) in view.segment(geographic(pair[0]), geographic(pair[1])) {
            let (a, b) = (at(a), at(b));
            route.move_to(a);
            route.line_to(b);
            halo.move_to(a);
            halo.line_to(b);
            has_route = true;
        }
    }
    if has_route {
        if let Ok(path) = halo.build() {
            win.paint_path(path, rgb(t.surface));
        }
        if let Ok(path) = route.build() {
            win.paint_path(path, rgb(t.accent));
        }
    }
    for (i, &p) in points.iter().enumerate() {
        let is_current = current && i + 1 == points.len();
        if !p.segment_start && !is_current {
            continue;
        }
        let coord = view.map_point(geographic(p));
        if !view.rect.contains(coord) {
            continue;
        }
        let q = at(coord);
        let d = if is_current { space::SM } else { space::XS };
        let outer = d + space::XS * 0.5;
        win.paint_quad(
            fill(
                Bounds {
                    origin: point(q.x - px(outer / 2.), q.y - px(outer / 2.)),
                    size: size(px(outer), px(outer)),
                },
                rgb(t.surface),
            )
            .corner_radii(px(outer / 2.)),
        );
        win.paint_quad(
            fill(
                Bounds {
                    origin: point(q.x - px(d / 2.), q.y - px(d / 2.)),
                    size: size(px(d), px(d)),
                },
                rgb(if is_current { t.accent } else { t.ink_muted }),
            )
            .corner_radii(px(d / 2.)),
        );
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
    width: f32,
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
    let coordinates = track
        .points
        .iter()
        .copied()
        .map(geographic)
        .collect::<Vec<_>>();
    let available_w = (width - GRAPH_PAD * 2.).max(0.);
    let available_h = (graph_h - GRAPH_PAD * 2.).max(0.);
    let planned_view = Viewport::fit(&coordinates, available_w, available_h, false);
    let wider_context = planned_view.local_detail()
        && available_w >= CONTEXT_MIN_W
        && available_h >= CONTEXT_MIN_H
        && !coordinates.is_empty();
    let map_label = if planned_view.regional {
        word(
            en,
            "Natural Earth 1:50m · 离线",
            "Natural Earth 1:50m · offline",
        )
    } else {
        word(
            en,
            "Natural Earth 1:110m · 离线",
            "Natural Earth 1:110m · offline",
        )
    };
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
            let context_width = if wider_context && w >= CONTEXT_MIN_W {
                (w * 0.30).min(112.)
            } else {
                0.
            };
            let main_w = if context_width > 0. {
                w - context_width - space::SM
            } else {
                w
            };
            let view = Viewport::fit(&coordinates, main_w, h, false);
            draw_map(
                "gps-main",
                Bounds {
                    origin: point(left, top),
                    size: size(px(main_w), px(h)),
                },
                view,
                &track.points,
                current.is_some(),
                t,
                win,
            );
            if context_width > 0. {
                let context = Viewport::fit(&coordinates, context_width, h, true);
                draw_map(
                    "gps-context",
                    Bounds {
                        origin: point(left + px(main_w + space::SM), top),
                        size: size(px(context_width), px(h)),
                    },
                    context,
                    &track.points,
                    current.is_some(),
                    t,
                    win,
                );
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
                .child(hint(map_label, t).flex_1().min_w_0().truncate())
                .child(hint("N ↑   E →", t).flex_none()),
        )
        .child(graph)
        .child(
            coords
                .id("gps-coordinates")
                .tooltip(move |win, cx| Tooltip::new(tip.clone()).build(win, cx)),
        )
        .child(
            hint(
                format!(
                    "{} · {}",
                    status,
                    if wider_context {
                        word(
                            en,
                            "右侧概览 / 无街道细节",
                            "Context at right / no street detail",
                        )
                    } else {
                        word(en, "无街道细节", "No street detail")
                    }
                ),
                t,
            )
            .h(px(LABEL_H))
            .truncate(),
        );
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
    #[test]
    fn cached_land_uses_exact_projection_and_current_theme() {
        let view = Viewport::fit(&[(-122.68, 37.58), (-122.12, 38.02)], 240., 150., false);
        let b = Bounds::new(point(px(10.), px(20.)), size(px(240.), px(150.)));
        let mut cache = MapLayer::default();
        let first = cache.resolve(view, b);
        let again = cache.resolve(view, b);
        assert!(Rc::ptr_eq(&first, &again));
        let colors = |paths: &LandPaths, t: Tokens| {
            let mut colors = Vec::new();
            paths.paint(t, |_, color| colors.push(color));
            colors
        };
        for t in [Tokens::LIGHT, Tokens::DARK, Tokens::LIGHT] {
            assert_eq!(
                colors(&again, t),
                [rgb(t.surface), rgba((t.ink_muted << 8) | 0x99)]
            );
        }
        drop((first, again));
        let mut shifted = view;
        shifted.rect.left = f64::from_bits(view.rect.left.to_bits() + 1);
        let mut larger = b;
        larger.size.width += px(1.);
        let mut moved = b;
        moved.origin.y += px(1.);
        for (other, bounds) in [(shifted, b), (view, larger), (view, moved)] {
            let previous = cache.resolve(view, b);
            assert!(!Rc::ptr_eq(&previous, &cache.resolve(other, bounds)));
            // Only one entry is retained, even after repeated changes.
            assert_eq!(Rc::strong_count(&previous), 1);
        }
    }

    #[test]
    fn cached_land_distinguishes_dateline_and_draws_large_maps_uncached() {
        let b = Bounds::new(point(px(0.), px(0.)), size(px(240.), px(120.)));
        let mut cache = MapLayer::default();
        let local = Viewport::fit(&[(179.8, 10.), (180.2, 10.2)], 240., 120., false);
        let paths = cache.resolve(local, b);
        assert!(Rc::ptr_eq(&paths, &cache.resolve(local, b)));
        let world = Viewport::fit(&[], 240., 120., false);
        let full = cache.resolve(world, b);
        assert!(full.land.is_some() && full.coast.is_some());
        assert!(cache.0.is_none());
        assert!(!Rc::ptr_eq(&paths, &cache.resolve(local, b)));
    }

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
        let p = geographic(track.points[0]);
        let view = Viewport::fit(&[p], 160., 80., false);
        assert_eq!(view.rect.screen(p, 160., 80.), (80., 40.));
    }
    #[test]
    fn north_up_and_aspect_preserving_local_projection() {
        let rows = [
            sample(1, Some(-0.5), Some(-0.5), false),
            sample(2, Some(0.5), Some(0.5), false),
        ];
        let track = collect(&rows);
        let points = track
            .points
            .iter()
            .copied()
            .map(geographic)
            .collect::<Vec<_>>();
        let view = Viewport::fit(&points, 200., 100., false);
        let a = view.rect.screen(points[0], 200., 100.);
        let b = view.rect.screen(points[1], 200., 100.);
        assert!(a.0 < b.0 && a.1 > b.1);
        assert!(((b.0 - a.0) - (a.1 - b.1)).abs() < 0.001);
    }
}
