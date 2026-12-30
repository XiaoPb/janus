//! Signed same-record channel comparison. Never mixes timestamps, units or streams.
use super::*;
use gpui_kit::{Bounds, canvas, component::tooltip::Tooltip, fill, point, size};
use janus_services::dashboard::SampleRow;

const ROW_H: f32 = 24.;
const MAX_CHANNELS: usize = 8;

fn numeric_cell<'a>(row: Option<&SampleRow<'a>>, index: usize) -> Option<Value<'a>> {
    let v = row?.values.get(index).copied().flatten()?;
    fields::numeric(Some(v))?;
    Some(v)
}

fn extent(values: &[Option<f64>]) -> Option<(f64, f64)> {
    let mut found = false;
    let (mut low, mut high) = (0_f64, 0_f64);
    for v in values.iter().flatten().filter(|v| v.is_finite()) {
        found = true;
        low = low.min(*v);
        high = high.max(*v);
    }
    found.then_some(if low == high { (0., 1.) } else { (low, high) })
}

fn span(v: f64, limits: (f64, f64)) -> Option<(f32, f32)> {
    let zero = fields::normalized(0., limits.0, limits.1)?;
    let end = fields::normalized(v, limits.0, limits.1)?;
    Some((zero.min(end), zero.max(end)))
}

fn axis_text(text: String, t: Tokens) -> Div {
    hint(text, t).truncate()
}

pub(super) fn render(
    rows: &[SampleRow<'_>],
    widget: &Widget,
    t: Tokens,
    en: bool,
    width: f32,
    _height: f32,
) -> Div {
    let n = widget.series.len();
    if !(1..=MAX_CHANNELS).contains(&n) {
        return empty(t, en);
    }
    let unit = widget.series[0].unit.trim();
    if widget.series.iter().any(|s| s.unit.trim() != unit) {
        return stack()
            .size_full()
            .items_center()
            .justify_center()
            .child(hint(
                word(
                    en,
                    "比较通道须使用相同单位",
                    "Comparison requires matching units",
                ),
                t,
            ));
    }
    let latest = rows.last();
    let cells = (0..n).map(|i| numeric_cell(latest, i)).collect::<Vec<_>>();
    let values = cells
        .iter()
        .map(|v| fields::numeric(*v))
        .collect::<Vec<_>>();
    let limits = extent(&values);
    let gap = space::XS;
    let width = width.max(0.);
    let label_width = (width * 0.28).min(120.);
    let value_width = (width * 0.27).min(116.);
    let plot_width = (width - label_width - value_width - gap * 2.).max(0.);
    let palette = t.chart_colors();
    let mut body = stack().w_full().gap(px(gap));
    if let Some(limits) = limits {
        body = body.child(
            row()
                .w_full()
                .gap(px(gap))
                .child(div().w(px(label_width)))
                .child(
                    row()
                        .w(px(plot_width))
                        .justify_between()
                        .child(axis_text(format::compact(limits.0), t))
                        .child(axis_text(format::compact(limits.1), t)),
                )
                .child(
                    axis_text(unit.to_owned(), t)
                        .w(px(value_width))
                        .text_right(),
                ),
        );
    }
    for (i, line) in widget.series.iter().enumerate() {
        let color = palette[i % palette.len()];
        let name = line.field.label();
        let label = hint(name.clone(), t).truncate().w(px(label_width));
        let exact = cells[i].map(format::raw).unwrap_or_else(|| "—".into());
        let display = values[i].map(format::compact).unwrap_or_else(|| "—".into());
        let range = values[i].zip(limits).and_then(|(v, r)| span(v, r));
        let zero = limits.and_then(|r| fields::normalized(0., r.0, r.1));
        let graph = canvas(
            |_, _, _| (),
            move |b, _, win, _| {
                let w = b.size.width;
                let h = b.size.height;
                if w <= px(0.) || h <= px(0.) {
                    return;
                }
                let x = b.origin.x;
                let y = b.origin.y;
                win.paint_quad(fill(
                    Bounds {
                        origin: point(x, y + h * 0.5 - px(1.)),
                        size: size(w, px(2.)),
                    },
                    rgb(t.line),
                ));
                if let Some((left, right)) = range {
                    let draw_w = w * (right - left);
                    // Zero has no artificial bar; a separate baseline remains visible.
                    if draw_w > px(0.) {
                        win.paint_quad(
                            fill(
                                Bounds {
                                    origin: point(x + w * left, y + h * 0.2),
                                    size: size(draw_w, h * 0.6),
                                },
                                rgb(color),
                            )
                            .corner_radii(px(space::XS)),
                        );
                    }
                }
                if let Some(z) = zero {
                    win.paint_quad(fill(
                        Bounds {
                            origin: point(
                                x + (w * z).min((w - px(space::HAIRLINE)).max(px(0.))),
                                y,
                            ),
                            size: size(px(space::HAIRLINE), h),
                        },
                        rgb(t.ink_muted),
                    ));
                }
            },
        )
        .w(px(plot_width))
        .h(px(ROW_H - space::SM));
        body = body.child(
            row()
                .w_full()
                .h(px(ROW_H))
                .gap(px(gap))
                .items_center()
                .child(
                    label
                        .id(("bar-label", i))
                        .tooltip(move |w, cx| Tooltip::new(name.clone()).build(w, cx)),
                )
                .child(graph)
                .child(
                    div()
                        .w(px(value_width))
                        .min_w_0()
                        .text_right()
                        .truncate()
                        .text_color(rgb(if values[i].is_some() {
                            t.ink
                        } else {
                            t.ink_muted
                        }))
                        .child(display)
                        .id(("bar-value", i))
                        .tooltip(move |w, cx| Tooltip::new(exact.clone()).build(w, cx)),
                ),
        );
    }
    let status = latest
        .map(|s| format!("{} {} · {} ms", word(en, "帧", "Frame"), s.seq, s.time_ms))
        .unwrap_or_else(|| word(en, "等待数据", "Waiting for data").into());
    body = body.child(hint(status, t).truncate());
    stack().size_full().justify_center().child(
        div()
            .id("bar-content")
            .w_full()
            .min_h_0()
            .overflow_y_scroll()
            .child(body),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn limits_are_signed_zero_based_and_finite() {
        assert_eq!(extent(&[Some(-2.), Some(8.), None]), Some((-2., 8.)));
        assert_eq!(extent(&[Some(-4.), Some(-2.)]), Some((-4., 0.)));
        assert_eq!(extent(&[Some(0.)]), Some((0., 1.)));
        assert_eq!(extent(&[None, Some(f64::NAN)]), None);
        assert_eq!(span(-2., (-2., 8.)), Some((0., 0.2)));
        assert_eq!(span(8., (-2., 8.)), Some((0.2, 1.)));
        assert_eq!(span(0., (0., 2.)), Some((0., 0.)));
    }
    #[test]
    fn absent_latest_channel_does_not_inherit_previous_record() {
        let old = SampleRow {
            seq: 1,
            time_ms: 1,
            gap_before: false,
            values: vec![Some(Value::Signed(3))],
        };
        let new = SampleRow {
            seq: 2,
            time_ms: 2,
            gap_before: false,
            values: vec![None, Some(Value::Number(f64::INFINITY))],
        };
        let records = [old, new];
        assert!(numeric_cell(records.last(), 0).is_none());
        assert!(numeric_cell(records.last(), 1).is_none());
    }
}
