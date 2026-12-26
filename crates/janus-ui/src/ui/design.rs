//! Runtime UI design metrics (logical pixels, never physical device pixels).
//! Component-native rem typography and dynamic layout math remain adaptive.

/// Cross-workspace sizes selected by what a control does, not by page.
pub(crate) mod control {
    pub const FORM: f32 = 32.;
    pub const COMFORTABLE: f32 = 40.;
    pub const TERMINAL: f32 = FORM;
    pub const PLOT: f32 = FORM;
    pub const ICON_COMPACT: f32 = 24.;
    pub const INLINE_ICON: f32 = 16.;
    pub const NAV_ICON: f32 = 18.;
}

/// Insets and gaps for pixel-aligned, shared control rows and shell geometry.
pub(crate) mod space {
    pub const HAIRLINE: f32 = 1.;
    pub const XXS: f32 = 2.;
    pub const XS: f32 = 4.;
    pub const INSET: f32 = SM;
    pub const SM: f32 = 8.;
    pub const NAV_INSET: f32 = SM;
    pub const MD: f32 = 12.;
    pub const FORM_GAP: f32 = LG;
    pub const LG: f32 = 16.;
    pub const XL: f32 = 20.;
    pub const XXL: f32 = 24.;
    pub const PAGE: f32 = 32.;
}

/// Optical travel times and the maximum radius of a pointer reflection on
/// large panels. Small controls clamp the reflection to their inscribed disc.
pub(crate) mod glass {
    use super::space;
    use gpui_kit::{Pixels, px};

    // The wider bevel needs room at the corners. The hitbox and control
    // heights stay unchanged; icons and tabs round at half their height.
    pub const PANEL_RADIUS: Pixels = px(space::XXL);
    pub const GROUP_RADIUS: Pixels = px(space::XL);
    pub const NAV_RADIUS: Pixels = px(space::LG);
    pub const TAB_RADIUS: Pixels = px(space::LG);
    pub const TILE_RADIUS: Pixels = px(space::LG);
    pub const CONTROL_RADIUS: Pixels = px(space::MD);
    pub const ICON_RADIUS: Pixels = px(space::LG);
    pub const TRAVEL: std::time::Duration = std::time::Duration::from_millis(390);
    pub const FADE_S: f32 = 0.135;
    pub const RELEASE_S: f32 = 0.28;
    pub const PRESS_S: f32 = 0.075;
    pub const FOCUS_RADIUS: f32 = 54.;
}

/// Text-led layouts use the same spacing scale; text and line height still scale.
pub(crate) mod text_space {
    use super::space;
    use gpui_kit::{Pixels, px};
    pub const XS: Pixels = px(space::XS);
    pub const SM: Pixels = px(space::SM);
    pub const MD: Pixels = px(space::MD);
    pub const LG: Pixels = px(space::LG);
    pub const SECTION: Pixels = px(space::XXL);
    pub const EMPTY_STATE: Pixels = px(space::PAGE);
}

/// Rectangular corners are density independent.
pub(crate) mod corner {
    use gpui_kit::{Pixels, px};
    pub const SM: Pixels = px(super::space::XS);
    pub const MD: Pixels = SM;
    pub const LG: Pixels = px(super::space::SM);
    pub const FULL: Pixels = px(crate::theme::radius::RADIUS_FULL);
}

/// Shell metrics also used by hit targets, accessibility and window sizing.
/// A device console is deliberately dark, even inside a light application.
pub(crate) mod terminal_surface {
    use super::space;

    pub const BACKGROUND: u32 = 0x0c0c0c;
    pub const INK: u32 = 0xd6dce5;
    pub const EDGE: u32 = 0x657084;
    pub const FOCUS_EDGE: u32 = 0x98a9c5;
    pub const CURSOR: u32 = 0xe0e8f8;
    pub const SELECTION: u32 = 0x25354b;
    pub const INSET: f32 = space::SM + space::HAIRLINE;
    pub const CURSOR_HEIGHT: f32 = space::XXS;
}

pub(crate) mod shell {
    use super::{control, space};
    pub const TITLE_ROW: f32 = 48.;
    pub const TAB_HEIGHT: f32 = 32.;
    pub const STATUS_HEIGHT: f32 = 32.;
    pub const RAIL_ITEM_HEIGHT: f32 = 40.;
    pub const RAIL_COMPACT_WIDTH: f32 = 56.;
    pub const RAIL_HANDLE: f32 = space::XS;
    pub const RAIL_EDGE_TOGGLE_INSET: f32 = space::XXS;
    pub const RAIL_INDICATOR_INSET: f32 = space::SM;
    pub const FRAME_INSET: f32 = space::SM;
    pub const FRAME_STROKE: f32 = space::HAIRLINE;
    pub const FRAME_RADIUS: f32 = space::SM;
    pub const TAB_WIDTH_ZH: f32 = 132.;
    pub const TAB_WIDTH_EN: f32 = 160.;
    pub const INACTIVE_SHELL_OPACITY: f32 = 0.85;
    pub const CAPTION_BUTTON_WIDTH: f32 = 46.;
    pub const CAPTION_QUICK_WIDTH: f32 = control::COMFORTABLE;
    pub const MAIN_CAPTION_QUICK_COUNT: usize = 3;
    pub const MAIN_CAPTION_CONTROLS_WIDTH: f32 =
        MAIN_CAPTION_QUICK_COUNT as f32 * CAPTION_QUICK_WIDTH + 3. * CAPTION_BUTTON_WIDTH;
    pub const CAPTION_ICON: f32 = 17.;
    // Allow three localized close actions on one line. Cap long notices before scrolling.
    pub const CLOSE_DIALOG_WIDTH: f32 = 480.;
    pub const NOTICE_BODY_MAX: f32 = 240.;
    pub const SEARCH_DIALOG_WIDTH: f32 = 464.;
    pub const SEARCH_VISIBLE_ROWS: f32 = 9.;
    pub const SEARCH_ROW_HEIGHT: f32 = control::FORM;
    pub const GROUP_CAP_RADIUS: f32 = space::XS;
    pub const TAB_RADIUS: f32 = space::SM;
    pub const TAB_DISMISS_RADIUS: f32 = space::XS;
    pub const TAB_DISMISS_ICON: f32 = 14.;
    pub const STATUS_ICON: f32 = 13.;
    pub const STATUS_CAPTURE_WIDTH: f32 = 192.;
    pub const RAIL_LABEL_FONT_FALLBACK: f32 = 14.;
    pub const BRAND_WORDMARK_HEIGHT: f32 = control::INLINE_ICON;
    // Preserve the aspect ratio of the bundled SVG viewBox (2962 × 800).
    pub const BRAND_WORDMARK_WIDTH: f32 = BRAND_WORDMARK_HEIGHT * 2962. / 800.;
    pub const RAIL_LABEL_WIDTH_FALLBACK: f32 = 56.;
    pub const RAIL_DRAG_THRESHOLD: f32 = space::XS;
    // One grid unit of intentional overdrag before swapping rail layouts.
    pub const RAIL_SNAP_THRESHOLD: f32 = space::SM;
    pub const RAIL_MAX_WIDTH_FACTOR: f32 = 2.;
    pub const GRID_WIDE_WIDTH: f32 = 1040.;
    pub const MIN_WINDOW_WIDTH: f32 = 880.;
    pub const MIN_WINDOW_HEIGHT: f32 = 560.;
    pub const DEFAULT_WINDOW_WIDTH: f32 = 1024.;
    pub const DEFAULT_WINDOW_HEIGHT: f32 = 720.;
    pub const LEGACY_WINDOW_HEADER_HEIGHT: f32 = 40.;
}

/// Room for the toolbar categories, device names, command descriptions and
/// route labels. The viewport constrains the whole strip before it is anchored.
pub(crate) mod cascade {
    use super::control;
    pub const WIDTHS: [f32; 4] = [168., 200., 304., 224.];
    pub const HEIGHT: f32 = control::FORM * 8.;
}

/// Inset the selection mark without reserving space in a virtual row.
pub(crate) mod list {
    use super::space;
    // Preserve Kit ListItem's rem-based horizontal and vertical padding.
    pub const INSET_X: gpui_kit::Rems = gpui_kit::rems(0.75);
    pub const INSET_Y: gpui_kit::Rems = gpui_kit::rems(0.25);
    pub const MARK_WIDTH: f32 = space::XXS + space::HAIRLINE;
    pub const FADE: std::time::Duration = std::time::Duration::from_millis(140);
}
