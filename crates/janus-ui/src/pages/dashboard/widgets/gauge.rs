use super::*;
use gpui_kit::{Bounds, PathBuilder, canvas, fill, point, size};

// Explicit line boxes leave room for the endpoint labels in the compact
// four-track gauge (94 logical pixels after card insets).
const STATUS_H: f32 = 14.;
const VALUE_H: f32 = 24.;
const ENDPOINT_H: f32 = 14.;
const BAR_H: f32 = 22.;
const LINE_GAP: f32 = space::XXS;
fn reserved_height() -> f32 {
    STATUS_H + VALUE_H + ENDPOINT_H + 3. * LINE_GAP
}
fn arc_height(height: f32, width: f32) -> f32 {
    (height - reserved_height()).min(width * 0.45).max(0.)
}

#[test]
fn gauge_labels_fit_compact_and_radial_content() {
    let (_, h) = content_size(320., 152.);
    assert_eq!(h, 94.);
    assert!(reserved_height() + BAR_H <= h);
    let (w, h) = content_size(320., 232.);
    assert!(arc_height(h, w) >= 64.);
    assert!(reserved_height() + arc_height(h, w) <= h);
}

pub(super) fn render(
    p: &VecDeque<Point<'_>>,
    unit: &str,
    t: Tokens,
    en: bool,
    height: f32,
    width: f32,
) -> Div {
    let g = fields::gauge(p.iter().map(|p| fields::numeric(p.value)));
    let vals = g.stats.values.as_ref();
    let current = p.back().and_then(|p| p.value);
    let status = if g.latest.is_none() {
        word(en, "当前缺测", "Current missing")
    } else if g.position.is_none() {
        word(en, "观测值恒定", "Constant observed value")
    } else {
        word(en, "观测范围", "Observed range")
    };
    // Keep stroke and text geometry stable even when a card is resized very
    // short. Natural content height is scrollable; the children never shrink.
    let mut body = stack()
        .w_full()
        .flex_none()
        .gap(px(LINE_GAP))
        .child(
            row()
                .flex_none()
                .h(px(STATUS_H))
                .line_height(px(STATUS_H))
                .justify_between()
                .child(hint(status, t).truncate())
                .child(hint(format!("{}/{}", g.stats.valid, g.stats.records), t)),
        )
        .child(
            row()
                .flex_none()
                .h(px(VALUE_H))
                .line_height(px(VALUE_H))
                .justify_center()
                .gap(px(space::XS))
                .child(div().flex_1().min_w_0().text_center().child(format::value(
                    current,
                    "gauge-value",
                    t,
                    en,
                    22.,
                )))
                .when(!unit.is_empty(), |d| {
                    d.child(hint(unit.to_owned(), t).truncate())
                }),
        );
    let radial = height >= 168. && width >= 180. && g.position.is_some();
    let mut end_padding = 6.;
    if radial {
        let position = g.position;
        // Keep room for the header, extrema, unit and raw number. The radius
        // follows the usable card size rather than reserving a fixed 74px.
        let arc_height = arc_height(height, width);
        // Labels move inward with the arc's actual estimated horizontal span.
        let r = (width * 0.40).min(arc_height * 0.85).max(2.);
        end_padding = (width * 0.5 - r - 20.).max(4.);
        let arc = canvas(
            |_, _, _| (),
            move |b, _, win, _| {
                let r = (f32::from(b.size.width) * 0.40)
                    .min(f32::from(b.size.height) * 0.85)
                    .max(2.);
                let center = point(
                    b.origin.x + b.size.width * 0.5,
                    b.origin.y + b.size.height * 0.92,
                );
                let pos = |f: f32, rad: f32| {
                    let a = std::f32::consts::PI * (1. - f);
                    point(center.x + px(rad * a.cos()), center.y - px(rad * a.sin()))
                };
                let mut track = PathBuilder::stroke(px(7.));
                let mut fill = PathBuilder::stroke(px(7.));
                for i in 0..=48 {
                    let f = i as f32 / 48.;
                    if i == 0 {
                        track.move_to(pos(f, r));
                        fill.move_to(pos(f, r));
                    } else {
                        track.line_to(pos(f, r));
                        if f <= position.unwrap_or(0.) {
                            fill.line_to(pos(f, r));
                        }
                    }
                }
                if let Some(p) = position {
                    fill.line_to(pos(p, r));
                }
                if let Ok(path) = track.build() {
                    win.paint_path(path, rgb(t.line));
                }
                if let Ok(path) = fill.build() {
                    win.paint_path(path, rgb(t.accent));
                }
                let mut ticks = PathBuilder::stroke(px(1.));
                for i in 0..=8 {
                    let f = i as f32 / 8.;
                    ticks.move_to(pos(f, r - 9.));
                    ticks.line_to(pos(f, r - if i % 2 == 0 { 15. } else { 12. }));
                }
                if let Ok(path) = ticks.build() {
                    win.paint_path(path, rgb(t.ink_muted));
                }
                if let Some(f) = position {
                    let mut needle = PathBuilder::stroke(px(2.));
                    needle.move_to(center);
                    needle.line_to(pos(f, r - 19.));
                    if let Ok(path) = needle.build() {
                        win.paint_path(path, rgb(t.ink));
                    }
                }
            },
        )
        .w_full()
        .h(px(arc_height))
        .flex_none();
        body = body.child(arc);
    } else {
        let position = g.position;
        // GPUI flex percentage widths were collapsing with the track in short
        // cards. Render the track and ticks in one fixed-height paint element.
        let bar = canvas(
            |_, _, _| (),
            move |b, _, win, _| {
                let x = b.origin.x + px(6.);
                let w = (b.size.width - px(12.)).max(px(1.));
                let y = b.origin.y + px(1.);
                let track = Bounds {
                    origin: point(x, y),
                    size: size(w, px(12.)),
                };
                win.paint_quad(fill(track, rgb(t.line)).corner_radii(px(3.)));
                if let Some(f) = position {
                    let filled = bar_fill_width(f32::from(w), f);
                    if filled > 0. {
                        let rect = Bounds {
                            origin: point(x, y),
                            size: size(px(filled), px(12.)),
                        };
                        win.paint_quad(fill(rect, rgb(t.accent)).corner_radii(px(3.)));
                    }
                    // Position marker is visible even at exact 0 and 1.
                    let marker = x + px(filled);
                    let marker = Bounds {
                        origin: point(marker - px(1.), y - px(1.)),
                        size: size(px(2.), px(14.)),
                    };
                    win.paint_quad(fill(marker, rgb(t.ink)));
                }
                for i in 0..=8 {
                    let tick = Bounds {
                        origin: point(x + w * (i as f32 / 8.) - px(0.5), y + px(14.)),
                        size: size(px(1.), px(if i % 2 == 0 { 6. } else { 3. })),
                    };
                    win.paint_quad(fill(tick, rgb(t.ink_muted)));
                }
            },
        )
        .w_full()
        .h(px(BAR_H))
        .flex_none();
        body = body.child(bar);
    }
    body.child(
        row()
            .flex_none()
            .h(px(ENDPOINT_H))
            .line_height(px(ENDPOINT_H))
            .px(px(end_padding))
            .gap(px(space::XS))
            .child(div().flex_1().min_w_0().text_left().child(format::finite(
                vals.map(|v| v.min),
                "gauge-min",
                t,
                en,
                12.,
            )))
            .child(div().flex_1().min_w_0().text_right().child(format::finite(
                vals.map(|v| v.max),
                "gauge-max",
                t,
                en,
                12.,
            ))),
    )
}

fn bar_fill_width(width: f32, position: f32) -> f32 {
    width.max(0.) * position.clamp(0., 1.)
}

#[test]
fn horizontal_fill_spans_observed_range() {
    let gauge = fields::gauge([Some(-14.9868), Some(15.), Some(13.1446)].into_iter());
    let fraction = gauge.position.unwrap();
    let filled = bar_fill_width(200., fraction);
    assert!(filled > 180. && filled < 200.);
    assert_eq!(bar_fill_width(200., 0.), 0.);
    assert_eq!(bar_fill_width(200., 1.), 200.);
}

#[test]
fn gauge_is_observed_only_and_missing_latest_has_no_pointer() {
    let g = fields::gauge([Some(-f64::MAX), Some(f64::MAX), Some(0.)].into_iter());
    assert_eq!(g.position, Some(0.5));
    let g = fields::gauge([Some(1.), Some(1.)].into_iter());
    assert_eq!(g.position, None);
    let g = fields::gauge([Some(0.), Some(1.), None].into_iter());
    assert_eq!(g.latest, None);
    assert_eq!(g.position, None);
    assert_eq!(g.stats.valid, 2);
}
