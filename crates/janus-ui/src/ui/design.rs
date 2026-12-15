//! Runtime UI design metrics (logical pixels, never physical device pixels).
//! Component-native rem typography and dynamic layout math remain adaptive.

/// Cross-workspace sizes selected by what a control does, not by page.
pub(crate) mod control {
    pub const FORM: f32 = 34.;
    pub const TERMINAL: f32 = 28.;
    pub const PLOT: f32 = 30.;
    pub const ICON_COMPACT: f32 = 24.;
    pub const INLINE_ICON: f32 = 16.;
    pub const NAV_ICON: f32 = 18.;
}

/// Insets and gaps for pixel-aligned, shared control rows and shell geometry.
pub(crate) mod space {
    pub const HAIRLINE: f32 = 1.;
    pub const XXS: f32 = 2.;
    pub const XS: f32 = 4.;
    pub const INSET: f32 = 6.;
    pub const SM: f32 = 8.;
    pub const NAV_INSET: f32 = 10.;
    pub const MD: f32 = 12.;
    pub const FORM_GAP: f32 = 14.;
    pub const LG: f32 = 16.;
    pub const XL: f32 = 20.;
    pub const XXL: f32 = 24.;
}

/// Typography-relative spaces keep text-led and accessible layouts responsive.
pub(crate) mod text_space {
    use gpui_kit::{Rems, rems};
    pub const XS: Rems = rems(0.25);
    pub const SM: Rems = rems(0.5);
    pub const MD: Rems = rems(0.75);
    pub const LG: Rems = rems(1.);
    pub const SECTION: Rems = rems(1.5);
    pub const EMPTY_STATE: Rems = rems(3.);
}

/// Content corner radii use the same type scale as GPUI controls.
pub(crate) mod corner {
    use gpui_kit::{Pixels, Rems, px, rems};
    pub const SM: Rems = rems(0.25);
    pub const MD: Rems = rems(0.375);
    pub const LG: Rems = rems(0.5);
    pub const FULL: Pixels = px(crate::theme::radius::RADIUS_FULL);
}

/// Shell metrics also used by hit targets, accessibility and window sizing.
pub(crate) mod shell {
    use super::{control, space};
    pub const TITLE_ROW: f32 = 48.;
    pub const TAB_HEIGHT: f32 = control::FORM;
    pub const STATUS_HEIGHT: f32 = 32.;
    pub const RAIL_ITEM_HEIGHT: f32 = 42.;
    pub const RAIL_COMPACT_WIDTH: f32 = 56.;
    pub const RAIL_HANDLE: f32 = space::XS;
    pub const RAIL_EDGE_TOGGLE_INSET: f32 = space::XXS;
    pub const RAIL_INDICATOR_INSET: f32 = 9.;
    pub const FRAME_INSET: f32 = space::SM;
    pub const FRAME_STROKE: f32 = space::HAIRLINE;
    pub const FRAME_RADIUS: f32 = 10.;
    pub const TAB_WIDTH_ZH: f32 = 132.;
    pub const TAB_WIDTH_EN: f32 = 160.;
    pub const INACTIVE_SHELL_OPACITY: f32 = 0.85;
    pub const CAPTION_BUTTON_WIDTH: f32 = 46.;
    pub const CAPTION_ICON: f32 = 17.;
    pub const CAPTION_CARET: f32 = 13.;
    pub const SEARCH_TIGHT_WIDTH: f32 = 38.;
    pub const SEARCH_WIDE_WIDTH: f32 = 190.;
    pub const SEARCH_DIALOG_WIDTH: f32 = 464.;
    pub const SEARCH_VISIBLE_ROWS: f32 = 9.;
    pub const SEARCH_ROW_HEIGHT: f32 = control::FORM;
    pub const GROUP_CAP_RADIUS: f32 = 7.;
    pub const TAB_RADIUS: f32 = space::SM;
    pub const TAB_DISMISS_RADIUS: f32 = 5.;
    pub const TAB_DISMISS_ICON: f32 = 14.;
    pub const STATUS_ICON: f32 = 13.;
    pub const RAIL_LABEL_FONT_FALLBACK: f32 = 14.;
    pub const BRAND_FONT_DELTA: f32 = 2.;
    pub const RAIL_LABEL_WIDTH_FALLBACK: f32 = 56.;
    pub const BRAND_TEXT_WIDTH_FALLBACK: f32 = 42.;
    pub const RAIL_DRAG_THRESHOLD: f32 = space::XS;
    pub const RAIL_MAX_WIDTH_FACTOR: f32 = 2.;
    pub const MIN_WINDOW_WIDTH: f32 = 880.;
    pub const MIN_WINDOW_HEIGHT: f32 = 560.;
    pub const DEFAULT_WINDOW_WIDTH: f32 = 1024.;
    pub const DEFAULT_WINDOW_HEIGHT: f32 = 720.;
    pub const LEGACY_WINDOW_HEADER_HEIGHT: f32 = 40.;
}
