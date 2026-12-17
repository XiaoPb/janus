//! Navigation is a projection. Owners of sessions and datasets retain instance
//! order, selection and drafts; this module never creates a device or dataset.
use crate::Route;
use gpui_kit::{Font, FontWeight, Window, px};
use janus_services::Language;

use crate::ui::design::{control, shell, space};

pub const RAIL_GUTTER: f32 = space::NAV_INSET;
// Reserve the outer half of the expanded hit target in the caption only.
// The glyph stays 2px inside the live rail seam; the navigation never widens.
pub const fn caption_width(rail: f32, compact: bool) -> f32 {
    if compact {
        brand_left(true) + BRAND_CONTENT_WIDTH + space::INSET
    } else {
        rail + TAB_HEIGHT / 2.
    }
}
pub const RAIL_TOGGLE_GUTTER: f32 = shell::RAIL_EDGE_TOGGLE_INSET;
pub const RAIL_PAD: f32 = space::NAV_INSET;
pub const RAIL_ICON: f32 = control::NAV_ICON;
pub const RAIL_HANDLE: f32 = shell::RAIL_HANDLE;
pub const BRAND_LOGO: f32 = control::ICON_COMPACT;
pub const BRAND_GAP: f32 = space::INSET;
pub const BRAND_RIGHT: f32 = RAIL_TOGGLE_GUTTER + TAB_HEIGHT + space::INSET;

const BRAND_CONTENT_WIDTH: f32 = BRAND_LOGO + BRAND_GAP + shell::BRAND_WORDMARK_WIDTH;

/// Center the logo on the same vertical axis as a glyph in the body rail.
/// Compact rows center in the rail; expanded rows use two navigation insets.
pub const fn brand_left(compact: bool) -> f32 {
    let center = if compact {
        COMPACT_WIDTH / 2.
    } else {
        RAIL_GUTTER + RAIL_PAD + RAIL_ICON / 2.
    };
    center - BRAND_LOGO / 2.
}

fn fitted_width(label: f32) -> f32 {
    // Two horizontal insets and the icon gap, plus a 2px focus border per side.
    let row = 2. * RAIL_GUTTER + RAIL_HANDLE + 3. * RAIL_PAD + RAIL_ICON + label + space::XS;
    // Preserve the rail’s width budget; only the caption repositions the logo.
    let caption = space::NAV_INSET + BRAND_CONTENT_WIDTH + BRAND_RIGHT;
    (row.max(caption) + space::XXS).ceil()
}
pub const COMPACT_WIDTH: f32 = shell::RAIL_COMPACT_WIDTH;
// Keep the existing public shell geometry names for callers and smoke probes.
pub use shell::{FRAME_INSET, FRAME_RADIUS, FRAME_STROKE, STATUS_HEIGHT, TAB_HEIGHT, TITLE_ROW};

#[derive(Debug, Clone, Copy)]
struct RailDrag {
    start_x: f32,
    start_width: f32,
    preview: Option<f32>,
}

#[derive(Debug, Clone)]
pub struct Rail {
    pub compact: bool,
    drag: Option<RailDrag>,
    fitted: f32,
    manual: Option<f32>,
    measured: Option<(Language, Font, f32)>,
}
impl Default for Rail {
    fn default() -> Self {
        Self::initial(false)
    }
}
impl Rail {
    pub fn initial(expanded: bool) -> Self {
        Self {
            compact: !expanded,
            drag: None,
            fitted: fitted_width(shell::RAIL_LABEL_WIDTH_FALLBACK),
            manual: None,
            measured: None,
        }
    }
    pub fn measure(&mut self, language: Language, size: f32, family: &str, window: &Window) {
        let mut style = window.text_style();
        style.font_family = family.to_owned().into();
        style.font_weight = FontWeight::NORMAL;
        let key = (language, style.font(), size);
        if self.measured.as_ref() == Some(&key) {
            return;
        }
        self.measured = Some(key);
        let mut measure = |label: &str, size: f32, weight| {
            style.font_weight = weight;
            f32::from(
                window
                    .text_system()
                    .shape_line(
                        label.to_owned().into(),
                        px(size),
                        &[style.to_run(label.len())],
                        None,
                    )
                    .width,
            )
        };
        // Measure both states, including Home and Settings, so selection never shifts the workspace.
        let widest = Route::ALL
            .into_iter()
            .map(|route| {
                let label = route.title(language);
                measure(&label, size, FontWeight::NORMAL).max(measure(
                    &label,
                    size,
                    FontWeight::SEMIBOLD,
                ))
            })
            .fold(0., f32::max);
        self.fitted = fitted_width(widest);
    }
    pub fn label_size(&self) -> f32 {
        self.measured
            .as_ref()
            .map_or(shell::RAIL_LABEL_FONT_FALLBACK, |key| key.2)
    }
    pub fn intrinsic_width(&self) -> f32 {
        self.fitted
    }
    pub fn width(&self) -> f32 {
        if self.compact {
            COMPACT_WIDTH
        } else {
            self.drag
                .and_then(|drag| drag.preview)
                .or(self.manual)
                .unwrap_or(self.fitted)
                .clamp(self.fitted, self.fitted * shell::RAIL_MAX_WIDTH_FACTOR)
        }
    }
    pub fn toggle(&mut self) {
        self.end_resize();
        self.compact = !self.compact;
    }
    /// Preview a newly applied default without reapplying an unchanged one
    /// over the operator's manual layout or losing their preferred width.
    pub fn apply_default(&mut self, previous: bool, expanded: bool) {
        if previous != expanded && self.compact == expanded {
            self.toggle();
        }
    }
    pub fn resizing(&self) -> bool {
        self.drag.is_some()
    }
    pub fn end_resize(&mut self) {
        if let Some(width) = self.drag.take().and_then(|drag| drag.preview) {
            self.resize(width);
        }
    }
    pub fn start_resize(&mut self, x: f32, double_click: bool) {
        self.end_resize();
        if !x.is_finite() {
            return;
        }
        if double_click {
            if !self.compact {
                // Drop only the override. Keep the measured font and localized label metrics.
                self.manual = None;
            }
        } else {
            self.drag = Some(RailDrag {
                start_x: x,
                start_width: self.width(),
                preview: None,
            });
        }
    }
    pub fn drag_to(&mut self, x: f32) {
        let Some(mut drag) = self.drag else { return };
        let delta = x - drag.start_x;
        let width = drag.start_width + delta;
        // A press anywhere inside the handle, including jitter between clicks,
        // must not shift the divider before the second mouse-down arrives.
        if !width.is_finite()
            || (drag.preview.is_none() && delta.abs() < shell::RAIL_DRAG_THRESHOLD)
        {
            return;
        }
        let snap = shell::RAIL_SNAP_THRESHOLD;
        if self.compact {
            if delta >= snap {
                self.compact = false;
                // The edge jumps to the fitted width; the next movement is
                // relative to this pointer position, not to the old edge.
                drag = RailDrag {
                    start_x: x,
                    start_width: self.fitted,
                    preview: Some(self.fitted),
                };
            }
        } else if width <= self.fitted - snap {
            self.compact = true;
            // Drop only the preview, keeping the last committed expanded
            // width so the independent title-bar toggle can still restore it.
            drag = RailDrag {
                start_x: x,
                start_width: COMPACT_WIDTH,
                preview: None,
            };
        } else {
            drag.preview = Some(width);
        }
        self.drag = Some(drag);
    }
    pub fn resize(&mut self, width: f32) {
        if !self.compact && width.is_finite() {
            self.manual = (width > self.fitted)
                .then_some(width.min(self.fitted * shell::RAIL_MAX_WIDTH_FACTOR));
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
    fn rail_starts_in_icon_only_mode() {
        let mut rail = Rail::default();
        assert!(rail.compact);
        assert_eq!(rail.width(), COMPACT_WIDTH);
        rail.toggle();
        assert_eq!(rail.width(), rail.intrinsic_width());

        let mut configured = Rail::initial(true);
        assert!(!configured.compact);
        assert_eq!(configured.width(), configured.intrinsic_width());
        configured.toggle();
        assert!(configured.compact);
        assert!(!Rail::initial(true).compact);
    }
    #[test]
    fn applying_an_unchanged_sidebar_default_keeps_manual_layout_and_width() {
        let mut rail = Rail::initial(true);
        rail.resize(200.);
        assert_eq!(rail.width(), 200.);
        rail.toggle();
        rail.apply_default(true, true);
        assert!(rail.compact);
        rail.apply_default(true, false);
        assert!(rail.compact);
        rail.apply_default(false, true);
        assert!(!rail.compact);
        assert_eq!(rail.width(), 200.);
        rail.apply_default(true, false);
        assert!(rail.compact);
    }
    #[test]
    fn rail_recovers_width_and_maintains_alignment() {
        let mut r = Rail::default();
        r.toggle();
        assert_eq!(r.width(), r.intrinsic_width());
        r.resize(359.);
        assert_eq!(r.width(), r.intrinsic_width() * 2.);
        r.resize(100.);
        assert_eq!(r.width(), r.intrinsic_width());
        r.resize(242.);
        r.toggle();
        r.resize(201.);
        assert_eq!(r.width(), 56.);
        r.toggle();
        assert_eq!(r.width(), 242.);
        assert_eq!((TITLE_ROW - TAB_HEIGHT) / 2., 8.);
        assert_eq!(TITLE_ROW * 1.5, 72.);
    }
    #[test]
    fn divider_ignores_click_jitter_then_tracks_relative_motion() {
        let mut rail = Rail::default();
        rail.toggle();
        rail.resize(220.);
        rail.start_resize(218., false);
        for x in [218., 217., 221., 215.] {
            rail.drag_to(x);
            assert_eq!(rail.width(), 220.);
        }
        rail.end_resize();
        rail.drag_to(245.);
        assert_eq!(rail.width(), 220.);
        rail.start_resize(218., true);
        rail.drag_to(245.);
        assert_eq!(rail.width(), rail.intrinsic_width());

        rail.resize(220.);
        rail.start_resize(218., false);
        for (x, expected) in [(222., 224.), (219., 221.), (218., 220.), (209., 211.)] {
            rail.drag_to(x);
            assert_eq!(rail.width(), expected);
        }
        rail.end_resize();
        assert!(!rail.resizing());
    }
    #[test]
    fn rail_snaps_only_after_overdrag_and_rebases_the_held_pointer() {
        let mut rail = Rail::initial(true);
        let fitted = rail.intrinsic_width();
        let preferred = fitted + space::PAGE;
        rail.resize(preferred);
        rail.start_resize(preferred - space::XXS, false);

        let at_min = fitted - space::XXS;
        rail.drag_to(at_min);
        assert!(!rail.compact);
        assert_eq!(rail.width(), fitted);
        rail.drag_to(at_min - space::SM + space::HAIRLINE);
        assert!(!rail.compact, "minor undershoot must not collapse the rail");
        let collapsed_at = at_min - space::SM;
        rail.drag_to(collapsed_at);
        assert!(
            rail.compact,
            "dragging past the minimum must collapse the rail"
        );
        assert_eq!(rail.width(), COMPACT_WIDTH);
        assert!(
            rail.resizing(),
            "the original pointer press still owns the drag"
        );

        rail.drag_to(collapsed_at + space::SM - space::HAIRLINE);
        assert!(rail.compact, "a small reversal must not toggle the layout");
        let expanded_at = collapsed_at + space::SM;
        rail.drag_to(expanded_at);
        assert!(!rail.compact);
        assert_eq!(rail.width(), fitted);
        rail.drag_to(expanded_at + space::MD);
        assert_eq!(
            rail.width(),
            fitted + space::MD,
            "same drag must resize immediately"
        );
        rail.end_resize();
        assert!(!rail.resizing());
        rail.drag_to(expanded_at + space::PAGE);
        assert_eq!(rail.width(), fitted + space::MD);
    }

    #[test]
    fn rail_drag_collapse_preserves_button_width_and_compact_handle() {
        let mut rail = Rail::initial(true);
        let fitted = rail.intrinsic_width();
        let preferred = fitted + space::PAGE;
        rail.resize(preferred);
        rail.start_resize(preferred, false);
        rail.drag_to(fitted - space::SM);
        assert!(rail.compact);
        rail.end_resize();
        rail.toggle();
        assert_eq!(
            rail.width(),
            preferred,
            "button restore keeps the pre-gesture width"
        );

        rail.toggle();
        let grip = COMPACT_WIDTH - space::XXS;
        rail.start_resize(grip, true);
        assert!(rail.compact);
        assert!(
            !rail.resizing(),
            "compact double-click is not a second drag"
        );
        rail.start_resize(grip, false);
        rail.drag_to(grip - space::PAGE);
        assert!(rail.compact, "drag away from expansion does not toggle");
        rail.drag_to(grip + space::SM);
        assert!(!rail.compact);
        assert_eq!(rail.width(), fitted);
        rail.end_resize();
        assert_eq!(rail.width(), fitted);
    }

    #[test]
    fn double_click_releases_drag_and_tracks_future_label_widths() {
        let mut rail = Rail::default();
        rail.toggle();
        rail.start_resize(132., false);
        assert!(rail.resizing());
        rail.resize(220.);
        rail.fitted = 180.;
        rail.start_resize(132., true);
        assert!(!rail.resizing());
        assert_eq!(rail.width(), 180.);
        rail.fitted = 130.;
        assert_eq!(rail.width(), 130.);
        rail.start_resize(132., false);
        rail.resize(205.);
        rail.toggle();
        rail.start_resize(132., true);
        rail.toggle();
        assert_eq!(rail.width(), 205.);
    }
    #[test]
    fn expanded_toggle_stays_near_edge_without_covering_brand() {
        assert_eq!(
            caption_width(COMPACT_WIDTH, true),
            brand_left(true) + BRAND_CONTENT_WIDTH + space::INSET
        );
        assert!(brand_left(true) + BRAND_CONTENT_WIDTH > COMPACT_WIDTH);
        for label in [56., 94., 96.] {
            let fitted = fitted_width(label);
            let brand_end = brand_left(false) + BRAND_CONTENT_WIDTH;
            for width in [fitted, fitted * 2.] {
                let right = caption_width(width, false) - RAIL_TOGGLE_GUTTER;
                assert_eq!(right - TAB_HEIGHT / 2., width - 2.);
                let toggle_left = right - TAB_HEIGHT;
                assert!(toggle_left >= brand_end + 6.);
            }
        }
    }
    #[test]
    fn rail_fits_caption_and_labels_across_font_changes() {
        assert_eq!(fitted_width(56.), 144.);
        assert_eq!(fitted_width(104.5), 173.);
        let mut rail = Rail::default();
        rail.toggle();
        rail.resize(155.);
        rail.fitted = 183.;
        assert_eq!(rail.width(), 183.);
        rail.fitted = 134.;
        assert_eq!(rail.width(), 155.);
        rail.fitted = 183.;
        rail.resize(500.);
        assert_eq!(rail.width(), 366.);
        rail.fitted = 126.;
        assert_eq!(rail.width(), 252.);
        rail.resize(0.);
        rail.fitted = 126.;
        assert_eq!(rail.width(), 126.);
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
