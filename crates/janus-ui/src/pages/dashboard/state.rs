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
    fn refresh_live(&mut self, s: &janus_services::AppService) -> bool {
        if self.recording.is_some() {
            return false;
        }
        let changed = self.hub.refresh(s, self.editing);
        if changed || self.paused {
            self.hub.filtered.refresh(&self.doc, &self.hub.slots, false);
        }
        changed
    }
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.cadence
            .pending
            .into_iter()
            .chain(self.polling.deadline())
            .min()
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
            self.refresh_live(s) || fft_changed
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
                || (!v.invalid
                    && s.dashboard_raw_watermark(v.target.binding)
                        .is_some_and(|mark| mark != v.feed.raw_watermark()))
        })
    }
    #[cfg(all(test, feature = "fixture-driver", debug_assertions))]
    pub(crate) fn refresh_sources(&mut self, s: &janus_services::AppService) {
        self.refresh_live(s);
    }
    /// Only the picker can resume process-local assignments. Library loads,
    /// imports and newly created boards always start with empty slots.
    pub(super) fn switch_open_board(&mut self, b: Board, service: &janus_services::AppService) {
        if self.replace_board(b, Some(service)) {
            self.register_active_tab();
        }
    }
    pub(super) fn open(&mut self, b: Board) -> bool {
        if !self.replace_board(b, None) {
            return false;
        }
        self.register_active_tab();
        true
    }
    pub(super) fn detach_for_copy(&mut self, archived: Option<&Board>) {
        let id = self.doc.board_id;
        self.parked.remove(&id);
        if let Some(original) = archived.filter(|b| b.board_id == id) {
            let mut parked = self.hub.park(&self.doc);
            parked.retain(|_, p| original.slots.contains(&p.slot));
            self.parked.insert(id, parked);
        }
        self.release_views();
    }
    pub(super) fn release_views(&mut self) {
        self.polling.release_board();
        self.stop_recording();
        self.cancel_drag();
        self.pending_add = None;
        self.candidate = None;
        self.candidate_group = None;
        self.hub = Default::default();
        self.paused = false;
        self.slot = None;
        self.grids.get_mut().clear();
        self.spectra.get_mut().clear();
        self.motion.get_mut().clear();
        self.terminal_views.get_mut().clear();
        self.trajectory_views.clear();
        self.cadence = Default::default();
        self.charts = Default::default();
        self.error = None;
        self.projections.clear();
    }
    pub(super) fn replace_board(
        &mut self,
        mut b: Board,
        service: Option<&janus_services::AppService>,
    ) -> bool {
        if !self.can_switch_tabs() || self.others.len() >= 64 {
            self.failed = true;
            return false;
        }
        self.mark_pending();
        self.park_tab_view();
        // Legacy sparse boards open compact in memory, with no automatic disk
        // rewrite solely for viewing. Explicit edits/saves persist the layout.
        b.compact_layout();
        let old = std::mem::replace(&mut self.doc, b);
        if self.tabs.id(old.board_id).is_some()
            || self.saved.contains_key(&old.board_id)
            || self.dirty
            || !old.widgets.is_empty()
            || !old.slots.is_empty()
            || !old.name.is_empty()
        {
            self.parked.insert(old.board_id, self.hub.park(&old));
            self.others.push(old)
        }
        self.dirty = self.drafts.remove(&self.doc.board_id)
            || !self.saved.contains_key(&self.doc.board_id) && !self.doc.is_blank();
        self.queue.remove(&self.doc.board_id);
        self.next_slot = self.doc.slots.iter().map(|s| s.id).max().unwrap_or(0) + 1;
        self.release_views();
        if let (Some(service), Some(parked)) = (service, self.parked.remove(&self.doc.board_id)) {
            self.hub.resume(service, &self.doc, parked);
        }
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
        self.restore_tab_view();
        true
    }
    fn changed(&mut self, redo: bool) {
        self.recording_setup = None;
        self.spectra.get_mut().clear();
        self.motion.get_mut().clear();
        self.terminal_views.get_mut().clear();
        self.grids
            .get_mut()
            .retain(|id, _| self.doc.sections.iter().any(|s| s.id == *id));
        self.drag = None;
        let prior = if redo {
            self.redo.last()
        } else {
            self.undo.last()
        };
        if let Some(before) = prior {
            self.polling.stop_changed(before, &self.doc);
        }
        self.charts.retain_views(|id| {
            let Some((old, current)) = prior.and_then(|p| p.get(id)).zip(self.doc.get(id)) else {
                return false;
            };
            old.kind == Kind::Trend
                && current.kind == Kind::Trend
                && old.series == current.series
                && old.invalid == current.invalid
        });
        self.trajectory_views.retain(|id, view| {
            view.end_drag();
            let Some((old, current)) = prior.and_then(|p| p.get(*id)).zip(self.doc.get(*id)) else {
                return false;
            };
            old.kind == Kind::Trajectory3d
                && current.kind == Kind::Trajectory3d
                && old.series == current.series
                && old.invalid == current.invalid
        });
        self.error = None;
        self.projections
            .retain(|id, _| self.doc.get(*id).is_some_and(|c| c.panel.is_some()));
        self.revision += 1;
        self.dirty = !self.doc.is_blank() || self.saved.contains_key(&self.doc.board_id);
        self.register_active_tab();
        self.failed = false;
        self.hub
            .slots
            .retain(|id, _| self.doc.slots.iter().any(|s| s.id == *id));
        self.hub.filtered.refresh(&self.doc, &self.hub.slots, true);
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
    pub(super) fn commit(&mut self, mut b: Board) -> bool {
        if self.busy || self.recording.is_some() {
            return false;
        }
        b.acquisitions
            .retain(|d| b.slots.iter().any(|s| s.id == d.slot));
        if !b.valid() {
            self.error = Some(Problem::Invalid);
            return false;
        }
        b.compact_layout();
        if self.doc == b {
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
        if self.busy || self.recording.is_some() {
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
#[test]
fn sparse_saved_layout_opens_compact_and_edit_undo_redo_retain_section_geometry() {
    let mut w = Workspace::default();
    let mut b = Board::default();
    b.slots.push(Slot {
        id: 1,
        label: "A".into(),
        protocol: "justfloat".into(),
        protocol_version: Some(1),
        max_age_ms: None,
    });
    b.sections.push(Section {
        id: 2,
        title: "Second".into(),
        collapsed: false,
        filter: None,
        rule: None,
    });
    let card = Card {
        source: fields::Source::Signal("CH1".into()),
        kind: Kind::Trend,
        span: 24,
        group: janus_services::dashboard::Group::Generic,
    };
    let a = b.append(1, 1, &card);
    let next = b.append(1, 1, &card);
    let other = b.append(2, 1, &card);
    b.widget(next).unwrap().rect.y += 10;
    b.widget(other).unwrap().rect.y = 20;
    assert!(b.valid());
    let bytes = serde_json::to_vec(&b).unwrap();
    w.saved.insert(b.board_id, bytes.clone());
    w.open(b.clone());
    assert_eq!(w.saved[&b.board_id], bytes);
    assert!(!w.dirty && w.auto_at.is_none());
    assert_eq!(
        w.doc.get(next).unwrap().rect.y,
        w.doc.get(a).unwrap().rect.h
    );
    assert_eq!(w.doc.get(other).unwrap().rect.y, 0);
    let opened = w.doc.clone();
    let mut resized = opened.clone();
    let rect = resized.get(a).unwrap().rect;
    assert!(resized.arrange(
        a,
        1,
        layout::Rect {
            h: rect.h - 1,
            ..rect
        }
    ));
    assert!(w.commit(resized));
    assert_eq!(w.doc.get(next).unwrap().rect.y, rect.h - 1);
    let mut deleted = w.doc.clone();
    deleted.widgets.retain(|x| x.id != a);
    assert!(w.commit(deleted));
    assert_eq!(w.doc.get(next).unwrap().rect.y, 0);
    assert_eq!(
        w.doc.get(other).unwrap().rect,
        opened.get(other).unwrap().rect
    );
    let deleted = w.doc.clone();
    w.history(false);
    assert_eq!(w.doc.get(next).unwrap().rect.y, rect.h - 1);
    w.history(false);
    assert_eq!(w.doc, opened);
    w.history(true);
    w.history(true);
    assert_eq!(w.doc, deleted);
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
        let origin_open = self.dashboard.pending_add.as_ref().is_some_and(|p| {
            let (tab, binding) = p.origin();
            self.dashboard_origin_open(tab, binding)
        });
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
        let pending = visible
            && w.pending_add
                .as_mut()
                .is_some_and(|p| p.refresh(&self.service, origin_open));
        if w.hub.slots.is_empty() {
            return pending;
        }
        let mut changed = w.refresh_live(&self.service) || pending;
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
