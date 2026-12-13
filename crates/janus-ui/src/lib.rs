//! janus-ui — Phase 0 crate shell; implementation follows the project plan.

pub mod components;
pub mod pages;
pub mod theme;
pub mod ui;

// Re-export Route for components
pub use crate::pages::Route;
