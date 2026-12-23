use super::*;
use gpui_kit::base::FocusTrapElement as _;

const IMPORT_DIALOG_WIDTH: f32 = 780.;

impl PlotWorkspace {
    pub(crate) fn dismiss_import(&mut self) {
        let confirming = std::mem::take(&mut self.pane.confirming_csv);
        let editing = self.pane.import_owner.take().is_some();
        if confirming || editing || (self.pane.active != 0 && self.pane.entry == SourcePage::Csv) {
            if confirming {
                self.pane.draft_path = None;
            }
            if confirming || self.pane.active != 0 {
                self.pane.entry = SourcePage::Choose;
            }
            self.pane.segment = None;
            self.pane.segment_required = false;
            self.pane.indexed_required = false;
            self.invalidate();
        }
    }
}

pub(super) fn dialog(w: &PlotWorkspace, t: Tokens, en: bool, cx: &mut Cx<'_>) -> gpui_kit::Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .p(px(space::LG))
        .child(
            div()
                .id("csv-edit-backdrop")
                .absolute()
                .inset_0()
                .occlude()
                .bg(t.modal_scrim())
                .on_click(pane::listen(cx, |app, _, _, cx| {
                    app.plot_workspace.dismiss_import();
                    cx.notify();
                })),
        )
        .child(
            div()
                .id("csv-edit-dialog")
                .focus_trap("csv-edit", &w.pane.import_focus)
                .tab_stop(false)
                .occlude()
                .w(px(IMPORT_DIALOG_WIDTH))
                .max_w_full()
                .max_h_full()
                .overflow_y_scroll()
                .rounded(crate::ui::design::corner::MD)
                .shadow_md()
                .bg(rgb(t.surface))
                .when(true, |el| {
                    crate::theme::glass::surface(el, t, crate::theme::glass::Layer::Dialog)
                })
                .text_color(rgb(t.ink))
                .capture_key_down(pane::listen(cx, |app, e: &KeyDownEvent, _, cx| {
                    if e.keystroke.key == "escape" {
                        cx.stop_propagation();
                        app.plot_workspace.dismiss_import();
                        cx.notify();
                    }
                }))
                .child(csv_options(w, t, en, false, cx)),
        )
}

// Opt-in release smoke: render each transition, including a stale read finishing
// after cancelling the dialog. No file writes or external devices are involved.
impl PlotWorkspace {
    pub(crate) fn smoke_csv_dialog_after_navigation(
        &mut self,
        tab: usize,
        window: &mut Window,
        cx: &mut Cx<'_>,
    ) {
        assert_eq!(self.pane.active, tab);
        assert!(self.pane.import_owner.is_none() && !self.pane.pending);
        self.edit_draft(0, window, cx);
        assert_eq!(self.pane.import_owner, Some(tab));
    }

    pub(crate) fn smoke_csv_dialog(
        &mut self,
        tab: usize,
        phase: &mut usize,
        window: &mut Window,
        cx: &mut Cx<'_>,
    ) -> bool {
        assert_eq!(self.pane.active, tab);
        assert_eq!(self.csv.documents.len(), 1);
        if self.pane.pending {
            return false;
        }
        match *phase {
            0 => {
                assert_eq!(self.current().unwrap().linked, self.defaults.linked);
                self.current_mut().unwrap().linked = false;
                self.edit_draft(0, window, cx);
                assert_eq!(self.pane.import_owner, Some(tab));
            }
            1 => {
                self.load(None, true, window, cx);
                assert!(self.pane.pending);
                self.dismiss_import();
                self.edit_draft(1, window, cx);
                self.pane.file.skip = "9999999".into();
                [
                    self.pane.skip,
                    self.pane.rate,
                    self.pane.time,
                    self.pane.columns,
                ] = Self::options_fields(&self.pane.file, window, cx);
                self.load(None, true, window, cx);
            }
            2 => {
                assert!(self.pane.preview.error.is_some());
                assert_eq!(self.pane.import_owner, Some(tab));
                assert_ne!(
                    self.current().unwrap().original_file.as_ref().unwrap().skip,
                    "9999999"
                );
            }
            3 => {
                self.dismiss_import();
                self.edit_draft(2, window, cx);
                assert_eq!(self.pane.import_owner, Some(tab));
                assert_eq!(
                    &self.pane.file,
                    self.current().unwrap().original_file.as_ref().unwrap()
                );
            }
            4 => self.load(None, true, window, cx),
            _ => {
                assert!(self.pane.import_owner.is_none());
                assert!(!self.current().unwrap().linked);
                assert!(self.pane.preview.error.is_none());
                assert_eq!(self.smoke_csv_result().unwrap().unwrap()[0], tab);
                return true;
            }
        }
        assert_eq!(self.pane.active, tab);
        *phase += 1;
        cx.notify();
        false
    }
}

impl JanusApp {
    pub(crate) fn smoke_detached_csv_step(
        app: &Entity<Self>,
        window: &mut Window,
        cx: &mut gpui_kit::App,
        tab: usize,
        phase: usize,
        revision: &mut u64,
    ) -> bool {
        app.update(cx, |model, cx| {
            let main_revision = model.plot_workspace.pane.preview.revision;
            let result = pane::apply(model, window, cx, |model, win, cx| {
                let plot = &mut model.plot_workspace;
                assert!(plot.pane.detached);
                assert_eq!(plot.pane.active, tab);
                match phase {
                    0 => {
                        plot.edit_draft(0, win, cx);
                        assert_eq!(plot.pane.import_owner, Some(tab));
                        *revision = plot.pane.preview.revision;
                        plot.pane
                            .rate
                            .update(cx, |field, cx| field.replace_all("50", win, cx));
                    }
                    1 => {
                        assert!(
                            plot.pane.preview.revision > *revision,
                            "CSV input must invalidate its own child pane"
                        );
                        plot.load(None, true, win, cx);
                        assert!(plot.pane.pending, "cached CSV reload must be asynchronous");
                    }
                    2 => {
                        if plot.pane.pending {
                            return false;
                        }
                        assert!(
                            plot.pane.preview.error.is_none(),
                            "{:?}",
                            plot.pane.preview.error
                        );
                        assert!(plot.pane.import_owner.is_none());
                        let doc = plot.current().unwrap();
                        assert_eq!(doc.original_file.as_ref().unwrap().rate, "50");
                    }
                    _ => unreachable!(),
                }
                true
            })
            .expect("registered plot pane");
            assert_eq!(model.plot_workspace.pane.preview.revision, main_revision);
            result
        })
    }
}
