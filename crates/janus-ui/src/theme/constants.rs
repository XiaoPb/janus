//! Design system constants for spacing, radius, and shadows.

/// Spacing scale (in pixels)
pub mod spacing {
    use crate::ui::design::space;
    pub const SPACE_0: f32 = 0.0;
    pub const SPACE_1: f32 = space::XS;
    pub const SPACE_2: f32 = space::SM;
    pub const SPACE_3: f32 = space::MD;
    pub const SPACE_4: f32 = space::LG;
    pub const SPACE_5: f32 = space::XL;
    pub const SPACE_6: f32 = space::XXL;
    pub const SPACE_7: f32 = 28.0;
    pub const SPACE_8: f32 = 32.0;
    pub const SPACE_9: f32 = 36.0;
    pub const SPACE_10: f32 = 40.0;
    pub const SPACE_11: f32 = 44.0;
    pub const SPACE_12: f32 = 48.0;
}

/// Border radius scale (in pixels)
pub mod radius {
    pub const RADIUS_NONE: f32 = 0.0;
    pub const RADIUS_SM: f32 = 4.0;
    pub const RADIUS_MD: f32 = RADIUS_SM;
    pub const RADIUS_LG: f32 = 8.0;
    pub const RADIUS_XL: f32 = 12.0;
    pub const RADIUS_2XL: f32 = 16.0;
    pub const RADIUS_FULL: f32 = 9999.0; // Effectively circular
}

/// Shadow configurations
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shadow {
    None,
    Small,
    Medium,
    Large,
    XLarge,
}

impl Shadow {
    /// Get shadow blur radius
    pub fn blur(&self) -> f32 {
        match self {
            Shadow::None => 0.0,
            Shadow::Small => 4.0,
            Shadow::Medium => 8.0,
            Shadow::Large => 16.0,
            Shadow::XLarge => 24.0,
        }
    }

    /// Get shadow spread radius
    pub fn spread(&self) -> f32 {
        match self {
            Shadow::None => 0.0,
            Shadow::Small => 0.0,
            Shadow::Medium => 0.0,
            Shadow::Large => -2.0,
            Shadow::XLarge => -4.0,
        }
    }

    /// Get shadow offset Y
    pub fn offset_y(&self) -> f32 {
        match self {
            Shadow::None => 0.0,
            Shadow::Small => 1.0,
            Shadow::Medium => 2.0,
            Shadow::Large => 4.0,
            Shadow::XLarge => 8.0,
        }
    }

    /// Get shadow offset X (usually 0 for elevation shadows)
    pub fn offset_x(&self) -> f32 {
        0.0
    }

    /// Get shadow opacity (0.0 - 1.0)
    pub fn opacity(&self) -> f32 {
        match self {
            Shadow::None => 0.0,
            Shadow::Small => 0.08,
            Shadow::Medium => 0.12,
            Shadow::Large => 0.16,
            Shadow::XLarge => 0.20,
        }
    }
}

/// Layout constants
pub mod layout {
    use crate::ui::design::{control, shell};

    /// Height of the current title row.
    pub const TITLE_BAR_HEIGHT: f32 = shell::TITLE_ROW;

    /// Height of a regular control row. Compact and plot variants use their own roles.
    pub const TOOLBAR_HEIGHT: f32 = control::FORM;

    /// Status bar frame height.
    pub const STATUS_BAR_HEIGHT: f32 = shell::STATUS_HEIGHT;

    /// Sidebar default width
    pub const SIDEBAR_WIDTH: f32 = 220.0;

    /// Sidebar minimum width
    pub const SIDEBAR_MIN_WIDTH: f32 = 180.0;

    /// Sidebar maximum width
    pub const SIDEBAR_MAX_WIDTH: f32 = 320.0;

    /// Minimum window width
    pub const MIN_WINDOW_WIDTH: f32 = shell::MIN_WINDOW_WIDTH;

    /// Minimum window height
    pub const MIN_WINDOW_HEIGHT: f32 = shell::MIN_WINDOW_HEIGHT;

    /// Default window width
    pub const DEFAULT_WINDOW_WIDTH: f32 = shell::DEFAULT_WINDOW_WIDTH;

    /// Default window height
    pub const DEFAULT_WINDOW_HEIGHT: f32 = shell::DEFAULT_WINDOW_HEIGHT;
}

/// Typography constants
pub mod typography {
    /// Font sizes
    pub const FONT_SIZE_XS: f32 = 11.0;
    pub const FONT_SIZE_SM: f32 = 12.0;
    pub const FONT_SIZE_BASE: f32 = 14.0;
    pub const FONT_SIZE_LG: f32 = 16.0;
    pub const FONT_SIZE_XL: f32 = 20.0;
    pub const FONT_SIZE_2XL: f32 = 24.0;
    pub const FONT_SIZE_3XL: f32 = 30.0;

    /// Line heights
    pub const LINE_HEIGHT_TIGHT: f32 = 1.25;
    pub const LINE_HEIGHT_NORMAL: f32 = 1.5;
    pub const LINE_HEIGHT_RELAXED: f32 = 1.75;

    /// Font weights (approximated as these map to font families)
    pub const FONT_WEIGHT_NORMAL: u16 = 400;
    pub const FONT_WEIGHT_MEDIUM: u16 = 500;
    pub const FONT_WEIGHT_SEMIBOLD: u16 = 600;
    pub const FONT_WEIGHT_BOLD: u16 = 700;
}

/// Animation durations (in milliseconds)
pub mod duration {
    pub const INSTANT: u64 = 0;
    pub const FAST: u64 = 100;
    pub const NORMAL: u64 = 200;
    pub const SLOW: u64 = 300;
    pub const SLOWER: u64 = 500;
}

/// Z-index layers
pub mod z_index {
    pub const BASE: i32 = 0;
    pub const DROPDOWN: i32 = 100;
    pub const STICKY: i32 = 200;
    pub const MODAL_BACKDROP: i32 = 300;
    pub const MODAL: i32 = 400;
    pub const POPOVER: i32 = 500;
    pub const TOOLTIP: i32 = 600;
    pub const NOTIFICATION: i32 = 700;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_spacing_scale() {
        use spacing::*;
        assert_eq!(SPACE_0, 0.0);
        assert_eq!(SPACE_1, 4.0);
        assert_eq!(SPACE_12, 48.0);
    }

    #[test]
    fn test_shadow_properties() {
        let shadow = Shadow::Medium;
        assert_eq!(shadow.blur(), 8.0);
        assert_eq!(shadow.offset_y(), 2.0);
        assert_eq!(shadow.opacity(), 0.12);
    }

    #[test]
    fn test_layout_constants() {
        use layout::*;
        assert_eq!(TITLE_BAR_HEIGHT, 48.0);
        assert_eq!(TOOLBAR_HEIGHT, 32.0);
        assert_eq!(STATUS_BAR_HEIGHT, 32.0);
        const { assert!(SIDEBAR_WIDTH >= SIDEBAR_MIN_WIDTH && SIDEBAR_WIDTH <= SIDEBAR_MAX_WIDTH) };
    }
}
