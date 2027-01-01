//! One shell tab owns one document. The library is separate; only explicitly
//! opened documents acquire a process-local tab ID. Never park a live feed.
use super::*;
use crate::state::navigation::Tabs;
use janus_services::AppService;

#[derive(Default)]
pub(super) struct OpenTabs {
    next: u64,
    items: Vec<(u64, Uuid)>,
    views: HashMap<Uuid, View>,
}
struct View {
    section: u32,
    slot: Option<u32>,
    selected: Option<u32>,
    enlarged: Option<u32>,
    editing: bool,
    layout_properties: bool,
    left: bool,
    right: bool,
    last_right: bool,
    scroll: gpui_kit::ScrollHandle,
    detail_scroll: gpui_kit::ScrollHandle,
    undo: Vec<Board>,
    redo: Vec<Board>,
}
impl OpenTabs {
    pub(super) fn open_boards(&self) -> impl Iterator<Item = (u64, Uuid)> + '_ {
        self.items.iter().copied()
    }
    pub(super) fn id(&self, board: Uuid) -> Option<u64> {
        self.items
            .iter()
            .find_map(|(id, owner)| (*owner == board).then_some(*id))
    }
    fn owner(&self, tab: u64) -> Option<Uuid> {
        self.items
            .iter()
            .find_map(|(id, owner)| (*id == tab).then_some(*owner))
    }
    fn register(&mut self, owner: Uuid) {
        if self.id(owner).is_none() {
            self.next = self
                .next
                .checked_add(1)
                .expect("dashboard tab identity exhausted");
            self.items.push((self.next, owner));
        }
    }
    fn remove(&mut self, owner: Uuid) {
        self.items.retain(|(_, id)| *id != owner);
        self.views.remove(&owner);
    }
}
impl Workspace {
    pub(crate) fn shell_tabs(&self, en: bool) -> Tabs {
        let mut entries = self
            .tabs
            .items
            .iter()
            .filter_map(|(id, owner)| {
                Some((
                    *id,
                    self.board_by_id(*owner)?.label(en),
                    self.board_dirty(*owner),
                ))
            })
            .collect::<Vec<_>>();
        let mut counts = HashMap::new();
        for (_, title, _) in &entries {
            *counts.entry(title.clone()).or_insert(0usize) += 1;
        }
        Tabs::from_items(
            entries
                .drain(..)
                .map(|(id, title, dirty)| {
                    let title = if counts[&title] > 1 {
                        format!("{id} · {title}")
                    } else {
                        title
                    };
                    (id, format!("{title}{}", if dirty { " *" } else { "" }))
                })
                .collect(),
            self.tabs.id(self.doc.board_id),
        )
    }
    pub(super) fn board_by_id(&self, id: Uuid) -> Option<&Board> {
        if self.doc.board_id == id {
            Some(&self.doc)
        } else {
            self.others.iter().find(|b| b.board_id == id)
        }
    }
    pub(super) fn board_dirty(&self, id: Uuid) -> bool {
        if self.doc.board_id == id {
            self.dirty
        } else {
            self.drafts.contains(&id)
        }
    }
    pub(super) fn register_active_tab(&mut self) {
        self.tabs.register(self.doc.board_id);
    }
    pub(super) fn archived_tab(&mut self, owner: Uuid, archive: bool) {
        if !archive {
            if let Some(id) = self.tabs.id(owner) {
                self.polling.retire_owner(id);
            }
            self.tabs.remove(owner);
        }
        self.register_active_tab();
    }
    pub(super) fn park_tab_view(&mut self) {
        let owner = self.doc.board_id;
        if self.tabs.id(owner).is_none() {
            return;
        }
        // The live pause freeze owns an entire Feed snapshot. It is released
        // with the active Hub; a revisited tab explicitly resumes live and
        // reports real evictions instead of fabricating its old paused window.
        // Keep the active board's 32 snapshots, but bound parked undo/redo
        // combined across all inactive tabs to the same budget.
        let view = View {
            section: self.section,
            slot: self.slot,
            selected: self.selected,
            enlarged: self.enlarged,
            editing: self.editing,
            layout_properties: self.layout_properties,
            left: self.left,
            right: self.right,
            last_right: self.last_right,
            scroll: std::mem::take(&mut self.board_scroll),
            detail_scroll: std::mem::take(&mut self.detail_scroll),
            undo: std::mem::take(&mut self.undo),
            redo: std::mem::take(&mut self.redo),
        };
        self.tabs.views.insert(owner, view);
        let mut excess = self
            .tabs
            .views
            .values()
            .map(|v| v.undo.len() + v.redo.len())
            .sum::<usize>()
            .saturating_sub(32);
        let old = self
            .tabs
            .items
            .iter()
            .map(|(_, id)| *id)
            .filter(|id| *id != owner)
            .chain(std::iter::once(owner));
        for id in old {
            if let Some(v) = self.tabs.views.get_mut(&id) {
                let n = excess.min(v.undo.len());
                v.undo.drain(..n);
                excess -= n;
                let n = excess.min(v.redo.len());
                v.redo.drain(..n);
                excess -= n;
            }
            if excess == 0 {
                break;
            }
        }
    }
    pub(super) fn restore_tab_view(&mut self) {
        let Some(v) = self.tabs.views.remove(&self.doc.board_id) else {
            return;
        };
        self.section = if self.doc.sections.iter().any(|s| s.id == v.section) {
            v.section
        } else {
            self.doc.sections[0].id
        };
        self.slot = v
            .slot
            .filter(|id| self.doc.slots.iter().any(|s| s.id == *id));
        self.selected = v.selected.filter(|id| self.doc.get(*id).is_some());
        self.enlarged = v.enlarged.filter(|id| self.doc.get(*id).is_some());
        self.editing = v.editing;
        self.layout_properties = v.layout_properties;
        self.left = v.left;
        self.right = v.right;
        self.last_right = v.last_right;
        self.board_scroll = v.scroll;
        self.detail_scroll = v.detail_scroll;
        self.undo = v.undo;
        self.redo = v.redo;
    }
    pub(super) fn can_switch_tabs(&self) -> bool {
        !self.busy && !self.asking && self.recording.is_none()
    }
    pub(super) fn focus_board(&mut self, owner: Uuid, service: &AppService) {
        if !self.can_switch_tabs() {
            return;
        }
        if self.doc.board_id == owner {
            self.register_active_tab();
        } else if let Some(i) = self.others.iter().position(|b| b.board_id == owner) {
            let next = self.others.remove(i);
            let pending = self.pending_add.take();
            self.switch_open_board(next, service);
            if let Some(p) = pending {
                self.begin_add(p);
            }
        }
    }
    pub(crate) fn select_shell_tab(&mut self, id: Option<u64>, service: &AppService) {
        if !self.can_switch_tabs() {
            return;
        }
        if let Some(id) = id {
            if let Some(owner) = self.tabs.owner(id) {
                self.focus_board(owner, service);
            }
        } else if self.tabs.id(self.doc.board_id).is_some() {
            // The pinned entry is the ordinary empty/open dashboard surface.
            // This does not create another closable tab until a board is opened.
            self.replace_board(Board::default(), None);
        }
    }
    pub(super) fn tab_board(&self, id: u64) -> Option<Uuid> {
        self.tabs.owner(id)
    }

    /// Exact tab closure after explicit save/discard or an already-clean tab.
    /// Never remove its persisted board or keep its runtime assignments alive.
    pub(super) fn finish_tab_close(
        &mut self,
        id: u64,
        service: &AppService,
        discard: bool,
    ) -> bool {
        if !self.can_switch_tabs() {
            return false;
        }
        let Some(owner) = self.tabs.owner(id) else {
            return false;
        };
        if self.board_dirty(owner) && !discard {
            return false;
        }
        let active = self.doc.board_id == owner;
        let index = self
            .tabs
            .items
            .iter()
            .position(|(tab, _)| *tab == id)
            .unwrap();
        let fallback = self
            .tabs
            .items
            .get(index + 1)
            .or_else(|| index.checked_sub(1).and_then(|i| self.tabs.items.get(i)))
            .map(|(_, owner)| *owner);
        let saved = self
            .saved
            .get(&owner)
            .and_then(|bytes| storage::decode(bytes).ok());
        self.polling.retire_owner(id);
        self.tabs.remove(owner);
        self.parked.remove(&owner);
        self.drafts.remove(&owner);
        self.queue.remove(&owner);
        self.others.retain(|b| b.board_id != owner);
        if let Some(saved) = saved {
            self.others.push(saved);
        }
        if active {
            self.release_views();
            self.doc = Board::default();
            self.dirty = false;
            self.auto_at = None;
            self.next_slot = 1;
            self.section = self.doc.sections[0].id;
            self.selected = None;
            self.undo.clear();
            self.redo.clear();
            self.board_scroll = Default::default();
            self.detail_scroll = Default::default();
            self.failed = false;
            self.revision += 1;
            self.finish_edit();
            if let Some(next) = fallback {
                self.focus_board(next, service);
            }
        }
        true
    }
    pub(crate) fn close_clean_shell_tab(&mut self, id: u64, service: &AppService) {
        self.finish_tab_close(id, service, false);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use presets::{HealthPreset, Template};

    #[test]
    fn dashboard_tabs_open_focus_and_close_without_deleting_saved_layout() {
        let service = AppService::new();
        let mut w = Workspace::default();
        let saved = HealthPreset::Gh3036.board(true);
        let owner = saved.board_id;
        w.saved.insert(owner, storage::encode(&saved).unwrap());
        w.others.push(saved.clone());
        assert!(w.shell_tabs(true).items.is_empty());
        w.focus_board(owner, &service);
        let a = w.shell_tabs(true).selected.unwrap();
        w.editing = true;
        w.left = true;
        w.right = true;
        w.selected = Some(w.doc.widgets[0].id);
        w.focus_board(owner, &service);
        assert_eq!(w.shell_tabs(true).items.len(), 1);
        assert!(w.open_template(Template::Saved(owner), true));
        let b = w.shell_tabs(true).selected.unwrap();
        assert_ne!(a, b);
        assert_ne!(w.doc.board_id, owner);
        assert!(w.hub.slots.is_empty());
        assert_eq!(w.shell_tabs(true).items.len(), 2);
        assert!(!w.finish_tab_close(b, &service, false)); // dirty template clone
        w.select_shell_tab(Some(a), &service);
        assert!(w.editing && w.left && w.right);
        assert_eq!(w.selected, Some(saved.widgets[0].id));
        assert_eq!(w.doc, saved);
        assert!(w.finish_tab_close(a, &service, false));
        assert_eq!(w.shell_tabs(true).selected, Some(b));
        assert_eq!(storage::decode(&w.saved[&owner]).unwrap(), saved);
        assert!(w.board_by_id(owner).is_some());
        assert!(w.finish_tab_close(b, &service, true));
        assert!(w.shell_tabs(true).items.is_empty());
        assert!(w.doc.is_blank());
        w.focus_board(owner, &service);
        let c = w.shell_tabs(true).selected.unwrap();
        assert!(c > b);
        assert_eq!(w.doc, saved);
        assert!(w.hub.slots.is_empty());
        w.select_shell_tab(None, &service);
        assert!(w.shell_tabs(true).selected.is_none());
        assert_eq!(w.shell_tabs(true).items.len(), 1);
        w.select_shell_tab(Some(c), &service);
        assert_eq!(w.doc, saved);
    }
}
