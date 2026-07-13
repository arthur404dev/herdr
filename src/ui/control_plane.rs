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
            .title(format!(" {} ", state.scope.title()))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(p.accent)),
        state.popup,
    );
    for (idx, section) in state.scope.sections().iter().enumerate() {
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
        format!(
            "new {}: {input}▏",
            if state.section == ControlPlaneSection::Workspaces {
                "workspace"
            } else {
                "session"
            }
        )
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
    if rows.is_empty() {
        let message = if state.query.is_empty() {
            match state.section {
                ControlPlaneSection::Connections => "No connections available",
                ControlPlaneSection::Sessions => "No sessions available",
                ControlPlaneSection::Workspaces => "No workspaces in this session",
                ControlPlaneSection::Agents => "No agents in this session",
            }
        } else {
            "No matches"
        };
        frame.render_widget(
            Paragraph::new(message).style(Style::default().fg(p.subtext0)),
            state.body,
        );
    }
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
        let selected = state.selected_row();
        let can_stop = selected.as_ref().is_some_and(|row| row.can_stop);
        let can_delete = selected.as_ref().is_some_and(|row| {
            matches!(
                row.target,
                crate::app::control_plane::ControlPlaneTarget::Session(_)
                    | crate::app::control_plane::ControlPlaneTarget::Workspace(_)
            )
        });
        let actions = match state.section {
            ControlPlaneSection::Connections => "[ Refresh ]".into(),
            ControlPlaneSection::Sessions | ControlPlaneSection::Workspaces => format!(
                "[ Create ] {} {} [ Refresh ]",
                if can_stop { "[ Stop ]" } else { "        " },
                if can_delete {
                    "[ Delete ]"
                } else {
                    "          "
                },
            ),
            ControlPlaneSection::Agents => format!(
                "{} [ Refresh ]",
                if can_stop { "[ Stop ]" } else { "        " },
            ),
        };
        format!(
            "{actions}  enter {} · / search · esc close",
            match state.scope {
                crate::app::control_plane::ControlPlaneScope::Finder => "focus",
                crate::app::control_plane::ControlPlaneScope::Sessions => "attach/switch",
            }
        )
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
        app.control_plane.scope = crate::app::control_plane::ControlPlaneScope::Sessions;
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
        assert!(snapshot.contains("Sessions"));
        assert!(snapshot.contains("Connections"));
        assert!(!snapshot.contains("Workspaces"));
        assert!(snapshot.contains("local"));
        assert!(snapshot.contains("online"));
        assert!(snapshot.contains("●"));
    }
}
