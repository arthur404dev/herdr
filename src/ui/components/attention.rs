//! Unified Attention component home.
//!
//! Rendering delegates to `sidebar.rs`, which owns the existing sidebar list,
//! scrollbar, and hit-area helpers.

use ratatui::{layout::Rect, Frame};

use crate::{app::AppState, terminal::TerminalRuntimeRegistry};

pub(in crate::ui) fn render_expanded(
    app: &AppState,
    terminal_runtimes: &TerminalRuntimeRegistry,
    frame: &mut Frame,
    area: Rect,
) {
    super::super::sidebar::render_attention(app, terminal_runtimes, frame, area);
}

pub(in crate::ui) fn render_collapsed(app: &AppState, frame: &mut Frame, area: Rect) {
    super::super::sidebar::render_collapsed_attention_list(app, frame, area);
}
