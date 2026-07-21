//! Opt-in desktop Explorer sidebar.

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

use super::super::{
    sidebar::agent_panel_entries,
    status::{agent_icon, state_dot},
    text::{display_width, truncate_end},
};
use crate::{
    app::{AppState, Mode},
    attention::AttentionSeverity,
    config::UiComponentId,
    layout::PaneId,
    pane::ScrollMetrics,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExplorerRowTarget {
    Workspace { ws_idx: usize },
    Detail { ws_idx: usize },
    Pane { ws_idx: usize, pane_id: PaneId },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ExplorerRowArea {
    pub target: ExplorerRowTarget,
    pub rect: Rect,
}

fn header_height(collapsed: bool) -> u16 {
    if collapsed {
        1
    } else {
        2
    }
}

fn footer_height(collapsed: bool) -> u16 {
    u16::from(!collapsed)
}

fn content_rows(app: &AppState, collapsed: bool) -> usize {
    app.workspaces
        .iter()
        .enumerate()
        .map(|(idx, _)| {
            usize::from(collapsed || Some(idx) != app.active)
                + if !collapsed && Some(idx) == app.active {
                    3
                } else {
                    0
                }
        })
        .sum()
}

pub(crate) fn scroll_metrics(app: &AppState, area: Rect, collapsed: bool) -> ScrollMetrics {
    let viewport_rows = usize::from(
        area.height
            .saturating_sub(header_height(collapsed) + footer_height(collapsed)),
    );
    let max = content_rows(app, collapsed).saturating_sub(viewport_rows);
    ScrollMetrics {
        offset_from_bottom: max.saturating_sub(app.explorer_scroll.min(max)),
        max_offset_from_bottom: max,
        viewport_rows,
    }
}

pub(crate) fn scrollbar_rect(app: &AppState, area: Rect, collapsed: bool) -> Option<Rect> {
    let metrics = scroll_metrics(app, area, collapsed);
    crate::ui::should_show_scrollbar(metrics).then_some(Rect::new(
        area.x + area.width.saturating_sub(1),
        area.y + header_height(collapsed),
        1,
        area.height
            .saturating_sub(header_height(collapsed) + footer_height(collapsed)),
    ))
}

pub(crate) fn enabled(app: &AppState) -> bool {
    app.left_sidebar.enabled
        && app
            .left_sidebar
            .components
            .contains(&UiComponentId::Explorer)
}

pub(crate) fn workspace_areas(app: &AppState, area: Rect, collapsed: bool) -> Vec<ExplorerRowArea> {
    if area.width == 0 || area.height <= header_height(collapsed) {
        return Vec::new();
    }
    let metrics = scroll_metrics(app, area, collapsed);
    let width = area
        .width
        .saturating_sub(u16::from(crate::ui::should_show_scrollbar(metrics)));
    let mut logical_row = 0usize;
    let mut rows = Vec::new();
    for (ws_idx, workspace) in app.workspaces.iter().enumerate() {
        let targets = if !collapsed && Some(ws_idx) == app.active {
            vec![
                ExplorerRowTarget::Workspace { ws_idx },
                ExplorerRowTarget::Detail { ws_idx },
                workspace
                    .focused_pane_id()
                    .map_or(ExplorerRowTarget::Detail { ws_idx }, |pane_id| {
                        ExplorerRowTarget::Pane { ws_idx, pane_id }
                    }),
            ]
        } else {
            vec![ExplorerRowTarget::Workspace { ws_idx }]
        };
        for target in targets {
            if logical_row >= app.explorer_scroll
                && logical_row - app.explorer_scroll < metrics.viewport_rows
            {
                rows.push(ExplorerRowArea {
                    target,
                    rect: Rect::new(
                        area.x,
                        area.y
                            + header_height(collapsed)
                            + (logical_row - app.explorer_scroll) as u16,
                        width,
                        1,
                    ),
                });
            }
            logical_row += 1;
        }
    }
    rows
}

type AttentionSummary = (usize, Option<AttentionSeverity>);

fn attention_counts(app: &AppState) -> (Vec<AttentionSummary>, AttentionSummary) {
    let mut workspaces = vec![(0, None); app.workspaces.len()];
    let mut session = (0, None);
    for item in app.attention.list() {
        let summary = match item.workspace_id.as_deref().and_then(|id| {
            app.workspaces
                .iter()
                .position(|workspace| workspace.id == id)
        }) {
            Some(index) => &mut workspaces[index],
            None => &mut session,
        };
        summary.0 += 1;
        if severity_rank(item.severity) > summary.1.map_or(0, severity_rank) {
            summary.1 = Some(item.severity);
        }
    }
    (workspaces, session)
}

fn severity_rank(severity: AttentionSeverity) -> u8 {
    match severity {
        AttentionSeverity::Info => 1,
        AttentionSeverity::Warning => 2,
        AttentionSeverity::Critical => 3,
    }
}

fn badge(summary: AttentionSummary) -> String {
    if summary.0 > 0 {
        format!("●{}", summary.0)
    } else {
        String::new()
    }
}

fn badge_style(summary: AttentionSummary, app: &AppState) -> Style {
    Style::default().fg(match summary.1 {
        Some(AttentionSeverity::Info) => app.palette.blue,
        Some(AttentionSeverity::Warning) => app.palette.yellow,
        Some(AttentionSeverity::Critical) => app.palette.red,
        None => app.palette.overlay0,
    })
}

fn labelled_line<'a>(
    prefix: Vec<Span<'a>>,
    label: &str,
    label_style: Style,
    attention: AttentionSummary,
    width: usize,
    app: &AppState,
) -> Line<'a> {
    let prefix_width = prefix
        .iter()
        .map(|span| display_width(span.content.as_ref()))
        .sum::<usize>();
    let badge = badge(attention);
    let badge_width = display_width(&badge);
    let mut spans = prefix;
    spans.push(Span::styled(
        truncate_end(
            label,
            width.saturating_sub(prefix_width + badge_width + usize::from(badge_width > 0)),
        ),
        label_style,
    ));
    if badge_width > 0 {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(badge, badge_style(attention, app)));
    }
    Line::from(spans)
}

pub(in crate::ui) fn render(app: &AppState, frame: &mut Frame, area: Rect, collapsed: bool) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let palette = &app.palette;
    let (attention, session_attention) = attention_counts(app);
    let root = app.session_root.display().to_string();
    let header = if collapsed {
        labelled_line(
            vec![Span::styled("◆", Style::default().fg(palette.accent))],
            "",
            Style::default(),
            session_attention,
            usize::from(area.width),
            app,
        )
    } else {
        Line::from(Span::styled(
            truncate_end(&app.explorer_component.title, usize::from(area.width)),
            Style::default()
                .fg(palette.accent)
                .add_modifier(Modifier::BOLD),
        ))
    };
    frame.render_widget(
        Paragraph::new(header),
        Rect::new(area.x, area.y, area.width, 1),
    );
    if !collapsed && area.height > 1 {
        frame.render_widget(
            Paragraph::new(labelled_line(
                vec![Span::styled(" ", Style::default().fg(palette.accent))],
                &root,
                Style::default().fg(palette.overlay0),
                session_attention,
                usize::from(area.width),
                app,
            )),
            Rect::new(area.x, area.y + 1, area.width, 1),
        );
    }

    let agents = agent_panel_entries(app);
    for card in &app.view.explorer_workspace_areas {
        let ws_idx = match card.target {
            ExplorerRowTarget::Workspace { ws_idx }
            | ExplorerRowTarget::Detail { ws_idx }
            | ExplorerRowTarget::Pane { ws_idx, .. } => ws_idx,
        };
        let Some(workspace) = app.workspaces.get(ws_idx) else {
            continue;
        };
        let active = Some(ws_idx) == app.active;
        let selected = app.mode == Mode::Navigate && ws_idx == app.selected;
        let background = if selected && matches!(card.target, ExplorerRowTarget::Workspace { .. }) {
            palette.surface0
        } else if active {
            palette.surface_dim
        } else {
            palette.panel_bg
        };
        let row_style = Style::default().bg(background);
        let (state, seen) = workspace.aggregate_state(&app.terminals);
        let (dot, dot_style) = state_dot(state, seen, palette);

        if matches!(card.target, ExplorerRowTarget::Workspace { .. }) {
            let tree = if ws_idx + 1 == app.workspaces.len() {
                "└─"
            } else {
                "├─"
            };
            let disclosure = if active { "▾" } else { "▸" };
            let name_style = Style::default()
                .fg(if active || selected {
                    palette.text
                } else {
                    palette.subtext0
                })
                .add_modifier(if active || selected {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                });
            let line = labelled_line(
                vec![
                    Span::styled(format!("{tree} "), Style::default().fg(palette.overlay0)),
                    Span::styled(disclosure, Style::default().fg(palette.accent)),
                    Span::raw(" "),
                    Span::styled(dot, dot_style),
                    Span::styled(" 󰙅 ", Style::default().fg(palette.overlay1)),
                ],
                &workspace.display_name(),
                name_style,
                attention[ws_idx],
                usize::from(card.rect.width),
                app,
            );
            frame.render_widget(Paragraph::new(line).style(row_style), card.rect);
            continue;
        }

        if matches!(card.target, ExplorerRowTarget::Detail { .. }) {
            let mut spans = vec![Span::styled(
                "│  ├─ ",
                Style::default().fg(palette.overlay0),
            )];
            if let Some(branch) = workspace.branch() {
                let sync = workspace.git_ahead_behind().unwrap_or_default();
                let sync_width = [
                    (sync.0 > 0).then(|| format!("↑{}", sync.0)),
                    (sync.1 > 0).then(|| format!("↓{}", sync.1)),
                ]
                .into_iter()
                .flatten()
                .map(|label| display_width(&label) + 1)
                .sum::<usize>();
                spans.push(Span::styled(
                    truncate_end(
                        &branch,
                        usize::from(card.rect.width).saturating_sub(6 + sync_width),
                    ),
                    Style::default().fg(palette.mauve),
                ));
                if sync.0 > 0 {
                    spans.push(Span::styled(
                        format!(" ↑{}", sync.0),
                        Style::default().fg(palette.green),
                    ));
                }
                if sync.1 > 0 {
                    spans.push(Span::styled(
                        format!(" ↓{}", sync.1),
                        Style::default().fg(palette.red),
                    ));
                }
            }
            frame.render_widget(
                Paragraph::new(Line::from(spans)).style(row_style),
                card.rect,
            );
            continue;
        }

        let tab_idx = workspace.active_tab_index();
        if let Some(pane_id) = workspace.focused_pane_id() {
            let agent = agents.iter().find(|entry| {
                entry.ws_idx == ws_idx && entry.tab_idx == tab_idx && entry.pane_id == pane_id
            });
            let identity = workspace.public_pane_number(pane_id).map(|number| {
                format!(
                    "{}/p{number}",
                    workspace
                        .tab_display_name(tab_idx)
                        .unwrap_or_else(|| (tab_idx + 1).to_string())
                )
            });
            let (icon, icon_style) = agent.map_or_else(
                || (dot, dot_style),
                |entry| agent_icon(entry.state, entry.seen, app.spinner_tick, palette),
            );
            let mut metadata = vec![
                identity.map(|value| (value, Style::default().fg(palette.text))),
                agent
                    .and_then(|entry| entry.agent_label.clone())
                    .map(|value| (value, Style::default().fg(palette.blue))),
                agent
                    .and_then(|entry| entry.custom_status.clone())
                    .map(|value| (value, Style::default().fg(palette.yellow))),
                agent
                    .and_then(|entry| entry.processes.first())
                    .map(|process| {
                        (
                            process.executable.clone(),
                            Style::default().fg(palette.overlay1),
                        )
                    }),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
            let available = usize::from(card.rect.width).saturating_sub(8);
            while metadata.len() > 1
                && metadata
                    .iter()
                    .map(|(value, _)| display_width(value))
                    .sum::<usize>()
                    + (metadata.len() - 1) * 3
                    > available
            {
                metadata.pop();
            }
            let mut spans = vec![
                Span::styled("│  └─ ", Style::default().fg(palette.overlay0)),
                Span::styled(icon, icon_style),
                Span::raw(" "),
            ];
            for (index, (value, style)) in metadata.into_iter().enumerate() {
                if index > 0 {
                    spans.push(Span::styled(" · ", Style::default().fg(palette.overlay0)));
                }
                spans.push(Span::styled(value, style));
            }
            frame.render_widget(
                Paragraph::new(Line::from(spans)).style(row_style),
                card.rect,
            );
        }
    }
    if let Some(track) = scrollbar_rect(app, area, collapsed) {
        super::super::scrollbar::render_scrollbar(
            frame,
            scroll_metrics(app, area, collapsed),
            track,
            palette.surface_dim,
            palette.overlay0,
            "▕",
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{detect::Agent, workspace::Workspace};
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn active_workspace_expands_and_inactive_stays_compact() {
        let mut app = AppState::test_new();
        app.workspaces = vec![Workspace::test_new("one"), Workspace::test_new("two")];
        app.active = Some(1);
        let areas = workspace_areas(&app, Rect::new(0, 0, 20, 10), false);
        assert_eq!(areas.len(), 4);
        assert_eq!(areas[0].target, ExplorerRowTarget::Workspace { ws_idx: 0 });
        assert_eq!(areas[1].target, ExplorerRowTarget::Workspace { ws_idx: 1 });
        assert!(areas.iter().all(|area| area.rect.height == 1));
    }

    #[test]
    fn collapsed_rows_are_all_compact() {
        let mut app = AppState::test_new();
        app.workspaces = vec![Workspace::test_new("一"), Workspace::test_new("two")];
        app.active = Some(0);
        assert!(workspace_areas(&app, Rect::new(0, 0, 2, 3), true)
            .iter()
            .all(|area| area.rect.height == 1));
    }

    #[test]
    fn unicode_narrow_short_and_collapsed_render_safely() {
        for (width, height, collapsed) in [(1, 1, false), (2, 3, true), (6, 4, false)] {
            let mut app = AppState::test_new();
            app.workspaces = vec![Workspace::test_new("项目")];
            app.active = Some(0);
            app.view.explorer_rect = Rect::new(0, 0, width, height);
            app.view.explorer_workspace_areas =
                workspace_areas(&app, app.view.explorer_rect, collapsed);
            let mut terminal = Terminal::new(TestBackend::new(width.max(1), height.max(1)))
                .expect("test terminal");
            terminal
                .draw(|frame| render(&app, frame, app.view.explorer_rect, collapsed))
                .expect("explorer should render safely");
        }
    }

    #[test]
    fn expanded_render_owns_session_attention_and_active_pane_details() {
        let mut app = AppState::test_new();
        app.explorer_component.title = "configured explorer".into();
        app.attention_component.title = "legacy attention".into();
        app.session_root = "/session-root".into();
        app.workspaces = vec![Workspace::test_new("one")];
        app.active = Some(0);
        app.selected = 0;
        app.ensure_test_terminals();
        let pane_id = app.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.workspaces[0].tabs[0].panes[&pane_id]
            .attached_terminal_id
            .clone();
        app.terminals
            .get_mut(&terminal_id)
            .expect("terminal")
            .detected_agent = Some(Agent::Pi);
        app.pane_process_snapshots.insert(
            pane_id,
            crate::platform::PaneProcessSnapshot {
                supported: true,
                complete: true,
                authoritative: true,
                processes: vec![crate::platform::PaneProcess {
                    pid: 2,
                    parent_pid: Some(1),
                    executable: "cargo".into(),
                    depth: Some(1),
                }],
            },
        );
        app.attention
            .raise(
                crate::attention::AttentionInput {
                    source: "test".into(),
                    key: "legacy-list-item".into(),
                    title: "legacy list item".into(),
                    body: None,
                    severity: crate::attention::AttentionSeverity::Warning,
                },
                crate::attention::AttentionTarget::default(),
                1,
            )
            .expect("valid attention");
        let area = Rect::new(0, 0, 40, 6);
        app.view.explorer_rect = area;
        app.view.explorer_workspace_areas = workspace_areas(&app, area, false);

        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|frame| render(&app, frame, area, false))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row = |y| {
            (0..area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_string()
        };

        assert_eq!(row(0), "configured explorer");
        assert_eq!(row(1), " /session-root ●1");
        assert!(row(4).contains("1/p1 · pi · cargo"));
        let rendered = buffer
            .content()
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(!rendered.contains("legacy attention"));
        assert!(!rendered.contains("legacy list item"));
    }

    #[test]
    fn expanded_render_shows_single_tab_shell_pane_identity_without_agent_metadata() {
        let mut app = AppState::test_new();
        app.workspaces = vec![Workspace::test_new("one")];
        app.active = Some(0);
        let area = Rect::new(0, 0, 20, 6);
        app.view.explorer_rect = area;
        app.view.explorer_workspace_areas = workspace_areas(&app, area, false);

        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|frame| render(&app, frame, area, false))
            .unwrap();
        let detail = (0..area.width)
            .map(|x| terminal.backend().buffer()[(x, 4)].symbol())
            .collect::<String>();

        assert!(detail.contains("1/p1"));
    }

    #[test]
    fn polished_hierarchy_preserves_metadata_and_attention_at_25_columns() {
        let mut app = AppState::test_new();
        app.session_root = "/very/long/session/root".into();
        app.workspaces = vec![
            Workspace::test_new("active"),
            Workspace::test_new("inactive-workspace-with-a-long-name"),
        ];
        app.active = Some(0);
        app.selected = 0;
        app.mode = Mode::Navigate;
        app.workspaces[0].cached_git_branch = Some("feature/long-branch-name".into());
        app.workspaces[0].cached_git_ahead_behind = Some((3, 2));
        app.ensure_test_terminals();
        let pane_id = app.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.workspaces[0].tabs[0].panes[&pane_id]
            .attached_terminal_id
            .clone();
        app.terminals.get_mut(&terminal_id).unwrap().detected_agent = Some(Agent::Pi);
        app.pane_process_snapshots.insert(
            pane_id,
            crate::platform::PaneProcessSnapshot {
                supported: true,
                complete: true,
                authoritative: true,
                processes: vec![crate::platform::PaneProcess {
                    pid: 2,
                    parent_pid: Some(1),
                    executable: "long-running-process".into(),
                    depth: Some(1),
                }],
            },
        );
        let workspace_id = app.workspaces[1].id.clone();
        for (key, severity, target) in [
            (
                "session",
                AttentionSeverity::Info,
                crate::attention::AttentionTarget::default(),
            ),
            (
                "workspace",
                AttentionSeverity::Critical,
                crate::attention::AttentionTarget {
                    workspace_id: Some(workspace_id),
                    ..Default::default()
                },
            ),
        ] {
            app.attention
                .raise(
                    crate::attention::AttentionInput {
                        source: "test".into(),
                        key: key.into(),
                        title: key.into(),
                        body: None,
                        severity,
                    },
                    target,
                    1,
                )
                .unwrap();
        }
        let area = Rect::new(0, 0, 25, 7);
        app.view.explorer_rect = area;
        app.view.explorer_workspace_areas = workspace_areas(&app, area, false);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|frame| render(&app, frame, area, false))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row = |y| {
            (0..area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_string()
        };

        assert_eq!(row(0), "EXPLORER");
        assert!(row(1).starts_with(" "));
        assert!(row(1).ends_with("●1"));
        assert!(row(2).contains("├─ ▾"));
        assert!(row(2).contains("󰙅"));
        assert!(row(3).starts_with("│  ├─ "));
        assert!(row(3).contains("↑3"));
        assert!(row(3).contains("↓2"));
        assert!(row(4).starts_with("│  └─ "));
        assert!(row(4).contains("1/p1"));
        assert!(row(5).starts_with("└─ ▸"));
        assert!(row(5).ends_with("●1"));
        let session_badge = (0..area.width)
            .find(|&x| buffer[(x, 1)].symbol() == "●")
            .expect("session badge");
        let workspace_badge = (0..area.width)
            .find(|&x| buffer[(x, 5)].symbol() == "●")
            .expect("workspace badge");
        assert_eq!(buffer[(session_badge, 1)].fg, app.palette.blue);
        assert_eq!(buffer[(workspace_badge, 5)].fg, app.palette.red);
        assert!((0..area.width).all(|x| buffer[(x, 2)].bg == app.palette.surface0));
        assert!((0..area.width).all(|x| buffer[(x, 3)].bg == app.palette.surface_dim));
        assert!((0..area.width).all(|x| buffer[(x, 4)].bg == app.palette.surface_dim));
        assert!((0..area.width).all(|x| buffer[(x, 5)].bg == app.palette.panel_bg));
        let active_name = (0..area.width)
            .find(|&x| buffer[(x, 2)].symbol() == "a")
            .expect("active name");
        assert!(buffer[(active_name, 2)].modifier.contains(Modifier::BOLD));
    }

    #[test]
    fn narrow_14_column_render_keeps_badges_safe_beside_scrollbar() {
        let mut app = AppState::test_new();
        app.session_root = "/long/session".into();
        app.workspaces = vec![
            Workspace::test_new("very-long-active"),
            Workspace::test_new("two"),
        ];
        app.active = Some(0);
        let workspace_id = app.workspaces[0].id.clone();
        for (key, target) in [
            ("session", crate::attention::AttentionTarget::default()),
            (
                "workspace",
                crate::attention::AttentionTarget {
                    workspace_id: Some(workspace_id),
                    ..Default::default()
                },
            ),
        ] {
            app.attention
                .raise(
                    crate::attention::AttentionInput {
                        source: "test".into(),
                        key: key.into(),
                        title: key.into(),
                        body: None,
                        severity: AttentionSeverity::Warning,
                    },
                    target,
                    1,
                )
                .unwrap();
        }
        let area = Rect::new(0, 0, 14, 5);
        app.view.explorer_rect = area;
        app.view.explorer_workspace_areas = workspace_areas(&app, area, false);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        terminal
            .draw(|frame| render(&app, frame, area, false))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row = |y| {
            (0..area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        };

        assert!(row(1).contains("●1"));
        assert!(row(2).contains("●1"));
        assert!(row(2).ends_with("●1▕"));
        assert_eq!(buffer[(area.width - 1, 2)].symbol(), "▕");
    }

    #[test]
    fn attention_is_owned_by_resolvable_workspace_or_session_root() {
        let mut app = AppState::test_new();
        app.workspaces = vec![Workspace::test_new("one"), Workspace::test_new("two")];
        let first_id = app.workspaces[0].id.clone();
        for (key, workspace_id) in [
            ("owned", Some(first_id)),
            ("session", None),
            ("missing", Some("missing".into())),
        ] {
            app.attention
                .raise(
                    crate::attention::AttentionInput {
                        source: "test".into(),
                        key: key.into(),
                        title: key.into(),
                        body: None,
                        severity: crate::attention::AttentionSeverity::Warning,
                    },
                    crate::attention::AttentionTarget {
                        workspace_id,
                        ..Default::default()
                    },
                    1,
                )
                .expect("valid attention");
        }
        assert_eq!(
            attention_counts(&app),
            (
                vec![(1, Some(AttentionSeverity::Warning)), (0, None)],
                (2, Some(AttentionSeverity::Warning))
            )
        );
    }
}
