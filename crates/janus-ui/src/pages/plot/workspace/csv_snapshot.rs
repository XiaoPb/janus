//! The export snapshot table keeps display rows separate from output. Memory
//! snapshots save their exact bytes; indexed previews save a frozen streaming
//! request, never the truncated prefix.
use super::*;
use gpui_kit::{base::FocusTrapElement as _, component::tooltip::Tooltip, uniform_list};
use janus_services::indexed_csv_export::PlotCsvExport;

const DIALOG_WIDTH: f32 = 672.;
const DIALOG_HEIGHT: f32 = 400.;

/// Snapshot inputs are presentation-independent but depend on the exact chart
/// selection. A delayed result must not attach to a reordered/reused chart.
#[derive(Clone, Debug, PartialEq)]
struct PreviewSelection {
    chart_number: usize,
    column: Option<usize>,
    channels: Vec<(usize, i64)>,
    chart_range: (i64, i64),
    selection: Option<(i64, i64)>,
    include_stats: bool,
    axis: Axis,
}
impl PreviewSelection {
    fn capture(doc: &Document, id: usize, column: Option<usize>) -> Option<Self> {
        let chart = doc.charts.get(id)?;
        let channels = doc
            .ordered_lines(chart)
            .into_iter()
            .filter(|line| column.map_or(line.visible, |col| line.col == col))
            .map(|line| (line.col, line.delta))
            .collect();
        Some(Self {
            chart_number: chart.number,
            column,
            channels,
            chart_range: chart.range,
            selection: chart.selection,
            include_stats: doc.include_stats,
            axis: doc.axis().clone(),
        })
    }
    fn range(&self) -> (i64, i64) {
        self.selection.unwrap_or(self.chart_range)
    }
    fn still_matches(&self, doc: &Document) -> bool {
        doc.charts
            .iter()
            .position(|chart| chart.number == self.chart_number)
            .and_then(|id| Self::capture(doc, id, self.column))
            .as_ref()
            == Some(self)
    }
    fn indexed_request(
        &self,
        source: Arc<janus_services::indexed_csv::IndexedCsv>,
    ) -> Result<PlotCsvExport, String> {
        let request = PlotCsvExport::new(
            source,
            self.channels.clone(),
            self.range(),
            self.include_stats,
        )?;
        match self.axis {
            Axis::Index => request.with_rate_override(None),
            Axis::Regular { hz } => request.with_rate_override(Some(hz)),
            _ => Ok(request),
        }
    }
}

impl PlotWorkspace {
    pub(super) fn preview_snapshot(
        &mut self,
        id: usize,
        column: Option<usize>,
        window: &mut Window,
        cx: &mut Cx<'_>,
    ) {
        let tab = self.pane.active;
        let Some(doc) = self.current_mut() else {
            return;
        };
        let Some(binding) = PreviewSelection::capture(doc, id, column) else {
            return;
        };
        let range = binding.range();
        if let Some(source) = doc.indexed_source().cloned() {
            doc.cancel_pending_preview();
            doc.output = None;
            let request = match binding.indexed_request(source.clone()) {
                Ok(request) => request,
                Err(error) => {
                    defer_plot_failure(cx, window.window_handle(), error);
                    return;
                }
            };
            let token = doc.begin_indexed_preview();
            let worker_token = token.clone();
            let origin = window.window_handle();
            cx.notify();
            // App-scoped completion clears this document's matching pending
            // state even if its original detached window was closed meanwhile.
            cx.spawn(async move |this, cx| {
                let result = cx
                    .background_spawn(async move {
                        let preview = request.preview(&worker_token)?;
                        if preview.shown == 0 && !preview.truncated {
                            return Err("选区没有有效原始样本".into());
                        }
                        CsvSnapshot::from_indexed(request, preview)
                    })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    let origin_active = pane::scope(app, origin.window_id(), cx, |app, _| {
                        let w = &app.plot_workspace;
                        (w.pane.detached || (app.route == crate::Route::Plot && !app.searching))
                            && w.pane.active == tab
                    })
                    .unwrap_or(false);
                    let w = &mut app.plot_workspace;
                    let Some((_, doc)) = w.csv.documents.get_mut(&tab) else {
                        return;
                    };
                    if !doc.indexed_preview_matches(&token) {
                        return;
                    }
                    let accepted = origin_active
                        && doc
                            .indexed_source()
                            .is_some_and(|current| Arc::ptr_eq(current, &source))
                        && binding.still_matches(doc);
                    doc.cancel_pending_preview();
                    if !accepted {
                        cx.notify();
                        return;
                    }
                    match result {
                        Ok(snapshot) => {
                            doc.notice = None;
                            doc.output = Some(snapshot);
                            let weak = cx.entity().downgrade();
                            cx.defer(move |cx| {
                                let _ = origin.update(cx, |_, window, cx| {
                                    let _ = weak.update(cx, |app, cx| {
                                        pane::apply(app, window, cx, |app, window, cx| {
                                            if app.plot_workspace.pane.active == tab {
                                                focus_after_menu(tab, window, cx);
                                            }
                                        });
                                    });
                                });
                            });
                        }
                        Err(error) => {
                            doc.notice = None;
                            doc.output = None;
                            notify_plot_failure(
                                app,
                                crate::operation_notice::NoticeScope::Window(origin),
                                error,
                            );
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        if !binding
            .channels
            .iter()
            .any(|&(col, delta)| doc.data.window(col, range, delta).stats.n != 0)
        {
            doc.output = None;
            defer_plot_failure(cx, window.window_handle(), "选区没有有效原始样本".into());
            return;
        }
        doc.notice = None;
        doc.output = Some(CsvSnapshot::new(doc.data.slice_csv_channels(
            &binding.channels,
            range,
            binding.include_stats,
        )));
        focus_after_menu(tab, window, cx);
    }

    fn close_snapshot(&mut self, tab: usize) -> bool {
        if self.pane.active != tab {
            return false;
        }
        self.current_mut().is_some_and(|d| {
            let output = d.output.take().is_some();
            let pending = d.cancel_pending_preview();
            output || pending
        })
    }
}

pub(super) fn focus_after_menu(tab: usize, window: &mut Window, cx: &mut Cx<'_>) {
    // PopupMenu restores its trigger focus after executing the click handler.
    let view = cx.entity().downgrade();
    window.on_next_frame(move |window, cx| {
        let _ = view.update(cx, |app, cx| {
            pane::apply(app, window, cx, |app, window, cx| {
                let w = &app.plot_workspace;
                if (w.pane.detached || (app.route == crate::Route::Plot && !app.searching))
                    && w.pane.active == tab
                    && w.current().is_some_and(|d| d.output.is_some())
                {
                    window.focus(&w.pane.snapshot_focus, cx);
                }
            });
        });
    });
}

fn column_weight(index: usize) -> f32 {
    if index == 0 { 2. } else { 1. }
}

fn record(cells: &[String], t: Tokens, header: bool) -> gpui_kit::Div {
    let mut line = div()
        .flex()
        .h(px(control::FORM))
        .w_full()
        .items_center()
        .border_b_1()
        .border_color(rgb(t.line));
    if header {
        line = line.font_weight(FontWeight::SEMIBOLD);
    }
    for (column, text) in cells.iter().enumerate() {
        let mut cell = div()
            .flex_1()
            .flex_grow(column_weight(column))
            .min_w_0()
            .px(px(space::SM))
            .truncate();
        if column > 0 {
            cell = cell.border_l_1().border_color(rgb(t.line));
        }
        let title = compact_trace_name(text, 2048);
        line = line.child(
            cell.child(compact_trace_name(text, 512))
                .id(("csv-snapshot-cell", column))
                .tooltip(move |window, cx| Tooltip::new(title.clone()).build(window, cx)),
        );
    }
    line
}

pub(super) fn dialog(
    w: &PlotWorkspace,
    snapshot: &CsvSnapshot,
    t: Tokens,
    en: bool,
    cx: &mut Cx<'_>,
) -> gpui_kit::Div {
    let tab = w.pane.active;
    let rows = snapshot.rows.clone();
    let close = move |w: &mut PlotWorkspace, _: &mut Window, _: &mut Cx<'_>| {
        w.close_snapshot(tab);
    };
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .p(px(space::LG))
        .child(
            div()
                .id("csv-snapshot-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .bg(t.modal_scrim())
                .on_click(pane::listen(cx, move |app, _, _, cx| {
                    if app.plot_workspace.close_snapshot(tab) {
                        cx.notify();
                    }
                })),
        )
        .child(
            div()
                .id(("csv-snapshot-dialog", tab))
                .focus_trap("csv-snapshot", &w.pane.snapshot_focus)
                .tab_stop(false)
                .occlude()
                .w(px(DIALOG_WIDTH))
                .h(px(DIALOG_HEIGHT))
                .max_w_full()
                .max_h_full()
                .flex()
                .flex_col()
                .gap(px(space::SM))
                .p(px(space::LG))
                .rounded(crate::ui::design::corner::MD)
                .shadow_md()
                .bg(rgb(t.surface))
                .when(true, |el| {
                    crate::theme::glass::surface(el, t, crate::theme::glass::Layer::Dialog)
                })
                .text_color(rgb(t.ink))
                .capture_key_down(pane::listen(cx, move |app, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "escape" && app.plot_workspace.close_snapshot(tab) {
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(
                    row()
                        .flex_none()
                        .child(
                            div()
                                .flex_1()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(if en { "CSV preview" } else { "CSV 预览" }),
                        )
                        .child(button(
                            "close-preview",
                            if en { "Close" } else { "关闭" },
                            cx,
                            close,
                        ))
                        .child(
                            button(
                                "save-csv",
                                if en {
                                    "Save CSV as…"
                                } else {
                                    "另存 CSV…"
                                },
                                cx,
                                move |w, window, cx| {
                                    if w.pane.active == tab
                                        && let Some(s) = w.current().and_then(|d| d.output.as_ref())
                                    {
                                        let task = if let Some(request) = &s.indexed_request {
                                            Export::IndexedCsv(request.clone())
                                        } else {
                                            Export::Csv(s.text.clone())
                                        };
                                        w.save(task, window.window_handle(), cx);
                                    }
                                },
                            )
                            .primary(),
                        ),
                )
                .when(snapshot.indexed_request.is_some() && snapshot.preview_truncated, |el| {
                    el.child(div().flex_none().text_color(rgb(t.ink_muted)).text_xs().child(if en {
                        format!("Showing first {} data rows. Statistics (if present) and Save use the full selection.", snapshot.preview_shown)
                    } else {
                        format!("仅显示前 {} 条数据。统计（如有）及保存均使用完整选区。", snapshot.preview_shown)
                    }))
                })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .border_1()
                        .border_color(rgb(t.line))
                        .child(record(&snapshot.header, t, true).flex_none())
                        .child(
                            uniform_list(
                                ("csv-snapshot-rows", tab),
                                rows.len(),
                                move |range, _, _| {
                                    range
                                        .map(|i| {
                                            div()
                                                .id(("csv-snapshot-row", i))
                                                .child(record(&rows[i], t, false))
                                        })
                                        .collect::<Vec<_>>()
                                },
                            )
                            .flex_1()
                            .min_h_0(),
                        ),
                ),
        )
}

#[test]
fn snapshot_table_preserves_quoted_headers_empty_cells_and_export_bytes() {
    let source = "\"Time, s\",\"Trace\"\"A\nnext\"\n0.1,\n0.2,2\n# Count,1\n";
    let snapshot = CsvSnapshot::new(source.into());
    assert_eq!(snapshot.header, ["Time, s", "Trace\"A\nnext"]);
    assert_eq!(snapshot.rows[0], ["0.1", ""]);
    assert_eq!(snapshot.rows[1], ["0.2", "2"]);
    assert_eq!(snapshot.rows[2], ["# Count", "1"]);
    assert_eq!(snapshot.text.as_bytes(), source.as_bytes());
    assert!(snapshot.indexed_request.is_none());
    assert!(!snapshot.preview_truncated);
}

#[test]
fn preview_is_stable_while_csv_playback_advances() {
    let data = Import::sample().parse().unwrap();
    let text = data.slice_csv(0, data.extent(), 0);
    let mut doc = Document::build(data);
    doc.output = Some(CsvSnapshot::new(text.clone()));
    doc.running = true;
    doc.tick(0.1);
    assert_eq!(doc.output.take().unwrap().text, text);
}

#[test]
fn chart_snapshot_preserves_explicit_seconds_and_aligns_offsets_by_source_row() {
    let mut file = Import::picked(
        "Seconds,A,B\n 000001.040000000 ,2,9\n000001.080000000,3,\n000001.120000000,4,7".into(),
    );
    file.time_column = Some(0);
    let data = file.parse().unwrap();
    let raw = data.slice_csv_channels(
        &[(1, 40_000_000), (0, 0)],
        (1_040_000_000, 1_120_000_000),
        true,
    );
    let preview = CsvSnapshot::new(raw.clone());
    assert_eq!(preview.header, ["Seconds", "B", "A"]);
    assert_eq!(preview.rows[0], [" 000001.040000000 ", "9", "2"]);
    assert_eq!(preview.rows[1], ["000001.080000000", "", "3"]);
    assert_eq!(preview.rows[2], ["# Count", "1", "2"]);
    assert_eq!(preview.text, raw);
}

#[test]
fn chart_preview_reserves_more_room_for_the_original_x() {
    let columns = 5; // X plus up to four traces on any chart.
    let total_weight: f32 = (0..columns).map(column_weight).sum();
    let x_width = (DIALOG_WIDTH - 2. * space::LG) * column_weight(0) / total_weight;
    let sample = "000001.040000000";
    assert!(x_width - 2. * space::SM > sample.len() as f32 * 8.);
}

#[cfg(test)]
mod indexed_snapshot_tests {
    use super::*;
    use janus_services::{
        indexed_csv::{CsvOptions, IndexedCsv},
        indexed_csv_export::{
            MAX_PLOT_CSV_PREVIEW_BYTES, MAX_PLOT_CSV_PREVIEW_ROWS, PlotCsvPreview,
        },
    };
    use std::io::Write;

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            let directory = std::env::temp_dir().join(format!(
                "janus-indexed-snapshot-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir(&directory).unwrap();
            let mut output = std::fs::File::create_new(directory.join("source.csv")).unwrap();
            writeln!(output, "A,B").unwrap();
            for i in 0..MAX_PLOT_CSV_PREVIEW_ROWS + 2 {
                writeln!(output, "{i},{}", i + 1).unwrap();
            }
            Self(directory)
        }
        fn source(&self) -> Arc<IndexedCsv> {
            Arc::new(
                IndexedCsv::open(
                    &self.0.join("source.csv"),
                    &CsvOptions::default(),
                    &AtomicBool::new(false),
                    |_, _| {},
                )
                .unwrap(),
            )
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(self.0.join("source.csv"));
            let _ = std::fs::remove_file(self.0.join("full.csv"));
            let _ = std::fs::remove_dir(&self.0);
        }
    }

    #[test]
    fn indexed_snapshot_freezes_full_export_even_when_preview_is_truncated() {
        let fixture = Fixture::new();
        let source = fixture.source();
        let mut doc = Document::build_indexed(source.clone());
        assert!(doc.set_indexed_rate(50.));
        doc.include_stats = true;
        let selection = PreviewSelection::capture(&doc, 0, None).unwrap();
        let request = selection.indexed_request(source).unwrap();
        assert!(selection.still_matches(&doc));
        doc.charts[0].selection = Some((0, 10));
        assert!(!selection.still_matches(&doc));
        doc.charts[0].selection = None;
        doc.charts[0].lines[0].delta = 1;
        assert!(!selection.still_matches(&doc));
        doc.charts[0].lines[0].delta = 0;
        assert!(selection.still_matches(&doc));
        doc.include_stats = false;
        assert!(!selection.still_matches(&doc));
        assert!(doc.set_indexed_rate(100.));
        let cancel = AtomicBool::new(false);
        let preview = request.preview(&cancel).unwrap();
        assert_eq!(preview.shown, MAX_PLOT_CSV_PREVIEW_ROWS);
        assert!(preview.truncated);
        let snapshot = CsvSnapshot::from_indexed(request, preview).unwrap();
        assert_eq!(snapshot.preview_shown, MAX_PLOT_CSV_PREVIEW_ROWS);
        assert!(snapshot.preview_truncated);
        assert_eq!(snapshot.header, ["Time", "A", "B"]);
        assert_eq!(snapshot.rows[1], ["0.02", "1", "2"]);
        assert_eq!(
            snapshot.rows[MAX_PLOT_CSV_PREVIEW_ROWS as usize][0],
            "# Count"
        );
        let destination = fixture.0.join("full.csv");
        let result = snapshot
            .indexed_request
            .as_ref()
            .unwrap()
            .write(&destination, &cancel)
            .unwrap();
        assert_eq!(result.rows, MAX_PLOT_CSV_PREVIEW_ROWS + 2);
        let full = std::fs::read_to_string(destination).unwrap();
        assert!(full.contains("20.02,1001,1002\n"));
        assert!(full.contains("# Count,1002,1002\n"));
        assert_ne!(full, snapshot.text);
    }

    #[test]
    fn indexed_snapshot_rejects_oversize_text_and_mismatched_counts() {
        let fixture = Fixture::new();
        let doc = Document::build_indexed(fixture.source());
        let request = PreviewSelection::capture(&doc, 0, None)
            .unwrap()
            .indexed_request(doc.indexed_source().unwrap().clone())
            .unwrap();
        let invalid = PlotCsvPreview {
            text: "x".repeat(MAX_PLOT_CSV_PREVIEW_BYTES + 1),
            shown: 0,
            truncated: true,
        };
        assert!(CsvSnapshot::from_indexed(request.clone(), invalid).is_err());
        let wrong = PlotCsvPreview {
            text: "Time,A,B\n0,1,2\n".into(),
            shown: 2,
            truncated: true,
        };
        assert!(CsvSnapshot::from_indexed(request, wrong).is_err());
    }

    #[test]
    fn pending_preview_replacement_and_drop_cancel_only_matching_worker() {
        let mut doc = Document::build(Import::sample().parse().unwrap());
        let first = doc.begin_indexed_preview();
        assert!(doc.indexed_preview_matches(&first));
        let second = doc.begin_indexed_preview();
        assert!(first.load(Ordering::Acquire));
        assert!(!doc.indexed_preview_matches(&first));
        assert!(doc.indexed_preview_matches(&second));
        assert!(doc.cancel_pending_preview());
        assert!(second.load(Ordering::Acquire));
        assert!(!doc.cancel_pending_preview());
        let last = doc.begin_indexed_preview();
        drop(doc);
        assert!(last.load(Ordering::Acquire));
    }
}
