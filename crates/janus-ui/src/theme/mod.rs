//! Enhanced theme system for Janus
//!
//! This module provides a comprehensive theming system with:
//! - Material design support (Solid, Acrylic, Mica, MicaAlt)
//! - Semantic color tokens with state variants
//! - Design system constants (spacing, radius, shadows)
//! - Theme presets and custom theme support
//! - Chart color palettes

pub mod backdrop;
pub mod constants;
pub mod family;
pub(crate) mod glass;
pub mod legacy;
pub mod material;
pub mod presets;
pub mod tokens;

pub use constants::*;
pub use material::{Material, MaterialArea, MaterialConfig};
pub use presets::{ThemeManager, ThemePreset, ThemePresets};
pub use tokens::{ChartColors, ColorTokens, ThemeTokens};

// Re-export legacy functions for backward compatibility
pub use legacy::{apply, init};

/// Re-export commonly used spacing constants
pub mod space {
    pub use super::constants::spacing::*;
}

/// Re-export commonly used radius constants
pub mod radius {
    pub use super::constants::radius::*;
}

/// Re-export layout constants
pub mod layout {
    pub use super::constants::layout::*;
}

/// Re-export typography constants
pub mod typography {
    pub use super::constants::typography::*;
}

/// Re-export animation durations
pub mod duration {
    pub use super::constants::duration::*;
}

/// Re-export z-index layers
pub mod z_index {
    pub use super::constants::z_index::*;
}
