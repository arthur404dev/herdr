//! Agent list/status component home.
//!
//! Agent panel rendering still delegates to `sidebar.rs` during the
//! section/component migration so visual output and hit areas stay unchanged.

use ratatui::{layout::Rect, Frame};

use crate::{app::AppState, terminal::TerminalRuntimeRegistry};

pub(in crate::ui) fn render_expanded(
    app: &AppState,
    terminal_runtimes: &TerminalRuntimeRegistry,
    frame: &mut Frame,
    area: Rect,
) {
    super::super::sidebar::render_agent_detail(app, terminal_runtimes, frame, area);
}

pub(in crate::ui) fn render_collapsed(app: &AppState, frame: &mut Frame, area: Rect) {
    super::super::sidebar::render_collapsed_agent_list(app, frame, area);
}
