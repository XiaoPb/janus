use super::*;
use gpui_kit::{component::tooltip::Tooltip, uniform_list};
use janus_services::dashboard::{FeedOrigin, Group, SampleRow};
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

const MAX_CSV_BYTES: usize = 16 * 1024 * 1024;

// A CSV is intended for spreadsheets as well as text editors. Only
// untrusted textual cells/headers are protected against formula execution;
// negative numeric values remain exactly numeric. Control characters are
// shown explicitly, matching the existing protocol CSV text-cell policy.
fn csv_text(text: &str) -> String {
    let mut safe = String::new();
    for c in text.chars() {
        if c.is_control() {
            safe.extend(c.escape_default());
        } else {
            safe.push(c);
        }
    }
    if safe.trim_start().starts_with(['=', '+', '-', '@']) {
        safe.insert(0, '\'');
    }
    if safe.contains([',', '"']) {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe
    }
}

#[derive(Debug)]
struct CsvSnapshot {
    text: String,
    rows: usize,
}

fn serialize_csv(headers: &[String], rows: &[SampleRow<'_>]) -> Result<CsvSnapshot, &'static str> {
    use std::fmt::Write;
    let mut text = String::from("Seq,Time ms,Gap before");
    for name in headers {
        text.push(',');
        text.push_str(&csv_text(name));
    }
    text.push_str("\r\n");
    for row in rows {
        let _ = write!(
            text,
            "{},{},{}",
            row.seq,
            row.time_ms,
            u8::from(row.gap_before)
        );
        for col in 0..headers.len() {
            text.push(',');
            match row.values.get(col).copied().flatten() {
                None => {}
                Some(Value::Text(value)) => text.push_str(&csv_text(value)),
                Some(value) => text.push_str(&format::raw(value)),
            }
            if text.len() > MAX_CSV_BYTES {
                return Err("too large");
            }
        }
        text.push_str("\r\n");
        if text.len() > MAX_CSV_BYTES {
            return Err("too large");
        }
    }
    Ok(CsvSnapshot {
        text,
        rows: rows.len(),
    })
}

fn snapshot(feed: &Feed, card: &Card, widget: &Widget) -> Result<CsvSnapshot, &'static str> {
    let group_id = card.group;
    let count = feed.rows().filter(|r| group(r) == group_id).count();
    let columns = widget
        .series
        .iter()
        .map(|line| line.field.clone())
        .collect::<Vec<_>>();
    let rows = visible_rows(feed, group_id, &columns, count, 0..count.min(HISTORY));
    if rows.is_empty() {
        return Err("empty");
    }
    let headers = widget
        .series
        .iter()
        .map(|line| field_caption(line))
        .collect::<Vec<_>>();
    serialize_csv(&headers, &rows)
}

fn caption(line: &Line, count: usize, en: bool) -> String {
    if count != 1 {
        return field_caption(line);
    }
    let mut label = word(en, "数值", "Value").to_owned();
    if !line.unit.is_empty() {
        label.push_str(&format!(" ({})", line.unit));
    }
    label
}

fn field_caption(line: &Line) -> String {
    let mut label = line.field.label();
    if !line.unit.is_empty() {
        label.push_str(&format!(" ({})", line.unit));
    }
    label
}
#[derive(Clone)]
struct TableRequest {
    board: Uuid,
    revision: u64,
    widget: u32,
    origin: Option<FeedOrigin>,
}

impl TableRequest {
    fn read(&self, app: &JanusApp) -> Result<CsvSnapshot, &'static str> {
        let w = &app.dashboard;
        if app.route != crate::Route::Dashboard
            || w.editing
            || w.busy
            || w.doc.board_id != self.board
            || w.revision != self.revision
            || w.enlarged.is_some_and(|id| id != self.widget)
        {
            return Err("stale");
        }
        let widget = w
            .doc
            .get(self.widget)
            .filter(|c| c.kind == Kind::Table)
            .ok_or("stale")?;
        let s = w
            .doc
            .sections
            .iter()
            .find(|s| {
                s.id == widget.section
                    && !s.collapsed
                    && s.filter.is_none_or(|slot| widget.uses(slot))
            })
            .ok_or("stale")?;
        // Read the exact same filtered, paused, or retained feed the table
        // displays, not the underlying transport record history or a new source.
        let mut query = super::super::query::Query::new(w, s);
        query.select(widget);
        let (feed, card) = query.table_source(widget).ok_or("empty")?;
        self.read_source(feed, &card, widget)
    }

    fn read_source(
        &self,
        feed: &Feed,
        card: &Card,
        widget: &Widget,
    ) -> Result<CsvSnapshot, &'static str> {
        // A replay seek or reopen changes recording generation without
        // changing the portable board revision. Fence the original source,
        // but intentionally accept newer rows within that same generation.
        if self.origin.as_ref() != Some(feed.origin()) {
            return Err("stale");
        }
        if !current(feed, card) {
            return Err("empty");
        }
        snapshot(feed, card, widget)
    }
}

fn table_notice(app: &mut JanusApp, ok: bool, detail: String, en: bool) {
    use crate::operation_notice::{Notice, NoticeKind};
    app.enqueue_notice(Notice::new(
        if ok {
            NoticeKind::Success
        } else {
            NoticeKind::Warn
        },
        word(en, "数据表", "Data grid"),
        detail,
    ));
}

pub(in crate::pages::dashboard) fn controls(
    app: &JanusApp,
    widget: &Widget,
    origin: Option<FeedOrigin>,
    cx: &Context<JanusApp>,
) -> Div {
    use crate::components::app_icon::{Icon, IconId};
    use gpui_kit::{AppContext, ClipboardItem, component::button::ButtonVariants as _};
    let id = widget.id;
    let request = TableRequest {
        board: app.dashboard.doc.board_id,
        revision: app.dashboard.revision,
        widget: id,
        origin,
    };
    let available = request.origin.is_some();
    let copy_request = request.clone();
    let en = app.language == Language::English;
    let button = |key: &'static str, label: &'static str, glyph: IconId| {
        Button::new((key, u64::from(id)))
            .ghost()
            .size(px(control::ICON_COMPACT))
            .p_0()
            .disabled(!available || app.dashboard.busy)
            .tooltip(label)
            .accessibility_label(label)
            .child(Icon::new(glyph).size(px(control::INLINE_ICON)))
    };
    let copy = word(en, "复制表格 CSV", "Copy table as CSV");
    let export = word(en, "导出表格 CSV", "Export table CSV");
    row().flex_none().gap(px(space::XS))
        .child(div().debug_selector(move || format!("board-table-copy-{id}")).child(
            button("board-table-copy", copy, IconId::Copy).on_click(cx.listener(move |app, _, _, cx| {
                let en = app.language == Language::English;
                match copy_request.read(app) {
                    Ok(data) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(data.text));
                        table_notice(app, true, format!("{} {}", word(en, "已复制行数：", "Copied rows:"), data.rows), en);
                    }
                    Err(reason) => invalid_snapshot_notice(app, reason, en),
                }
                cx.stop_propagation();
                cx.notify();
            })),
        ))
        .child(div().debug_selector(move || format!("board-table-export-{id}")).child(
            button("board-table-export", export, IconId::Export).on_click(cx.listener(move |app, _, _, cx| {
                let en = app.language == Language::English;
                let data = match request.read(app) {
                    Ok(data) => data,
                    Err(reason) => {
                        invalid_snapshot_notice(app, reason, en);
                        cx.notify();
                        return;
                    }
                };
                let Some(dir) = crate::platform_paths::export_start_dir(None, || Some(".".into())) else {
                    table_notice(app, false, word(en, "无法获取本地保存目录", "No local save directory").to_owned(), en);
                    cx.notify();
                    return;
                };
                let picker = cx.prompt_for_new_path(&dir, Some("dashboard-table.csv"));
                cx.spawn(async move |this, cx| {
                    let rows = data.rows;
                    let result = match picker.await {
                        Ok(Ok(Some(path))) => Some(cx.background_spawn(async move {
                            janus_services::write_plot_export(&path, data.text.as_bytes(), "csv")
                        }).await),
                        Ok(Ok(None)) => None,
                        _ => Some(Err(String::new())),
                    };
                    if let Some(result) = result {
                        let _ = this.update(cx, |app, cx| {
                            let en = app.language == Language::English;
                            match result {
                                Ok(()) => table_notice(app, true, format!("{} {}", word(en, "已导出行数：", "Exported rows:"), rows), en),
                                Err(message) => {
                                    // The shared service validates extension/local path,
                                    // never overwrites, and reports write failures.
                                    let detail = if en || message.is_empty() {
                                        word(en, "无法保存本地 CSV，请检查路径、文件是否已存在及权限", "Could not save CSV. Check the local path, existing file, and permissions.").to_owned()
                                    } else {
                                        message
                                    };
                                    table_notice(app, false, detail, en);
                                }
                            }
                            cx.notify();
                        });
                    }
                }).detach();
                cx.stop_propagation();
            })),
        ))
}

fn invalid_snapshot_notice(app: &mut JanusApp, reason: &str, en: bool) {
    let detail = match reason {
        "too large" => word(en, "表格快照超过 16 MiB", "Table snapshot exceeds 16 MiB"),
        "stale" => word(en, "表格已切换或失效", "Table changed or expired"),
        _ => word(en, "没有可导出的显示数据", "No displayed data to export"),
    };
    table_notice(app, false, detail.to_owned(), en);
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
        item = item.child(format::grid_cell(
            value,
            format!("grid-cell-{id}-{}-{i}", sample.seq),
            column,
            t,
            en,
        ));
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
        let caption = caption(line, widget.series.len(), en);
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

#[cfg(all(test, feature = "fixture-driver", debug_assertions))]
#[gpui_kit::test]
fn grid_cell_hit_regions_preserve_raw_values_and_skip_missing(cx: &mut gpui_kit::TestAppContext) {
    use gpui_kit::{Render, point, size};
    struct Grid;
    impl Render for Grid {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            record(
                7,
                SampleRow {
                    seq: 99,
                    time_ms: 42,
                    gap_before: true,
                    values: vec![
                        Some(Value::Number(1.23456789)),
                        None,
                        Some(Value::Unsigned(u64::MAX)),
                    ],
                },
                CELL_MIN,
                Tokens::LIGHT,
                true,
            )
        }
    }
    cx.update(|cx| gpui_kit::init(cx));
    let (_, view) = cx.add_window_view(|_, _| Grid);
    view.simulate_resize(size(px(grid_width(0., 3).0), px(control::FORM)));
    view.update(|win, cx| {
        win.refresh();
        win.draw(cx).clear(cx);
    });
    for (i, expected) in ["1.23456789", "1.23456789", "18446744073709551615"]
        .iter()
        .enumerate()
    {
        let x = SEQUENCE_WIDTH
            + TIME_WIDTH
            + space::SM * 2.
            + CELL_MIN / 2.
            + i as f32 * (CELL_MIN + space::SM);
        view.simulate_click(point(px(x), px(control::FORM / 2.)), Default::default());
        assert_eq!(
            view.read_from_clipboard().unwrap().text().as_deref(),
            Some(*expected)
        );
    }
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
    let exported = serialize_csv(
        &["CH1 (mV)".into(), "CH2 (mV)".into()],
        &visible_rows(&feed, Group::Generic, &columns, count, 0..HISTORY),
    )
    .unwrap();
    assert_eq!(exported.rows, 128);
    let lines = exported.text.lines().collect::<Vec<_>>();
    assert_eq!(lines.len(), 129);
    assert_eq!(lines[0], "Seq,Time ms,Gap before,CH1 (mV),CH2 (mV)");
    for (line, seq) in lines[1..].iter().zip((23..=150).rev()) {
        let cells = line.split(',').collect::<Vec<_>>();
        assert_eq!(cells.len(), 5);
        assert_eq!(cells[0].parse::<u64>().unwrap(), seq);
        assert_eq!(cells[2], "0");
        assert_eq!(cells[3].parse::<f64>().unwrap(), seq as f64);
        assert_eq!(cells[4].parse::<f64>().unwrap(), -(seq as f64));
    }
}

#[test]
fn table_csv_preserves_exact_numeric_and_sparse_cells_and_sanitizes_text() {
    let headers = [
        "=formula".into(),
        "Current (mA)".into(),
        "missing".into(),
        "msg".into(),
        "quoted, header".into(),
    ];
    let rows = vec![
        SampleRow {
            seq: u64::MAX,
            time_ms: 42,
            gap_before: true,
            values: vec![
                Some(Value::Unsigned(u64::MAX)),
                Some(Value::Number(-0.000012345678)),
                None,
                Some(Value::Text(" =cmd(1,2)")),
                Some(Value::Text("a\"b\nc")),
            ],
        },
        SampleRow {
            seq: 3,
            time_ms: 40,
            gap_before: false,
            values: vec![
                Some(Value::Signed(-1)),
                Some(Value::Number(0.0)),
                Some(Value::Text("+test")),
                None,
                Some(Value::Words(1, u32::MAX)),
            ],
        },
    ];
    let csv = serialize_csv(&headers, &rows).unwrap();
    assert_eq!(csv.rows, 2);
    assert_eq!(
        csv.text,
        concat!(
            "Seq,Time ms,Gap before,'=formula,Current (mA),missing,msg,\"quoted, header\"\r\n",
            "18446744073709551615,42,1,18446744073709551615,-0.000012345678,,\"' =cmd(1,2)\",\"a\"\"b\\nc\"\r\n",
            "3,40,0,-1,0,'+test,,00000001 FFFFFFFF\r\n",
        )
    );
}

#[test]
fn table_request_rejects_old_recording_generation_but_accepts_new_rows_of_same_origin() {
    use janus_services::dashboard::replay::{Clock, Format, Recording};
    use std::{io::Cursor, sync::atomic::AtomicBool, time::Duration};

    let cancel = AtomicBool::new(false);
    let open = || {
        Recording::new(
            Cursor::new("TimeMs,CH1\n0,1\n100,2\n200,3\n"),
            Format::Wide {
                skip: 0,
                clock: Clock::Milliseconds("TimeMs".into()),
                fields: vec![],
            },
            &cancel,
        )
        .unwrap()
    };
    let mut board = Board::default();
    board.slots.push(Slot {
        id: 1,
        label: "source".into(),
        protocol: "justfloat".into(),
        protocol_version: Some(1),
        max_age_ms: None,
    });
    let card = Card {
        group: Group::Generic,
        source: fields::Source::Signal("CH1".into()),
        kind: Kind::Table,
        span: 12,
    };
    let id = board.append(1, 1, &card);
    let widget = board.get(id).unwrap();
    let capture = |feed: &Feed| TableRequest {
        board: board.board_id,
        revision: 0,
        widget: id,
        origin: Some(feed.origin().clone()),
    };

    let mut player = open();
    player.play();
    player.poll(Duration::ZERO, &cancel);
    let old = capture(player.feed());
    assert_eq!(
        old.read_source(player.feed(), &card, widget).unwrap().rows,
        1
    );
    // A new row before the click is accepted if it is the same exact source.
    player.poll(Duration::from_millis(100), &cancel);
    assert_eq!(
        old.read_source(player.feed(), &card, widget).unwrap().rows,
        2
    );

    // Seeking the same file changes only the recording generation, not the
    // board, card id or revision. Even when the new watermark matches, reject.
    player.seek(0, &cancel).unwrap();
    assert_eq!(
        old.read_source(player.feed(), &card, widget).unwrap_err(),
        "stale"
    );
    player.play();
    player.poll(Duration::from_millis(100), &cancel);
    assert_eq!(
        old.read_source(player.feed(), &card, widget).unwrap_err(),
        "stale"
    );
    let after_seek = capture(player.feed());
    assert_eq!(
        after_seek
            .read_source(player.feed(), &card, widget)
            .unwrap()
            .rows,
        2
    );

    let mut reopened = open();
    reopened.play();
    reopened.poll(Duration::from_millis(100), &cancel);
    assert_eq!(reopened.feed().watermark(), player.feed().watermark());
    assert_eq!(
        after_seek
            .read_source(reopened.feed(), &card, widget)
            .unwrap_err(),
        "stale"
    );
    assert_eq!(
        capture(reopened.feed())
            .read_source(reopened.feed(), &card, widget)
            .unwrap()
            .rows,
        2
    );
}
