//! Explicit-scale radar card. Vertices always originate from a single record;
//! incomplete/out-of-range records do not produce a misleading filled polygon.
use super::*;
use gpui_kit::{Bounds, PathBuilder, canvas, component::tooltip::Tooltip, fill, point, rgba, size};
use janus_services::dashboard::SampleRow;

// A fixed row and bounded reading column keep the legend stable as values change.
const LEGEND_ROW_H: f32 = space::MD + space::SM;
const LEGEND_SWATCH: f32 = space::SM;
const LEGEND_VALUE_MAX_WIDTH: f32 = 92.;
const LEGEND_UNIT_MAX_WIDTH: f32 = 64.;
const LEGEND_MAX_WIDTH: f32 = 320.;
const LEGEND_SIDE_MIN_WIDTH: f32 = 420.;
const STATUS_H: f32 = space::MD + space::XS;

#[derive(Debug, PartialEq)]
struct LegendGeometry {
    swatch: f32,
    gap: f32,
    name: f32,
    value: f32,
    unit: f32,
}

// Reserve all three text columns from the card width, not current text.
// A long exact value still remains available through the existing tooltip.
fn legend_geometry(width: f32) -> LegendGeometry {
    let width = width.max(0.);
    let swatch = LEGEND_SWATCH.min(width);
    let gap = space::XS.min((width - swatch) / 3.);
    let available = (width - swatch - gap * 3.).max(0.);
    let value = LEGEND_VALUE_MAX_WIDTH.min(available * 0.44);
    let unit = LEGEND_UNIT_MAX_WIDTH.min(available * 0.24);
    LegendGeometry {
        swatch,
        gap,
        name: available - value - unit,
        value,
        unit,
    }
}
fn legend_height(count: usize) -> f32 {
    count as f32 * LEGEND_ROW_H + count as f32 * space::XS + STATUS_H
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    #[serde(default)]
    pub ranges: Vec<Range>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Range {
    pub min: String,
    pub max: String,
}

impl Default for Range {
    fn default() -> Self {
        Self {
            min: "0".into(),
            max: "100".into(),
        }
    }
}
impl Range {
    pub fn bounds(&self) -> Option<(f64, f64)> {
        if self.min.len() > 32 || self.max.len() > 32 {
            return None;
        }
        let lo = self.min.parse::<f64>().ok()?;
        let hi = self.max.parse::<f64>().ok()?;
        (lo.is_finite() && hi.is_finite() && lo < hi).then_some((lo, hi))
    }
}

impl Settings {
    pub fn valid_for(&self, count: usize) -> bool {
        self.ranges.is_empty()
            || ((1..=8).contains(&count)
                && self.ranges.len() == count
                && self.ranges.iter().all(|r| r.bounds().is_some()))
    }
}

fn projection(v: Option<f64>, range: &Range) -> Option<f32> {
    let (lo, hi) = range.bounds()?;
    let v = v?;
    if !v.is_finite() || v < lo || v > hi {
        return None;
    }
    fields::normalized(v, lo, hi)
}

fn polar(i: usize, n: usize, r: f32) -> (f32, f32) {
    let angle = std::f32::consts::TAU * i as f32 / n as f32;
    (r * angle.sin(), -r * angle.cos())
}
fn diameter(width: f32, height: f32, legend_h: f32) -> f32 {
    width.max(0.).min((height - legend_h).max(0.)).min(280.)
}
fn ready(settings: Option<&Settings>, count: usize) -> bool {
    settings.is_some_and(|s| s.valid_for(count) && s.ranges.len() == count)
}

pub(super) fn render(
    rows: &[SampleRow<'_>],
    widget: &Widget,
    t: Tokens,
    en: bool,
    width: f32,
    height: f32,
) -> Div {
    let count = widget.series.len();
    if !(3..=8).contains(&count) {
        return empty(t, en);
    }
    let settings = widget.radar.as_ref();
    let configured = ready(settings, count);
    let latest = rows.last();
    let mut values = Vec::new();
    let mut original = Vec::new();
    for i in 0..count {
        let raw = latest.and_then(|s| s.values.get(i).copied().flatten());
        let value = fields::numeric(raw);
        original.push(raw.filter(|_| value.is_some()));
        values.push(value);
    }
    let radii = (0..count)
        .map(|i| {
            settings
                .and_then(|s| s.ranges.get(i))
                .and_then(|r| projection(values[i], r))
        })
        .collect::<Vec<_>>();
    let complete = configured && radii.iter().all(Option::is_some);
    let palette = t.chart_colors();
    let colors = (0..count)
        .map(|i| palette[i % palette.len()])
        .collect::<Vec<_>>();
    let draw_colors = colors.clone();
    let wide = width >= LEGEND_SIDE_MIN_WIDTH;
    let legend_h = legend_height(count);
    let graph_limit = if wide { width * 0.45 } else { width }.max(0.);
    let d = diameter(
        graph_limit,
        height,
        if wide { 0. } else { legend_h + space::SM },
    )
    .max(100.)
    .min(graph_limit);
    let legend_width = if wide {
        (width - d - space::SM).max(0.)
    } else {
        width.max(0.)
    }
    .min(LEGEND_MAX_WIDTH);
    let columns = legend_geometry(legend_width);
    // Short cards scroll vertically; no axis moves into a second column.
    let graph = canvas(
        |_, _, _| (),
        move |b, _, win, _| {
            let r = (f32::from(b.size.width.min(b.size.height)) * 0.5 - space::SM).max(0.);
            if r < 12. {
                return;
            }
            let c = point(
                b.origin.x + b.size.width * 0.5,
                b.origin.y + b.size.height * 0.5,
            );
            let at = |i, scale| {
                let (x, y) = polar(i, count, r * scale);
                point(c.x + px(x), c.y + px(y))
            };
            for k in 1..=4 {
                let mut outline = PathBuilder::stroke(px(space::HAIRLINE));
                for i in 0..count {
                    let v = at(i, k as f32 / 4.);
                    if i == 0 {
                        outline.move_to(v);
                    } else {
                        outline.line_to(v);
                    }
                }
                outline.close();
                if let Ok(path) = outline.build() {
                    win.paint_path(path, rgb(t.line));
                }
            }
            for (i, color) in draw_colors.iter().enumerate() {
                let mut axis = PathBuilder::stroke(px(space::HAIRLINE));
                axis.move_to(c);
                axis.line_to(at(i, 1.));
                if let Ok(path) = axis.build() {
                    win.paint_path(path, rgb(*color));
                }
                let marker = at(i, 1.);
                win.paint_quad(
                    fill(
                        Bounds {
                            origin: point(marker.x - px(3.), marker.y - px(3.)),
                            size: size(px(6.), px(6.)),
                        },
                        rgb(*color),
                    )
                    .corner_radii(px(3.)),
                );
            }
            if complete {
                let mut shape = PathBuilder::fill();
                let mut outline = PathBuilder::stroke(px(2.));
                for (i, v) in radii.iter().enumerate() {
                    let p = at(i, v.unwrap_or(0.));
                    if i == 0 {
                        shape.move_to(p);
                        outline.move_to(p);
                    } else {
                        shape.line_to(p);
                        outline.line_to(p);
                    }
                }
                shape.close();
                outline.close();
                if let Ok(path) = shape.build() {
                    win.paint_path(path, rgba((t.accent << 8) | 0x44));
                }
                if let Ok(path) = outline.build() {
                    win.paint_path(path, rgb(t.accent));
                }
                // Per-axis dots link each vertex to its matching color legend.
                for i in 0..count {
                    let p = at(i, radii[i].unwrap_or(0.));
                    win.paint_quad(
                        fill(
                            Bounds {
                                origin: point(p.x - px(2.5), p.y - px(2.5)),
                                size: size(px(5.), px(5.)),
                            },
                            rgb(draw_colors[i]),
                        )
                        .corner_radii(px(2.5)),
                    );
                }
            }
        },
    )
    .size(px(d))
    .flex_none();
    let mut legend = stack().w(px(legend_width)).flex_none().gap(px(space::XS));
    for (i, line) in widget.series.iter().enumerate() {
        let label = line.field.label();
        let unit = &line.unit;
        let visible = values[i].map(format::compact).unwrap_or_else(|| "—".into());
        let exact = original[i].map(format::raw).unwrap_or_else(|| "—".into());
        let limits = settings
            .and_then(|s| s.ranges.get(i))
            .and_then(Range::bounds)
            .map(|(lo, hi)| format!("{} .. {}", format::compact(lo), format::compact(hi)))
            .unwrap_or_else(|| "—".into());
        let tip = format!(
            "{label}: {exact} {unit}\n{}: {limits}",
            word(en, "范围", "Range")
        );

        let cell = row()
            .w_full()
            .flex_none()
            .min_w_0()
            .h(px(LEGEND_ROW_H))
            .gap(px(columns.gap))
            .items_center()
            .child(
                div()
                    .size(px(columns.swatch))
                    .rounded(ui::design::corner::FULL)
                    .bg(rgb(colors[i]))
                    .flex_none(),
            )
            .child(
                hint(format!("{} {label}", i + 1), t)
                    .w(px(columns.name))
                    .flex_none()
                    .truncate(),
            )
            .child(
                div()
                    .w(px(columns.value))
                    .flex_none()
                    .text_right()
                    .truncate()
                    .text_color(rgb(t.ink))
                    .child(visible),
            )
            .child(
                hint(unit.to_owned(), t)
                    .w(px(columns.unit))
                    .flex_none()
                    .truncate(),
            )
            .id(("radar-axis", i))
            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx));
        legend = legend.child(cell);
    }
    let status = if !configured {
        word(en, "请设置各轴范围", "Configure each axis range")
    } else if !complete {
        word(
            en,
            "缺测或超出范围，不绘制数据",
            "Missing/out of range; no data polygon",
        )
    } else {
        word(en, "各轴范围归一化", "Per-axis range normalized")
    };
    legend = legend.child(hint(status, t).w_full().h(px(STATUS_H)).truncate());
    let content = if wide {
        row()
            .w_full()
            .items_center()
            .justify_center()
            .gap(px(space::SM))
            .child(graph)
            .child(legend)
    } else {
        stack()
            .w_full()
            .items_center()
            .gap(px(space::SM))
            .child(graph)
            .child(legend)
    };
    stack().size_full().justify_center().child(
        div()
            .id("radar-content")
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
    fn r(min: &str, max: &str) -> Range {
        Range {
            min: min.into(),
            max: max.into(),
        }
    }
    #[test]
    fn fixed_single_column_fits_narrow_and_wide_cards() {
        for width in [0., 50., 180., 240., 320.] {
            let g = legend_geometry(width);
            assert!((g.swatch + g.gap * 3. + g.name + g.value + g.unit - width).abs() < 0.01);
            assert!(g.name >= 0. && g.value >= 0. && g.unit >= 0.);
        }
        assert_eq!(
            legend_height(8),
            8. * LEGEND_ROW_H + 8. * space::XS + STATUS_H
        );
        assert!(legend_height(8) > legend_height(4));
    }
    #[test]
    fn strict_ranges_and_signed_projection() {
        let mut s = Settings::default();
        assert!(s.valid_for(4));
        assert!(!ready(Some(&s), 4));
        s.ranges = vec![r("-2", "2"); 4];
        assert!(s.valid_for(4));
        assert!(ready(Some(&s), 4));
        assert_eq!(projection(Some(-2.), &s.ranges[0]), Some(0.));
        assert_eq!(projection(Some(0.), &s.ranges[0]), Some(0.5));
        assert_eq!(projection(None, &s.ranges[0]), None);
        assert_eq!(projection(Some(3.), &s.ranges[0]), None);
        assert_eq!(projection(Some(f64::NAN), &s.ranges[0]), None);
        assert!(!s.valid_for(3));
        for x in [
            r("1", "1"),
            r("2", "0"),
            r("nan", "1"),
            r("-inf", "1"),
            r("", ""),
        ] {
            assert!(x.bounds().is_none());
        }
    }
    #[test]
    fn axis_geometry_is_centered_and_bounded() {
        assert_eq!(polar(0, 4, 20.), (0., -20.));
        for n in 3..=8 {
            for i in 0..n {
                let (x, y) = polar(i, n, 50.);
                assert!((x.hypot(y) - 50.).abs() < 0.001);
            }
        }
        assert_eq!(diameter(120., 200., 100.), 100.);
        assert_eq!(diameter(1000., 1000., 10.), 280.);
        assert_eq!(diameter(0., 0., 0.), 0.);
    }
}
