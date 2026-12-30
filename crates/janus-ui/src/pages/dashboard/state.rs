use super::*;
use std::time::Instant;

#[derive(Default)]
pub(super) struct Cadence {
    next: Option<Instant>,
    pending: Option<Instant>,
}
impl Cadence {
    // Leading edge after an idle period, trailing edge for a burst. A slow
    // frame has already paid the throttle interval, so do not add it again.
    fn due(&mut self, now: Instant, dirty: bool) -> bool {
        if !dirty {
            self.pending = None;
            return false;
        }
        if self.next.is_some_and(|next| now < next) {
            self.pending = self.next;
            return false;
        }
        self.pending = None;
        self.next = now.checked_add(crate::event_budget::SAMPLE_REFRESH_INTERVAL);
        true
    }
}
#[test]
fn slow_frames_pay_only_one_visual_interval() {
    let mut gate = Cadence::default();
    let t = Instant::now();
    let step = crate::event_budget::SAMPLE_REFRESH_INTERVAL;
    assert!(gate.due(t, true));
    assert!(!gate.due(t + step / 2, true));
    assert_eq!(gate.pending, Some(t + step));
    assert!(gate.due(t + step, true));
    assert_eq!(gate.pending, None);
    assert!(gate.due(t + step * 3, true));
    assert!(!gate.due(t + step * 4, false));
    assert_eq!(gate.pending, None);
}
impl Workspace {
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.cadence.pending
    }
    pub(crate) fn present(
        &mut self,
        s: &janus_services::AppService,
        now: Instant,
        control: bool,
    ) -> bool {
        let dirty = self.spectra.get_mut().redraw_pending() || self.pending_samples(s);
        if self.cadence.due(now, dirty) || control {
            let fft_changed = self.spectra.get_mut().take_redraw();
            self.hub.refresh(s, self.editing) || fft_changed
        } else {
            false
        }
    }
    // A protocol record need not have a terminal, line, or PlotPoint event.
    // Compare counters only. Materialize the shared rows at the visual deadline.
    pub(crate) fn pending_samples(&self, s: &janus_services::AppService) -> bool {
        self.hub.slots.values().any(|v| {
            let (seq, errors, _) = v.feed.watermark();
            !v.invalid
                && s.protocol_summary(v.target.binding)
                    .is_ok_and(|r| r.records != seq || r.errors != errors)
        })
    }
    #[cfg(all(test, feature = "fixture-driver", debug_assertions))]
    pub(crate) fn refresh_sources(&mut self, s: &janus_services::AppService) {
        self.hub.refresh(s, self.editing);
    }
    pub(super) fn open(&mut self, b: Board) {
        if self.busy || self.others.len() >= 64 {
            self.failed = true;
            return;
        }
        self.mark_pending();
        let old = std::mem::replace(&mut self.doc, b);
        if self.saved.contains_key(&old.board_id)
            || self.dirty
            || !old.widgets.is_empty()
            || !old.slots.is_empty()
            || !old.name.is_empty()
        {
            self.others.push(old)
        }
        self.dirty = self.drafts.remove(&self.doc.board_id)
            || !self.saved.contains_key(&self.doc.board_id) && !self.doc.is_blank();
        self.queue.remove(&self.doc.board_id);
        self.next_slot = self.doc.slots.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        self.hub = Default::default();
        self.paused = false;
        self.slot = None;
        self.grids.get_mut().clear();
        self.spectra.get_mut().clear();
        self.motion.get_mut().clear();
        self.cadence = Default::default();
        self.charts = Default::default();
        self.error = None;
        self.projections.clear();
        self.board_scroll = Default::default();
        self.section = self.doc.sections[0].id;
        self.failed = false;
        self.selected = None;
        self.undo.clear();
        self.redo.clear();
        self.auto_at = (self.dirty && self.saved.contains_key(&self.doc.board_id))
            .then(std::time::Instant::now);
        self.revision += 1;
        self.finish_edit();
    }
    fn changed(&mut self, redo: bool) {
        self.spectra.get_mut().clear();
        self.motion.get_mut().clear();
        self.grids
            .get_mut()
            .retain(|id, _| self.doc.sections.iter().any(|s| s.id == *id));
        self.drag = None;
        let prior = if redo {
            self.redo.last()
        } else {
            self.undo.last()
        };
        self.charts.retain_views(|id| {
            let Some((old, current)) = prior.and_then(|p| p.get(id)).zip(self.doc.get(id)) else {
                return false;
            };
            old.kind == Kind::Trend && current.kind == Kind::Trend && old.series == current.series
        });
        self.error = None;
        self.projections
            .retain(|id, _| self.doc.get(*id).is_some_and(|c| c.panel.is_some()));
        self.revision += 1;
        self.dirty = !self.doc.is_blank() || self.saved.contains_key(&self.doc.board_id);
        self.failed = false;
        self.hub
            .slots
            .retain(|id, _| self.doc.slots.iter().any(|s| s.id == *id));
        self.slot = self
            .slot
            .filter(|id| self.doc.slots.iter().any(|s| s.id == *id));
        self.selected = self.selected.filter(|id| self.doc.get(*id).is_some());
        if !self.doc.sections.iter().any(|s| s.id == self.section) {
            self.section = self.doc.sections[0].id
        }
        if let Some(c) = self.selected.and_then(|id| self.doc.get(id)) {
            self.section = c.section
        }
        if self.saved.contains_key(&self.doc.board_id) {
            self.auto_at = Some(std::time::Instant::now() + std::time::Duration::from_millis(750));
        }
    }
    pub(super) fn commit(&mut self, b: Board) -> bool {
        if self.busy || self.doc == b {
            return false;
        }
        if !b.valid() {
            self.error = Some(Problem::Invalid);
            return false;
        }
        self.undo.push(std::mem::replace(&mut self.doc, b));
        if self.undo.len() > 32 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.changed(false);
        true
    }
    pub(super) fn history(&mut self, redo: bool) {
        if self.busy {
            return;
        }
        let (from, to) = if redo {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        if let Some(b) = from.pop() {
            to.push(std::mem::replace(&mut self.doc, b));
            self.changed(!redo)
        }
    }
}
impl JanusApp {
    pub(crate) fn poll_board(&mut self, cx: &mut Context<Self>) -> bool {
        if self.route == crate::Route::Dashboard && !self.dashboard.initialized {
            let root = (!self.is_mock())
                .then(|| self.preferences.dashboard_layout_root())
                .flatten()
                .map(|r| r.join("dashboards").join("v2"));
            self.dashboard.init_library(root, cx);
            return true;
        }
        let w = &mut self.dashboard;
        if !w.busy && !w.asking && w.drag.is_none() {
            if let Some(id) = w.queue.pop_first() {
                if let Some(doc) = w.others.iter().find(|b| b.board_id == id).cloned() {
                    w.persist_board(doc, cx)
                }
            } else if w.auto_at.is_some_and(|at| std::time::Instant::now() >= at) {
                w.auto_at = None;
                w.persist(cx);
            }
        }
        let visible = self.route == crate::Route::Dashboard;
        if w.hub.slots.is_empty() {
            return false;
        }
        let mut changed = w.hub.refresh(&self.service, w.editing);
        changed |= w.hub.check_expiry(&w.doc);
        if !w.paused && !w.projections.is_empty() {
            let mut projections = std::mem::take(&mut w.projections);
            for p in projections.values_mut() {
                changed |= p.refresh(self)
            }
            self.dashboard.projections = projections;
        }
        visible && changed
    }
}
