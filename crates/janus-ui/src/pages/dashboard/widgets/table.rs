use super::*;
// Fixed numeric columns keep consecutive records aligned as the value column flexes.
const SEQUENCE_WIDTH: f32 = 64.;
const TIME_WIDTH: f32 = 84.;
pub(super) fn render(p: &VecDeque<Point<'_>>, unit: &str, t: Tokens, en: bool) -> Div {
    let header = row()
        .gap(px(space::SM))
        .w_full()
        .border_b_1()
        .border_color(rgb(t.line))
        .pb(px(space::XS))
        .child(hint(word(en, "序号", "Seq"), t).w(px(SEQUENCE_WIDTH)))
        .child(hint(word(en, "时间 ms", "Time ms"), t).w(px(TIME_WIDTH)))
        .child(
            hint(
                if unit.is_empty() {
                    word(en, "数值", "Value").into()
                } else {
                    format!("{} ({unit})", word(en, "数值", "Value"))
                },
                t,
            )
            .flex_1()
            .text_right()
            .truncate(),
        );
    let mut body = stack()
        .id("dashboard-table-rows")
        .flex_1()
        .min_h_0()
        .w_full()
        .gap(px(space::XS))
        .overflow_y_scroll();
    for point in p.iter().rev().take(12) {
        body = body.child(
            row()
                .w_full()
                .gap(px(space::SM))
                .border_b_1()
                .border_color(rgb(t.line))
                .pb(px(space::XS))
                .child(
                    hint(point.seq.to_string(), t)
                        .w(px(SEQUENCE_WIDTH))
                        .truncate(),
                )
                .child(
                    hint(
                        format!(
                            "{}{}",
                            if point.gap_before { "↯ " } else { "" },
                            point.time_ms
                        ),
                        t,
                    )
                    .w(px(TIME_WIDTH))
                    .truncate(),
                )
                .child(div().flex_1().min_w_0().text_right().child(format::value(
                    point.value,
                    ("seq", point.seq),
                    t,
                    en,
                    13.,
                ))),
        );
    }
    if p.is_empty() {
        body = body.child(hint("—", t));
    }
    stack()
        .size_full()
        .gap(px(space::XS))
        .child(header.flex_none())
        .child(body)
}

// Same-record Data Grid. The outer horizontal viewport scrolls the header
// and body together; the inner viewport only scrolls the newest-first rows.
const CELL_MIN: f32 = 104.;
fn grid_width(width: f32, columns: usize) -> (f32, f32) {
    let fixed = SEQUENCE_WIDTH + TIME_WIDTH + space::SM * (columns + 1) as f32;
    let cell = ((width - fixed) / columns.max(1) as f32).max(CELL_MIN);
    (fixed + cell * columns as f32, cell)
}
pub(super) fn render_grid(
    rows: &[janus_services::dashboard::SampleRow<'_>],
    widget: &Widget,
    t: Tokens,
    en: bool,
    width: f32,
) -> Div {
    let (total, column) = grid_width(width, widget.series.len());
    let mut header = row()
        .w_full()
        .gap(px(space::SM))
        .flex_none()
        .border_b_1()
        .border_color(rgb(t.line))
        .pb(px(space::XS))
        .child(
            hint(word(en, "序号", "Seq"), t)
                .w(px(SEQUENCE_WIDTH))
                .flex_none(),
        )
        .child(
            hint(word(en, "时间 ms", "Time ms"), t)
                .w(px(TIME_WIDTH))
                .flex_none(),
        );
    for (i, line) in widget.series.iter().enumerate() {
        let caption = if line.unit.is_empty() {
            line.field.label()
        } else {
            format!("{} ({})", line.field.label(), line.unit)
        };
        let full = caption.clone();
        header = header.child(
            hint(caption, t)
                .id(format!("grid-head-{}-{i}", widget.id))
                .w(px(column))
                .flex_none()
                .truncate()
                .text_right()
                .tooltip(move |win, cx| {
                    gpui_kit::component::tooltip::Tooltip::new(full.clone()).build(win, cx)
                }),
        );
    }
    let mut body = stack()
        .id(("dashboard-grid-rows", u64::from(widget.id)))
        .flex_1()
        .min_h_0()
        .w_full()
        .gap(px(space::XS))
        .overflow_y_scroll();
    for sample in rows.iter().rev() {
        let mut item = row()
            .w_full()
            .gap(px(space::SM))
            .flex_none()
            .border_b_1()
            .border_color(rgb(t.line))
            .pb(px(space::XS))
            .child(
                hint(sample.seq.to_string(), t)
                    .w(px(SEQUENCE_WIDTH))
                    .flex_none()
                    .truncate(),
            )
            .child(
                hint(
                    format!(
                        "{}{}",
                        if sample.gap_before { "↯ " } else { "" },
                        sample.time_ms
                    ),
                    t,
                )
                .w(px(TIME_WIDTH))
                .flex_none()
                .truncate(),
            );
        for (i, value) in sample.values.iter().enumerate() {
            item = item.child(
                div()
                    .w(px(column))
                    .flex_none()
                    .min_w_0()
                    .text_right()
                    .child(format::value(
                        *value,
                        format!("grid-cell-{}-{}-{i}", widget.id, sample.seq),
                        t,
                        en,
                        crate::theme::typography::FONT_SIZE_SM,
                    )),
            );
        }
        body = body.child(item);
    }
    if rows.is_empty() {
        body = body.child(hint("—", t));
    }
    // Width is never less than the columns' natural minimum, so narrow cards
    // retain every column and can scroll without cutting the rightmost values.
    div().size_full().min_w_0().child(
        div()
            .id(("dashboard-grid-x", u64::from(widget.id)))
            .size_full()
            .min_w_0()
            .overflow_x_scroll()
            .child(
                stack()
                    .w(px(total))
                    .h_full()
                    .gap(px(space::XS))
                    .child(header)
                    .child(body),
            ),
    )
}

#[test]
fn grid_keeps_column_width_on_narrow_and_wide_cards() {
    let (total, cell) = grid_width(180., 4);
    assert!(total > 180.);
    assert_eq!(cell, CELL_MIN);
    let (total, cell) = grid_width(960., 4);
    assert_eq!(total, 960.);
    assert!(cell > CELL_MIN);
}
