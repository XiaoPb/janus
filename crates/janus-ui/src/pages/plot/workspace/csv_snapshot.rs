//! The export snapshot table owns no save transformation: the displayed rows
//! are parsed once and the original bytes go straight to the existing picker.
use super::*;
use gpui_kit::{base::FocusTrapElement as _, component::tooltip::Tooltip, uniform_list};

const DIALOG_WIDTH: f32 = 672.;
const DIALOG_HEIGHT: f32 = 400.;

impl PlotWorkspace {
    pub(super) fn preview_snapshot(
        &mut self,
        id: usize,
        column: Option<usize>,
        window: &mut Window,
        cx: &mut Cx<'_>,
    ) {
        let Some(doc) = self.current_mut() else {
            return;
        };
        let Some(chart) = doc.charts.get(id) else {
            return;
        };
        let channels: Vec<_> = doc
            .ordered_lines(chart)
            .into_iter()
            .filter(|line| column.map_or(line.visible, |col| line.col == col))
            .map(|line| (line.col, line.delta))
            .collect();
        let range = chart.selection.unwrap_or(chart.range);
        if !channels
            .iter()
            .any(|&(col, delta)| doc.data.window(col, range, delta).stats.n != 0)
        {
            doc.output = None;
            doc.notice = Some("选区没有有效原始样本".into());
            return;
        }
        doc.notice = None;
        doc.output = Some(CsvSnapshot::new(doc.data.slice_csv_channels(
            &channels,
            range,
            doc.include_stats,
        )));
        focus_after_menu(self.pane.active, window, cx);
    }

    fn close_snapshot(&mut self, tab: usize) -> bool {
        if self.pane.active != tab {
            return false;
        }
        self.current_mut()
            .is_some_and(|d| d.output.take().is_some())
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
        let title = text.clone();
        line = line.child(
            cell.child(text.clone())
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
                                move |w, _, cx| {
                                    if w.pane.active == tab
                                        && let Some(s) = w.current().and_then(|d| d.output.as_ref())
                                    {
                                        w.save(Export::Csv(s.text.clone()), cx);
                                    }
                                },
                            )
                            .primary(),
                        ),
                )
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
    let columns = 6; // X plus up to five plots on a live chart.
    let total_weight: f32 = (0..columns).map(column_weight).sum();
    let x_width = (DIALOG_WIDTH - 2. * space::LG) * column_weight(0) / total_weight;
    let sample = "000001.040000000";
    assert!(x_width - 2. * space::SM > sample.len() as f32 * 8.);
}
