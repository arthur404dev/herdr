//! Shared chrome for modal/dialog-style overlay surfaces.
//!
//! These re-export the existing helpers first; moving implementations can be a
//! no-op for callers later.

pub(crate) use super::super::widgets::{
    action_button_row_rects, action_button_width, centered_popup_rect, modal_stack_areas,
    panel_contrast_fg, render_action_button, render_modal_choice_list, render_modal_description,
    render_modal_header, render_modal_shell, render_panel_shell, ActionButtonSpec,
};
