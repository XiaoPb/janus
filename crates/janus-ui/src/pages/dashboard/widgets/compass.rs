//! Read-only degree heading dial. The caller supplies an explicitly selected
//! heading field, not a magnetometer vector or an inferred orientation.
use super::*;
use gpui_kit::{
    Bounds, ClipboardItem, PathBuilder, canvas, component::tooltip::Tooltip, fill, point, size,
};

#[derive(Clone, Copy, Debug, PartialEq)]
struct Heading(f64);

/// Units must be supplied explicitly; no assumption about an unlabeled field.
pub(super) fn degree_unit(unit: &str) -> bool {
    super::orientation::math::angle_per_unit(unit).is_some()
}
impl Heading {
    fn from_value(value: Option<Value<'_>>, unit: &str) -> Option<Self> {
        if !degree_unit(unit) {
            return None;
        }
        let n = super::orientation::math::convert(
            fields::numeric(value)?,
            super::orientation::math::angle_per_unit(unit)?,
        )?;
        let angle = n.rem_euclid(360.);
        // Floating remainder can round to the divisor for a tiny negative
        // angle; preserve the canonical half-open interval.
        Some(Self(if angle >= 360. || angle == 0. {
            0.
        } else {
            angle
        }))
    }
    /// Screen coordinates: +x is east, -y north; angles are clockwise.
    fn direction(self) -> (f32, f32) {
        let r = self.0.to_radians();
        (r.sin() as f32, -r.cos() as f32)
    }
    fn sector(self) -> usize {
        ((self.0 / 45.).round() as usize) % 8
    }
    fn text(self) -> String {
        let tenth = (self.0 * 10.).round() % 3600.;
        format!("{:.1}°", tenth / 10.)
    }
}

const LABEL_HEIGHT: f32 = 16.;
// The square compass markers are centered on the four radial tick axes.
const CARDINAL_SIZE: f32 = 20.;
const VALUE_HEIGHT: f32 = 32.;
const MAX_DIAL: f32 = 272.;
fn dial_size(width: f32, height: f32) -> f32 {
    // Leave room for the heading, raw value/status, and card padding. Small
    // cards can scroll vertically rather than compressing the scale to zero.
    width
        .max(0.)
        .min((height - VALUE_HEIGHT - LABEL_HEIGHT - 2. * space::XS).max(80.))
        .min(MAX_DIAL)
}
fn draw_dial(heading: Option<Heading>, d: f32, t: Tokens) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |b, _, win, _| {
            let radius = (f32::from(b.size.width.min(b.size.height)) * 0.5 - 2.).max(0.);
            if radius < 20. {
                return;
            }
            let center = point(
                b.origin.x + b.size.width * 0.5,
                b.origin.y + b.size.height * 0.5,
            );
            let polar = |angle, r| {
                let (x, y) = Heading(angle).direction();
                point(center.x + px(r * x), center.y + px(r * y))
            };
            let mut ring = PathBuilder::stroke(px(space::HAIRLINE));
            for k in 0..=96 {
                let p = polar(k as f64 * 360. / 96., radius);
                if k == 0 {
                    ring.move_to(p);
                } else {
                    ring.line_to(p);
                }
            }
            if let Ok(path) = ring.build() {
                win.paint_path(path, rgb(t.line));
            }
            let mut major = PathBuilder::stroke(px(1.5));
            let mut minor = PathBuilder::stroke(px(space::HAIRLINE));
            for k in 0..36 {
                let angle = k as f64 * 10.;
                if k % 9 == 0 {
                    major.move_to(polar(angle, radius - 3.));
                    major.line_to(polar(angle, radius - 10.));
                } else {
                    minor.move_to(polar(angle, radius - 3.));
                    minor.line_to(polar(angle, radius - if k % 3 == 0 { 9. } else { 6. }));
                }
            }
            if let Ok(path) = minor.build() {
                win.paint_path(path, rgb(t.ink_muted));
            }
            if let Ok(path) = major.build() {
                win.paint_path(path, rgb(t.ink));
            }
            if let Some(v) = heading {
                let needle = (radius - 25.).max(0.);
                if needle < 6. {
                    return;
                }
                let wing = needle * 0.20;
                // Distinct halves: the accent tip is the heading, the subdued
                // tail is its reciprocal. No pointer is painted for missing data.
                for (angle, color) in [(v.0, t.accent), (v.0 + 180., t.ink_muted)] {
                    let mut triangle = PathBuilder::fill();
                    triangle.move_to(polar(angle, needle));
                    triangle.line_to(polar(angle + 90., wing));
                    triangle.line_to(polar(angle - 90., wing));
                    triangle.close();
                    if let Ok(path) = triangle.build() {
                        win.paint_path(path, rgb(color));
                    }
                }
                let dot = Bounds {
                    origin: point(center.x - px(2.), center.y - px(2.)),
                    size: size(px(4.), px(4.)),
                };
                win.paint_quad(fill(dot, rgb(t.ink)).corner_radii(px(2.)));
            }
        },
    )
    .size(px(d))
    .flex_none()
}

pub(super) fn render(
    value: Option<Value<'_>>,
    unit: &str,
    t: Tokens,
    en: bool,
    width: f32,
    height: f32,
) -> Div {
    let valid_unit = degree_unit(unit);
    let heading = Heading::from_value(value, unit);
    let d = dial_size(width, height);
    let label = |text, x, y| {
        div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .size(px(CARDINAL_SIZE))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(crate::theme::typography::FONT_SIZE_SM))
            .text_color(rgb(t.ink))
            .child(text)
    };
    let dial = div()
        .relative()
        .size(px(d))
        .flex_none()
        .child(draw_dial(heading, d, t))
        .when(d >= 80., |dial| {
            let mid = (d - CARDINAL_SIZE) * 0.5;
            let far = d - 28.;
            dial.child(label("N", mid, 10.))
                .child(label("E", far, mid))
                .child(label("S", mid, far))
                .child(label("W", 10., mid))
        });
    let mut number = div()
        .text_size(px(crate::theme::typography::FONT_SIZE_2XL))
        .text_color(rgb(if heading.is_some() {
            t.ink
        } else {
            t.ink_muted
        }))
        .child(heading.map_or_else(|| "—".into(), Heading::text))
        .into_any_element();
    if let (Some(v), Some(raw)) = (heading, value) {
        let exact = format::raw(raw);
        let detail = format!(
            "{}: {} {} · {}",
            word(en, "完整数值", "Full value"),
            exact,
            unit,
            word(en, "点击复制", "Click to copy")
        );
        number = div()
            .id("dashboard-heading-exact")
            .cursor_pointer()
            .child(
                row()
                    .gap(px(space::SM))
                    .child(
                        div()
                            .text_size(px(crate::theme::typography::FONT_SIZE_2XL))
                            .text_color(rgb(t.ink))
                            .child(v.text()),
                    )
                    .child(hint(
                        ["N", "NE", "E", "SE", "S", "SW", "W", "NW"][v.sector()],
                        t,
                    )),
            )
            .tooltip(move |win, cx| Tooltip::new(detail.clone()).build(win, cx))
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(exact.clone()))
            })
            .into_any_element();
    }
    let status = if !valid_unit {
        word(en, "角度单位须为度", "Use degree angle unit")
    } else if heading.is_none() {
        word(en, "当前缺测", "Current missing")
    } else {
        word(en, "北为 0° · 顺时针", "0° north · clockwise")
    };
    stack()
        .w_full()
        .items_center()
        .gap(px(space::XS))
        .child(dial)
        .child(
            div()
                .h(px(VALUE_HEIGHT))
                .flex_none()
                .flex()
                .items_center()
                .child(number),
        )
        .child(
            div()
                .h(px(LABEL_HEIGHT))
                .flex_none()
                .child(hint(status, t).truncate()),
        )
}

#[test]
fn compass_normalizes_degree_headings_north_clockwise() {
    let from = |v| Heading::from_value(Some(Value::Number(v)), "°").unwrap();
    for (n, x, y) in [
        (0., 0., -1.),
        (90., 1., 0.),
        (180., 0., 1.),
        (270., -1., 0.),
    ] {
        let (u, v) = from(n).direction();
        assert!((u - x).abs() < 1e-6 && (v - y).abs() < 1e-6);
    }
    assert_eq!(from(360.), from(0.));
    assert_eq!(
        Heading::from_value(Some(Value::Number(512.)), "512LSB/deg"),
        Some(from(1.))
    );
    assert_eq!(from(-90.), from(270.));
    assert_eq!(from(720.), from(0.));
    assert_eq!(from(-f64::MIN_POSITIVE), from(0.));
    assert_eq!(from(359.999).text(), "0.0°");
    assert_eq!(from(350.).sector(), 0);
    assert_eq!(from(45.).sector(), 1);
}

#[test]
fn compass_requires_explicit_units_and_finite_heading() {
    let n = Some(Value::Number(0.));
    assert!(Heading::from_value(n, " DEG ").is_some());
    for unit in ["", "rad", "g", "°/s"] {
        assert!(Heading::from_value(n, unit).is_none());
    }
    assert!(Heading::from_value(None, "deg").is_none());
    assert!(Heading::from_value(Some(Value::Number(f64::NAN)), "deg").is_none());
    assert!(Heading::from_value(Some(Value::Number(f64::INFINITY)), "deg").is_none());
    assert!(Heading::from_value(Some(Value::Text("10")), "deg").is_none());
    assert!(dial_size(180., 232.) <= 180.);
}
