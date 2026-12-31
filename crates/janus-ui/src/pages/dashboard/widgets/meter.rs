//! Configurable geometry for the shared dashboard meter.
use super::*;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{Bounds, PathBuilder, canvas, fill, point, size};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Style {
    LegacyAdaptive,
    Ring,
    OpenArc,
    SegmentedBar,
    GoalRing,
    WideArc,
    SegmentedArc,
    BipolarBar,
    Capacity,
    DigitalBar,
    #[default]
    Needle,
    VerticalFill,
    Bullet,
}
impl Style {
    pub(crate) const ALL: [Self; 12] = [
        Self::Ring,
        Self::OpenArc,
        Self::SegmentedBar,
        Self::GoalRing,
        Self::WideArc,
        Self::SegmentedArc,
        Self::BipolarBar,
        Self::Capacity,
        Self::DigitalBar,
        Self::Needle,
        Self::VerticalFill,
        Self::Bullet,
    ];
    pub(crate) fn label(self, en: bool) -> &'static str {
        match self {
            Self::LegacyAdaptive => word(en, "传统自适应", "Legacy adaptive"),
            Self::Ring => word(en, "环形", "Ring"),
            Self::OpenArc => word(en, "区间弧", "Open arc"),
            Self::SegmentedBar => word(en, "分段条", "Segmented bar"),
            Self::GoalRing => word(en, "目标环", "Goal ring"),
            Self::WideArc => word(en, "宽弧", "Wide arc"),
            Self::SegmentedArc => word(en, "分段弧", "Segmented arc"),
            Self::BipolarBar => word(en, "双向条", "Bipolar bar"),
            Self::Capacity => word(en, "容量槽", "Capacity"),
            Self::DigitalBar => word(en, "数字条", "Digital bar"),
            Self::Needle => word(en, "指针", "Needle"),
            Self::VerticalFill => word(en, "竖直填充", "Vertical fill"),
            Self::Bullet => word(en, "容差条", "Bullet"),
        }
    }
    fn radial(self) -> bool {
        matches!(
            self,
            Self::Ring
                | Self::GoalRing
                | Self::OpenArc
                | Self::WideArc
                | Self::SegmentedArc
                | Self::Needle
        )
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Visual {
    pub(crate) style: Style,
    pub(crate) label: String,
    pub(crate) target: String,
    pub(crate) goal_base: String,
    pub(crate) auto_low: String,
    pub(crate) auto_high: String,
    pub(crate) segments: u8,
    pub(crate) zones: String,
    pub(crate) zone_colors: String,
    pub(crate) accent: Option<u32>,
    pub(crate) warning: Option<u32>,
}
impl Default for Visual {
    fn default() -> Self {
        Self {
            style: Style::default(),
            label: String::new(),
            target: String::new(),
            goal_base: "0".into(),
            auto_low: String::new(),
            auto_high: String::new(),
            segments: 12,
            zones: String::new(),
            zone_colors: String::new(),
            accent: None,
            warning: None,
        }
    }
}
impl Visual {
    pub(crate) fn valid(&self) -> bool {
        super::super::model::safe(&self.label)
            && self.target.len() <= 32
            && (self.target.trim().is_empty() || parse(&self.target).is_some())
            && self.goal_base.len() <= 32
            && parse(&self.goal_base).is_some()
            && [self.auto_low.as_str(), self.auto_high.as_str()]
                .into_iter()
                .all(|s| s.len() <= 32 && (s.trim().is_empty() || parse(s).is_some()))
            && !matches!((parse(&self.auto_low),parse(&self.auto_high)),(Some(a),Some(b)) if a>=b)
            && self.bands().is_some()
            && (2..=48).contains(&self.segments)
            && [self.accent, self.warning]
                .into_iter()
                .flatten()
                .all(|c| c <= 0xffffff)
    }
    // Bounded, explicit source-unit boundaries and optional one color per zone.
    pub(crate) fn bands(&self) -> Option<(Vec<f64>, Vec<Option<u32>>)> {
        if self.zones.len() > 1536 || self.zone_colors.len() > 384 {
            return None;
        }
        let bounds = if self.zones.trim().is_empty() {
            vec![]
        } else {
            self.zones
                .split(',')
                .map(parse)
                .collect::<Option<Vec<_>>>()?
        };
        if bounds.len() > 47 || bounds.windows(2).any(|x| x[0] >= x[1]) {
            return None;
        }
        let colors = if self.zone_colors.trim().is_empty() {
            vec![]
        } else {
            self.zone_colors
                .split(',')
                .map(|s| {
                    let s = s.trim();
                    if s.eq_ignore_ascii_case("auto") || s.is_empty() {
                        Some(None)
                    } else {
                        let s = s.strip_prefix('#').unwrap_or(s);
                        (s.len() == 6)
                            .then(|| u32::from_str_radix(s, 16).ok().map(Some))
                            .flatten()
                    }
                })
                .collect::<Option<Vec<_>>>()?
        };
        if !colors.is_empty() && (bounds.is_empty() || colors.len() != bounds.len() + 1) {
            return None;
        }
        Some((bounds, colors))
    }
    // Editing the boundaries leaves previously chosen colours in their ordinal
    // slots, drops removed slots, and lets new slots follow the theme.
    pub(crate) fn set_boundaries(&mut self, text: &str) -> bool {
        let Some((_, colors)) = self.bands() else {
            return false;
        };
        let mut next = self.clone();
        next.zones = text.trim().into();
        next.zone_colors.clear();
        let Some((bounds, _)) = next.bands() else {
            return false;
        };
        if !bounds.is_empty() {
            let mut colors = colors;
            colors.resize(bounds.len() + 1, None);
            if !next.set_band_colors(colors) {
                return false;
            }
        }
        *self = next;
        true
    }
    pub(crate) fn set_band_colors(&mut self, colors: Vec<Option<u32>>) -> bool {
        let Some((bounds, _)) = self.bands() else {
            return false;
        };
        if !colors.is_empty()
            && (bounds.is_empty()
                || colors.len() != bounds.len() + 1
                || colors.iter().flatten().any(|c| *c > 0xffffff))
        {
            return false;
        }
        self.zone_colors = if colors.iter().all(Option::is_none) {
            String::new()
        } else {
            colors
                .into_iter()
                .map(|c| {
                    c.map(|n| format!("#{n:06X}"))
                        .unwrap_or_else(|| "auto".into())
                })
                .collect::<Vec<_>>()
                .join(",")
        };
        true
    }
    pub(crate) fn set_band_color(&mut self, index: usize, color: Option<u32>) -> bool {
        let Some((bounds, mut colors)) = self.bands() else {
            return false;
        };
        if bounds.is_empty() || index > bounds.len() {
            return false;
        }
        colors.resize(bounds.len() + 1, None);
        colors[index] = color;
        self.set_band_colors(colors)
    }
}
fn parse(s: &str) -> Option<f64> {
    s.trim().parse::<f64>().ok().filter(|n| n.is_finite())
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Meter {
    span: Option<(f64, f64)>,
    pos: Option<f32>,
    low: Option<f32>,
    high: Option<f32>,
    target: Option<f32>,
    zero: Option<f32>,
    state: State,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Missing,
    Invalid,
    Constant,
    Below,
    Above,
    WarnLow,
    WarnHigh,
    Normal,
}
impl State {
    fn label(self, en: bool) -> &'static str {
        match self {
            Self::Missing => word(en, "缺测", "Missing"),
            Self::Invalid => word(en, "无效数值", "Invalid value"),
            Self::Constant => word(en, "观测值恒定", "Constant observed value"),
            Self::Below => word(en, "↓ 低于量程", "↓ Below range"),
            Self::Above => word(en, "↑ 超出量程", "↑ Above range"),
            Self::WarnLow => word(en, "低值预警", "Low warning"),
            Self::WarnHigh => word(en, "高值预警", "High warning"),
            Self::Normal => "",
        }
    }
    fn color(self, t: Tokens, v: &Visual) -> u32 {
        match self {
            Self::Below | Self::Above => t.danger,
            Self::WarnLow | Self::WarnHigh => v.warning.unwrap_or(t.warn),
            Self::Missing | Self::Invalid | Self::Constant => t.ink_muted,
            Self::Normal => v.accent.unwrap_or(t.accent),
        }
    }
}
fn meter(
    span: Option<(f64, f64)>,
    latest: Option<Value<'_>>,
    low: Option<f64>,
    high: Option<f64>,
    target: Option<f64>,
) -> Meter {
    let n = fields::numeric(latest);
    let fraction = |v: f64| {
        span.and_then(|(l, h)| {
            if l < h && (l..=h).contains(&v) {
                fields::normalized(v, l, h)
            } else {
                None
            }
        })
    };
    let state = match (latest, n, span) {
        (None, _, _) => State::Missing,
        (_, None, _) => State::Invalid,
        (_, Some(v), Some((l, _))) if v < l => State::Below,
        (_, Some(v), Some((_, h))) if v > h => State::Above,
        (_, Some(v), _) if low.is_some_and(|x| v <= x) => State::WarnLow,
        (_, Some(v), _) if high.is_some_and(|x| v >= x) => State::WarnHigh,
        (_, _, Some((l, h))) if l == h => State::Constant,
        _ => State::Normal,
    };
    Meter {
        span,
        pos: n.and_then(fraction),
        low: low.and_then(fraction),
        high: high.and_then(fraction),
        target: target.and_then(fraction),
        zero: fraction(0.),
        state,
    }
}
// Goal progress is relative to the explicit baseline/target, never to the
// observed or fixed display range. Both increasing and decreasing goals work.
fn goal_fraction(n: Option<f64>, baseline: Option<f64>, target: Option<f64>) -> Option<f32> {
    let (n, b, z) = (n?, baseline?, target?);
    if b == z {
        return None;
    }
    if z > b {
        if n <= b {
            Some(0.)
        } else if n >= z {
            Some(1.)
        } else {
            fields::normalized(n, b, z)
        }
    } else if n >= b {
        Some(0.)
    } else if n <= z {
        Some(1.)
    } else {
        fields::normalized(n, z, b).map(|f| 1. - f)
    }
}

// A nearly-empty progress arc can disappear at its valid minimum. Mark the
// true position, without changing the filled fraction or inventing a range.
fn minimum_marker(m: Meter) -> Option<f32> {
    m.pos.filter(|f| (0. ..=0.02).contains(f))
}
fn meter_status(m: Meter, fixed: bool, en: bool) -> String {
    let state = m.state.label(en);
    if !fixed && m.state == State::Normal {
        word(en, "自动量程（观测）", "Auto range (observed)").into()
    } else if !fixed
        && matches!(m.state, State::WarnLow | State::WarnHigh)
        && m.span.is_some_and(|(a, b)| a == b)
    {
        format!("{} · {}", state, State::Constant.label(en))
    } else {
        state.into()
    }
}
fn visible_bands(v: &Visual, m: Meter, t: Tokens) -> Vec<(f32, f32, u32)> {
    let (Some((lo, hi)), Some((bounds, colors))) = (m.span, v.bands()) else {
        return vec![];
    };
    if bounds.is_empty() || lo >= hi {
        return vec![];
    }
    let palette = t.chart_colors();
    let mut result = vec![];
    for i in 0..=bounds.len() {
        let a = if i == 0 { lo } else { bounds[i - 1].max(lo) };
        let z = if i == bounds.len() {
            hi
        } else {
            bounds[i].min(hi)
        };
        if a < z {
            let c = colors
                .get(i)
                .copied()
                .flatten()
                .unwrap_or(palette[i % palette.len()]);
            if let (Some(a), Some(z)) =
                (fields::normalized(a, lo, hi), fields::normalized(z, lo, hi))
            {
                result.push((a, z, c));
            }
        }
    }
    result
}
// Unit width depends only on the label and available card space, never on
// the current reading. Conservative glyph estimates let the text renderer
// display normal engineering units in full without measuring every frame.
fn unit_width_hint(unit: &str) -> f32 {
    if unit.is_empty() {
        return 0.;
    }
    let em = unit
        .chars()
        .map(|c| match c {
            'i' | 'l' | 'I' | '1' | ' ' | '.' | ',' | ':' | ';' => 0.45,
            'm' | 'w' | 'M' | 'W' | '@' | '%' => 0.96,
            c if c.is_ascii_uppercase() => 0.84,
            c if c.is_ascii_lowercase() || c.is_ascii_digit() => 0.70,
            c if c.is_ascii() => 0.65,
            _ => 1.10,
        })
        .sum::<f32>();
    em * crate::theme::typography::FONT_SIZE_SM + space::XS
}
const UNIT_LINE_H: f32 = 16.;
#[derive(Clone, Copy, Debug, PartialEq)]
struct ReadoutGeometry {
    number_x: f32,
    number_w: f32,
    unit_x: f32,
    unit_w: f32,
    unit_below: bool,
}
fn readout_geometry(width: f32, unit: &str, font: f32) -> ReadoutGeometry {
    let width = width.max(0.);
    let number_w = width.min(font * 5.5);
    let number_x = (width - number_w) * 0.5;
    if unit.is_empty() {
        return ReadoutGeometry {
            number_x,
            number_w,
            unit_x: 0.,
            unit_w: 0.,
            unit_below: false,
        };
    }
    let right_x = (number_x + number_w + space::XS).min(width);
    let desired = unit_width_hint(unit);
    let right_room = (width - right_x).max(0.);
    // Numeric anchor is fixed; if the right-hand unit does not fit, it gets
    // a separate line instead of pushing the number left or overlapping it.
    let unit_below = desired > right_room;
    let unit_w = desired.min(if unit_below { width } else { right_room });
    let unit_x = if unit_below {
        (width - unit_w) * 0.5
    } else {
        right_x
    };
    ReadoutGeometry {
        number_x,
        number_w,
        unit_x,
        unit_w,
        unit_below,
    }
}
fn constrained_readout_geometry(
    width: f32,
    unit: &str,
    font: f32,
    allow_below: bool,
) -> ReadoutGeometry {
    let mut g = readout_geometry(width, unit, font);
    if g.unit_below && !allow_below {
        g.unit_below = false;
        g.unit_x = (g.number_x + g.number_w + space::XS).min(width.max(0.));
        g.unit_w = unit_width_hint(unit).min((width - g.unit_x).max(0.));
    }
    g
}
pub(super) fn readout_extra(width: f32, unit: &str, font: f32) -> f32 {
    if readout_geometry(width, unit, font).unit_below {
        UNIT_LINE_H + space::XS
    } else {
        0.
    }
}
fn unit_text(
    unit: &str,
    key: impl Into<gpui_kit::ElementId>,
    t: Tokens,
    width: f32,
    center: bool,
) -> Div {
    div().w(px(width)).child(
        hint(unit.to_owned(), t)
            .w_full()
            .min_w_0()
            .flex_none()
            .truncate()
            .when(center, |d| d.text_center())
            .when(!center, |d| d.text_left())
            .id(key)
            .tooltip({
                let unit = unit.to_owned();
                move |win, cx| Tooltip::new(unit.clone()).build(win, cx)
            }),
    )
}
pub(super) fn inline_readout(
    value: Option<Value<'_>>,
    unit: &str,
    key: &'static str,
    t: Tokens,
    en: bool,
    font: f32,
    width: f32,
    base_h: f32,
) -> Div {
    inline_readout_with_geometry(value, unit, key, t, en, font, width, base_h, true)
}
fn inline_readout_with_geometry(
    value: Option<Value<'_>>,
    unit: &str,
    key: &'static str,
    t: Tokens,
    en: bool,
    font: f32,
    width: f32,
    base_h: f32,
    allow_below: bool,
) -> Div {
    let g = constrained_readout_geometry(width, unit, font, allow_below);
    let number = row()
        .w_full()
        .h(px(base_h))
        .relative()
        .justify_center()
        .items_center()
        .flex_none()
        .child(
            div()
                .w(px(g.number_w))
                .min_w_0()
                .flex_none()
                .text_center()
                .child(format::value(value, key, t, en, font)),
        )
        .when(!unit.is_empty() && !g.unit_below, |d| {
            d.child(
                div()
                    .absolute()
                    .left(px(g.unit_x))
                    .top(px(((base_h - UNIT_LINE_H) * 0.5).max(0.)))
                    .h(px(UNIT_LINE_H))
                    .child(unit_text(unit, format!("{key}-unit"), t, g.unit_w, false)),
            )
        });
    stack()
        .w_full()
        .flex_none()
        .items_center()
        .gap(px(space::XS))
        .h(px(base_h
            + if g.unit_below {
                UNIT_LINE_H + space::XS
            } else {
                0.
            }))
        .child(number)
        .when(g.unit_below, |d| {
            d.child(unit_text(unit, format!("{key}-unit"), t, g.unit_w, true).h(px(UNIT_LINE_H)))
        })
}
fn center_readout_width(graph_width: f32, drawing_h: f32) -> f32 {
    ((drawing_h - SCALE_LABEL_H - 3.).max(0.).min(graph_width) * 0.42)
        .max(56.)
        .min(graph_width)
}
fn can_center_readout(style: Style, width: f32, height: f32) -> bool {
    matches!(
        style,
        Style::Ring | Style::GoalRing | Style::OpenArc | Style::SegmentedArc | Style::WideArc
    ) && width >= 180.
        && height >= 176.
}
fn center_unit_outside(unit: &str, graph_width: f32, drawing_h: f32) -> bool {
    unit_width_hint(unit) > center_readout_width(graph_width, drawing_h.min(240.))
}
const SCALE_LABEL_H: f32 = 16.;
#[derive(Clone, Copy, Debug)]
struct ArcScale {
    cx: f32,
    cy: f32,
    r: f32,
    start: f32,
    sweep: f32,
    labels: bool,
    full: bool,
}
impl ArcScale {
    fn polar(self, f: f32, r: f32) -> (f32, f32) {
        let a = (self.start + self.sweep * f).to_radians();
        (self.cx + a.cos() * r, self.cy + a.sin() * r)
    }
}
#[derive(Clone, Copy, Debug)]
struct VerticalScale {
    x: f32,
    w: f32,
    top: f32,
    bottom: f32,
    label_x: f32,
    label_w: f32,
}
impl VerticalScale {
    fn y(self, f: f32) -> f32 {
        self.bottom - (self.bottom - self.top) * f
    }
    fn ticks(self) -> &'static [f32] {
        if self.bottom - self.top >= 112. {
            &[0., 0.25, 0.5, 0.75, 1.]
        } else if self.bottom - self.top >= 44. {
            &[0., 0.5, 1.]
        } else {
            &[0., 1.]
        }
    }
}
#[derive(Clone, Copy, Debug)]
struct BarScale {
    x: f32,
    w: f32,
    y: f32,
    h: f32,
    labels: bool,
}
impl BarScale {
    fn pos(self, f: f32) -> f32 {
        self.x + self.w * f
    }
}
#[derive(Clone, Copy, Debug)]
enum MeterShape {
    Arc(ArcScale),
    Vertical(VerticalScale),
    Bar(BarScale),
}
fn meter_shape(style: Style, w: f32, h: f32) -> MeterShape {
    if style.radial() && h >= 54. && w >= 70. {
        let full = matches!(style, Style::Ring | Style::GoalRing);
        let wide = style == Style::WideArc;
        let labels = h >= 54.;
        let dh = (h - if labels { SCALE_LABEL_H + 3. } else { 0. }).max(12.);
        let r = if full {
            w.min(dh) * 0.38
        } else {
            (w * 0.42).min(dh * if wide { 0.72 } else { 0.43 })
        }
        .max(4.);
        MeterShape::Arc(ArcScale {
            cx: w * 0.5,
            cy: if wide { dh * 0.84 } else { dh * 0.49 },
            r,
            start: if full {
                -90.
            } else if wide {
                180.
            } else {
                135.
            },
            sweep: if full {
                360.
            } else if wide {
                180.
            } else {
                270.
            },
            labels,
            full,
        })
    } else if style == Style::VerticalFill && h >= 44. && w >= 70. {
        let tw = (w * 0.18).clamp(12., 38.);
        let x = w * 0.38 - tw * 0.5;
        let label_x = (x + tw + 13.).min(w);
        MeterShape::Vertical(VerticalScale {
            x,
            w: tw,
            top: 9.,
            bottom: h - 9.,
            label_x,
            label_w: (w - label_x).max(0.),
        })
    } else {
        let labels = h >= 36. && w >= 36.;
        let plot = (h - if labels { SCALE_LABEL_H + 2. } else { 0. }).max(0.);
        let th = if style == Style::DigitalBar {
            (plot * 0.18).clamp(4., 10.)
        } else {
            (plot * 0.46).clamp(8., 30.)
        };
        MeterShape::Bar(BarScale {
            x: 8.,
            w: (w - 16.).max(0.),
            y: (plot - th) * 0.5,
            h: th,
            labels,
        })
    }
}
#[derive(Clone, Copy, Debug)]
struct ScaleLabel {
    x: f32,
    y: f32,
    w: f32,
    value: f64,
    align: ScaleAlignment,
}
#[derive(Clone, Copy, Debug)]
enum ScaleAlignment {
    Left,
    Center,
    Right,
}
fn range_value(span: (f64, f64), fraction: f32) -> f64 {
    let (a, b) = span;
    if fraction <= 0. {
        return a;
    }
    if fraction >= 1. {
        return b;
    }
    let f = f64::from(fraction);
    let span = b - a;
    let n = if span.is_finite() {
        a + span * f
    } else {
        a * (1. - f) + b * f
    };
    n.clamp(a, b)
}
fn scale_labels(
    shape: MeterShape,
    span: Option<(f64, f64)>,
    width: f32,
    height: f32,
) -> Vec<ScaleLabel> {
    let Some(span) = span else {
        return vec![];
    };
    match shape {
        MeterShape::Vertical(s) => s
            .ticks()
            .iter()
            .map(|&f| ScaleLabel {
                x: s.label_x,
                y: (s.y(f) - SCALE_LABEL_H * 0.5).clamp(0., (height - SCALE_LABEL_H).max(0.)),
                w: s.label_w,
                value: range_value(span, f),
                align: ScaleAlignment::Left,
            })
            .collect(),
        MeterShape::Arc(s) if s.labels => {
            // Full circles share min/max at the zero meridian. Readable
            // endpoints sit below the corresponding left/right visual edge.
            // Open/wide arcs instead use their actual angular endpoints.
            let (l, r, y) = if s.full {
                (s.cx - s.r, s.cx + s.r, s.cy + s.r)
            } else {
                let a = s.polar(0., s.r);
                let b = s.polar(1., s.r);
                (a.0, b.0, a.1.max(b.1))
            };
            let lw = (width * 0.25)
                .min((r - l).abs() * 0.45)
                .max(8.)
                .min(width * 0.5);
            let y = (y + 5.).min((height - SCALE_LABEL_H).max(0.));
            let desired_l = unit_width_hint(&format::compact(span.0));
            let desired_r = unit_width_hint(&format::compact(span.1));
            // The radius is constrained by height, not necessarily width.
            // In a short, wide card, borrow the otherwise unused horizontal
            // space outward from each endpoint instead of truncating them.
            if lw < desired_l.max(desired_r) {
                let gap = 4.;
                let le = (l - gap).max(0.);
                let rs = (r + gap).min(width);
                let (lx, lwidth, rx, rwidth) = if le >= desired_l && width - rs >= desired_r {
                    (le - desired_l, desired_l, rs, desired_r)
                } else {
                    // A genuinely narrow card may not have room outward.
                    // The two disjoint half-width regions keep labels
                    // legible for as long as possible and never overlap.
                    let mid = ((l + r) * 0.5).clamp(0., width);
                    let le = mid - gap * 0.5;
                    let rs = mid + gap * 0.5;
                    let lwidth = desired_l.min(le.max(0.));
                    let rwidth = desired_r.min((width - rs).max(0.));
                    ((le - lwidth).max(0.), lwidth, rs.min(width), rwidth)
                };
                return vec![
                    ScaleLabel {
                        x: lx,
                        y,
                        w: lwidth,
                        value: span.0,
                        align: ScaleAlignment::Right,
                    },
                    ScaleLabel {
                        x: rx,
                        y,
                        w: rwidth,
                        value: span.1,
                        align: ScaleAlignment::Left,
                    },
                ];
            }
            vec![
                ScaleLabel {
                    x: (l - lw * 0.5).clamp(0., (width - lw).max(0.)),
                    y,
                    w: lw,
                    value: span.0,
                    align: ScaleAlignment::Center,
                },
                ScaleLabel {
                    x: (r - lw * 0.5).clamp(0., (width - lw).max(0.)),
                    y,
                    w: lw,
                    value: span.1,
                    align: ScaleAlignment::Center,
                },
            ]
        }
        MeterShape::Bar(s) if s.labels => {
            let lw = s.w * 0.46;
            let y = (s.y + s.h + 3.).min((height - SCALE_LABEL_H).max(0.));
            vec![
                ScaleLabel {
                    x: s.x,
                    y,
                    w: lw,
                    value: span.0,
                    align: ScaleAlignment::Left,
                },
                ScaleLabel {
                    x: s.x + s.w - lw,
                    y,
                    w: lw,
                    value: span.1,
                    align: ScaleAlignment::Right,
                },
            ]
        }
        _ => vec![],
    }
}
// All rows participate in one explicit height budget. The status row has
// reserved height even for a normal sample, so warning transitions never
// change placement. Optional rows yield before the actual reading/status.
#[derive(Clone, Copy, Debug)]
struct MeterSpace {
    label_h: f32,
    value_h: f32,
    outside_unit_h: f32,
    caption_h: f32,
    endpoint_h: f32,
    status_h: f32,
    drawing_h: f32,
    used: f32,
    base_value_h: f32,
    allow_below: bool,
    bottom_h: f32,
}
fn rows_height(rows: &[f32]) -> f32 {
    let active = rows.iter().filter(|h| **h > 0.).count();
    rows.iter().sum::<f32>() + space::XS * active.saturating_sub(1) as f32
}
fn fit_meter_space(
    height: f32,
    width: f32,
    font: f32,
    centered: bool,
    outside_unit: bool,
    has_label: bool,
    goal: bool,
    radial: bool,
    unit: &str,
) -> MeterSpace {
    let status_h = if width >= 134. { 20. } else { 32. };
    let base_value_h = if height < 110. { 28. } else { 30. };
    let allow_below = height >= base_value_h + status_h + UNIT_LINE_H + space::XS * 2.;
    let value_h = if centered {
        0.
    } else {
        base_value_h
            + if allow_below {
                readout_extra(width, unit, font)
            } else {
                0.
            }
    };
    let outside_unit_h = if outside_unit { UNIT_LINE_H } else { 0. };
    let mut label_h = if has_label { 18. } else { 0. };
    let mut caption_h = if goal { 16. } else { 0. };
    // Scale labels are embedded at the actual drawing coordinates. No
    // detached endpoint row consumes extra space or appears at card edges.
    let endpoint_h = 0.;
    let min_graph = if centered { 54. } else { 18. };
    let mandatory = rows_height(&[value_h, outside_unit_h, status_h]);
    let bottom_h = (height - mandatory).max(0.).min(space::XS);
    let usable = (height - bottom_h).max(0.);
    let remaining = |l, c| {
        usable - rows_height(&[l, value_h, outside_unit_h, c, status_h, min_graph]) + min_graph
    };
    if remaining(label_h, caption_h) < min_graph {
        label_h = 0.;
    }
    if remaining(label_h, caption_h) < min_graph {
        caption_h = 0.;
    }
    let free = remaining(label_h, caption_h);
    let drawing_h = if free >= min_graph {
        free.min(if radial { 240. } else { 56. })
    } else {
        0.
    };
    let used = rows_height(&[
        label_h,
        value_h,
        drawing_h,
        outside_unit_h,
        caption_h,
        status_h,
    ]) + bottom_h;
    MeterSpace {
        label_h,
        value_h,
        outside_unit_h,
        caption_h,
        endpoint_h,
        status_h,
        drawing_h,
        used,
        base_value_h,
        allow_below,
        bottom_h,
    }
}
fn compact_meter_status(m: Meter, fixed: bool, en: bool, width: f32) -> String {
    if width >= 180. {
        return meter_status(m, fixed, en);
    }
    if !fixed && m.state == State::Normal {
        return word(en, "自动量程（观测）", "Auto (observed)").into();
    }
    if !fixed && m.span.is_some_and(|(a, b)| a == b) {
        return match m.state {
            State::WarnLow => word(en, "恒定 · 低值预警", "Constant · low warn").into(),
            State::WarnHigh => word(en, "恒定 · 高值预警", "Constant · high warn").into(),
            State::Constant => word(en, "观测值恒定", "Constant range").into(),
            _ => meter_status(m, fixed, en),
        };
    }
    meter_status(m, fixed, en)
}
pub(super) fn render(
    p: &VecDeque<Point<'_>>,
    unit: &str,
    settings: &FixedGaugeSettings,
    fixed: bool,
    t: Tokens,
    en: bool,
    width: f32,
    height: f32,
) -> Div {
    let visual = settings.visual.clone().unwrap_or_default();
    if !settings.valid_for(fixed) {
        return stack()
            .size_full()
            .items_center()
            .justify_center()
            .child(hint(word(en, "量程设置无效", "Invalid meter settings"), t));
    }
    let current = p.back().and_then(|p| p.value);
    let observed = fields::gauge(p.iter().map(|p| fields::numeric(p.value)));
    let span = if fixed {
        parse(&settings.min).zip(parse(&settings.max))
    } else {
        observed.stats.values.as_ref().map(|s| (s.min, s.max))
    };
    let m = meter(
        span,
        current,
        parse(if fixed {
            &settings.warning_low
        } else {
            &visual.auto_low
        }),
        parse(if fixed {
            &settings.warning_high
        } else {
            &visual.auto_high
        }),
        parse(&visual.target),
    );
    let color = m.state.color(t, &visual);
    let goal = goal_fraction(
        fields::numeric(current),
        parse(&visual.goal_base),
        parse(&visual.target),
    );
    let goal_caption = if visual.style == Style::GoalRing {
        parse(&visual.target)
            .map(|target| format!("{} {}", word(en, "目标", "Goal"), format::compact(target)))
    } else {
        None
    };
    let style = visual.style;
    let graph_width = width.min(match style {
        Style::Ring | Style::GoalRing | Style::Needle | Style::SegmentedArc | Style::OpenArc => {
            320.
        }
        Style::WideArc => 430.,
        Style::VerticalFill => 220.,
        Style::Capacity => 340.,
        _ => 440.,
    });
    let centered = can_center_readout(style, width, height);
    let font = if style == Style::DigitalBar { 28. } else { 24. };
    let estimated_graph = (height
        - 20.
        - 16.
        - if visual.label.is_empty() { 0. } else { 18. }
        - if goal_caption.is_some() { 16. } else { 0. }
        - space::XS * 4.)
        .max(0.);
    let outside_unit = centered && center_unit_outside(unit, graph_width, estimated_graph);
    let layout = fit_meter_space(
        height,
        width,
        font,
        centered,
        outside_unit,
        !visual.label.is_empty(),
        goal_caption.is_some(),
        style.radial() || style == Style::VerticalFill,
        unit,
    );
    let MeterSpace {
        label_h,
        value_h: _,
        outside_unit_h,
        caption_h,
        endpoint_h: _,
        status_h,
        drawing_h,
        used,
        base_value_h,
        allow_below,
        bottom_h,
    } = layout;
    let zones = visible_bands(&visual, m, t);
    let design = visual.clone();
    let paint = canvas(
        |_, _, _| (),
        move |b, _, win, _| {
            let w = f32::from(b.size.width);
            let h = f32::from(b.size.height);
            if w < 18. || h < 18. {
                return;
            }
            let rect = |x: f32, y: f32, w: f32, h: f32| {
                Bounds::new(
                    point(b.origin.x + px(x), b.origin.y + px(y)),
                    size(px(w.max(0.)), px(h.max(0.))),
                )
            };
            let coord = |x: f32, y: f32| point(b.origin.x + px(x), b.origin.y + px(y));
            let accent = design.accent.unwrap_or(t.accent);
            let warning = design.warning.unwrap_or(t.warn);
            let paint_rect =
                |win: &mut gpui_kit::Window, x: f32, y: f32, w: f32, h: f32, c: u32| {
                    if w > 0. && h > 0. {
                        win.paint_quad(fill(rect(x, y, w, h), rgb(c)).corner_radii(px(3.)));
                    }
                };
            let stroke =
                |win: &mut gpui_kit::Window, pairs: &[(f32, f32)], thickness: f32, c: u32| {
                    if pairs.len() < 2 {
                        return;
                    }
                    let mut line = PathBuilder::stroke(px(thickness.max(1.)));
                    line.move_to(coord(pairs[0].0, pairs[0].1));
                    for &(x, y) in &pairs[1..] {
                        line.line_to(coord(x, y));
                    }
                    if let Ok(path) = line.build() {
                        win.paint_path(path, rgb(c));
                    }
                };
            let band = |f: f32| {
                if m.low.is_some_and(|l| f < l) || m.high.is_some_and(|r| f > r) {
                    warning
                } else {
                    accent
                }
            };
            let shape = meter_shape(style, w, h);
            if let MeterShape::Arc(scale) = shape {
                let (cx, cy, r) = (scale.cx, scale.cy, scale.r);
                let thick = (r * 0.16).clamp(4., 12.);
                let polar = |f: f32, r: f32| scale.polar(f, r);
                let arc =
                    |win: &mut gpui_kit::Window, a: f32, z: f32, r: f32, thick: f32, c: u32| {
                        if z <= a || r <= 0. {
                            return;
                        }
                        let count = ((z - a) * 80.).ceil().max(2.) as usize;
                        let points = (0..=count)
                            .map(|i| polar(a + (z - a) * i as f32 / count as f32, r))
                            .collect::<Vec<_>>();
                        stroke(win, &points, thick, c);
                    };
                let marker = |win: &mut gpui_kit::Window, f: f32, c: u32| {
                    stroke(
                        win,
                        &[polar(f, r - thick * 0.85), polar(f, r + thick * 0.85)],
                        2.,
                        c,
                    )
                };
                if style == Style::SegmentedArc && !zones.is_empty() {
                    for &(a, z, c) in &zones {
                        let gap = ((z - a) * 0.1).min(0.008);
                        let z = z - gap;
                        arc(win, a, z, r, thick, ui::mix_rgb(t.line, c, 35));
                        if let Some(f) = m.pos {
                            arc(win, a, z.min(f), r, thick, c);
                        }
                    }
                } else if style == Style::SegmentedArc {
                    let n = f32::from(design.segments);
                    for i in 0..design.segments {
                        let a = f32::from(i) / n;
                        let z = (f32::from(i) + 0.76) / n;
                        arc(win, a, z, r, thick, t.line);
                        if let Some(f) = m.pos {
                            arc(win, a, z.min(f), r, thick, band((a + z) * 0.5));
                        }
                    }
                } else {
                    arc(win, 0., 1., r, thick, t.line);
                    if matches!(style, Style::OpenArc | Style::Needle) {
                        if let Some(f) = m.low {
                            arc(win, 0., f, r, thick, warning);
                        }
                        if let Some(f) = m.high {
                            arc(win, f, 1., r, thick, warning);
                        }
                        if let Some(f) = m.pos {
                            marker(win, f, color);
                        }
                    } else if let Some(f) = m.pos {
                        arc(win, 0., f, r, thick, color);
                    }
                }
                if style == Style::GoalRing {
                    let inner = (r - thick * 1.5).max(3.);
                    if let Some(f) = goal {
                        arc(win, 0., 1., inner, thick * 0.50, t.line);
                        arc(win, 0., f, inner, thick * 0.50, color);
                    }
                }
                if style == Style::Needle {
                    for i in 0..=8 {
                        let f = i as f32 / 8.;
                        stroke(
                            win,
                            &[
                                polar(f, r - thick - 2.),
                                polar(f, r - thick - if i % 2 == 0 { 8. } else { 5. }),
                            ],
                            1.,
                            t.ink_muted,
                        );
                    }
                    if let Some(f) = m.pos {
                        stroke(win, &[(cx, cy), polar(f, r - thick - 3.)], 2.5, color);
                    }
                }
                for (f, c) in [(m.low, warning), (m.high, warning), (m.target, t.ink)] {
                    if let Some(f) = f {
                        marker(win, f, c);
                    }
                }
                if matches!(
                    style,
                    Style::Ring | Style::GoalRing | Style::WideArc | Style::SegmentedArc
                ) && let Some(f) = minimum_marker(m)
                {
                    let (x, y) = polar(f, r);
                    let radius = 4.5;
                    // A point is an exact position indicator, not a nonzero arc.
                    paint_rect(win, x - radius, y - radius, radius * 2., radius * 2., t.ink);
                    paint_rect(
                        win,
                        x - (radius - 1.5),
                        y - (radius - 1.5),
                        (radius - 1.5) * 2.,
                        (radius - 1.5) * 2.,
                        color,
                    );
                }
            } else if let MeterShape::Vertical(scale) = shape {
                let (x, tw, y) = (scale.x, scale.w, scale.top);
                let th = scale.bottom - scale.top;
                paint_rect(win, x, y, tw, th, t.line);
                if let Some(f) = m.pos {
                    paint_rect(win, x, scale.y(f), tw, scale.bottom - scale.y(f), color);
                }
                for &f in scale.ticks() {
                    let yy = scale.y(f);
                    stroke(
                        win,
                        &[(x + tw + 4., yy), (x + tw + 10., yy)],
                        1.,
                        t.ink_muted,
                    );
                }
                for (f, c) in [
                    (m.low, warning),
                    (m.high, warning),
                    (m.target, t.ink),
                    (m.zero.filter(|f| *f > 0. && *f < 1.), t.ink_muted),
                ] {
                    if let Some(f) = f {
                        let yy = scale.y(f);
                        stroke(win, &[(x - 3., yy), (x + tw + 3., yy)], 2., c);
                    }
                }
            } else if let MeterShape::Bar(scale) = shape {
                let (x, tw, y, th) = (scale.x, scale.w, scale.y, scale.h);
                let cap = style == Style::Capacity;
                let bars = matches!(
                    style,
                    Style::SegmentedBar | Style::DigitalBar | Style::SegmentedArc
                );
                let cx = |f: f32| scale.pos(f);
                if cap {
                    paint_rect(win, x - 3., y - 3., tw + 6., th + 6., t.ink_muted);
                    paint_rect(win, x + tw + 3., y + th * 0.25, 3., th * 0.5, t.ink_muted);
                }
                paint_rect(win, x, y, tw, th, t.line);
                if bars && !zones.is_empty() && style != Style::DigitalBar {
                    for &(a, z, c) in &zones {
                        let width = (tw * (z - a) - 1.).max(0.);
                        paint_rect(win, cx(a), y, width, th, ui::mix_rgb(t.line, c, 35));
                        if let Some(f) = m.pos {
                            paint_rect(win, cx(a), y, (tw * (f - a)).clamp(0., width), th, c);
                        }
                    }
                } else if bars {
                    let n = f32::from(design.segments);
                    let gap = (tw / n * 0.19).clamp(1., 3.);
                    for i in 0..design.segments {
                        let a = f32::from(i) / n;
                        let z = (f32::from(i) + 1.) / n;
                        let sw = (tw / n - gap).max(0.);
                        paint_rect(win, cx(a), y, sw, th, t.surface);
                        if let Some(f) = m.pos {
                            paint_rect(
                                win,
                                cx(a),
                                y,
                                (tw * (f.min(z) - a)).clamp(0., sw),
                                th,
                                band((a + z) * 0.5),
                            );
                        }
                    }
                } else if style == Style::BipolarBar {
                    if let Some(z) = m.zero {
                        if let Some(f) = m.pos {
                            paint_rect(
                                win,
                                cx(z.min(f)),
                                y,
                                tw * (f - z).abs(),
                                th,
                                if f < z && m.state == State::Normal {
                                    t.chart_colors()[3]
                                } else {
                                    color
                                },
                            );
                        }
                        stroke(win, &[(cx(z), y - 4.), (cx(z), y + th + 4.)], 1.5, t.ink);
                    } else if let Some(f) = m.pos {
                        paint_rect(win, x, y, tw * f, th, color);
                    }
                } else if style == Style::Bullet || style == Style::OpenArc {
                    if let Some(f) = m.low {
                        paint_rect(win, x, y, tw * f, th, warning);
                    }
                    if let Some(f) = m.high {
                        paint_rect(win, cx(f), y, tw * (1. - f), th, warning);
                    }
                    if let Some(f) = m.pos {
                        paint_rect(win, x, y + th * 0.25, tw * f, th * 0.5, color);
                    }
                } else if let Some(f) = m.pos {
                    paint_rect(win, x, y, tw * f, th, color);
                }
                if style == Style::GoalRing {
                    if let Some(f) = goal {
                        paint_rect(win, x, (y - th * 0.35).max(1.), tw, 3., t.line);
                        paint_rect(win, x, (y - th * 0.35).max(1.), tw * f, 3., color);
                    }
                }
                if let Some(f) = m.pos {
                    stroke(win, &[(cx(f), y - 2.), (cx(f), y + th + 2.)], 2., color);
                }
                for (f, c) in [(m.low, warning), (m.high, warning), (m.target, t.ink)] {
                    if let Some(f) = f {
                        stroke(win, &[(cx(f), y - 5.), (cx(f), y + th + 5.)], 2., c);
                    }
                }
            }
        },
    )
    .w(px(graph_width))
    .h(px(drawing_h))
    .flex_none();
    let value = current.filter(|v| fields::numeric(Some(*v)).is_some());
    let reading = || {
        format::value(
            value,
            "meter-reading",
            t,
            en,
            if style == Style::DigitalBar { 28. } else { 24. },
        )
    };
    let shape = meter_shape(style, graph_width, drawing_h);
    let ticks = scale_labels(shape, m.span, graph_width, drawing_h);
    let mut graphic = div()
        .relative()
        .w(px(graph_width))
        .h(px(drawing_h))
        .child(paint);
    for (i, tick) in ticks.into_iter().enumerate() {
        let n = tick.value;
        graphic = graphic.child(
            div()
                .absolute()
                .left(px(tick.x))
                .top(px(tick.y))
                .w(px(tick.w))
                .h(px(SCALE_LABEL_H))
                .child(
                    hint(format::compact(n), t)
                        .w_full()
                        .line_height(px(SCALE_LABEL_H))
                        .truncate()
                        .when(matches!(tick.align, ScaleAlignment::Center), |d| {
                            d.text_center()
                        })
                        .when(matches!(tick.align, ScaleAlignment::Right), |d| {
                            d.text_right()
                        })
                        .when(matches!(tick.align, ScaleAlignment::Left), |d| {
                            d.text_left()
                        })
                        .id(("meter-scale-tick", i))
                        .tooltip(move |win, cx| Tooltip::new(n.to_string()).build(win, cx)),
                ),
        );
    }
    if centered && let MeterShape::Arc(scale) = shape {
        let cy = if style == Style::WideArc {
            scale.cy - scale.r * 0.32
        } else {
            scale.cy
        };
        let rw = center_readout_width(graph_width, drawing_h);
        graphic = graphic.child(
            stack()
                .absolute()
                .left(px((graph_width - rw) * 0.5))
                .top(px((cy - 18.).max(0.)))
                .w(px(rw))
                .items_center()
                .child(div().w_full().text_center().child(reading()))
                .when(!unit.is_empty() && !outside_unit, |d| {
                    d.child(unit_text(unit, "meter-unit-center", t, rw, true))
                }),
        );
    }
    stack()
        .w_full()
        .h(px(height.max(used)))
        .pb(px(bottom_h))
        .items_center()
        .justify_center()
        .flex_none()
        .gap(px(space::XS))
        .when(label_h > 0., |d| {
            d.child(
                div()
                    .w_full()
                    .h(px(label_h))
                    .text_center()
                    .truncate()
                    .text_color(rgb(t.ink_muted))
                    .child(visual.label.clone())
                    .id("meter-label")
                    .tooltip({
                        let text = visual.label.clone();
                        move |win, cx| Tooltip::new(text.clone()).build(win, cx)
                    }),
            )
        })
        .when(!centered, |d| {
            d.child(inline_readout_with_geometry(
                value,
                unit,
                "meter-reading",
                t,
                en,
                font,
                width,
                base_value_h,
                allow_below,
            ))
        })
        .when(drawing_h > 0., |d| d.child(graphic))
        .when(outside_unit_h > 0., |d| {
            d.child(
                unit_text(
                    unit,
                    "meter-unit-outside",
                    t,
                    unit_width_hint(unit).min(width),
                    true,
                )
                .h(px(UNIT_LINE_H)),
            )
        })
        .when_some(goal_caption.filter(|_| caption_h > 0.), |d, c| {
            d.child(
                div()
                    .h(px(16.))
                    .w_full()
                    .text_center()
                    .child(hint(c, t).truncate()),
            )
        })
        .child(
            div()
                .w_full()
                .h(px(status_h))
                .flex_none()
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .w_full()
                        .min_w_0()
                        .text_center()
                        .text_size(px(crate::theme::typography::FONT_SIZE_SM))
                        .line_height(px(16.))
                        .whitespace_normal()
                        .text_color(rgb(color))
                        .child(compact_meter_status(m, fixed, en, width))
                        .id("meter-status")
                        .tooltip({
                            let text = meter_status(m, fixed, en);
                            move |win, cx| Tooltip::new(text.clone()).build(win, cx)
                        }),
                ),
        )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn valid_minimum_markers_do_not_invent_progress() {
        let observed = fields::gauge([Some(40.), Some(70.), Some(40.)].into_iter());
        assert_eq!(observed.position, Some(0.));
        let m = meter(Some((40., 70.)), Some(Value::Number(40.)), None, None, None);
        assert_eq!(m.pos, Some(0.));
        assert_eq!(minimum_marker(m), Some(0.));
        assert_eq!(meter_status(m, false, true), "Auto range (observed)");
        let near = meter(Some((0., 100.)), Some(Value::Number(1.)), None, None, None);
        assert_eq!(minimum_marker(near), Some(0.01));
        let constant = meter(Some((40., 40.)), Some(Value::Number(40.)), None, None, None);
        assert_eq!(minimum_marker(constant), None);
        assert_eq!(
            meter_status(constant, false, true),
            "Constant observed value"
        );
        for invalid in [
            None,
            Some(Value::Number(f64::NAN)),
            Some(Value::Number(-1.)),
            Some(Value::Number(101.)),
        ] {
            assert_eq!(
                minimum_marker(meter(Some((0., 100.)), invalid, None, None, None)),
                None
            );
        }
        assert_eq!(
            minimum_marker(meter(
                Some((0., 100.)),
                Some(Value::Number(50.)),
                None,
                None,
                None
            )),
            None
        );
    }
    #[test]
    fn meter_invalid_bounds_and_zero() {
        let eval = |v| meter(Some((-10., 10.)), v, Some(-4.), Some(8.), Some(5.));
        assert_eq!(eval(None).state, State::Missing);
        assert_eq!(eval(Some(Value::Number(f64::NAN))).state, State::Invalid);
        assert_eq!(eval(Some(Value::Signed(-11))).pos, None);
        assert_eq!(eval(Some(Value::Signed(11))).state, State::Above);
        assert_eq!(eval(Some(Value::Signed(0))).pos, Some(0.5));
        assert_eq!(eval(Some(Value::Signed(-10))).pos, Some(0.));
        assert_eq!(eval(Some(Value::Signed(10))).pos, Some(1.));
        assert_eq!(eval(Some(Value::Signed(-4))).state, State::WarnLow);
        assert_eq!(eval(Some(Value::Signed(8))).state, State::WarnHigh);
        assert_eq!(eval(Some(Value::Signed(0))).target, Some(0.75));
        assert_eq!(
            meter(Some((2., 2.)), Some(Value::Signed(2)), None, None, None).state,
            State::Constant
        );
        assert_eq!(
            meter(
                Some((-f64::MAX, f64::MAX)),
                Some(Value::Signed(0)),
                None,
                None,
                None
            )
            .pos,
            Some(0.5)
        );
    }
    #[test]
    fn goal_progress_independent_of_meter_range() {
        assert_eq!(goal_fraction(Some(30.), Some(10.), Some(50.)), Some(0.5));
        assert_eq!(goal_fraction(Some(30.), Some(50.), Some(10.)), Some(0.5));
        assert_eq!(goal_fraction(Some(70.), Some(10.), Some(50.)), Some(1.));
        assert_eq!(goal_fraction(None, Some(10.), Some(50.)), None);
        assert_eq!(goal_fraction(Some(20.), Some(10.), Some(10.)), None);
        let m = meter(Some((-20., 80.)), Some(Value::Signed(5)), None, None, None);
        assert_eq!(m.zero, Some(0.2));
        assert_eq!(m.pos, Some(0.25));
    }
    #[test]
    fn explicit_bands_are_sorted_bounded_and_clipped() {
        let mut v = Visual {
            zones: "10,20,30".into(),
            zone_colors: "#112233,#223344,#334455,#445566".into(),
            ..Default::default()
        };
        assert!(v.valid());
        let m = meter(Some((15., 25.)), Some(Value::Signed(22)), None, None, None);
        assert_eq!(
            visible_bands(&v, m, Tokens::LIGHT),
            vec![(0., 0.5, 0x223344), (0.5, 1., 0x334455)]
        );
        v.zones = "20,10".into();
        assert!(!v.valid());
        v.zones = "10,20,NaN".into();
        assert!(!v.valid());
        v.zones = "10,20".into();
        assert!(!v.valid());
        v.zone_colors.clear();
        assert!(v.valid());
    }
    #[test]
    fn palette_edit_preserves_slots_and_theme_defaults() {
        let mut v = Visual {
            zones: "20,60".into(),
            ..Default::default()
        };
        assert!(v.set_band_color(1, Some(0x332211)));
        assert_eq!(v.zone_colors, "auto,#332211,auto");
        assert_eq!(v.bands().unwrap().1, vec![None, Some(0x332211), None]);
        assert!(v.set_boundaries("10,20,60"));
        assert_eq!(v.bands().unwrap().1, vec![None, Some(0x332211), None, None]);
        assert!(!v.set_band_color(4, Some(0x112233)));
        assert!(!v.set_band_color(0, Some(0x1000000)));
        assert!(v.set_band_color(1, None));
        assert!(v.zone_colors.is_empty());
        assert!(v.set_boundaries(""));
        assert!(v.zone_colors.is_empty());
        assert_eq!(
            serde_json::from_str::<Visual>(&serde_json::to_string(&v).unwrap()).unwrap(),
            v
        );
    }
    #[test]
    fn unit_geometry_is_stable_bounded_and_wide_labels_fit() {
        let long = "A-very-long-engineering-unit";
        for width in [0., 5., 134., 184., 214., 320., 600., 1200.] {
            let baseline = readout_geometry(width, "", 24.);
            for unit in ["", "℃", "mV", "LSB/G", long, "每秒毫伏加速度"] {
                let g = readout_geometry(width, unit, 24.);
                assert_eq!(
                    (g.number_x, g.number_w),
                    (baseline.number_x, baseline.number_w)
                );
                assert!((g.number_x + g.number_w * 0.5 - width * 0.5).abs() < 0.001);
                assert!(g.number_x >= 0. && g.number_w >= 0. && g.unit_x >= 0. && g.unit_w >= 0.);
                assert!(
                    g.number_x + g.number_w <= width + 0.01 && g.unit_x + g.unit_w <= width + 0.01
                );
                if !unit.is_empty() && !g.unit_below {
                    assert!(g.unit_x >= g.number_x + g.number_w);
                }
                if unit.is_empty() {
                    assert_eq!(g.unit_w, 0.);
                    assert_eq!(readout_extra(width, unit, 24.), 0.);
                }
                if width >= 134. && ["℃", "mV", "LSB/G"].contains(&unit) {
                    assert_eq!(g.unit_w, unit_width_hint(unit));
                }
                if width >= 600. {
                    assert_eq!(g.unit_w, unit_width_hint(unit));
                }
            }
        }
        let narrow = readout_geometry(134., long, 24.);
        assert!(
            narrow.unit_below && narrow.unit_w < unit_width_hint(long) && narrow.number_w >= 120.
        );
        let wide = readout_geometry(600., long, 24.);
        assert!(!wide.unit_below);
        assert_eq!(wide.unit_w, unit_width_hint(long));
        assert!(can_center_readout(Style::Ring, 600., 300.));
        assert!(!center_unit_outside("LSB/G", 320., 240.));
        assert!(center_unit_outside(long, 320., 240.));
        assert!(!center_unit_outside("", 320., 240.));
    }
    #[test]
    fn warning_row_height_is_reserved_in_compact_and_tall_cards() {
        for (width, height) in [
            (134., 94.),
            (200., 94.),
            (200., 176.),
            (600., 300.),
            (134., 54.),
        ] {
            for unit in ["", "℃", "LSB/G", "A-very-long-engineering-unit"] {
                let centered = can_center_readout(Style::Ring, width, height);
                let outside = centered && center_unit_outside(unit, width.min(320.), height - 56.);
                let g = fit_meter_space(
                    height, width, 24., centered, outside, true, true, true, unit,
                );
                assert!(g.status_h >= 20.);
                assert_eq!(
                    g.used,
                    rows_height(&[
                        g.label_h,
                        g.value_h,
                        g.drawing_h,
                        g.outside_unit_h,
                        g.caption_h,
                        g.endpoint_h,
                        g.status_h
                    ]) + g.bottom_h
                );
                assert!(
                    g.used <= height + 0.01,
                    "width={width} height={height} unit={unit:?}: {g:?}"
                );
                assert!(g.drawing_h >= 0.);
                for state in [
                    State::WarnHigh,
                    State::WarnLow,
                    State::Above,
                    State::Below,
                    State::Constant,
                    State::Missing,
                    State::Invalid,
                ] {
                    let m = Meter {
                        span: Some((0., 100.)),
                        pos: None,
                        low: None,
                        high: None,
                        target: None,
                        zero: None,
                        state,
                    };
                    assert!(!compact_meter_status(m, false, true, width).is_empty());
                }
            }
        }
    }
    #[test]
    fn scales_share_coordinates_and_keep_labels_close() {
        for w in [134., 220., 440.] {
            for h in [54., 94., 200.] {
                let v = meter_shape(Style::VerticalFill, w, h);
                let MeterShape::Vertical(s) = v else {
                    panic!("vertical expected");
                };
                assert_eq!(s.y(0.), s.bottom);
                assert_eq!(s.y(1.), s.top);
                assert_eq!(s.y(0.5), (s.top + s.bottom) * 0.5);
                let labels = scale_labels(v, Some((-20., 80.)), w, h);
                assert_eq!(labels.first().unwrap().value, -20.);
                assert_eq!(labels.last().unwrap().value, 80.);
                for (tick, label) in s.ticks().iter().zip(labels.iter()) {
                    assert!((label.y + SCALE_LABEL_H * 0.5 - s.y(*tick)).abs() < 0.01);
                    assert!(label.x > s.x + s.w && label.x + label.w <= w + 0.01);
                    assert_eq!(label.value, range_value((-20., 80.), *tick));
                }
                assert!(labels.windows(2).all(|x| x[0].y - x[1].y >= SCALE_LABEL_H));
                let m = meter(
                    Some((-20., 80.)),
                    Some(Value::Signed(30)),
                    Some(5.),
                    Some(55.),
                    Some(25.),
                );
                assert_eq!(s.y(m.pos.unwrap()), s.y(0.5));
                assert_eq!(s.y(m.low.unwrap()), s.y(0.25));
                assert_eq!(s.y(m.high.unwrap()), s.y(0.75));
                let auto = meter(Some((10., 50.)), Some(Value::Signed(30)), None, None, None);
                assert_eq!(s.y(auto.pos.unwrap()), s.y(0.5));
            }
        }
        for style in Style::ALL {
            if style == Style::VerticalFill {
                continue;
            }
            let w = 320.;
            let h = 180.;
            let shape = meter_shape(style, w, h);
            let labels = scale_labels(shape, Some((0., 100.)), w, h);
            assert_eq!(labels.len(), 2);
            for l in &labels {
                assert!(
                    l.x >= 0.
                        && l.y >= 0.
                        && l.x + l.w <= w + 0.01
                        && l.y + SCALE_LABEL_H <= h + 0.01
                );
            }
            assert!(labels[0].x + labels[0].w <= labels[1].x + 0.01);
            match shape {
                MeterShape::Bar(s) => {
                    assert_eq!(labels[0].x, s.x);
                    assert_eq!(labels[1].x + labels[1].w, s.x + s.w);
                    assert!(labels[0].y - s.y - s.h <= 3.01);
                }
                MeterShape::Arc(s) => {
                    let a = if s.full {
                        s.cx - s.r
                    } else {
                        s.polar(0., s.r).0
                    };
                    let b = if s.full {
                        s.cx + s.r
                    } else {
                        s.polar(1., s.r).0
                    };
                    assert!((labels[0].x + labels[0].w * 0.5 - a).abs() < 0.01);
                    assert!((labels[1].x + labels[1].w * 0.5 - b).abs() < 0.01);
                }
                _ => unreachable!(),
            }
        }
    }
    #[test]
    fn compact_radial_scale_uses_available_card_width() {
        let span = (40.4174, 81.7892);
        for style in [
            Style::Ring,
            Style::GoalRing,
            Style::OpenArc,
            Style::SegmentedArc,
            Style::WideArc,
            Style::Needle,
        ] {
            for w in [180., 220., 288., 580., 600., 1027.] {
                for h in [54., 64., 78., 100., 200.] {
                    let shape = meter_shape(style, w, h);
                    let MeterShape::Arc(arc) = shape else {
                        panic!("arc expected");
                    };
                    let labels = scale_labels(shape, Some(span), w, h);
                    assert_eq!(labels.len(), 2);
                    let a = if arc.full {
                        arc.cx - arc.r
                    } else {
                        arc.polar(0., arc.r).0
                    };
                    let b = if arc.full {
                        arc.cx + arc.r
                    } else {
                        arc.polar(1., arc.r).0
                    };
                    let expected = [
                        unit_width_hint(&format::compact(span.0)),
                        unit_width_hint(&format::compact(span.1)),
                    ];
                    for (i, label) in labels.iter().enumerate() {
                        assert!(label.x >= 0. && label.x + label.w <= w + 0.01);
                        assert!(label.y >= 0. && label.y + SCALE_LABEL_H <= h + 0.01);
                        assert!(label.w + 0.01 >= expected[i], "{style:?} {w}x{h} {label:?}");
                    }
                    assert!(labels[0].x + labels[0].w <= labels[1].x + 0.01);
                    if matches!(labels[0].align, ScaleAlignment::Right)
                        && a - 4. >= expected[0]
                        && w - b - 4. >= expected[1]
                    {
                        assert!((labels[0].x + labels[0].w - (a - 4.)).abs() < 0.01);
                        assert!((labels[1].x - (b + 4.)).abs() < 0.01);
                    }
                }
            }
        }
    }

    #[test]
    fn all_styles_roundtrip_and_validate() {
        for style in Style::ALL {
            let v = Visual {
                style,
                ..Default::default()
            };
            assert!(v.valid());
            assert_eq!(
                serde_json::from_str::<Visual>(&serde_json::to_string(&v).unwrap()).unwrap(),
                v
            );
        }
        assert!(
            !Visual {
                segments: 0,
                ..Default::default()
            }
            .valid()
        );
        assert!(
            !Visual {
                target: "NaN".into(),
                ..Default::default()
            }
            .valid()
        );
        assert!(
            !Visual {
                accent: Some(0x1000000),
                ..Default::default()
            }
            .valid()
        );
    }
}
