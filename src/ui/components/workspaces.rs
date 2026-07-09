//! Workspace list/card component home.
//!
//! Workspace-specific rendering still delegates to `sidebar.rs` during the
//! section/component migration so visual output and hit areas stay unchanged.

use ratatui::{layout::Rect, Frame};

use crate::{app::AppState, terminal::TerminalRuntimeRegistry};

pub(in crate::ui) fn render_expanded(
    app: &AppState,
    terminal_runtimes: &TerminalRuntimeRegistry,
    frame: &mut Frame,
    area: Rect,
    is_navigating: bool,
) {
    super::super::sidebar::render_workspace_list(
        app,
        terminal_runtimes,
        frame,
        area,
        is_navigating,
    );
}

pub(in crate::ui) fn render_collapsed(app: &AppState, frame: &mut Frame, area: Rect) {
    super::super::sidebar::render_collapsed_workspace_list(app, frame, area);
}
