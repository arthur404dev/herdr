use crate::app::{control_plane::ControlPlaneSection, AppState};
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
    Frame,
};

pub(super) fn render_control_plane_overlay(app: &AppState, frame: &mut Frame) {
    let state = &app.control_plane;
    let p = &app.palette;
    frame.render_widget(Clear, state.popup);
    frame.render_widget(
        Block::default()
            .title(" Control plane ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(p.accent)),
        state.popup,
    );
    for (idx, section) in ControlPlaneSection::ALL.iter().enumerate() {
        let style = if *section == state.section {
            Style::default().fg(p.accent).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(p.subtext0)
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(section.label(), style))).centered(),
            state.tabs[idx],
        );
    }
    let prompt = if let Some(input) = &state.create_input {
        format!("new session: {input}▏")
    } else {
        format!(
            "search: {}{}",
            state.query,
            if state.search_focused { "▏" } else { "" }
        )
    };
    frame.render_widget(
        Paragraph::new(prompt).style(Style::default().fg(p.text)),
        state.search,
    );
    let rows = state.rows();
    for (line, (idx, row)) in rows
        .iter()
        .enumerate()
        .skip(state.scroll)
        .take(state.body.height as usize)
        .enumerate()
    {
        let marker = if idx == state.selected { "›" } else { " " };
        let current = if row.current { "●" } else { " " };
        let style = if idx == state.selected {
            Style::default().fg(p.accent).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(p.text)
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(format!("{marker} {current} {}", row.label), style),
                Span::styled(format!("  {}", row.status), Style::default().fg(p.subtext0)),
            ])),
            ratatui::layout::Rect::new(
                state.body.x,
                state.body.y + line as u16,
                state.body.width,
                1,
            ),
        );
    }
    if state.section == ControlPlaneSection::Workspaces {
        if let Some(row) = state.selected_row() {
            if matches!(
                row.target,
                crate::app::control_plane::ControlPlaneTarget::Workspace(_)
            ) {
                frame.render_widget(
                    Paragraph::new("[ Pin ] [ Unpin ] [ Extend ] [ Collect ]")
                        .style(Style::default().fg(p.subtext0)),
                    state.governance,
                );
            }
        }
    }
    let footer = if state.pending_confirmation.is_some() {
        "[ Confirm ] [ Cancel ]".into()
    } else if let Some(error) = &state.error {
        format!("[ Retry ]  Disconnected: {error}")
    } else {
        "[ Create ] [ Stop ] [ Delete ] [ Retry ]  enter attach/switch · / search · esc close"
            .into()
    };
    frame.render_widget(
        Paragraph::new(footer).style(Style::default().fg(if state.error.is_some() {
            p.red
        } else {
            p.subtext0
        })),
        state.footer,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control_plane_read::{Actions, ConnectionView, Freshness};
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn control_plane_snapshot_shows_sections_status_and_current() {
        let mut app = AppState::test_new();
        app.control_plane.catalog.connections.push(ConnectionView {
            id: "local".into(),
            health: Freshness::Fresh,
            actions: Actions {
                inspect: true,
                focus: false,
                stop: false,
            },
        });
        app.control_plane.current_connection = Some("local".into());
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 72, 16));
        let mut terminal = Terminal::new(TestBackend::new(72, 16)).expect("backend");
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw");
        let snapshot = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(snapshot.contains("Control plane"));
        assert!(snapshot.contains("Connections"));
        assert!(snapshot.contains("local"));
        assert!(snapshot.contains("online"));
        assert!(snapshot.contains("●"));
    }
}
