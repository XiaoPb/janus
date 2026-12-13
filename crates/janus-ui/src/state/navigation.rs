//! Navigation is a projection. Owners of sessions and datasets retain instance
//! order, selection and drafts; this module never creates a device or dataset.
pub const HOME_WIDTH: f32 = 220.;
pub const COMPACT_WIDTH: f32 = 56.;
pub const TITLE_ROW: f32 = 48.;
pub const TAB_HEIGHT: f32 = 34.;
// R5.4 workspace-frame: (228,96)..(1272,792) at 1280x800; the
// compact reference is translated by -164 in its 1116x800 viewport.
pub const FRAME_INSET: f32 = 8.;
pub const FRAME_RADIUS: f32 = 10.;
pub const FRAME_STROKE: f32 = 1.;
/// Includes the shared frame's bottom stroke, as in workspace-status.
pub const STATUS_HEIGHT: f32 = 32.;

#[derive(Debug, Clone, Copy)]
pub struct Rail {
    pub compact: bool,
    pub resizing: bool,
    expanded: f32,
}
impl Default for Rail {
    fn default() -> Self {
        Self {
            compact: false,
            resizing: false,
            expanded: HOME_WIDTH,
        }
    }
}
impl Rail {
    pub fn width(self) -> f32 {
        if self.compact {
            COMPACT_WIDTH
        } else {
            self.expanded
        }
    }
    pub fn toggle(&mut self) {
        self.compact = !self.compact;
        self.resizing = false;
    }
    pub fn resize(&mut self, width: f32) {
        if !self.compact && width.is_finite() {
            self.expanded = width.clamp(180., 320.);
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Tabs {
    pub items: Vec<(u64, String)>,
    pub selected: Option<u64>,
}
impl Tabs {
    pub fn from_items(items: Vec<(u64, String)>, selected: Option<u64>) -> Self {
        let selected = selected.filter(|id| items.iter().any(|(k, _)| id == k));
        Self { items, selected }
    }
    pub fn step(&self, backwards: bool) -> Option<u64> {
        let n = self.items.len() + 1;
        let current = self
            .items
            .iter()
            .position(|(id, _)| Some(*id) == self.selected)
            .map_or(0, |i| i + 1);
        let next = if backwards {
            (current + n - 1) % n
        } else {
            (current + 1) % n
        };
        next.checked_sub(1).map(|i| self.items[i].0)
    }
    pub fn label(&self, id: u64, name: &str) -> String {
        if self.items.iter().filter(|(_, s)| s == name).count() > 1 {
            format!("{name} · {id}")
        } else {
            name.to_owned()
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rail_recovers_width_and_maintains_alignment() {
        let mut r = Rail::default();
        assert_eq!(r.width(), 220.);
        r.resize(359.);
        assert_eq!(r.width(), 320.);
        r.resize(100.);
        assert_eq!(r.width(), 180.);
        r.resize(242.);
        r.toggle();
        r.resize(201.);
        assert_eq!(r.width(), 56.);
        r.toggle();
        assert_eq!(r.width(), 242.);
        assert_eq!((TITLE_ROW - TAB_HEIGHT) / 2., 7.);
        assert_eq!(TITLE_ROW * 1.5, 72.);
    }
    #[test]
    fn cycle_stays_in_group_and_includes_fixed_entry() {
        let mut tabs = Tabs::from_items(vec![(45, "COM".into()), (0, "COM".into())], Some(33));
        assert_eq!(tabs.selected, None);
        assert_eq!(tabs.step(true), Some(0));
        assert_eq!(tabs.label(45, "COM"), "COM · 45");
        for target in [Some(45), Some(0), None] {
            tabs.selected = tabs.step(false);
            assert_eq!(tabs.selected, target);
        }
        assert_eq!(Tabs::default().step(false), None);
    }
}
