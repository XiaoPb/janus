//! Read-only latest numeric values from one exact protocol record.
//! The caller supplies an already-validated same-slot/group sample. Missing
//! cells never inherit another row's value, and no unit conversion is implied.
use super::*;
use crate::theme::typography::{FONT_SIZE_3XL, FONT_SIZE_LG};
use gpui_kit::{FontWeight, component::tooltip::Tooltip};
use janus_services::dashboard::SampleRow;

const ROW_LIMIT: usize = 4;
// The fixed marker is contiguous with the value columns; do not add another gap.
const MARKER_GAP: f32 = 0.;
const MIN_ROW_H: f32 = control::FORM;
const MAX_ROW_H: f32 = control::FORM * 2.;
// Six significant digits, two exponent digits, 'e', decimal point and
// two signs (e.g. -1.23456e-12). Wider values keep the exact tooltip/copy.
const VALUE_EM: f32 = 9. * 0.62 + 0.32 + 2. * 0.42;

fn numeric_cell<'a>(sample: Option<&SampleRow<'a>>, i: usize) -> Option<Value<'a>> {
    let value = sample?.values.get(i).copied().flatten()?;
    match value {
        Value::Number(n) if n.is_finite() => Some(value),
        Value::Signed(_) | Value::Unsigned(_) => Some(value),
        _ => None,
    }
}

// Estimate in em so label, value and unit share one responsive type scale.
// Leave a little extra for wide Latin capitals and full-width glyphs.
fn caption_em(text: &str) -> f32 {
    text.chars()
        .map(|ch| match ch {
            'M' | 'W' | 'm' | 'w' => 1.,
            'A'..='Z' => 0.74,
            ch if ch.is_ascii() => 0.62,
            _ => 1.05,
        })
        .sum()
}

#[derive(Debug, PartialEq)]
struct Geometry {
    label: f32,
    unit: f32,
    value: f32,
    gap: f32,
    row_h: f32,
    font: f32,
}

impl Geometry {
    fn width(&self) -> f32 {
        self.label
            + self.value
            + self.unit
            + self.gap * (u8::from(self.label > 0.) + u8::from(self.unit > 0.)) as f32
    }
}

fn geometry(width: f32, height: f32, labels: &[String], units: &[&str]) -> Geometry {
    let width = width.max(0.);
    let count = labels.len().clamp(1, ROW_LIMIT);
    let has_unit = units.iter().any(|u| !u.is_empty());
    let has_label = labels.iter().any(|l| !l.is_empty());
    let gaps = (u8::from(has_unit) + u8::from(has_label)) as f32;
    let gap = if gaps > 0. {
        (if width < 240. { space::XS } else { space::SM }).min(width / gaps)
    } else {
        0.
    };
    let available = (width - gaps * gap).max(0.);
    let label_em = labels.iter().map(|s| caption_em(s)).fold(0., f32::max);
    let unit_em = units.iter().map(|s| caption_em(s)).fold(0., f32::max);
    let max_row_h =
        ((height - space::XS * (count - 1) as f32) / count as f32).clamp(MIN_ROW_H, MAX_ROW_H);
    // Long captions can truncate without forcing all readings to the minimum
    // size. In a short or narrow card, reduce the type and the row together.
    let fit_em = label_em.min(10.) + VALUE_EM + unit_em.min(6.);
    let font = ((available - space::XS * (gaps + 1.)) / fit_em)
        .min(max_row_h / 1.35)
        .clamp(FONT_SIZE_LG, FONT_SIZE_3XL);
    let row_h = (font * 1.35).ceil().clamp(MIN_ROW_H, max_row_h);
    let desired = |em: f32| (em * font).ceil() + space::XS;
    let label = if has_label { desired(label_em) } else { 0. };
    let unit = if has_unit { desired(unit_em) } else { 0. };
    // Reserve a readable share for each column under pressure. Spare space
    // goes around the whole group, never between a label and its reading.
    let label_floor = label.min(available * 0.30);
    let value =
        desired(VALUE_EM).min((available - label_floor - unit.min(available * 0.20)).max(0.));
    let unit = unit.min((available - value - label_floor).max(0.));
    let label = label.min((available - value - unit).max(0.));
    Geometry {
        label,
        unit,
        value,
        gap,
        row_h,
        font,
    }
}

fn marker_slot(width: f32, filtered: bool) -> f32 {
    if filtered {
        width.max(0.).min(space::MD)
    } else {
        0.
    }
}

pub(super) fn render(
    sample: Option<&SampleRow<'_>>,
    filtered: Option<&[(Option<Value<'_>>, Option<String>)]>,
    widget: &Widget,
    _labels: &[String],
    t: Tokens,
    en: bool,
    width: f32,
    height: f32,
) -> Div {
    let compiled = widget
        .display_limits
        .as_ref()
        .and_then(DisplayLimits::compile);
    let count = widget.series.len().min(ROW_LIMIT);
    if count == 0 {
        return empty(t, en);
    }
    if count == 1 {
        // The same large readout is used for a single bound field regardless
        // of whether a filter is enabled. Reserve the warning slot even
        // when the newest reading is accepted, so the value never jumps.
        let slot = marker_slot(width, filtered.is_some());
        let value =
            filtered.map_or_else(|| numeric_cell(sample, 0), |v| v.first().and_then(|v| v.0));
        let readout = single(
            value,
            widget.display_limits.as_ref(),
            &widget.number_label(0),
            &widget.series[0].unit,
            t,
            en,
            (width - slot).max(0.),
            height,
        );
        if let Some(values) = filtered {
            let mut marker = row()
                .w(px(slot))
                .h_full()
                .flex_none()
                .items_center()
                .justify_center()
                .id(format!("number-row-age-{}-0", widget.id));
            if let Some(status) = values.first().and_then(|v| v.1.clone()) {
                marker = marker
                    .child(
                        div()
                            .size(px(slot.min(space::SM)))
                            .rounded(ui::design::corner::FULL)
                            .bg(rgb(t.warn)),
                    )
                    .tooltip(move |win, cx| Tooltip::new(status.clone()).build(win, cx));
            }
            return row()
                .size_full()
                .items_center()
                .child(
                    div()
                        .w(px((width - slot).max(0.)))
                        .h_full()
                        .flex_none()
                        .child(readout),
                )
                .child(marker);
        }
        return readout;
    }
    let captions = widget
        .series
        .iter()
        .take(count)
        .enumerate()
        .map(|(i, _)| widget.number_label(i))
        .collect::<Vec<_>>();
    let units = widget
        .series
        .iter()
        .take(count)
        .map(|line| line.unit.as_str())
        .collect::<Vec<_>>();
    // Reserve a fixed inline marker slot for filtering. No row is added below
    // the value and changes between fresh/held never reflow the readout.
    let marker_slot = marker_slot(width, filtered.is_some());
    let g = geometry((width - marker_slot).max(0.), height, &captions, &units);
    let content_h = g.row_h * count as f32 + space::XS * (count - 1) as f32;
    let mut body = stack()
        .w_full()
        .min_h(px(height.max(content_h)))
        .items_center()
        .justify_center()
        .gap(px(space::XS));
    for (i, line) in widget.series.iter().take(count).enumerate() {
        let caption = captions[i].clone();
        let field = line.label();
        let full_label = if caption == line.field.label() {
            field
        } else {
            format!("{caption} · {field}")
        };
        let unit = units[i].to_owned();
        let full_unit = unit.clone();
        let value = filtered.map_or_else(|| numeric_cell(sample, i), |v| v[i].0);
        let mut item = row()
            .w(px(g.width()))
            .h(px(g.row_h))
            .line_height(px(g.row_h))
            .flex_none()
            .gap(px(g.gap))
            .when(g.label > 0., |d| {
                d.child(
                    div()
                        .id(format!("number-row-label-{}-{i}", widget.id))
                        .w(px(g.label))
                        .text_size(px(g.font))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(t.ink))
                        .flex_none()
                        .truncate()
                        .child(caption)
                        .tooltip(move |win, cx| Tooltip::new(full_label.clone()).build(win, cx)),
                )
            })
            .child(
                div()
                    .w(px(g.value))
                    .flex_none()
                    .min_w_0()
                    .text_right()
                    .child(format::value_with_limits(
                        value,
                        compiled.as_ref(),
                        format!("number-row-value-{}-{i}", widget.id),
                        t,
                        en,
                        g.font,
                    )),
            );
        if g.unit > 0. {
            if unit.is_empty() {
                item = item.child(div().w(px(g.unit)).flex_none());
            } else {
                item = item.child(
                    hint(unit, t)
                        .id(format!("number-row-unit-{}-{i}", widget.id))
                        .w(px(g.unit))
                        .text_size(px(g.font))
                        .flex_none()
                        .truncate()
                        .tooltip(move |win, cx| Tooltip::new(full_unit.clone()).build(win, cx)),
                );
            }
        }
        if let Some(v) = filtered {
            // Inactive slots are invisible but retain their width. A warning
            // dot indicates that this row is held or has no accepted value.
            // The tooltip and header retain the exact diagnostic and age.
            let mut marker = row()
                .w(px(marker_slot))
                .h(px(g.row_h))
                .flex_none()
                .items_center()
                .justify_center()
                .id(format!("number-row-age-{}-{i}", widget.id));
            if let Some(status) = v[i].1.clone() {
                marker = marker
                    .child(
                        div()
                            .size(px(marker_slot.min(space::SM)))
                            .rounded(ui::design::corner::FULL)
                            .bg(rgb(t.warn)),
                    )
                    .tooltip(move |win, cx| Tooltip::new(status.clone()).build(win, cx));
            }
            body = body.child(
                row()
                    .w(px(g.width() + marker_slot))
                    .h(px(g.row_h))
                    .flex_none()
                    .items_center()
                    .gap(px(MARKER_GAP))
                    .child(item)
                    .child(marker),
            );
        } else {
            body = body.child(item);
        }
    }
    // If the card is too short, the parent card's standard vertical viewport
    // may scroll; rows do not shrink below readable control height.
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_labels_and_units_consume_no_column_width() {
        for width in [0., 80., 160., 240., 600.] {
            let g = geometry(width, 140., &[String::new(), String::new()], &["", ""]);
            assert_eq!(g.label, 0.);
            assert_eq!(g.unit, 0.);
            assert_eq!(g.gap, 0.);
            assert!(g.width() <= width);
        }
    }

    #[test]
    fn filtered_marker_uses_only_a_fixed_horizontal_slot() {
        let labels = ["CH1".to_owned(), "CH2".to_owned()];
        let units = ["mV", "V"];
        for width in [0., 5., 134., 214., 600.] {
            let slot = marker_slot(width, true);
            assert_eq!(marker_slot(width, false), 0.);
            assert!(slot >= 0. && slot <= space::MD && slot <= width);
            let g = geometry(width - slot, 120., &labels, &units);
            assert!(g.width() + slot <= width + 0.01);
            // All states use the same geometry, with no diagnostic row.
            assert_eq!(geometry(width - slot, 120., &labels, &units), g);
        }
    }

    #[test]
    fn rows_keep_exact_integers_and_missing_numeric_cells() {
        let sample = SampleRow {
            seq: 9,
            time_ms: 12,
            gap_before: false,
            values: vec![
                Some(Value::Unsigned(u64::MAX)),
                None,
                Some(Value::Number(f64::NAN)),
                Some(Value::Signed(-27)),
            ],
        };
        assert_eq!(
            format::raw(numeric_cell(Some(&sample), 0).unwrap()),
            u64::MAX.to_string()
        );
        assert!(numeric_cell(Some(&sample), 1).is_none());
        assert!(numeric_cell(Some(&sample), 2).is_none());
        assert_eq!(format::raw(numeric_cell(Some(&sample), 3).unwrap()), "-27");
        assert!(numeric_cell(Some(&sample), 4).is_none());
        assert!(numeric_cell(None, 0).is_none());
    }

    #[test]
    fn one_to_four_rows_leave_room_on_all_sides_of_a_wide_card() {
        let labels = [
            "CH1".to_owned(),
            "温度".to_owned(),
            "X".to_owned(),
            "Y".to_owned(),
        ];
        let units = ["mA", "°C", "", "V"];
        for count in 1..=ROW_LIMIT {
            let g = geometry(800., 300., &labels[..count], &units[..count]);
            assert!(g.width() < 400.);
            assert!(g.row_h * count as f32 + space::XS * ((count - 1) as f32) < 300.);
            assert_eq!(g.font, FONT_SIZE_3XL);
            assert!(g.label >= caption_em("CH1") * g.font);
            assert!(g.unit >= caption_em("mA") * g.font);
            assert!(g.value >= caption_em("12.3") * g.font);
        }
    }

    #[test]
    fn changing_digits_and_missing_frames_keep_the_group_stable() {
        // Keep the layout API independent of frames, including missing frames.
        let measure: fn(f32, f32, &[String], &[&str]) -> Geometry = geometry;
        let labels = ["电流".to_owned(), "CH2".to_owned()];
        let units = ["mA", "V"];
        let frames = [
            [Some(Value::Number(0.)), Some(Value::Signed(-1))],
            [Some(Value::Number(1e-12)), Some(Value::Number(1e20))],
            [None, Some(Value::Number(-1.23456e-12))],
            [
                Some(Value::Signed(i32::MIN)),
                Some(Value::Unsigned(u64::MAX)),
            ],
            [None, None],
        ];
        for width in [214., 320., 800.] {
            let g = measure(width, 100., &labels, &units);
            let left = (width - g.width()) / 2.;
            let right = left + g.label + g.gap + g.value;
            assert!(left >= -0.01 && right + g.gap + g.unit <= width + 0.01);
            for values in frames {
                let frame = SampleRow {
                    seq: 1,
                    time_ms: 1,
                    gap_before: false,
                    values: values.to_vec(),
                };
                for i in 0..2 {
                    let cell = numeric_cell(Some(&frame), i);
                    let text = format::visible(cell);
                    if text.len() > 16 {
                        assert!(caption_em(&text) * g.font > g.value);
                        assert_eq!(format::raw(cell.unwrap()), text);
                    } else if width == 800. {
                        let em: f32 = text
                            .chars()
                            .map(|c| match c {
                                '-' => 0.42,
                                '.' => 0.32,
                                '—' => 1.,
                                _ => 0.62,
                            })
                            .sum();
                        assert!(em * g.font <= g.value);
                    }
                }
                assert_eq!(measure(width, 100., &labels, &units), g);
            }
        }
    }

    #[test]
    fn long_labels_units_and_number_columns_fit_tiny_and_wide_cards() {
        let labels = [
            "very long device label".repeat(4),
            "温度 / 加速度".repeat(6),
        ];
        let units = ["millivolts per second", "摄氏度每分钟"];
        for width in [0., 5., 134., 214., 240., 600.] {
            let g = geometry(width, 150., &labels, &units);
            assert!(g.label >= 0. && g.unit >= 0. && g.value >= 0.);
            assert!(g.width() <= width + 0.01);
            let half = (width - 2. * g.gap) * 0.5;
            assert!(g.value >= half.min(VALUE_EM * g.font) - 0.01);
            assert!(g.font >= FONT_SIZE_LG);
        }
        let g = geometry(160., 8., &labels, &["", ""]);
        assert_eq!(g.unit, 0.);
        assert_eq!(g.row_h, MIN_ROW_H);
        assert!(g.width() <= 160.01);
    }
}

// Numeric readouts keep a stable unit anchor as values gain/lose digits.
// Reserve enough width for six significant digits in scientific notation.
fn inline_geometry(width: f32, height: f32, unit: &str) -> (f32, f32, f32, f32) {
    let gap = space::XS.min(width.max(0.));
    let unit_em = unit
        .chars()
        .map(|c| if c.is_ascii() { 0.65 } else { 1.0 })
        .sum::<f32>();
    let room = (width - gap).max(0.);
    let font = (room / (7.5 + unit_em.min(6.) * 0.75))
        .min(height)
        .clamp(18., 36.);
    let unit_font = font * 0.75;
    let unit_width = if unit.is_empty() {
        0.
    } else {
        (unit_em * unit_font + space::XS).min(room * 0.35)
    };
    let value_width = (font * 7.5).min((room - unit_width).max(0.));
    (font, value_width, unit_width, gap)
}

pub(super) fn single(
    v: Option<Value<'_>>,
    limits: Option<&DisplayLimits>,
    label: &str,
    unit: &str,
    t: Tokens,
    en: bool,
    width: f32,
    height: f32,
) -> Div {
    let compiled = limits.and_then(DisplayLimits::compile);
    let text = matches!(v, Some(Value::Text(_) | Value::Words(..)));
    let len = format::visible_limited(v, compiled.as_ref())
        .0
        .chars()
        .count()
        .max(1) as f32;
    let size = if text {
        ((width - space::SM).max(0.) / (len * 0.57)).clamp(18., 22.)
    } else {
        // Keep a stable type scale as the numeric string changes length.
        ((width - space::SM).max(0.) / VALUE_EM).clamp(18., 36.)
    };
    let status = match v {
        None => word(en, "当前缺测", "Current missing"),
        Some(Value::Number(n)) if !n.is_finite() => word(en, "非有限值", "Non-finite"),
        _ => "",
    };
    let size = size.min(if !status.is_empty() {
        (height - 24.).clamp(18., 36.)
    } else {
        height.clamp(18., 36.)
    });
    let status_row = |d: Div| {
        d.when(!status.is_empty(), |d| {
            d.child(
                row()
                    .w_full()
                    .justify_center()
                    .child(hint(status, t).truncate()),
            )
        })
    };
    let body = stack().size_full().justify_center().gap(px(space::XS));
    if label.is_empty() && unit.is_empty() {
        return status_row(
            body.child(
                div()
                    .w_full()
                    .text_center()
                    .child(format::value_with_limits(
                        v,
                        compiled.as_ref(),
                        "latest-value",
                        t,
                        en,
                        size,
                    )),
            ),
        );
    }
    let label_width = if label.is_empty() {
        0.
    } else {
        (caption_em(label) * 36. + space::XS).min(width * 0.35)
    };
    let (font, value_width, unit_width, gap) = inline_geometry(
        (width - label_width - if label_width > 0. { space::XS } else { 0. }).max(0.),
        if status.is_empty() {
            height
        } else {
            (height - 24.).max(0.)
        },
        unit,
    );
    let font = if matches!(v, Some(Value::Text(_) | Value::Words(..))) {
        font.min(22.)
    } else {
        font
    };
    let unit_label = unit.to_owned();
    let exact_unit = unit_label.clone();
    let label_text = label.to_owned();
    let exact_label = label_text.clone();
    status_row(
        body.child(
            row()
                .w_full()
                .items_center()
                .justify_center()
                .gap(px(gap))
                .when(label_width > 0., |d| {
                    d.child(
                        div()
                            .w(px(label_width))
                            .flex_none()
                            .truncate()
                            .text_size(px(font))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(t.ink))
                            .id("latest-caption")
                            .child(label_text)
                            .tooltip(move |win, cx| {
                                Tooltip::new(exact_label.clone()).build(win, cx)
                            }),
                    )
                })
                .child(
                    div()
                        .w(px(value_width))
                        .flex_none()
                        .min_w_0()
                        .text_right()
                        .child(format::value_with_limits(
                            v,
                            compiled.as_ref(),
                            "latest-value",
                            t,
                            en,
                            font,
                        )),
                )
                .when(!unit.is_empty(), |d| {
                    d.child(
                        hint(unit_label, t)
                            .id("latest-unit")
                            .w(px(unit_width))
                            .flex_none()
                            .text_size(px(font * 0.75))
                            .truncate()
                            .tooltip(move |win, cx| {
                                Tooltip::new(exact_unit.clone()).build(win, cx)
                            }),
                    )
                }),
        ),
    )
}

#[test]
fn inline_unit_geometry_is_bounded_and_does_not_depend_on_value_digits() {
    for width in [80., 120., 240., 600.] {
        for unit in ["°C", "m/s²", "very long display unit"] {
            let (size, value, unit, gap) = inline_geometry(width, 120., unit);
            assert!((18. ..=36.).contains(&size));
            assert!(value + unit + gap <= width + 0.01);
            assert!(value > unit);
        }
    }
}
