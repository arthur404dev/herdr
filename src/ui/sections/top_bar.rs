//! Top bar section home.

use ratatui::{layout::Rect, Frame};

use crate::{app::AppState, config::UiComponentId};

pub(in crate::ui) fn render_top_bar(app: &AppState, frame: &mut Frame, area: Rect) {
    if !app.top_bar.enabled {
        return;
    }

    for component in &app.top_bar.components {
        match component {
            UiComponentId::Tabs => super::super::components::tabs::render_tab_bar(app, frame, area),
            UiComponentId::PaneStatus | UiComponentId::Workspaces | UiComponentId::Attention => {}
        }
    }
}
