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
            if state.create_workspace {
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
                crate::app::control_plane::ControlPlaneScope::Palette => {
                    "↵  run / focus\n/  fuzzy search everything\nTab filter results\n^R refresh\nEsc close actions"
                }
                crate::app::control_plane::ControlPlaneScope::Sessions => {
                    "↵  attach / switch\n/  fuzzy search everything\nTab filter results\n^R refresh\nEsc close actions"
                }
            },
            ControlPlaneSection::Commands => {
                "↵  run command\n/  fuzzy search commands\nEsc close actions"
            }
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
                crate::app::control_plane::ControlPlaneScope::Palette => "Loading catalog…",
                crate::app::control_plane::ControlPlaneScope::Sessions => {
                    "Loading connections and sessions…"
                }
            }
        } else if state.query.is_empty() {
            match state.section {
                ControlPlaneSection::All => "No results available",
                ControlPlaneSection::Commands => "No commands available",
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
    if !state.show_help && state.connection_input.is_none() && state.pending_confirmation.is_none()
    {
        let groups = state.groups();
        let mut row_index = 0;
        let mut display = Vec::new();
        for group in &groups {
            if state.grouped() {
                display.push((None, Some((group.label(), group.rows.len()))));
            }
            for row in &group.rows {
                display.push((Some((row_index, row)), None));
                row_index += 1;
            }
        }
        for (line, (row, header)) in display
            .into_iter()
            .skip(state.scroll)
            .take(state.body.height as usize)
            .enumerate()
        {
            let area = ratatui::layout::Rect::new(
                state.body.x,
                state.body.y + line as u16,
                state.body.width,
                1,
            );
            if let Some((label, count)) = header.filter(|_| state.grouped()) {
                frame.render_widget(
                    Paragraph::new(format!("{label} {count}"))
                        .style(Style::default().fg(p.subtext0)),
                    area,
                );
                continue;
            }
            let Some((idx, row)) = row else {
                continue;
            };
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
                area,
            );
        }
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
        state
            .selected_actions()
            .into_iter()
            .map(|action| format!("{} {}", action.key(), state.action_label(action)))
            .chain(["a panel".into(), "? help".into(), "esc close".into()])
            .collect::<Vec<_>>()
            .join(" · ")
    };
    frame.render_widget(
        Paragraph::new(footer).style(Style::default().fg(if state.error.is_some() {
            p.red
        } else {
            p.subtext0
        })),
        state.footer,
    );
    if state.action_panel_open && state.action_panel.width >= 2 && state.action_panel.height >= 2 {
        frame.render_widget(Clear, state.action_panel);
        let title = format!(
            " actions · {} ",
            state
                .selected_row()
                .map_or_else(String::new, |row| row.label)
        );
        frame.render_widget(
            Block::default()
                .title(title)
                .borders(Borders::ALL)
                .border_style(Style::default().fg(p.accent)),
            state.action_panel,
        );
        let inner = ratatui::layout::Rect::new(
            state.action_panel.x + 1,
            state.action_panel.y + 1,
            state.action_panel.width.saturating_sub(2),
            state.action_panel.height.saturating_sub(2),
        );
        for (index, action) in state
            .selected_actions()
            .into_iter()
            .take(inner.height as usize)
            .enumerate()
        {
            let selected = index == state.action_panel_selected;
            frame.render_widget(
                Paragraph::new(format!(
                    "{} {}  {}",
                    if selected { "›" } else { " " },
                    state.action_label(action),
                    action.key()
                ))
                .style(if selected {
                    Style::default().fg(p.accent).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(p.text)
                }),
                ratatui::layout::Rect::new(inner.x, inner.y + index as u16, inner.width, 1),
            );
        }
    }
}

fn row_icon(kind: ControlPlaneRowKind) -> &'static str {
    match kind {
        ControlPlaneRowKind::Command => "󰘳",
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
    use crate::{
        api::schema::AgentStatus,
        control_plane::{AgentRef, SessionRef, WorkspaceRef},
        control_plane_read::{
            Actions, AgentView, ConnectionView, Freshness, SessionView, WorkspaceView,
        },
    };
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn entity_kinds_have_distinct_nerd_font_icons() {
        let icons = [
            row_icon(ControlPlaneRowKind::Command),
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
    fn grouped_all_renders_headers_counts_and_global_selection_without_mutation() {
        let mut app = AppState::test_new();
        app.control_plane.scope = crate::app::control_plane::ControlPlaneScope::Palette;
        app.control_plane.catalog.connections.push(ConnectionView {
            id: "local".into(),
            health: Freshness::Fresh,
            actions: Actions {
                inspect: false,
                focus: false,
                stop: false,
            },
        });
        app.control_plane.catalog.sessions.push(SessionView {
            id: SessionRef {
                connection: "local".into(),
                session: "main".into(),
            },
            running: true,
            configured: true,
            root: None,
            root_conflict: false,
            freshness: Freshness::Fresh,
            actions: Actions {
                inspect: false,
                focus: false,
                stop: false,
            },
        });
        app.control_plane.catalog.workspaces.push(WorkspaceView {
            id: WorkspaceRef {
                connection: "local".into(),
                session: "main".into(),
                workspace_id: "axis".into(),
            },
            label: "axis".into(),
            agent_status: AgentStatus::Idle,
            freshness: Freshness::Fresh,
            actions: Actions {
                inspect: false,
                focus: false,
                stop: false,
            },
        });
        app.control_plane.catalog.agents.push(AgentView {
            id: AgentRef {
                connection: "local".into(),
                session: "main".into(),
                workspace_id: "axis".into(),
                tab_id: "tab".into(),
                pane_id: "pane".into(),
                agent_id: "agent".into(),
            },
            label: "pi".into(),
            context: String::new(),
            state: AgentStatus::Working,
            freshness: Freshness::Fresh,
            actions: Actions {
                inspect: false,
                focus: false,
                stop: false,
            },
        });
        app.control_plane.selected = 6;
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 72, 30));
        let selected = app.control_plane.selected;
        let scroll = app.control_plane.scroll;
        let rows = app.control_plane.rows();
        let mut terminal = Terminal::new(TestBackend::new(72, 30)).expect("backend");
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

        for header in [
            "COMMANDS 6",
            "CONNECTIONS 1",
            "SESSIONS 1",
            "WORKSPACES 1",
            "ACTIVITIES 1",
        ] {
            assert!(snapshot.contains(header), "missing {header:?}");
        }
        assert!(snapshot.contains("›   󰖟 local"));
        assert_eq!(app.control_plane.selected, selected);
        assert_eq!(app.control_plane.scroll, scroll);
        assert_eq!(app.control_plane.rows(), rows);
    }

    #[test]
    fn commands_are_grouped_but_entity_sections_are_flat() {
        let mut app = AppState::test_new();
        app.control_plane.scope = crate::app::control_plane::ControlPlaneScope::Palette;
        app.control_plane.section = ControlPlaneSection::Commands;
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 72, 16));
        let mut terminal = Terminal::new(TestBackend::new(72, 16)).expect("backend");
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw");
        let commands = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(commands.contains("COMMANDS 6"));

        app.control_plane.section = ControlPlaneSection::Connections;
        app.control_plane.catalog.connections.push(ConnectionView {
            id: "local".into(),
            health: Freshness::Fresh,
            actions: Actions {
                inspect: false,
                focus: false,
                stop: false,
            },
        });
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw");
        let connections = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(connections.contains("local"));
        assert!(!connections.contains("CONNECTIONS 1"));
    }

    #[test]
    fn action_panel_renders_selected_actions_without_mutation() {
        let mut app = AppState::test_new();
        app.control_plane.scope = crate::app::control_plane::ControlPlaneScope::Palette;
        app.control_plane.action_panel_open = true;
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 72, 16));
        let selected = app.control_plane.action_panel_selected;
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

        assert!(snapshot.contains("actions · Create workspace"));
        assert!(snapshot.contains("› run"));
        assert!(snapshot.contains("ent"));
        assert_eq!(app.control_plane.action_panel_selected, selected);
        assert!(app.control_plane.action_panel_open);
    }

    #[test]
    fn footer_lists_every_valid_selected_row_action_and_key() {
        let mut app = AppState::test_new();
        app.control_plane.scope = crate::app::control_plane::ControlPlaneScope::Palette;
        app.control_plane.section = ControlPlaneSection::Workspaces;
        app.control_plane.catalog.workspaces.push(WorkspaceView {
            id: WorkspaceRef {
                connection: "local".into(),
                session: "main".into(),
                workspace_id: "axis".into(),
            },
            label: "axis".into(),
            agent_status: AgentStatus::Idle,
            freshness: Freshness::Fresh,
            actions: Actions {
                inspect: true,
                focus: true,
                stop: false,
            },
        });
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 100, 16));
        let mut terminal = Terminal::new(TestBackend::new(100, 16)).expect("backend");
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

        for action in [
            "ent focus",
            "n create",
            "d delete",
            "p pin",
            "e extend",
            "g collect",
            "r refresh",
        ] {
            assert!(
                snapshot.contains(action),
                "missing footer action {action:?}"
            );
        }
        assert!(!snapshot.contains("s stop"));
        assert!(!snapshot.contains("u unpin"));
        assert!(snapshot.contains("a panel"));
        assert!(snapshot.contains("? help"));
        assert!(!snapshot.contains("? actions"));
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
        app.control_plane.section = ControlPlaneSection::Connections;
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
