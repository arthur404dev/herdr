//! Top bar section home.

use ratatui::{layout::Rect, Frame};

use crate::app::AppState;

pub(in crate::ui) fn render_top_bar(app: &AppState, frame: &mut Frame, area: Rect) {
    if !app.top_bar.enabled {
        return;
    }

    super::super::components::tabs::render_tab_bar(app, frame, area);
}
