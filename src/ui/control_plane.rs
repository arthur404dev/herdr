use crate::app::{
    control_plane::{ConnectionInputField, ControlPlaneRowKind, ControlPlaneSection},
    AppState,
};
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
    let prompt = if let Some(input) = &state.connection_input {
        format!(
            "new remote connection · {:?} · ^T transport · ^K keybinds",
            input.transport
        )
        .to_lowercase()
    } else if let Some(input) = &state.create_input {
        format!(
            "new {}: {input}▏",
            if state.scope == crate::app::control_plane::ControlPlaneScope::Finder {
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
    if let Some(input) = &state.connection_input {
        let name_cursor = if input.field == ConnectionInputField::Name {
            "▏"
        } else {
            ""
        };
        let target_cursor = if input.field == ConnectionInputField::Target {
            "▏"
        } else {
            ""
        };
        let error = state
            .error
            .as_deref()
            .map(|error| format!("\n\n! {error}"))
            .unwrap_or_default();
        frame.render_widget(
            Paragraph::new(format!(
                "name    {}{}\ntarget  {}{}\n\n[ {:?} ] transport\n[ {} ] keybindings\n\nenter next/save · tab field · ^T/^K toggle · esc cancel{}",
                input.name,
                name_cursor,
                input.target,
                target_cursor,
                input.transport,
                if input.propagate_keybindings { "source" } else { "server" },
                error
            ))
            .style(Style::default().fg(p.text)),
            state.body,
        );
    } else if let Some(pending) = &state.pending_confirmation {
        let message = match pending {
            crate::app::control_plane::ControlPlaneRequest::ResetSession(session) => format!(
                "Reset {}/{}?\n\nThis stops all pane processes and clears saved workspaces, tabs, panes, screen history, and Attention state.\n\nProject files, worktrees, configuration, plugins, and agent-owned conversations are preserved. This cannot be undone.",
                session.connection, session.session
            ),
            _ => "Confirm this destructive action?".into(),
        };
        frame.render_widget(
            Paragraph::new(message)
                .style(Style::default().fg(p.text))
                .wrap(ratatui::widgets::Wrap { trim: false }),
            state.body,
        );
    } else if state.show_help {
        let help = match state.section {
            ControlPlaneSection::All => match state.scope {
                crate::app::control_plane::ControlPlaneScope::Finder => {
                    "↵  focus / create directory\n/  fuzzy search everything\nTab filter results\n^R refresh\nEsc close actions"
                }
                crate::app::control_plane::ControlPlaneScope::Sessions => {
                    "↵  attach / switch\n/  fuzzy search everything\nTab filter results\n^R refresh\nEsc close actions"
                }
            },
            ControlPlaneSection::Connections => {
                "↵  attach default session\n^N create session here\n^R refresh connections\n/  return to search\nEsc close actions"
            }
            ControlPlaneSection::Sessions => {
                "↵  attach / switch\n^N create session\n^X stop session\n^K reset session\n^D delete session\n^R refresh sessions\nEsc close actions"
            }
            ControlPlaneSection::Workspaces => {
                "↵  focus open / create directory\n/  fuzzy search\n^N create workspace\n^X stop workspace\n^D delete workspace\np/u pin or unpin\ne extend · g collect\nEsc close actions"
            }
            ControlPlaneSection::Activities => {
                "↵  focus activity\n^X stop activity\n^R refresh activity\nEsc close actions"
            }
        };
        frame.render_widget(
            Paragraph::new(help).style(Style::default().fg(p.text)),
            state.body,
        );
    } else if rows.is_empty() {
        let message = if state.loading {
            match state.scope {
                crate::app::control_plane::ControlPlaneScope::Finder => "Discovering directories…",
                crate::app::control_plane::ControlPlaneScope::Sessions => {
                    "Loading connections and sessions…"
                }
            }
        } else if state.query.is_empty() {
            match state.section {
                ControlPlaneSection::All => "No results available",
                ControlPlaneSection::Connections => "No connections available",
                ControlPlaneSection::Sessions => "No sessions available",
                ControlPlaneSection::Workspaces => "No workspaces or directories available",
                ControlPlaneSection::Activities => "No live activity in this session",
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
        .filter(|_| {
            !state.show_help
                && state.connection_input.is_none()
                && state.pending_confirmation.is_none()
        })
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
                Span::styled(
                    format!("{marker} {current} {} {}", row_icon(row.kind), row.label),
                    style,
                ),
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
    let footer = if state.connection_input.is_some() {
        "[ Save ] [ Cancel ]".into()
    } else if state.pending_confirmation.is_some() {
        "[ Confirm ] [ Cancel ]".into()
    } else if let Some(error) = &state.error {
        if state.reconnect_retry_target.is_some() {
            format!("↻ retry  {error}")
        } else {
            format!("! {error} · esc dismiss")
        }
    } else {
        let selected = state.selected_row();
        let can_stop = selected.as_ref().is_some_and(|row| row.can_stop);
        let can_reset = selected.as_ref().is_some_and(|row| {
            matches!(
                row.target,
                crate::app::control_plane::ControlPlaneTarget::Session(_)
            )
        });
        let can_delete = selected.as_ref().is_some_and(|row| {
            matches!(
                row.target,
                crate::app::control_plane::ControlPlaneTarget::Session(_)
                    | crate::app::control_plane::ControlPlaneTarget::Workspace(_)
            )
        });
        let actions = match state.section {
            ControlPlaneSection::All => "↻ refresh".into(),
            ControlPlaneSection::Connections => "+ add  ^N session  ↻ refresh".into(),
            ControlPlaneSection::Sessions => format!(
                "+ create  {} {} {} ↻ refresh",
                if can_stop { "■ stop" } else { "      " },
                if can_reset { "↺ reset" } else { "       " },
                if can_delete { "× delete" } else { "        " },
            ),
            ControlPlaneSection::Workspaces => format!(
                "+ create  {} {} ↻ refresh",
                if can_stop { "■ stop" } else { "      " },
                if can_delete { "× delete" } else { "        " },
            ),
            ControlPlaneSection::Activities => {
                format!("{} ↻ refresh", if can_stop { "■ stop" } else { "      " },)
            }
        };
        format!(
            "{actions}  ↵ {} · ? actions · esc close",
            match selected.as_ref().map(|row| row.kind) {
                Some(ControlPlaneRowKind::Directory) => match state.scope {
                    crate::app::control_plane::ControlPlaneScope::Finder => "create workspace",
                    crate::app::control_plane::ControlPlaneScope::Sessions => "create session",
                },
                Some(ControlPlaneRowKind::Connection | ControlPlaneRowKind::Session) => {
                    "attach/switch"
                }
                _ => "focus",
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

fn row_icon(kind: ControlPlaneRowKind) -> &'static str {
    match kind {
        ControlPlaneRowKind::Connection => "󰖟",
        ControlPlaneRowKind::Session => "",
        ControlPlaneRowKind::Workspace => "󰙅",
        ControlPlaneRowKind::Directory => "",
        ControlPlaneRowKind::Activity => "󰐊",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control_plane_read::{Actions, ConnectionView, Freshness};
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn entity_kinds_have_distinct_nerd_font_icons() {
        let icons = [
            row_icon(ControlPlaneRowKind::Connection),
            row_icon(ControlPlaneRowKind::Session),
            row_icon(ControlPlaneRowKind::Workspace),
            row_icon(ControlPlaneRowKind::Directory),
            row_icon(ControlPlaneRowKind::Activity),
        ];
        assert!(icons.iter().all(|icon| !icon.is_empty()));
        assert_eq!(
            icons.iter().collect::<std::collections::HashSet<_>>().len(),
            icons.len()
        );
    }

    #[test]
    fn reset_confirmation_explains_scope_and_preservation() {
        let mut app = AppState::test_new();
        app.control_plane.scope = crate::app::control_plane::ControlPlaneScope::Sessions;
        app.control_plane.pending_confirmation = Some(
            crate::app::control_plane::ControlPlaneRequest::ResetSession(
                crate::control_plane::SessionRef {
                    connection: "local".into(),
                    session: "default".into(),
                },
            ),
        );
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 100, 30));
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).expect("backend");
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

        assert!(snapshot.contains("Reset local/default?"));
        assert!(snapshot.contains("Project files, worktrees, configuration"));
        assert!(snapshot.contains("cannot be undone"));
    }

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
        assert!(snapshot.contains("All"));
        assert!(snapshot.contains("Sessions"));
        assert!(snapshot.contains("Connections"));
        assert!(!snapshot.contains("Workspaces"));
        assert!(snapshot.contains(row_icon(ControlPlaneRowKind::Connection)));
        assert!(snapshot.contains("local"));
        assert!(snapshot.contains("online"));
        assert!(snapshot.contains("●"));
    }
}
