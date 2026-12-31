//! Read-only meter with user-defined engineering limits. The display range is
//! independent of received extrema; no control or protective action is implied.
use super::*;
use gpui_kit::{Bounds, PathBuilder, canvas, fill, point, size};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    pub min: String,
    pub max: String,
    pub warning_low: String,
    pub warning_high: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visual: Option<super::meter::Visual>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            min: "0".into(),
            max: "100".into(),
            warning_low: String::new(),
            warning_high: String::new(),
            visual: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Range {
    min: f64,
    max: f64,
    low: Option<f64>,
    high: Option<f64>,
}

fn parse(s: &str) -> Option<f64> {
    (s.len() <= 32)
        .then(|| s.trim().parse::<f64>().ok().filter(|n| n.is_finite()))
        .flatten()
}

fn optional(s: &str) -> Option<Option<f64>> {
    if s.len() <= 32 && s.trim().is_empty() {
        Some(None)
    } else {
        parse(s).map(Some)
    }
}

impl Settings {
    pub fn valid_for(&self, fixed: bool) -> bool {
        self.valid()
            && (!fixed
                || self.visual.as_ref().is_none_or(|v| {
                    let Some((bounds, _)) = v.bands() else {
                        return false;
                    };
                    let Some(r) = self.range() else {
                        return false;
                    };
                    bounds.into_iter().all(|b| r.min < b && b < r.max)
                }))
    }
    pub fn valid(&self) -> bool {
        self.range().is_some() && self.visual.as_ref().is_none_or(|v| v.valid())
    }

    fn range(&self) -> Option<Range> {
        let (min, max) = (parse(&self.min)?, parse(&self.max)?);
        let low = optional(&self.warning_low)?;
        let high = optional(&self.warning_high)?;
        if min >= max
            || !(max - min).is_finite()
            || low.is_some_and(|n| !(min..=max).contains(&n))
            || high.is_some_and(|n| !(min..=max).contains(&n))
            || matches!((low, high), (Some(l), Some(h)) if l >= h)
        {
            return None;
        }
        Some(Range {
            min,
            max,
            low,
            high,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Status {
    Missing,
    InvalidValue,
    BelowRange,
    AboveRange,
    LowWarning,
    HighWarning,
    InRange,
}

impl Range {
    fn state(self, v: Option<Value<'_>>) -> Status {
        if v.is_none() {
            return Status::Missing;
        }
        let Some(n) = fields::numeric(v) else {
            return Status::InvalidValue;
        };
        if n < self.min {
            Status::BelowRange
        } else if n > self.max {
            Status::AboveRange
        } else if self.low.is_some_and(|l| n <= l) {
            Status::LowWarning
        } else if self.high.is_some_and(|h| n >= h) {
            Status::HighWarning
        } else {
            Status::InRange
        }
    }

    // An out-of-range value has no position: never present a clipped endpoint
    // as a genuine reading. The exact value and directional status remain visible.
    fn fraction(self, n: f64) -> Option<f32> {
        (n.is_finite() && (self.min..=self.max).contains(&n))
            .then(|| ((n - self.min) / (self.max - self.min)) as f32)
    }
}

impl Status {
    fn label(self, en: bool) -> &'static str {
        match self {
            Self::Missing => word(en, "缺测", "Missing"),
            Self::InvalidValue => word(en, "无效数值", "Invalid value"),
            Self::BelowRange => word(en, "↓ 低于量程", "↓ Below range"),
            Self::AboveRange => word(en, "↑ 超出量程", "↑ Above range"),
            Self::LowWarning => word(en, "低值预警", "Low warning"),
            Self::HighWarning => word(en, "高值预警", "High warning"),
            Self::InRange => word(en, "量程内", "In range"),
        }
    }
    fn color(self, t: Tokens) -> u32 {
        match self {
            Self::BelowRange | Self::AboveRange => t.danger,
            Self::LowWarning | Self::HighWarning => t.warn,
            Self::InvalidValue | Self::Missing => t.ink_muted,
            Self::InRange => t.accent,
        }
    }
}

const STATUS_H: f32 = 16.;
const VALUE_H: f32 = 28.;
const LABEL_H: f32 = 16.;
const BAR_H: f32 = 24.;
const GAP: f32 = space::XXS;
const RESERVED_H: f32 = STATUS_H + VALUE_H + LABEL_H + 3. * GAP;

fn radial(height: f32, width: f32) -> bool {
    height >= RESERVED_H + 72. && width >= 180.
}

fn horizontal(
    pos: Option<f32>,
    low: Option<f32>,
    high: Option<f32>,
    color: u32,
    t: Tokens,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |b, _, win, _| {
            let w = f32::from(b.size.width) - 2. * space::XS;
            if w <= 0. {
                return;
            }
            let x = b.origin.x + px(space::XS);
            let y = b.origin.y;
            let coord = |f| x + px(w * f);
            let track_h = px(space::SM);
            win.paint_quad(fill(
                Bounds::new(point(x, y), size(px(w), track_h)),
                rgb(t.line),
            ));
            for (start, end) in [(Some(0.), low), (high, Some(1.))] {
                if let (Some(a), Some(z)) = (start, end) {
                    win.paint_quad(fill(
                        Bounds::new(point(coord(a), y), size(px(w * (z - a)), track_h)),
                        rgb(t.warn),
                    ));
                }
            }
            // A thin marker avoids concealing the displayed warning zones.
            if let Some(f) = pos {
                win.paint_quad(fill(
                    Bounds::new(
                        point(coord(f) - px(1.), y),
                        size(px(2.), px(space::SM + 2.)),
                    ),
                    rgb(color),
                ));
            }
            for i in 0..=8 {
                let tick = if i % 2 == 0 {
                    space::XS + 2.
                } else {
                    space::XXS + 2.
                };
                win.paint_quad(fill(
                    Bounds::new(
                        point(coord(i as f32 / 8.), y + track_h + px(space::XXS)),
                        size(px(space::HAIRLINE), px(tick)),
                    ),
                    rgb(t.ink_muted),
                ));
            }
        },
    )
    .w_full()
    .h(px(BAR_H))
}

fn semicircle(
    pos: Option<f32>,
    low: Option<f32>,
    high: Option<f32>,
    color: u32,
    t: Tokens,
    height: f32,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |b, _, win, _| {
            let r = (f32::from(b.size.width) * 0.40).min(f32::from(b.size.height) - 12.);
            if r < 24. {
                return;
            }
            let center = point(
                b.origin.x + b.size.width * 0.5,
                b.origin.y + b.size.height - px(4.),
            );
            let polar = |f: f32, radius: f32| {
                let a = std::f32::consts::PI * (1. - f);
                point(
                    center.x + px(radius * a.cos()),
                    center.y - px(radius * a.sin()),
                )
            };
            for (start, end, c) in [
                (Some(0.), Some(1.), t.line),
                (Some(0.), low, t.warn),
                (high, Some(1.), t.warn),
            ] {
                if let (Some(a), Some(z)) = (start, end) {
                    let mut arc = PathBuilder::stroke(px(space::SM));
                    arc.move_to(polar(a, r));
                    for i in 1..=64 {
                        arc.line_to(polar(a + (z - a) * i as f32 / 64., r));
                    }
                    if let Ok(path) = arc.build() {
                        win.paint_path(path, rgb(c));
                    }
                }
            }
            let mut ticks = PathBuilder::stroke(px(space::HAIRLINE));
            for i in 0..=8 {
                let f = i as f32 / 8.;
                ticks.move_to(polar(f, r - 7.));
                ticks.line_to(polar(f, r - if i % 2 == 0 { 15. } else { 11. }));
            }
            if let Ok(path) = ticks.build() {
                win.paint_path(path, rgb(t.ink_muted));
            }
            if let Some(f) = pos {
                let mut needle = PathBuilder::stroke(px(2.));
                needle.move_to(center);
                needle.line_to(polar(f, r - 18.));
                if let Ok(path) = needle.build() {
                    win.paint_path(path, rgb(color));
                }
            }
        },
    )
    .w_full()
    .h(px(height))
}

pub(super) fn render(
    value: Option<Value<'_>>,
    unit: &str,
    settings: &Settings,
    t: Tokens,
    en: bool,
    width: f32,
    height: f32,
) -> Div {
    let Some(range) = settings.range() else {
        return stack()
            .size_full()
            .items_center()
            .justify_center()
            .child(hint(word(en, "量程设置无效", "Invalid meter settings"), t));
    };
    let status = range.state(value);
    let color = status.color(t);
    let position = fields::numeric(value).and_then(|n| range.fraction(n));
    let low = range.low.and_then(|n| range.fraction(n));
    let high = range.high.and_then(|n| range.fraction(n));
    // Stable text slots + geometry solely determined from card dimensions.
    // No reflow on a missing, invalid or out-of-range sample.
    let mut body = stack()
        .w_full()
        .flex_none()
        .gap(px(GAP))
        .child(
            div()
                .w_full()
                .h(px(STATUS_H))
                .line_height(px(STATUS_H))
                .text_center()
                .text_size(px(crate::theme::typography::FONT_SIZE_SM))
                .text_color(rgb(color))
                .truncate()
                .child(status.label(en)),
        )
        .child(super::meter::inline_readout(
            value.filter(|v| fields::numeric(Some(*v)).is_some()),
            unit,
            "fixed-gauge-value",
            t,
            en,
            22.,
            width,
            VALUE_H,
        ));

    let drawable_height = (height - super::meter::readout_extra(width, unit, 22.)).max(0.);
    let mut end_padding = space::XS;
    if radial(drawable_height, width) {
        let arc_h = (drawable_height - RESERVED_H).min(width * 0.45 + 12.);
        end_padding = (width * 0.5 - (width * 0.4).min(arc_h - 12.)).max(space::XS);
        body = body.child(semicircle(position, low, high, color, t, arc_h));
    } else {
        body = body.child(horizontal(position, low, high, color, t));
    }
    body.child(
        row()
            .w_full()
            .h(px(LABEL_H))
            .line_height(px(LABEL_H))
            .px(px(end_padding))
            .justify_between()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(hint(format::compact(range.min), t).truncate()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_right()
                    .child(hint(format::compact(range.max), t).truncate()),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settings_validity_and_persistence() {
        let mut s = Settings::default();
        assert!(s.valid());
        s.warning_low = "20".into();
        s.warning_high = "80".into();
        assert!(s.valid());
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<Settings>(&json).unwrap(), s);
        s.warning_high = "10".into();
        assert!(!s.valid());
        s.warning_high = "Inf".into();
        assert!(!s.valid());
        s.warning_high.clear();
        s.min = "100".into();
        assert!(!s.valid());
        s.min = "-1e308".into();
        s.max = "1e308".into();
        assert!(!s.valid());
    }
    #[test]
    fn legacy_schema_and_visual_range_validation() {
        let json = r#"{"min":"0","max":"100","warning_low":"","warning_high":""}"#;
        let mut s: Settings = serde_json::from_str(json).unwrap();
        assert!(s.visual.is_none());
        assert_eq!(serde_json::to_string(&s).unwrap(), json);
        s.visual = Some(super::super::meter::Visual {
            zones: "10,120".into(),
            ..Default::default()
        });
        assert!(s.valid_for(false));
        assert!(!s.valid_for(true));
        s.visual.as_mut().unwrap().zones = "10,80".into();
        assert!(s.valid_for(true));
        assert_eq!(
            serde_json::from_str::<Settings>(&serde_json::to_string(&s).unwrap()).unwrap(),
            s
        );
    }
    #[test]
    fn status_and_geometry_distinguish_absence_invalid_and_out_of_range() {
        let s = Settings {
            warning_low: "20".into(),
            warning_high: "80".into(),
            ..Default::default()
        };
        let r = s.range().unwrap();
        assert_eq!(r.state(None), Status::Missing);
        assert_eq!(r.state(Some(Value::Text("0"))), Status::InvalidValue);
        assert_eq!(r.state(Some(Value::Number(f64::NAN))), Status::InvalidValue);
        assert_eq!(r.state(Some(Value::Signed(-1))), Status::BelowRange);
        assert_eq!(r.state(Some(Value::Unsigned(101))), Status::AboveRange);
        assert_eq!(r.state(Some(Value::Unsigned(20))), Status::LowWarning);
        assert_eq!(r.state(Some(Value::Number(80.))), Status::HighWarning);
        assert_eq!(r.state(Some(Value::Number(50.))), Status::InRange);
        assert_eq!(r.fraction(0.), Some(0.));
        assert_eq!(r.fraction(100.), Some(1.));
        assert_eq!(r.fraction(-1.), None);
        assert_eq!(r.fraction(101.), None);
        assert_eq!(r.fraction(f64::INFINITY), None);
        assert!(!radial(94., 320.));
        assert!(radial(180., 320.));
    }
}
