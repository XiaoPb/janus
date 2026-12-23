//! Real local CSV through the production workspace and GPUI renderer.
//! The Mock transport is used solely to keep hardware/services isolated.
use super::*;
use gpui_kit::{Context, Entity, IntoElement, ParentElement, Render, Styled, VisualTestContext};
use janus_services::{AppService, Language, ServiceMode, ThemeMode};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{BufWriter, Read, Write},
    sync::atomic::AtomicU64,
};

const ROWS: usize = janus_services::MAX_PLOT_ROWS + 1;
const SECOND: i64 = 1_000_000_000;

struct Fixture {
    path: PathBuf,
    original_hash: [u8; 32],
}
impl Fixture {
    fn large() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "janus-indexed-workspace-{}-{}.csv",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        let mut out = BufWriter::new(
            OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&path)
                .unwrap(),
        );
        writeln!(out, "time,A,B,C,D,E,F,G,H").unwrap();
        writeln!(out, "0,0,11,21,31,41,51,61,71").unwrap();
        writeln!(out, "0,,12,22,32,42,52,62,72").unwrap();
        writeln!(out, "1,6,13,23,33,43,53,63,73").unwrap();
        writeln!(out, "2,8,14,24,34,44,54,64,74").unwrap();
        for n in 4..ROWS {
            writeln!(out, "{},9,15,25,35,45,55.000000000000000000000,65.000000000000000000000,75.000000000000000000000", n - 1).unwrap();
        }
        out.flush().unwrap();
        drop(out);
        assert!(std::fs::metadata(&path).unwrap().len() > 8 * 1024 * 1024);
        let original_hash = hash(&path);
        Self {
            path,
            original_hash,
        }
    }
    fn assert_unchanged(&self) {
        assert_eq!(hash(&self.path), self.original_hash);
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // Only this generated test fixture, never the selected user's file.
        let _ = fs::remove_file(&self.path);
    }
}
fn hash(path: &std::path::Path) -> [u8; 32] {
    let mut input = File::open(path).unwrap();
    let mut buffer = [0; 65536];
    let mut digest = Sha256::new();
    loop {
        let n = input.read(&mut buffer).unwrap();
        if n == 0 {
            return digest.finalize().into();
        }
        digest.update(&buffer[..n]);
    }
}

/// Draw only the unchanged production plot page rather than the global shell;
/// the application model, import workers, query scheduler and plot view are
/// the real implementations.
struct Probe {
    app: Entity<JanusApp>,
}
impl Render for Probe {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.app.update(cx, |app, cx| {
            app.with_page_context(|context| render(context, &app.plot_workspace, cx))
        });
        div().size_full().child(view)
    }
}

fn mutate(
    probe: &Entity<Probe>,
    cx: &mut VisualTestContext,
    action: impl FnOnce(&mut JanusApp, &mut Window, &mut Cx<'_>),
) {
    cx.update(|window, cx| {
        probe.update(cx, |probe, cx| {
            probe.app.update(cx, |app, cx| {
                action(app, window, cx);
                cx.notify();
            });
            cx.notify();
        });
    });
}
fn inspect<R>(
    probe: &Entity<Probe>,
    cx: &mut VisualTestContext,
    action: impl FnOnce(&PlotWorkspace) -> R,
) -> R {
    cx.update(|_, cx| {
        probe.update(cx, |probe, cx| {
            let app = probe.app.read(cx);
            action(&app.plot_workspace)
        })
    })
}
fn draw(cx: &mut VisualTestContext) {
    cx.update(|window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        assert!(
            !window.painted_quads().is_empty(),
            "plot page did not render"
        );
    });
}
fn settle(
    probe: &Entity<Probe>,
    cx: &mut VisualTestContext,
    condition: impl Fn(&PlotWorkspace) -> bool,
) {
    for _ in 0..24 {
        cx.run_until_parked();
        if inspect(probe, cx, |w| condition(w)) {
            return;
        }
        // Import progress is deliberately timer-driven. Move only the
        // simulated clock (no wall-time sleep or polling of real user files).
        cx.executor().advance_clock(Duration::from_millis(125));
        draw(cx);
    }
    panic!("indexed workspace did not reach the expected state");
}

#[cfg(feature = "fixture-driver")]
#[gpui_kit::test]
fn indexed_real_workspace_import_render_hover_statistics_and_failed_reload(
    cx: &mut gpui_kit::TestAppContext,
) {
    let fixture = Fixture::large();
    let path = fixture.path.clone();
    cx.update(|cx| gpui_kit::init(cx));
    let (probe, cx) = cx.add_window_view(|window, cx| {
        let app = cx.new(|cx| {
            JanusApp::new(
                window,
                cx,
                AppService::with_mode(ServiceMode::Mock),
                crate::pages::settings::Preferences::fixture(),
            )
        });
        Probe { app }
    });

    // The same production open/preview/commit path as the CSV file selector.
    // The file is over the old row budget, forcing the real indexed source.
    mutate(&probe, cx, |app, window, cx| {
        app.goto(crate::Route::Plot);
        app.plot_workspace
            .set_new_document_defaults(0, true, true, true, 10);
        let w = &mut app.plot_workspace;
        w.reopen(path, window, cx);
        assert!(w.pane.pending);
        assert!(w.csv.documents.is_empty());
    });
    settle(&probe, cx, |w| !w.pane.pending);
    let tab = {
        let mut result = None;
        mutate(&probe, cx, |app, _, _| {
            let w = &mut app.plot_workspace;
            assert!(w.pane.preview.error.is_none(), "{:?}", w.pane.preview.error);
            assert!(w.pane.indexed_required);
            assert!(w.pane.indexed_preview.is_some());
            assert!(w.pane.segment.is_none());
            result = Some(w.commit_csv_preview().expect("validated indexed preview"));
        });
        result.unwrap()
    };
    let original_source = inspect(&probe, cx, |w| {
        let doc = w.document(tab).unwrap();
        assert_eq!(doc.sample_count(), ROWS);
        assert!(doc.is_indexed());
        assert!(matches!(doc.axis(), Axis::Time { .. }));
        assert_eq!(doc.names(), ["A", "B", "C", "D", "E", "F", "G", "H"]);
        assert_eq!(doc.charts.len(), 2);
        assert!(doc.charts.iter().all(|chart| chart.lines.len() == 4));
        assert!(
            doc.data.x.is_empty(),
            "large source must not materialize rows in the old Dataset"
        );
        doc.indexed_source().unwrap().clone()
    });

    // Apply real linked range navigation, selection and independent offsets.
    // The exact hover at duplicate X chooses the FIRST original row (zero).
    mutate(&probe, cx, |app, _, _| {
        let w = &mut app.plot_workspace;
        let number = {
            let doc = w.current_mut().unwrap();
            doc.linked = true;
            doc.navigate(0, 0, 3 * SECOND);
            assert_eq!(doc.charts[0].range, doc.charts[1].range);
            let c = &mut doc.charts[0];
            c.lines
                .iter_mut()
                .find(|line| line.col == 1)
                .unwrap()
                .set_delta(-SECOND);
            c.tools = true;
            c.selection = Some((0, 2 * SECOND));
            c.cursor = Some(0);
            // Shared group 0 and separate axes for the remaining two lines.
            assert!(c.set_y_group(0, Some(1)));
            assert!(c.set_y_group(1, Some(1)));
            c.number
        };
        w.pane.chart_hover = Some((tab, 0, number, 0.5));
    });
    draw(cx);
    settle(&probe, cx, |w| {
        let doc = w.current().unwrap();
        let c = &doc.charts[0];
        matches!(
            indexed::window(w, doc, c, c.range, false),
            indexed::QueryState::Ready(_)
        ) && matches!(indexed::stats(w, doc, c), indexed::QueryState::Ready(_))
            && matches!(
                indexed::hover(w, doc, c, 0, 0),
                indexed::QueryState::Ready(_)
            )
            && matches!(
                indexed::measurement(w, doc, c, 0),
                indexed::QueryState::Ready(_)
            )
    });

    for language in [Language::SimplifiedChinese, Language::English] {
        for theme in [ThemeMode::Light, ThemeMode::Dark] {
            mutate(&probe, cx, |app, _, cx| {
                app.set_language_choice(language, cx);
                app.set_theme_mode(theme, cx);
            });
            draw(cx);
            inspect(&probe, cx, |w| {
                let doc = w.current().unwrap();
                let chart = &doc.charts[0];
                let indexed::QueryState::Ready(windows) =
                    indexed::window(w, doc, chart, chart.range, false)
                else {
                    panic!("production chart range not ready");
                };
                assert_eq!(windows.len(), 4);
                assert_eq!(windows[0].stats.n, 3);
                assert_eq!(windows[0].stats.min, 0.);
                assert_eq!(windows[0].stats.max, 8.);
                let traces = project_windows(
                    chart,
                    Tokens::LIGHT,
                    false,
                    chart.range,
                    chart.lines.iter().filter(|l| l.visible).zip(windows.iter()),
                );
                assert_eq!(traces.len(), 4);
                assert!(!traces[0].points.is_empty());
                let lanes =
                    y_axes_from_bounds(
                        chart,
                        Tokens::LIGHT,
                        chart.lines.iter().filter(|l| l.visible).zip(windows).map(
                            |(line, data)| {
                                (
                                    line.col,
                                    (data.stats.n > 0).then_some((data.stats.min, data.stats.max)),
                                )
                            },
                        ),
                    );
                assert_eq!(lanes.len(), 3);
                let indexed::QueryState::Ready(stats) = indexed::stats(w, doc, chart) else {
                    panic!("exact statistics not ready");
                };
                assert_eq!(stats[0].stats.n, 2);
                assert!((stats[0].stats.mean - 3.).abs() < 1e-12);
                assert!(matches!(
                    indexed::hover(w, doc, chart, 0, 0),
                    indexed::QueryState::Ready(Some(indexed::HoverSample {
                        row: 0,
                        x: 0,
                        value: Some(0.)
                    }))
                ));
                assert!(matches!(
                    indexed::hover(w, doc, chart, 0, 1),
                    indexed::QueryState::Ready(Some(indexed::HoverSample {
                        row: 2,
                        x: SECOND,
                        value: Some(13.)
                    }))
                ));
                assert!(matches!(
                    indexed::measurement(w, doc, chart, 0),
                    indexed::QueryState::Ready(Some(8.))
                ));
            });
        }
    }

    // Cancel immediately after a new background reload. A late completion may
    // never replace the existing document, selection, source or chart range.
    mutate(&probe, cx, |app, window, cx| {
        let w = &mut app.plot_workspace;
        w.edit_draft(1, window, cx);
        w.load(None, true, window, cx);
        let cancel = w.pane.csv_cancel.clone().expect("reload cancellation");
        w.dismiss_import();
        assert!(cancel.load(Ordering::Acquire));
    });
    cx.run_until_parked();
    inspect(&probe, cx, |w| {
        let d = w.document(tab).unwrap();
        assert_eq!(w.csv.documents.len(), 1);
        assert!(!w.pane.pending);
        assert!(Arc::ptr_eq(d.indexed_source().unwrap(), &original_source));
        assert_eq!(d.charts[0].selection, Some((0, 2 * SECOND)));
        assert_eq!(d.charts[0].range, (0, 3 * SECOND));
    });

    // Invalid options on the same selected source preserve the old graph.
    mutate(&probe, cx, |app, window, cx| {
        let w = &mut app.plot_workspace;
        w.edit_draft(1, window, cx);
        w.pane.file.skip = "9999999".into();
        [w.pane.skip, w.pane.rate, w.pane.time, w.pane.columns] =
            PlotWorkspace::options_fields(&w.pane.file, window, cx);
        w.load(None, true, window, cx);
        assert!(w.pane.pending);
    });
    settle(&probe, cx, |w| !w.pane.pending);
    inspect(&probe, cx, |w| {
        assert!(w.pane.preview.error.is_some());
        let d = w.document(tab).unwrap();
        assert_eq!(w.csv.documents.len(), 1);
        assert!(Arc::ptr_eq(d.indexed_source().unwrap(), &original_source));
        assert_eq!(d.charts[0].selection, Some((0, 2 * SECOND)));
        assert_eq!(d.charts[0].range, (0, 3 * SECOND));
    });

    // Re-submit valid options. A successful rebuild installs a new source in
    // the existing tab and retires all old source query keys.
    mutate(&probe, cx, |app, window, cx| {
        let w = &mut app.plot_workspace;
        w.dismiss_import();
        w.edit_draft(1, window, cx);
        w.load(None, true, window, cx);
    });
    settle(&probe, cx, |w| !w.pane.pending);
    inspect(&probe, cx, |w| {
        let d = w.document(tab).unwrap();
        assert!(w.pane.preview.error.is_none(), "{:?}", w.pane.preview.error);
        assert_eq!(w.csv.documents.len(), 1);
        assert!(!Arc::ptr_eq(d.indexed_source().unwrap(), &original_source));
        assert_eq!(d.sample_count(), ROWS);
        assert!(d.is_indexed());
    });
    drop(original_source);
    mutate(&probe, cx, |app, _, _| {
        let w = &mut app.plot_workspace;
        w.close_tab(tab);
        assert!(w.csv.documents.is_empty());
    });
    cx.run_until_parked();
    fixture.assert_unchanged();
}
