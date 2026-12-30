use super::*;
use gpui_kit::{component::tooltip::Tooltip, uniform_list};
use janus_services::dashboard::{Group, SampleRow};
use std::ops::Range;

// Header and rows share one horizontal viewport. Sequence/time have fixed
// widths; all value columns grow together above their readable minimum.
const SEQUENCE_WIDTH: f32 = 64.;
const TIME_WIDTH: f32 = 84.;
const CELL_MIN: f32 = 104.;
// The dashboard service exposes a bounded 128-record exact-sample window.
// Virtualize it instead of limiting the user to twelve rendered rows.
const HISTORY: usize = 128;

fn grid_width(width: f32, columns: usize) -> (f32, f32) {
    let fixed = SEQUENCE_WIDTH + TIME_WIDTH + space::SM * (columns + 1) as f32;
    let cell = ((width - fixed) / columns.max(1) as f32).max(CELL_MIN);
    (fixed + cell * columns as f32, cell)
}

// GPUI requests newest-first indices. Iterate the feed in its original
// direction until the visible slice so points() keeps its real predecessor
// and the missing-value break on both sides of a gap.
fn single_rows<'a>(
    points: impl Iterator<Item = Point<'a>>,
    total: usize,
    range: Range<usize>,
) -> Vec<SampleRow<'a>> {
    let mut rows = points
        .skip(total - range.end)
        .take(range.len())
        .map(|p| SampleRow {
            seq: p.seq,
            time_ms: p.time_ms,
            gap_before: p.gap_before,
            values: vec![p.value],
        })
        .collect::<Vec<_>>();
    rows.reverse();
    rows
}

fn visible_rows<'a>(
    feed: &'a Feed,
    group: Group,
    columns: &'a [fields::Source],
    total: usize,
    range: Range<usize>,
) -> Vec<SampleRow<'a>> {
    if columns.is_empty() || range.is_empty() || range.end > total.min(HISTORY) {
        return Vec::new();
    }
    if let [field] = columns {
        return single_rows(feed.points(group, field.key()), total, range);
    }
    // Always select columns from one record. The extra predecessor used
    // internally by recent_samples preserves the oldest visible gap marker.
    let keys = columns.iter().map(fields::Source::key).collect::<Vec<_>>();
    feed.recent_samples(group, &keys, range.end)
        .into_iter()
        .rev()
        .skip(range.start)
        .take(range.len())
        .collect()
}

fn record(id: u32, sample: SampleRow<'_>, column: f32, t: Tokens, en: bool) -> Div {
    let mut item = row()
        .w_full()
        .h(px(control::FORM))
        .gap(px(space::SM))
        .border_b_1()
        .border_color(rgb(t.line))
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
    for (i, value) in sample.values.into_iter().enumerate() {
        item = item.child(
            div()
                .w(px(column))
                .flex_none()
                .min_w_0()
                .text_right()
                .child(format::value(
                    value,
                    format!("grid-cell-{id}-{}-{i}", sample.seq),
                    t,
                    en,
                    crate::theme::typography::FONT_SIZE_SM,
                )),
        );
    }
    item
}

pub(super) fn render(
    feed: &Feed,
    card: &Card,
    widget: &Widget,
    t: Tokens,
    en: bool,
    width: f32,
) -> Div {
    let id = widget.id;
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
        let mut caption = if widget.series.len() == 1 {
            word(en, "数值", "Value").to_owned()
        } else {
            line.field.label()
        };
        if !line.unit.is_empty() {
            caption.push_str(&format!(" ({})", line.unit));
        }
        let full = caption.clone();
        header = header.child(
            hint(caption, t)
                .id(format!("grid-head-{id}-{i}"))
                .w(px(column))
                .flex_none()
                .truncate()
                .text_right()
                .tooltip(move |win, cx| Tooltip::new(full.clone()).build(win, cx)),
        );
    }
    let source = card.group;
    let count = feed.rows().filter(|r| group(r) == source).count();
    let body = div().flex_1().min_h_0().w_full();
    let body = if count == 0 {
        body.child(hint("—", t))
    } else {
        // Own just a bounded view of Arc records for GPUI's deferred callback.
        // No text payload or rendered cell is copied for offscreen rows.
        let snapshot = feed.clone();
        let columns = widget
            .series
            .iter()
            .map(|l| l.field.clone())
            .collect::<Vec<_>>();
        body.child(
            uniform_list(
                ("dashboard-grid-rows", u64::from(id)),
                count.min(HISTORY),
                move |range, _, _| {
                    visible_rows(&snapshot, source, &columns, count, range)
                        .into_iter()
                        .map(|sample| record(id, sample, column, t, en))
                        .collect::<Vec<_>>()
                },
            )
            .size_full()
            .min_h_0(),
        )
    };
    div().size_full().min_w_0().child(
        div()
            .id(("dashboard-grid-x", u64::from(id)))
            .size_full()
            .min_w_0()
            .overflow_x_scroll()
            .child(
                stack()
                    .w(px(total))
                    .flex_none()
                    .h_full()
                    .gap(px(space::XS))
                    .child(header)
                    .child(body),
            ),
    )
}

#[test]
fn grid_visible_range_keeps_newest_first_and_preserves_exact_values_and_gaps() {
    let points = (1..=150u64).map(|seq| Point {
        seq,
        time_ms: seq / 2,
        gap_before: matches!(seq, 149 | 148),
        value: match seq {
            150 => Some(Value::Unsigned(u64::MAX)),
            149 => None,
            148 => Some(Value::Text("原文,1.2300")),
            _ => Some(Value::Unsigned(seq)),
        },
    });
    let newest = single_rows(points.clone(), 150, 0..3);
    assert_eq!(
        newest.iter().map(|r| r.seq).collect::<Vec<_>>(),
        [150, 149, 148]
    );
    assert_eq!(newest[0].values, [Some(Value::Unsigned(u64::MAX))]);
    assert_eq!(newest[1].values, [None]);
    assert_eq!(newest[2].values, [Some(Value::Text("原文,1.2300"))]);
    assert!(newest[1].gap_before && newest[2].gap_before);
    assert_eq!(newest[1].time_ms, newest[2].time_ms);
    let last = single_rows(points, 150, HISTORY - 2..HISTORY);
    assert_eq!(last.iter().map(|r| r.seq).collect::<Vec<_>>(), [24, 23]);
    assert!(!last[1].gap_before);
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

#[test]
fn virtual_grid_scrolls_the_same_record_window_without_crossing_columns() {
    use std::{
        io::Write,
        net::TcpListener,
        time::{Duration, Instant},
    };
    let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut service = janus_services::AppService::new();
    let device = service.connect_tcp(server.local_addr().unwrap()).unwrap();
    let (mut peer, _) = server.accept().unwrap();
    peer.set_nodelay(true).unwrap();
    let binding = service
        .bind_protocol(
            service.stream_binding(device).unwrap(),
            "justfloat",
            1,
            None,
        )
        .unwrap();
    let mut feed = Feed::attach(&service, binding).unwrap();
    // JustFloat intentionally discards bytes through its first tail to sync.
    // Start with an empty synchronization tail, then 150 complete records.
    let mut bytes = f32::INFINITY.to_le_bytes().to_vec();
    for n in 1..=150 {
        bytes.extend_from_slice(&(n as f32).to_le_bytes());
        bytes.extend_from_slice(&(-(n as f32)).to_le_bytes());
        bytes.extend_from_slice(&f32::INFINITY.to_le_bytes());
    }
    peer.write_all(&bytes).unwrap();
    peer.flush().unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    while feed.watermark().0 < 150 {
        service.pump();
        assert!(feed.refresh(&service));
        assert!(
            Instant::now() < deadline,
            "TCP fixture did not reach 150 records"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    let columns = [
        fields::Source::Signal("CH1".into()),
        fields::Source::Signal("CH2".into()),
    ];
    let count = feed.rows().count();
    assert_eq!(count, 150);
    for range in [0..3, 49..54, 126..128] {
        let rows = visible_rows(&feed, Group::Generic, &columns, count, range.clone());
        assert_eq!(rows.len(), range.len());
        for (row, index) in rows.iter().zip(range) {
            let expected = (150 - index) as f64;
            assert_eq!(
                row.values,
                [
                    Some(Value::Number(expected)),
                    Some(Value::Number(-expected))
                ]
            );
            assert_eq!(row.seq as usize, 150 - index);
            assert!(!row.gap_before);
        }
    }
    assert!(visible_rows(&feed, Group::Generic, &columns, count, 128..130).is_empty());
}
