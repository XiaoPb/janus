use super::*;
use gpui_kit::base::FocusTrapElement as _;

const IMPORT_DIALOG_WIDTH: f32 = 780.;

impl PlotWorkspace {
    pub(crate) fn dismiss_import(&mut self) {
        if self.import_owner.take().is_some() {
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
                .on_click(cx.listener(|app, _, _, cx| {
                    app.plot_workspace.dismiss_import();
                    cx.notify();
                })),
        )
        .child(
            div()
                .id("csv-edit-dialog")
                .focus_trap("csv-edit", &w.import_focus)
                .tab_stop(false)
                .occlude()
                .w(px(IMPORT_DIALOG_WIDTH))
                .max_w_full()
                .max_h_full()
                .overflow_y_scroll()
                .rounded(crate::ui::design::corner::MD)
                .shadow_lg()
                .bg(rgb(t.surface))
                .text_color(rgb(t.ink))
                .capture_key_down(cx.listener(|app, e: &KeyDownEvent, _, cx| {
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
        assert_eq!(self.active, tab);
        assert!(self.import_owner.is_none() && !self.pending);
        self.edit_draft(0, window, cx);
        assert_eq!(self.import_owner, Some(tab));
    }

    pub(crate) fn smoke_csv_dialog(
        &mut self,
        tab: usize,
        phase: &mut usize,
        window: &mut Window,
        cx: &mut Cx<'_>,
    ) -> bool {
        assert_eq!(self.active, tab);
        assert_eq!(self.csv.documents.len(), 1);
        if self.pending {
            return false;
        }
        match *phase {
            0 => {
                assert_eq!(self.current().unwrap().linked, self.defaults.linked);
                self.current_mut().unwrap().linked = false;
                self.edit_draft(0, window, cx);
                assert_eq!(self.import_owner, Some(tab));
            }
            1 => {
                self.load(None, true, window, cx);
                assert!(self.pending);
                self.dismiss_import();
                self.edit_draft(1, window, cx);
                self.file.skip = "9999999".into();
                [self.skip, self.rate, self.time, self.columns] =
                    Self::options_fields(&self.file, window, cx);
                self.load(None, true, window, cx);
            }
            2 => {
                assert!(self.preview.error.is_some());
                assert_eq!(self.import_owner, Some(tab));
                assert_ne!(
                    self.current().unwrap().original_file.as_ref().unwrap().skip,
                    "9999999"
                );
            }
            3 => {
                self.dismiss_import();
                self.edit_draft(2, window, cx);
                assert_eq!(self.import_owner, Some(tab));
                assert_eq!(
                    &self.file,
                    self.current().unwrap().original_file.as_ref().unwrap()
                );
            }
            4 => self.load(None, true, window, cx),
            _ => {
                assert!(self.import_owner.is_none());
                assert!(!self.current().unwrap().linked);
                assert!(self.preview.error.is_none());
                assert_eq!(self.smoke_csv_result().unwrap().unwrap()[0], tab);
                return true;
            }
        }
        assert_eq!(self.active, tab);
        *phase += 1;
        cx.notify();
        false
    }
}
