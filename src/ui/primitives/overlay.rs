//! Shared chrome for floating overlay/popup surfaces.
//!
//! Keep this module boring: it gathers the existing shell helpers so overlays
//! stop importing one-off helpers from `widgets.rs` directly.

pub(crate) use super::super::widgets::{panel_contrast_fg, render_panel_shell};
