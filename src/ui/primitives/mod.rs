//! Reusable UI primitive homes for overlay/popup/modal chrome.
//!
//! Overlays remain chrome drawn above sections; these are not top/bottom/sidebar
//! components.

pub(crate) mod modal;
pub(crate) mod overlay;

pub(crate) use modal::{centered_popup_rect, modal_stack_areas};
