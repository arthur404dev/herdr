use ratatui::{
    layout::{Alignment, Rect},
    style::{Modifier, Style},
    text::{Line, Span, Text},
    widgets::{Paragraph, Wrap},
    Frame,
};

use super::components::{attention, explorer, workspaces};
use super::scrollbar::{render_scrollbar, should_show_scrollbar};
use super::status::{agent_icon, state_dot, state_label, state_label_color};
use super::text::{display_width, display_width_u16, truncate_end};
use crate::app::state::{AgentPanelSort, Palette};
use crate::app::{AppState, Mode};
use crate::attention::{AttentionItem, AttentionSeverity};
use crate::config::{UiComponentDensity, UiComponentId};
use crate::detect::AgentState;
use crate::terminal::TerminalRuntimeRegistry;

const WORKSPACE_SECTION_HEADER_ROWS: u16 = 2;
const AGENT_PANEL_HEADER_ROWS: u16 = 3;

#[derive(Clone)]
pub(crate) struct AgentPanelEntry {
    pub ws_idx: usize,
    pub tab_idx: usize,
    pub pane_id: crate::layout::PaneId,
    pub primary_label: String,
    pub primary_tab_label: Option<String>,
    pub agent_label: Option<String>,
    pub state: AgentState,
    pub seen: bool,
    pub last_agent_state_change_seq: Option<u64>,
    pub custom_status: Option<String>,
    pub state_labels: std::collections::HashMap<String, String>,
    pub processes: Vec<crate::platform::PaneProcess>,
    pub process_snapshot_complete: bool,
    pub process_snapshot_authoritative: bool,
}

#[derive(Clone)]
pub(crate) enum AttentionPanelEntry {
    Agent(AgentPanelEntry),
    Explicit {
        item: AttentionItem,
        primary_label: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AttentionPanelTarget {
    Agent {
        ws_idx: usize,
        tab_idx: usize,
        pane_id: crate::layout::PaneId,
    },
    Explicit {
        workspace_id: Option<String>,
        tab_id: Option<String>,
        pane_id: Option<String>,
    },
}

fn sidebar_section_heights(total_h: u16, split_ratio: f32) -> (u16, u16) {
    if total_h == 0 {
        return (0, 0);
    }

    if total_h < 6 {
        let ws_h = total_h.div_ceil(2);
        return (ws_h, total_h.saturating_sub(ws_h));
    }

    let ratio = split_ratio.clamp(0.1, 0.9);
    let ws_h = ((total_h as f32) * ratio).round() as u16;
    let ws_h = ws_h.clamp(3, total_h.saturating_sub(3));
    let detail_h = total_h.saturating_sub(ws_h);
    (ws_h, detail_h)
}

#[cfg(test)]
fn expanded_sidebar_sections(area: Rect, split_ratio: f32) -> (Rect, Rect) {
    let content = Rect::new(area.x, area.y, area.width.saturating_sub(1), area.height);
    if content.width == 0 || content.height == 0 {
        return (Rect::default(), Rect::default());
    }

    let (ws_h, detail_h) = sidebar_section_heights(content.height, split_ratio);
    let ws_area = Rect::new(content.x, content.y, content.width, ws_h);
    let detail_area = Rect::new(content.x, content.y + ws_h, content.width, detail_h);
    (ws_area, detail_area)
}

#[cfg(test)]
fn sidebar_section_divider_rect(area: Rect, split_ratio: f32) -> Rect {
    let content = Rect::new(area.x, area.y, area.width.saturating_sub(1), area.height);
    if content.width == 0 || content.height < 6 {
        return Rect::default();
    }

    let (ws_h, _) = sidebar_section_heights(content.height, split_ratio);
    Rect::new(content.x, content.y + ws_h, content.width, 1)
}

fn workspace_list_requested_height(app: &AppState) -> u16 {
    let entries = workspace_list_entries(app);
    let entry_rows = entries
        .iter()
        .enumerate()
        .map(|(entry_idx, entry)| match entry {
            WorkspaceListEntry::Workspace { ws_idx, indented } => {
                let row_height = app
                    .workspaces
                    .get(*ws_idx)
                    .map(|workspace| {
                        if *indented {
                            1
                        } else {
                            workspace_row_height(app, workspace)
                        }
                    })
                    .unwrap_or(0);
                let gap = u16::from(
                    !(*indented && next_entry_is_indented_workspace(&entries, entry_idx)),
                );
                row_height.saturating_add(gap)
            }
        })
        .fold(0u16, u16::saturating_add);

    WORKSPACE_SECTION_HEADER_ROWS
        .saturating_add(entry_rows)
        .saturating_add(1)
}

pub(crate) fn computed_expanded_sidebar_sections(app: &AppState, area: Rect) -> (Rect, Rect, Rect) {
    let content = Rect::new(area.x, area.y, area.width.saturating_sub(1), area.height);
    if content.width == 0 || content.height == 0 {
        return (Rect::default(), Rect::default(), Rect::default());
    }

    let has_workspaces = sidebar_component_enabled(app, UiComponentId::Workspaces);
    let has_attention = sidebar_component_enabled(app, UiComponentId::Attention);
    match (has_workspaces, has_attention) {
        (true, false) => return (content, Rect::default(), Rect::default()),
        (false, true) => {
            let attention = Rect::new(
                content.x,
                content.y,
                content.width,
                content.height.saturating_sub(1),
            );
            return (Rect::default(), attention, Rect::default());
        }
        (false, false) => return (Rect::default(), Rect::default(), Rect::default()),
        (true, true) => {}
    }

    let (workspace_height, attention_height) = match app.sidebar_section_split {
        Some(split_ratio) => sidebar_section_heights(content.height, split_ratio),
        None if app.left_sidebar.sizing == crate::config::UiSectionSizing::Adaptive => {
            let configured_max = ((u32::from(content.height)
                * u32::from(app.left_sidebar.primary_max_percent.min(100)))
                / 100) as u16;
            let max_height = if content.height >= 6 {
                let minimum = if content.height >= 8 { 4 } else { 3 };
                configured_max.clamp(minimum, content.height - minimum)
            } else {
                configured_max
            };
            let workspace_height = workspace_list_requested_height(app).min(max_height);
            (
                workspace_height,
                content.height.saturating_sub(workspace_height),
            )
        }
        None => sidebar_section_heights(
            content.height,
            f32::from(app.left_sidebar.primary_max_percent.min(100)) / 100.0,
        ),
    };

    let workspace_area = Rect::new(content.x, content.y, content.width, workspace_height);
    let attention_area = Rect::new(
        content.x,
        content.y.saturating_add(workspace_height),
        content.width,
        attention_height,
    );
    let divider = if content.height >= 6 {
        Rect::new(
            content.x,
            content.y.saturating_add(workspace_height),
            content.width,
            1,
        )
    } else {
        Rect::default()
    };

    (workspace_area, attention_area, divider)
}

fn agent_panel_sort_label(sort: AgentPanelSort) -> &'static str {
    match sort {
        AgentPanelSort::Spaces => "grouped",
        AgentPanelSort::Priority => "priority",
    }
}

pub(crate) fn agent_panel_toggle_rect(area: Rect, sort: AgentPanelSort) -> Rect {
    if area.width == 0 || area.height < 2 {
        return Rect::default();
    }

    let label = agent_panel_sort_label(sort);
    let width = display_width_u16(label);
    Rect::new(
        area.x + area.width.saturating_sub(width),
        area.y + 1,
        width,
        1,
    )
}

pub(crate) fn agent_panel_entries(app: &AppState) -> Vec<AgentPanelEntry> {
    agent_panel_entries_with_runtimes(app, None)
}

pub(crate) fn agent_panel_entries_from(
    app: &AppState,
    terminal_runtimes: &TerminalRuntimeRegistry,
) -> Vec<AgentPanelEntry> {
    agent_panel_entries_with_runtimes(app, Some(terminal_runtimes))
}

fn active_pane_processes(
    app: &AppState,
    pane_id: crate::layout::PaneId,
) -> (Vec<crate::platform::PaneProcess>, bool, bool) {
    let Some(snapshot) = app.pane_process_snapshots.get(&pane_id) else {
        return (Vec::new(), true, false);
    };
    (
        snapshot
            .processes
            .iter()
            .filter(|process| process.depth != Some(0))
            .cloned()
            .collect(),
        snapshot.complete,
        snapshot.authoritative,
    )
}

fn agent_panel_entries_with_runtimes(
    app: &AppState,
    terminal_runtimes: Option<&TerminalRuntimeRegistry>,
) -> Vec<AgentPanelEntry> {
    let empty_runtimes;
    let terminal_runtimes = match terminal_runtimes {
        Some(terminal_runtimes) => terminal_runtimes,
        None => {
            empty_runtimes = TerminalRuntimeRegistry::new();
            &empty_runtimes
        }
    };

    let mut entries = Vec::new();
    let mut agent_panes = std::collections::HashSet::new();
    for (ws_idx, ws) in app.workspaces.iter().enumerate() {
        let multi_tab = ws.tabs.len() > 1;
        let workspace_label = ws.display_name_from(&app.terminals, terminal_runtimes);
        for detail in ws.pane_details(&app.terminals) {
            agent_panes.insert((ws_idx, detail.pane_id));
            let (processes, process_snapshot_complete, process_snapshot_authoritative) =
                active_pane_processes(app, detail.pane_id);
            entries.push(AgentPanelEntry {
                ws_idx,
                tab_idx: detail.tab_idx,
                pane_id: detail.pane_id,
                primary_label: workspace_label.clone(),
                primary_tab_label: multi_tab.then_some(detail.tab_label),
                agent_label: Some(detail.agent_label),
                state: detail.state,
                seen: detail.seen,
                last_agent_state_change_seq: detail.last_agent_state_change_seq,
                custom_status: detail.custom_status,
                state_labels: detail.state_labels,
                processes,
                process_snapshot_complete,
                process_snapshot_authoritative,
            });
        }

        for (tab_idx, tab) in ws.tabs.iter().enumerate() {
            for pane_id in tab.layout.pane_ids() {
                if agent_panes.contains(&(ws_idx, pane_id)) {
                    continue;
                }
                let (processes, process_snapshot_complete, process_snapshot_authoritative) =
                    active_pane_processes(app, pane_id);
                if processes.is_empty() {
                    continue;
                }
                entries.push(AgentPanelEntry {
                    ws_idx,
                    tab_idx,
                    pane_id,
                    primary_label: workspace_label.clone(),
                    primary_tab_label: multi_tab.then(|| {
                        ws.tab_display_name(tab_idx)
                            .unwrap_or_else(|| (tab_idx + 1).to_string())
                    }),
                    agent_label: None,
                    state: AgentState::Unknown,
                    seen: true,
                    last_agent_state_change_seq: None,
                    custom_status: None,
                    state_labels: std::collections::HashMap::new(),
                    processes,
                    process_snapshot_complete,
                    process_snapshot_authoritative,
                });
            }
        }
    }

    if matches!(app.agent_panel_sort, AgentPanelSort::Priority) {
        entries.sort_by_key(|entry| {
            (
                std::cmp::Reverse(workspace_attention_priority(entry.state, entry.seen)),
                std::cmp::Reverse(entry.last_agent_state_change_seq),
            )
        });
    }

    entries
}

pub(crate) fn attention_panel_entries(app: &AppState) -> Vec<AttentionPanelEntry> {
    attention_panel_entries_with_runtimes(app, None)
}

fn attention_panel_entries_from(
    app: &AppState,
    terminal_runtimes: &TerminalRuntimeRegistry,
) -> Vec<AttentionPanelEntry> {
    attention_panel_entries_with_runtimes(app, Some(terminal_runtimes))
}

fn attention_panel_entries_with_runtimes(
    app: &AppState,
    terminal_runtimes: Option<&TerminalRuntimeRegistry>,
) -> Vec<AttentionPanelEntry> {
    let agents = match terminal_runtimes {
        Some(runtimes) => agent_panel_entries_from(app, runtimes),
        None => agent_panel_entries(app),
    };
    let mut entries = agents
        .into_iter()
        .map(AttentionPanelEntry::Agent)
        .collect::<Vec<_>>();

    entries.extend(app.attention.list().into_iter().map(|item| {
        let primary_label = item.source.clone();
        AttentionPanelEntry::Explicit {
            item,
            primary_label,
        }
    }));

    if matches!(app.agent_panel_sort, AgentPanelSort::Priority) {
        entries.sort_by_key(|entry| std::cmp::Reverse(attention_entry_priority(entry)));
    }
    entries
}

fn attention_entry_priority(entry: &AttentionPanelEntry) -> u8 {
    match entry {
        AttentionPanelEntry::Explicit { item, .. } => match item.severity {
            AttentionSeverity::Critical => 7,
            AttentionSeverity::Warning => 5,
            AttentionSeverity::Info => 3,
        },
        AttentionPanelEntry::Agent(entry) => match (entry.state, entry.seen) {
            (AgentState::Blocked, _) => 6,
            (AgentState::Idle, false) => 4,
            (AgentState::Working, _) => 2,
            (AgentState::Idle | AgentState::Unknown, true) => 1,
            (AgentState::Unknown, false) => 1,
        },
    }
}

fn safe_attention_text(value: &str) -> String {
    value.chars().filter(|ch| !ch.is_control()).collect()
}

fn safe_attention_body(value: &str) -> String {
    value
        .chars()
        .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
        .map(|ch| if ch == '\t' { ' ' } else { ch })
        .collect()
}

fn explicit_severity_label(severity: AttentionSeverity) -> &'static str {
    match severity {
        AttentionSeverity::Info => "info",
        AttentionSeverity::Warning => "warning",
        AttentionSeverity::Critical => "critical",
    }
}

fn explicit_severity_color(
    severity: AttentionSeverity,
    palette: &Palette,
) -> ratatui::style::Color {
    match severity {
        AttentionSeverity::Info => palette.blue,
        AttentionSeverity::Warning => palette.yellow,
        AttentionSeverity::Critical => palette.red,
    }
}

fn process_summary(processes: &[crate::platform::PaneProcess]) -> String {
    let Some(first) = processes.first() else {
        return String::new();
    };
    if processes.len() == 1 {
        return first.executable.clone();
    }
    if processes
        .iter()
        .all(|process| process.executable == first.executable)
    {
        format!("{} ×{}", first.executable, processes.len())
    } else {
        format!("{} +{}", first.executable, processes.len() - 1)
    }
}

fn compact_attention_label(entry: &AttentionPanelEntry, max_width: usize) -> String {
    let (primary, detail) = match entry {
        AttentionPanelEntry::Agent(entry) => {
            let status = entry
                .custom_status
                .clone()
                .or_else(|| {
                    entry
                        .state_labels
                        .get(agent_panel_status_key(entry.state, entry.seen))
                        .cloned()
                })
                .unwrap_or_else(|| {
                    if entry.agent_label.is_none() && !entry.processes.is_empty() {
                        "running".into()
                    } else {
                        state_label(entry.state, entry.seen).into()
                    }
                });
            let process = process_summary(&entry.processes);
            let detail = if process.is_empty() {
                status
            } else {
                format!("{status} · {process}")
            };
            (entry.primary_label.clone(), detail)
        }
        AttentionPanelEntry::Explicit {
            item,
            primary_label,
        } => (primary_label.clone(), item.title.clone()),
    };
    let primary = safe_attention_text(&primary);
    let detail = safe_attention_text(&detail);
    let separator = " | ";
    let separator_width = display_width(separator);
    let available = max_width.saturating_sub(separator_width);
    if available < 2 {
        return truncate_end(&primary, max_width);
    }
    let primary_budget = display_width(&primary).min((available / 2).max(1));
    let primary = truncate_end(&primary, primary_budget);
    let detail = truncate_end(
        &detail,
        max_width.saturating_sub(display_width(&primary) + separator_width),
    );
    format!("{primary}{separator}{detail}")
}

pub(super) fn agent_panel_status_key(state: AgentState, seen: bool) -> &'static str {
    match (state, seen) {
        (AgentState::Idle, false) => "done",
        (AgentState::Idle, true) => "idle",
        (AgentState::Working, _) => "working",
        (AgentState::Blocked, _) => "blocked",
        (AgentState::Unknown, _) => "unknown",
    }
}

fn format_agent_panel_primary_label(entry: &AgentPanelEntry, max_width: usize) -> String {
    let Some(tab_label) = entry.primary_tab_label.as_deref() else {
        return truncate_end(&entry.primary_label, max_width);
    };

    let separator = " · ";
    let separator_width = display_width(separator);
    if max_width <= separator_width + 2 {
        return truncate_end(
            &format!("{}{}{}", entry.primary_label, separator, tab_label),
            max_width,
        );
    }

    let available = max_width.saturating_sub(separator_width);
    let min_tab = 4.min(available.saturating_sub(1)).max(1);
    let preferred_workspace = ((available * 2) / 3).max(1);
    let mut workspace_budget = preferred_workspace
        .min(available.saturating_sub(min_tab))
        .max(1);
    let mut tab_budget = available.saturating_sub(workspace_budget);

    let workspace_len = display_width(&entry.primary_label);
    let tab_len = display_width(tab_label);

    if workspace_len < workspace_budget {
        let spare = workspace_budget - workspace_len;
        workspace_budget = workspace_len;
        tab_budget = (tab_budget + spare).min(available.saturating_sub(workspace_budget));
    }
    if tab_len < tab_budget {
        let spare = tab_budget - tab_len;
        tab_budget = tab_len;
        workspace_budget = (workspace_budget + spare).min(available.saturating_sub(tab_budget));
    }

    format!(
        "{}{}{}",
        truncate_end(&entry.primary_label, workspace_budget),
        separator,
        truncate_end(tab_label, tab_budget)
    )
}

fn workspace_row_height(app: &AppState, ws: &crate::workspace::Workspace) -> u16 {
    if matches!(
        app.workspaces_component.density,
        UiComponentDensity::Detailed
    ) && ws.branch().is_some()
    {
        2
    } else {
        1
    }
}

fn workspace_attention_priority(state: AgentState, seen: bool) -> u8 {
    match (state, seen) {
        (AgentState::Blocked, _) => 4,
        (AgentState::Idle, false) => 3,
        (AgentState::Working, _) => 2,
        (AgentState::Idle, true) => 1,
        (AgentState::Unknown, _) => 0,
    }
}

fn space_aggregate_state(app: &AppState, key: &str) -> (AgentState, bool) {
    app.workspaces
        .iter()
        .filter(|ws| ws.worktree_space().is_some_and(|space| space.key == key))
        .map(|ws| ws.aggregate_state(&app.terminals))
        .max_by_key(|(state, seen)| workspace_attention_priority(*state, *seen))
        .unwrap_or((AgentState::Unknown, true))
}

pub(crate) fn workspace_parent_group_state(
    app: &AppState,
    ws_idx: usize,
) -> Option<(String, bool)> {
    let space = app.workspaces.get(ws_idx)?.worktree_space()?;
    if space.is_linked_worktree {
        return None;
    }
    let member_count = app
        .workspaces
        .iter()
        .filter(|ws| {
            ws.worktree_space()
                .is_some_and(|member| member.key == space.key)
        })
        .count();
    (member_count >= 2).then(|| {
        (
            space.key.clone(),
            app.collapsed_space_keys.contains(&space.key),
        )
    })
}

pub(crate) fn grouped_child_display_label(
    label: &str,
    branch: Option<&str>,
    has_custom_name: bool,
) -> String {
    if has_custom_name {
        return label.to_string();
    }
    let Some(branch) = branch else {
        return label.to_string();
    };
    branch
        .strip_prefix("worktree/")
        .unwrap_or(branch)
        .to_string()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WorkspaceListEntry {
    Workspace { ws_idx: usize, indented: bool },
}

pub(crate) fn next_entry_is_indented_workspace(entries: &[WorkspaceListEntry], idx: usize) -> bool {
    matches!(
        entries.get(idx.saturating_add(1)),
        Some(WorkspaceListEntry::Workspace { indented: true, .. })
    )
}

pub(crate) fn normalized_workspace_scroll(app: &AppState, area: Rect, requested: usize) -> usize {
    let body = workspace_list_body_rect(area, false);
    if body.height == 0 {
        return requested;
    }

    let entry_count = workspace_list_entries(app).len();
    if entry_count == 0 {
        0
    } else {
        requested.min(entry_count.saturating_sub(1))
    }
}

pub(crate) fn workspace_list_entries(app: &AppState) -> Vec<WorkspaceListEntry> {
    workspace_list_entries_inner(app, false)
}

/// Like [`workspace_list_entries`] but always expands worktree groups, ignoring
/// `collapsed_space_keys`. The mobile switcher has no collapse affordance and
/// always shows the full worktree tree.
pub(crate) fn workspace_list_entries_expanded(app: &AppState) -> Vec<WorkspaceListEntry> {
    workspace_list_entries_inner(app, true)
}

fn workspace_list_entries_inner(app: &AppState, force_expanded: bool) -> Vec<WorkspaceListEntry> {
    let mut members_by_key = std::collections::HashMap::<String, Vec<usize>>::new();
    for (ws_idx, ws) in app.workspaces.iter().enumerate() {
        if let Some(space) = ws.worktree_space() {
            members_by_key
                .entry(space.key.clone())
                .or_default()
                .push(ws_idx);
        }
    }
    let grouped_keys = members_by_key
        .iter()
        .filter(|(_, members)| {
            members.len() >= 2
                && members.iter().any(|idx| {
                    app.workspaces
                        .get(*idx)
                        .and_then(|ws| ws.worktree_space())
                        .is_some_and(|space| !space.is_linked_worktree)
                })
        })
        .map(|(key, _)| key.clone())
        .collect::<std::collections::HashSet<_>>();

    let visible_group_idx = if matches!(app.mode, Mode::Navigate) {
        Some(app.selected)
    } else {
        app.active
    };
    let active_group = visible_group_idx.and_then(|idx| {
        app.workspaces
            .get(idx)
            .and_then(|ws| ws.worktree_space())
            .map(|space| space.key.clone())
    });

    let mut emitted_groups = std::collections::HashSet::<String>::new();
    let mut entries = Vec::new();
    for (ws_idx, ws) in app.workspaces.iter().enumerate() {
        let Some(space) = ws
            .worktree_space()
            .filter(|space| grouped_keys.contains(&space.key))
        else {
            entries.push(WorkspaceListEntry::Workspace {
                ws_idx,
                indented: false,
            });
            continue;
        };

        if !emitted_groups.insert(space.key.clone()) {
            continue;
        }

        let Some(members) = members_by_key.get(&space.key) else {
            continue;
        };
        let Some(parent_idx) = members.iter().copied().find(|idx| {
            app.workspaces
                .get(*idx)
                .and_then(|member| member.worktree_space())
                .is_some_and(|member_space| !member_space.is_linked_worktree)
        }) else {
            entries.push(WorkspaceListEntry::Workspace {
                ws_idx,
                indented: false,
            });
            continue;
        };
        let collapsed = !force_expanded && app.collapsed_space_keys.contains(&space.key);
        entries.push(WorkspaceListEntry::Workspace {
            ws_idx: parent_idx,
            indented: false,
        });

        if collapsed {
            if let Some(active_idx) = visible_group_idx
                .filter(|idx| *idx != parent_idx)
                .filter(|_| active_group.as_deref() == Some(space.key.as_str()))
            {
                entries.push(WorkspaceListEntry::Workspace {
                    ws_idx: active_idx,
                    indented: true,
                });
            }
        } else {
            for member_idx in members {
                if *member_idx == parent_idx {
                    continue;
                }
                entries.push(WorkspaceListEntry::Workspace {
                    ws_idx: *member_idx,
                    indented: true,
                });
            }
        }
    }
    entries
}

pub(crate) fn workspace_list_body_rect(area: Rect, has_scrollbar: bool) -> Rect {
    if area.width == 0 || area.height <= WORKSPACE_SECTION_HEADER_ROWS {
        return Rect::default();
    }

    let body_y = area.y.saturating_add(WORKSPACE_SECTION_HEADER_ROWS);
    let footer_y = area.y + area.height.saturating_sub(1);
    let body_height = footer_y.saturating_sub(body_y);
    let body_width = area.width.saturating_sub(u16::from(has_scrollbar));
    Rect::new(area.x, body_y, body_width, body_height)
}

fn workspace_list_visible_count(app: &AppState, area: Rect, scroll: usize) -> usize {
    let body = workspace_list_body_rect(area, false);
    if body.width == 0 || body.height == 0 {
        return 0;
    }

    let mut used_rows = 0u16;
    let mut visible = 0usize;
    let entries = workspace_list_entries(app);
    for (entry_idx, entry) in entries.iter().enumerate().skip(scroll) {
        let needed = match entry {
            WorkspaceListEntry::Workspace { ws_idx, indented } => {
                let Some(ws) = app.workspaces.get(*ws_idx) else {
                    continue;
                };
                let row_height = if *indented {
                    1
                } else {
                    workspace_row_height(app, ws)
                };
                let gap = u16::from(
                    !(*indented && next_entry_is_indented_workspace(&entries, entry_idx)),
                );
                row_height.saturating_add(gap)
            }
        };
        if used_rows.saturating_add(needed) > body.height {
            break;
        }
        used_rows = used_rows.saturating_add(needed);
        visible += 1;
    }
    visible
}

pub(crate) fn workspace_list_scroll_metrics(
    app: &AppState,
    area: Rect,
) -> crate::pane::ScrollMetrics {
    let entries = workspace_list_entries(app);
    let total_rows = entries.len();
    let scroll = app.workspace_scroll.min(total_rows.saturating_sub(1));
    let viewport_rows = workspace_list_visible_count(app, area, scroll);
    let max_offset_from_bottom = total_rows.saturating_sub(viewport_rows);
    let offset_from_bottom = total_rows
        .saturating_sub(scroll)
        .saturating_sub(viewport_rows);

    crate::pane::ScrollMetrics {
        offset_from_bottom,
        max_offset_from_bottom,
        viewport_rows,
    }
}

pub(crate) fn workspace_list_scrollbar_rect(app: &AppState, area: Rect) -> Option<Rect> {
    let metrics = workspace_list_scroll_metrics(app, area);
    let body = workspace_list_body_rect(area, true);
    (should_show_scrollbar(metrics) && body.width > 0 && body.height > 0).then_some(Rect::new(
        area.x + area.width.saturating_sub(1),
        body.y,
        1,
        body.height,
    ))
}

pub(crate) fn agent_panel_body_rect(area: Rect, has_scrollbar: bool) -> Rect {
    if area.width == 0 || area.height <= AGENT_PANEL_HEADER_ROWS {
        return Rect::default();
    }

    let body_y = area.y.saturating_add(AGENT_PANEL_HEADER_ROWS);
    let body_height = (area.y + area.height).saturating_sub(body_y);
    let body_width = area.width.saturating_sub(u16::from(has_scrollbar));
    Rect::new(area.x, body_y, body_width, body_height)
}

fn explicit_attention_message(item: &AttentionItem) -> String {
    let mut message = safe_attention_text(&item.title);
    if let Some(body) = item.body.as_deref().filter(|body| !body.is_empty()) {
        message.push('\n');
        message.push_str(&safe_attention_body(body));
    }
    message
}

pub(crate) fn attention_panel_entry_height(
    app: &AppState,
    entry: &AttentionPanelEntry,
    width: u16,
) -> u16 {
    if matches!(app.attention_component.density, UiComponentDensity::Compact) {
        return 1;
    }
    match entry {
        AttentionPanelEntry::Agent(detail) => {
            let expanded = app.is_active_pane(detail.ws_idx, detail.tab_idx, detail.pane_id);
            let process_rows = if expanded {
                detail.processes.len().min(6) + usize::from(detail.processes.len() > 6)
            } else {
                0
            };
            2u16.saturating_add(u16::try_from(process_rows).unwrap_or(u16::MAX))
        }
        AttentionPanelEntry::Explicit { item, .. } => {
            let message_width = width.saturating_sub(3).max(1);
            let message_rows = Paragraph::new(explicit_attention_message(item))
                .wrap(Wrap { trim: true })
                .line_count(message_width)
                .max(1);
            1u16.saturating_add(u16::try_from(message_rows).unwrap_or(u16::MAX))
        }
    }
}

fn attention_panel_total_rows(
    app: &AppState,
    entries: &[AttentionPanelEntry],
    width: u16,
) -> usize {
    entries
        .iter()
        .map(|entry| usize::from(attention_panel_entry_height(app, entry, width)))
        .sum()
}

pub(crate) fn agent_panel_scroll_metrics(app: &AppState, area: Rect) -> crate::pane::ScrollMetrics {
    let entries = attention_panel_entries(app);
    let full_body = agent_panel_body_rect(area, false);
    let full_width_rows = attention_panel_total_rows(app, &entries, full_body.width);
    let body = agent_panel_body_rect(area, full_width_rows > usize::from(full_body.height));
    let total_rows = attention_panel_total_rows(app, &entries, body.width);
    let viewport_rows = usize::from(body.height);
    let max_offset_from_bottom = total_rows.saturating_sub(viewport_rows);
    let offset_from_bottom = max_offset_from_bottom.saturating_sub(app.agent_panel_scroll);

    crate::pane::ScrollMetrics {
        offset_from_bottom,
        max_offset_from_bottom,
        viewport_rows,
    }
}

pub(crate) fn agent_panel_scrollbar_rect(app: &AppState, area: Rect) -> Option<Rect> {
    let metrics = agent_panel_scroll_metrics(app, area);
    let body = agent_panel_body_rect(area, true);
    (should_show_scrollbar(metrics) && body.width > 0 && body.height > 0).then_some(Rect::new(
        area.x + area.width.saturating_sub(1),
        body.y,
        1,
        body.height,
    ))
}

pub(crate) fn compute_workspace_list_areas(
    app: &AppState,
    area: Rect,
) -> (Vec<crate::app::state::WorkspaceCardArea>, Vec<()>) {
    if area == Rect::default() {
        return (Vec::new(), Vec::new());
    }

    let metrics = workspace_list_scroll_metrics(app, area);
    let body = workspace_list_body_rect(area, should_show_scrollbar(metrics));
    if body.width == 0 || body.height == 0 {
        return (Vec::new(), Vec::new());
    }

    let scroll = app.workspace_scroll;
    let mut row_y = body.y;
    let body_bottom = body.y + body.height;
    let mut cards = Vec::new();
    let headers = Vec::new();

    let entries = workspace_list_entries(app);
    for (entry_idx, entry) in entries.iter().enumerate().skip(scroll) {
        match entry {
            WorkspaceListEntry::Workspace { ws_idx, indented } => {
                let Some(ws) = app.workspaces.get(*ws_idx) else {
                    continue;
                };
                let row_height = if *indented {
                    1
                } else {
                    workspace_row_height(app, ws)
                };
                let gap = u16::from(
                    !(*indented && next_entry_is_indented_workspace(&entries, entry_idx)),
                );
                if row_y.saturating_add(row_height).saturating_add(gap) > body_bottom {
                    break;
                }
                cards.push(crate::app::state::WorkspaceCardArea {
                    ws_idx: *ws_idx,
                    rect: Rect::new(body.x, row_y, body.width, row_height),
                    indented: *indented,
                });
                row_y = row_y.saturating_add(row_height + gap);
            }
        }
    }

    (cards, headers)
}

pub(crate) fn compute_workspace_card_areas(
    app: &AppState,
    area: Rect,
) -> Vec<crate::app::state::WorkspaceCardArea> {
    compute_workspace_list_areas(app, area).0
}

/// Auto-scale sidebar width based on workspace identity + agent summary.
pub(crate) fn collapsed_sidebar_sections(app: &AppState, area: Rect) -> (Rect, Rect, Rect) {
    let content = Rect::new(area.x, area.y, area.width.saturating_sub(1), area.height);
    if content.width == 0 || content.height == 0 {
        return (Rect::default(), Rect::default(), Rect::default());
    }

    match (
        sidebar_component_enabled(app, UiComponentId::Workspaces),
        sidebar_component_enabled(app, UiComponentId::Attention),
    ) {
        (true, false) => return (content, Rect::default(), Rect::default()),
        (false, true) => return (Rect::default(), content, Rect::default()),
        (false, false) => return (Rect::default(), Rect::default(), Rect::default()),
        (true, true) => {}
    }

    if content.height < 7 {
        return (content, Rect::default(), Rect::default());
    }

    let total_h = content.height as usize;
    let workspace_height = total_h.div_ceil(2) as u16;
    let attention_height = total_h.saturating_sub(workspace_height as usize + 1) as u16;
    if attention_height == 0 {
        return (content, Rect::default(), Rect::default());
    }

    let divider_y = content.y + workspace_height;
    (
        Rect::new(content.x, content.y, content.width, workspace_height),
        Rect::new(content.x, divider_y + 1, content.width, attention_height),
        Rect::new(content.x, divider_y, content.width, 1),
    )
}

/// Collapsed sidebar: workspace glance on top, compact agent list below.
pub(super) fn render_sidebar_collapsed(app: &AppState, frame: &mut Frame, area: Rect) {
    if !app.left_sidebar.enabled || area.width == 0 || area.height == 0 {
        return;
    }

    let p = &app.palette;
    render_sidebar_separator(app, frame, area);
    if explorer::enabled(app) {
        explorer::render(app, frame, app.view.explorer_rect, true);
        render_sidebar_toggle(app, frame, area, true, p);
        return;
    }

    let ws_area = app.view.workspace_list_rect;
    let attention_area = app.view.attention_rect;
    for component in &app.left_sidebar.components {
        match component {
            UiComponentId::Workspaces => workspaces::render_collapsed(app, frame, ws_area),
            UiComponentId::Attention => attention::render_collapsed(app, frame, attention_area),
            UiComponentId::Tabs | UiComponentId::PaneStatus | UiComponentId::Explorer => {}
        }
    }

    let divider = app.view.sidebar_section_divider_rect;
    if divider != Rect::default() {
        let buf = frame.buffer_mut();
        for x in divider.x..divider.x + divider.width {
            buf[(x, divider.y)].set_symbol("─");
            buf[(x, divider.y)].set_style(Style::default().fg(p.surface_dim));
        }
    }

    render_sidebar_toggle(app, frame, area, true, p);
}

fn render_sidebar_separator(app: &AppState, frame: &mut Frame, area: Rect) {
    let p = &app.palette;
    let sep_style = if matches!(app.mode, Mode::Navigate) {
        Style::default().fg(p.accent)
    } else {
        Style::default().fg(p.surface_dim)
    };
    let sep_x = area.x + area.width.saturating_sub(1);
    let buf = frame.buffer_mut();
    for y in area.y..area.y + area.height {
        buf[(sep_x, y)].set_symbol("│");
        buf[(sep_x, y)].set_style(sep_style);
    }
}

fn sidebar_component_enabled(app: &AppState, component: UiComponentId) -> bool {
    app.left_sidebar.enabled && app.left_sidebar.components.contains(&component)
}

pub(in crate::ui) fn render_collapsed_workspace_list(
    app: &AppState,
    frame: &mut Frame,
    area: Rect,
) {
    let p = &app.palette;
    let is_navigating = matches!(app.mode, Mode::Navigate);
    for (visible_idx, ws) in app.workspaces.iter().enumerate() {
        let y = area.y + visible_idx as u16;
        if y >= area.y + area.height {
            break;
        }
        let (agg_state, agg_seen) = ws.aggregate_state(&app.terminals);
        let (icon, icon_style) = state_dot(agg_state, agg_seen, p);
        let is_selected = visible_idx == app.selected && is_navigating;
        let is_active = Some(visible_idx) == app.active;
        let row_style = if is_selected {
            Style::default().bg(p.surface0)
        } else if is_active {
            Style::default().bg(p.surface_dim)
        } else {
            Style::default()
        };
        let num_style = if is_selected {
            Style::default().fg(p.overlay1).bg(p.surface0)
        } else if is_active {
            Style::default().fg(p.text).bg(p.surface_dim)
        } else {
            Style::default().fg(p.overlay0)
        };

        if is_selected || is_active {
            let buf = frame.buffer_mut();
            for x in area.x..area.x + area.width {
                buf[(x, y)].set_style(row_style);
            }
        }

        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(format!("{}", visible_idx + 1), num_style),
                Span::styled(" ", row_style),
                Span::styled(icon, icon_style),
            ])),
            Rect::new(area.x, y, area.width, 1),
        );
    }
}

pub(in crate::ui) fn render_collapsed_attention_list(
    app: &AppState,
    frame: &mut Frame,
    area: Rect,
) {
    let p = &app.palette;
    let detail_content_area = Rect::new(area.x, area.y, area.width, area.height.saturating_sub(1));
    if detail_content_area == Rect::default() {
        return;
    }

    for (detail_idx, detail) in attention_panel_entries(app).iter().enumerate() {
        let y = detail_content_area.y + detail_idx as u16;
        if y >= detail_content_area.y + detail_content_area.height {
            break;
        }
        let (number, icon, icon_style) = match detail {
            AttentionPanelEntry::Agent(detail) => {
                let (icon, icon_style) = agent_icon(detail.state, detail.seen, app.spinner_tick, p);
                (
                    app.workspaces
                        .get(detail.ws_idx)
                        .and_then(|ws| ws.public_pane_number(detail.pane_id))
                        .unwrap_or(detail_idx + 1),
                    icon,
                    icon_style,
                )
            }
            AttentionPanelEntry::Explicit { item, .. } => (
                detail_idx + 1,
                "●",
                Style::default().fg(explicit_severity_color(item.severity, p)),
            ),
        };
        let number_style = Style::default().fg(p.overlay0);
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(number.to_string(), number_style),
                Span::styled(" ", number_style),
                Span::styled(icon, icon_style),
            ])),
            Rect::new(detail_content_area.x, y, detail_content_area.width, 1),
        );
    }
}

pub(crate) fn workspace_drop_indicator_row(
    cards: &[crate::app::state::WorkspaceCardArea],
    area: Rect,
    insert_idx: usize,
) -> Option<u16> {
    if area.height == 0 {
        return None;
    }
    let list_bottom = area.y + area.height.saturating_sub(1);

    let first = cards.first()?;
    if insert_idx == first.ws_idx {
        return first.rect.y.checked_sub(1).filter(|y| *y < list_bottom);
    }

    if let Some(row) = cards
        .last()
        .filter(|card| insert_idx == card.ws_idx.saturating_add(1))
        .map(|card| card.rect.y.saturating_add(card.rect.height))
        .filter(|y| *y < list_bottom)
    {
        return Some(row);
    }

    if let Some(card) = cards.iter().find(|card| card.ws_idx == insert_idx) {
        return card.rect.y.checked_sub(1).filter(|y| *y < list_bottom);
    }

    None
}

pub(super) fn render_sidebar(
    app: &AppState,
    terminal_runtimes: &TerminalRuntimeRegistry,
    frame: &mut Frame,
    area: Rect,
) {
    if !app.left_sidebar.enabled || area.width == 0 || area.height == 0 {
        return;
    }

    let p = &app.palette;
    let is_navigating = matches!(app.mode, Mode::Navigate);
    render_sidebar_separator(app, frame, area);
    if explorer::enabled(app) {
        explorer::render(app, frame, app.view.explorer_rect, false);
        render_sidebar_footer(app, frame);
        render_sidebar_toggle(app, frame, area, false, p);
        return;
    }

    let ws_area = app.view.workspace_list_rect;
    let detail_area = app.view.attention_rect;

    for component in &app.left_sidebar.components {
        match component {
            UiComponentId::Workspaces => {
                workspaces::render_expanded(app, terminal_runtimes, frame, ws_area, is_navigating)
            }
            UiComponentId::Attention => {
                attention::render_expanded(app, terminal_runtimes, frame, detail_area)
            }
            UiComponentId::Tabs | UiComponentId::PaneStatus | UiComponentId::Explorer => {}
        }
    }
    if !sidebar_component_enabled(app, UiComponentId::Workspaces) {
        render_sidebar_footer(app, frame);
    }
    render_sidebar_toggle(app, frame, area, false, p);
}

pub(in crate::ui) fn render_workspace_list(
    app: &AppState,
    terminal_runtimes: &TerminalRuntimeRegistry,
    frame: &mut Frame,
    area: Rect,
    is_navigating: bool,
) {
    let p = &app.palette;
    let dragged_ws_idx = match app.drag.as_ref().map(|drag| &drag.target) {
        Some(crate::app::state::DragTarget::WorkspaceReorder { source_ws_idx, .. }) => {
            Some(*source_ws_idx)
        }
        _ => None,
    };
    let insertion_row = match app.drag.as_ref().map(|drag| &drag.target) {
        Some(crate::app::state::DragTarget::WorkspaceReorder {
            insert_idx: Some(insert_idx),
            ..
        }) => workspace_drop_indicator_row(&app.view.workspace_card_areas, area, *insert_idx),
        _ => None,
    };

    let list_bottom = area.y + area.height.saturating_sub(1);
    if area.height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(vec![Span::styled(
                format!(" {}", safe_attention_text(&app.workspaces_component.title)),
                Style::default().fg(p.overlay0).add_modifier(Modifier::BOLD),
            )])),
            Rect::new(area.x, area.y, area.width, 1),
        );
    }

    let metrics = workspace_list_scroll_metrics(app, area);
    let scrollbar_rect = workspace_list_scrollbar_rect(app, area);
    let cards = &app.view.workspace_card_areas;

    for card in cards {
        let i = card.ws_idx;
        let ws = &app.workspaces[i];
        let row_y = card.rect.y;
        let row_height = card.rect.height;
        let selected = i == app.selected && is_navigating;
        let is_active = Some(i) == app.active;
        let is_dragged = dragged_ws_idx == Some(i);
        let highlighted = selected || is_active || is_dragged;
        let (agg_state, agg_seen) = ws.aggregate_state(&app.terminals);

        if highlighted {
            let bg = if selected {
                p.surface0
            } else if is_dragged {
                p.surface1
            } else {
                p.surface_dim
            };
            let buf = frame.buffer_mut();
            for y in row_y..row_y + row_height {
                if y >= list_bottom {
                    break;
                }
                for x in card.rect.x..card.rect.x + card.rect.width {
                    buf[(x, y)].set_style(Style::default().bg(bg));
                }
            }
        }

        let name_style = if selected || is_active || is_dragged {
            Style::default().fg(p.text).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(p.subtext0)
        };

        let (icon, icon_style) = state_dot(agg_state, agg_seen, p);
        let label = ws.display_name_from(&app.terminals, terminal_runtimes);
        let mut line1 = Vec::new();
        let mut show_workspace_icon = true;
        if card.indented {
            line1.push(Span::styled("   ", Style::default()));
        } else if let Some((key, collapsed)) = workspace_parent_group_state(app, i) {
            let icon = if collapsed { "▸" } else { "▾" };
            let (state_icon, state_style) = if collapsed {
                let (state, seen) = space_aggregate_state(app, &key);
                state_dot(state, seen, p)
            } else {
                (icon, Style::default().fg(p.accent))
            };
            line1.push(Span::styled(icon, Style::default().fg(p.accent)));
            if collapsed {
                line1.push(Span::styled(" ", Style::default()));
                line1.push(Span::styled(state_icon, state_style));
                show_workspace_icon = false;
            }
            line1.push(Span::styled(" ", Style::default()));
        } else {
            line1.push(Span::styled(" ", Style::default()));
        }
        if show_workspace_icon {
            line1.push(Span::styled(icon, icon_style));
            line1.push(Span::styled(" ", Style::default()));
        }
        if card.indented {
            let display_label = grouped_child_display_label(
                &label,
                ws.branch().as_deref(),
                ws.custom_name.is_some(),
            );
            line1.push(Span::styled(display_label, name_style));
        } else {
            line1.push(Span::styled(label, name_style));
        }

        frame.render_widget(
            Paragraph::new(Line::from(line1)),
            Rect::new(card.rect.x, row_y, card.rect.width, 1),
        );

        if row_height > 1 && row_y + 1 < list_bottom {
            if let Some(branch) = ws.branch() {
                let upstream_label = ws.git_ahead_behind().and_then(|(ahead, behind)| {
                    let mut parts = Vec::new();
                    if ahead > 0 {
                        parts.push((format!("↑{}", ahead), p.green));
                    }
                    if behind > 0 {
                        parts.push((format!("↓{}", behind), p.red));
                    }
                    (!parts.is_empty()).then_some(parts)
                });
                let reserved = upstream_label
                    .as_ref()
                    .map(|parts| {
                        parts.iter().map(|(label, _)| label.len()).sum::<usize>() + parts.len()
                    })
                    .unwrap_or(0);
                let max_branch_len = (card.rect.width as usize).saturating_sub(5 + reserved);
                let branch_display = truncate_end(&branch, max_branch_len);
                let branch_color = if selected || is_active {
                    p.mauve
                } else {
                    p.overlay0
                };
                let branch_indent = if card.indented { "     " } else { "   " };
                let mut spans = vec![
                    Span::styled(branch_indent, Style::default()),
                    Span::styled(branch_display, Style::default().fg(branch_color)),
                ];
                if let Some(parts) = upstream_label {
                    spans.push(Span::styled(" ", Style::default()));
                    for (idx, (label, color)) in parts.into_iter().enumerate() {
                        if idx > 0 {
                            spans.push(Span::styled(" ", Style::default()));
                        }
                        spans.push(Span::styled(label, Style::default().fg(color)));
                    }
                }
                frame.render_widget(
                    Paragraph::new(Line::from(spans)),
                    Rect::new(card.rect.x, row_y + 1, card.rect.width, 1),
                );
            }
        }
    }

    if let Some(y) = insertion_row.filter(|y| *y < list_bottom) {
        let indicator_right = scrollbar_rect
            .map(|rect| rect.x)
            .unwrap_or(area.x + area.width);
        let buf = frame.buffer_mut();
        for x in area.x..indicator_right {
            buf[(x, y)].set_symbol("─");
            buf[(x, y)].set_style(Style::default().fg(p.accent));
        }
    }

    if let Some(track) = scrollbar_rect {
        render_scrollbar(frame, metrics, track, p.surface_dim, p.overlay0, "▕");
    }

    if list_bottom > area.y {
        render_sidebar_footer(app, frame);
    }
}

fn render_sidebar_footer(app: &AppState, frame: &mut Frame) {
    let footer = app.sidebar_footer_rect();
    if !app.mouse_capture || footer == Rect::default() {
        return;
    }

    let p = &app.palette;
    frame.render_widget(
        Paragraph::new(Span::styled(" new", Style::default().fg(p.overlay0))),
        app.sidebar_new_button_rect(),
    );

    let menu_line = if app.global_menu_attention_badge_visible() {
        Line::from(vec![
            Span::styled(
                "● ",
                Style::default().fg(p.accent).add_modifier(Modifier::BOLD),
            ),
            Span::styled("menu", Style::default().fg(p.overlay0)),
        ])
    } else {
        Line::from(vec![Span::styled("menu", Style::default().fg(p.overlay0))])
    };
    frame.render_widget(
        Paragraph::new(menu_line).alignment(Alignment::Right),
        app.global_launcher_rect(),
    );
}

pub(in crate::ui) fn render_attention(
    app: &AppState,
    terminal_runtimes: &TerminalRuntimeRegistry,
    frame: &mut Frame,
    area: Rect,
) {
    let p = &app.palette;
    if area.height < 3 || area.width == 0 {
        return;
    }

    let sep_line = "─".repeat(area.width as usize);
    frame.render_widget(
        Paragraph::new(Span::styled(&sep_line, Style::default().fg(p.surface_dim))),
        Rect::new(area.x, area.y, area.width, 1),
    );
    frame.render_widget(
        Paragraph::new(Line::from(vec![Span::styled(
            format!(" {}", safe_attention_text(&app.attention_component.title)),
            Style::default().fg(p.overlay0).add_modifier(Modifier::BOLD),
        )])),
        Rect::new(area.x, area.y + 1, area.width, 1),
    );
    let toggle_rect = agent_panel_toggle_rect(area, app.agent_panel_sort);
    if toggle_rect != Rect::default() {
        frame.render_widget(
            Paragraph::new(Span::styled(
                agent_panel_sort_label(app.agent_panel_sort),
                Style::default().fg(p.overlay0).add_modifier(Modifier::BOLD),
            ))
            .alignment(Alignment::Right),
            toggle_rect,
        );
    }

    let entries = attention_panel_entries_from(app, terminal_runtimes);
    let metrics = agent_panel_scroll_metrics(app, area);
    let scrollbar_rect = agent_panel_scrollbar_rect(app, area);
    let body = agent_panel_body_rect(area, should_show_scrollbar(metrics));
    if body == Rect::default() {
        return;
    }

    let mut row_y = body.y;
    let body_bottom = body.y + body.height;
    let mut skipped_rows = app.agent_panel_scroll;
    for entry in &entries {
        let entry_height = attention_panel_entry_height(app, entry, body.width);
        if skipped_rows >= usize::from(entry_height) {
            skipped_rows -= usize::from(entry_height);
            continue;
        }
        let entry_offset = u16::try_from(skipped_rows).unwrap_or(u16::MAX);
        skipped_rows = 0;

        if matches!(app.attention_component.density, UiComponentDensity::Compact) {
            if row_y >= body_bottom {
                break;
            }
            let (icon, icon_style, is_active) = match entry {
                AttentionPanelEntry::Agent(detail) => {
                    let (icon, style) = agent_icon(detail.state, detail.seen, app.spinner_tick, p);
                    (
                        icon,
                        style,
                        app.is_active_pane(detail.ws_idx, detail.tab_idx, detail.pane_id),
                    )
                }
                AttentionPanelEntry::Explicit { item, .. } => (
                    "●",
                    Style::default().fg(explicit_severity_color(item.severity, p)),
                    item.workspace_id.as_deref().is_some_and(|workspace_id| {
                        app.active
                            .and_then(|ws_idx| app.workspaces.get(ws_idx))
                            .is_some_and(|workspace| workspace.id == workspace_id)
                    }),
                ),
            };
            let row_style = if is_active {
                Style::default().bg(p.surface_dim)
            } else {
                Style::default()
            };
            let label_style = if is_active {
                Style::default().fg(p.text).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(p.subtext0)
            };
            let label = compact_attention_label(entry, body.width.saturating_sub(3) as usize);
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(" ", row_style),
                    Span::styled(icon, icon_style),
                    Span::styled(" ", row_style),
                    Span::styled(label, label_style),
                ]))
                .style(row_style),
                Rect::new(body.x, row_y, body.width, 1),
            );
            row_y += 1;
            continue;
        }

        if row_y >= body_bottom {
            break;
        }
        let visible_height = entry_height
            .saturating_sub(entry_offset)
            .min(body_bottom.saturating_sub(row_y));
        match entry {
            AttentionPanelEntry::Agent(detail) => render_detailed_agent_entry(
                app,
                frame,
                body,
                row_y,
                detail,
                entry_offset,
                visible_height,
            ),
            AttentionPanelEntry::Explicit {
                item,
                primary_label,
            } => {
                let color = explicit_severity_color(item.severity, p);
                let source_rows = u16::from(visible_height > 0);
                frame.render_widget(
                    Paragraph::new(Line::from(vec![
                        Span::raw(" "),
                        Span::styled("●", Style::default().fg(color)),
                        Span::raw(" "),
                        Span::styled(
                            truncate_end(
                                &safe_attention_text(primary_label),
                                body.width.saturating_sub(3) as usize,
                            ),
                            Style::default().fg(p.subtext0).add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            format!(" · {}", explicit_severity_label(item.severity)),
                            Style::default().fg(p.overlay0).add_modifier(Modifier::DIM),
                        ),
                    ])),
                    Rect::new(body.x, row_y, body.width, 1),
                );
                let message_height = visible_height.saturating_sub(source_rows);
                if message_height > 0 {
                    let mut message = vec![Line::from(Span::styled(
                        safe_attention_text(&item.title),
                        Style::default().fg(color),
                    ))];
                    if let Some(body_text) = item.body.as_deref().filter(|body| !body.is_empty()) {
                        message.extend(safe_attention_body(body_text).lines().map(|line| {
                            Line::from(Span::styled(
                                line.to_string(),
                                Style::default().fg(p.subtext0).add_modifier(Modifier::DIM),
                            ))
                        }));
                    }
                    frame.render_widget(
                        Paragraph::new(Text::from(message))
                            .wrap(Wrap { trim: true })
                            .scroll((entry_offset, 0)),
                        Rect::new(
                            body.x.saturating_add(3),
                            row_y.saturating_add(source_rows),
                            body.width.saturating_sub(3),
                            message_height,
                        ),
                    );
                }
            }
        }
        row_y = row_y.saturating_add(visible_height);
    }

    if let Some(track) = scrollbar_rect {
        render_scrollbar(frame, metrics, track, p.surface_dim, p.overlay0, "▕");
    }
}

fn render_detailed_agent_entry(
    app: &AppState,
    frame: &mut Frame,
    body: Rect,
    row_y: u16,
    detail: &AgentPanelEntry,
    row_offset: u16,
    visible_height: u16,
) {
    let p = &app.palette;
    let is_active = app.is_active_pane(detail.ws_idx, detail.tab_idx, detail.pane_id);
    let (icon, icon_style) = agent_icon(detail.state, detail.seen, app.spinner_tick, p);
    let label_color = state_label_color(detail.state, detail.seen, p);
    let label = detail
        .state_labels
        .get(agent_panel_status_key(detail.state, detail.seen))
        .map(String::as_str)
        .unwrap_or_else(|| {
            if detail.agent_label.is_none() && !detail.processes.is_empty() {
                "running"
            } else {
                state_label(detail.state, detail.seen)
            }
        });
    let row_style = if is_active {
        Style::default().bg(p.surface_dim)
    } else {
        Style::default()
    };
    let name_style = if is_active {
        Style::default().fg(p.text).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(p.subtext0).add_modifier(Modifier::BOLD)
    };
    let status_style = if is_active {
        Style::default().fg(label_color)
    } else {
        Style::default().fg(label_color).add_modifier(Modifier::DIM)
    };
    let metadata_style = Style::default().fg(p.overlay0).add_modifier(Modifier::DIM);
    let primary_label =
        format_agent_panel_primary_label(detail, body.width.saturating_sub(3) as usize);
    if row_offset == 0 && visible_height > 0 {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::raw(" "),
                Span::styled(icon, icon_style),
                Span::raw(" "),
                Span::styled(safe_attention_text(&primary_label), name_style),
            ]))
            .style(row_style),
            Rect::new(body.x, row_y, body.width, 1),
        );
    }

    let mut status_spans = vec![
        Span::raw("   "),
        Span::styled(safe_attention_text(label), status_style),
    ];
    if let Some(agent_label) = &detail.agent_label {
        status_spans.push(Span::styled(" · ", metadata_style));
        status_spans.push(Span::styled(
            safe_attention_text(agent_label),
            metadata_style,
        ));
    }
    if let Some(custom_status) = &detail.custom_status {
        status_spans.push(Span::styled(" · ", metadata_style));
        status_spans.push(Span::styled(
            safe_attention_text(custom_status),
            metadata_style,
        ));
    }
    if !detail.processes.is_empty() {
        status_spans.push(Span::styled(" · ", metadata_style));
        status_spans.push(Span::styled(
            safe_attention_text(&process_summary(&detail.processes)),
            metadata_style,
        ));
        status_spans.push(Span::styled(
            if detail.process_snapshot_authoritative {
                " · owned"
            } else {
                " · observed"
            },
            metadata_style,
        ));
        if !detail.process_snapshot_complete {
            status_spans.push(Span::styled(" · partial", metadata_style));
        }
    }
    if row_offset <= 1 && row_offset.saturating_add(visible_height) > 1 {
        frame.render_widget(
            Paragraph::new(Line::from(status_spans)).style(row_style),
            Rect::new(
                body.x,
                row_y.saturating_add(1u16.saturating_sub(row_offset)),
                body.width,
                1,
            ),
        );
    }

    if is_active {
        let process_rows = detail.processes.len().min(6);
        for (index, process) in detail.processes.iter().take(process_rows).enumerate() {
            let logical_row = 2u16.saturating_add(u16::try_from(index).unwrap_or(u16::MAX));
            if logical_row < row_offset || logical_row >= row_offset.saturating_add(visible_height)
            {
                continue;
            }
            let depth = process.depth.unwrap_or(1).saturating_sub(1).min(4);
            let indent = "  ".repeat(depth);
            let branch = if index + 1 == process_rows && detail.processes.len() <= process_rows {
                "└─ "
            } else {
                "├─ "
            };
            let text = format!("   {indent}{branch}{}", process.executable);
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    truncate_end(&safe_attention_text(&text), body.width as usize),
                    metadata_style,
                )))
                .style(row_style),
                Rect::new(
                    body.x,
                    row_y.saturating_add(logical_row.saturating_sub(row_offset)),
                    body.width,
                    1,
                ),
            );
        }
        if detail.processes.len() > process_rows {
            let logical_row = 2u16.saturating_add(u16::try_from(process_rows).unwrap_or(u16::MAX));
            if logical_row >= row_offset && logical_row < row_offset.saturating_add(visible_height)
            {
                let suffix = if detail.process_snapshot_complete {
                    format!("   └─ +{} more", detail.processes.len() - process_rows)
                } else {
                    format!(
                        "   └─ +{} more (partial)",
                        detail.processes.len() - process_rows
                    )
                };
                frame.render_widget(
                    Paragraph::new(Span::styled(suffix, metadata_style)).style(row_style),
                    Rect::new(
                        body.x,
                        row_y.saturating_add(logical_row.saturating_sub(row_offset)),
                        body.width,
                        1,
                    ),
                );
            }
        }
    }
}

pub(crate) fn collapsed_sidebar_toggle_rect(area: Rect) -> Rect {
    let bottom_y = area.y + area.height.saturating_sub(1);
    let content_w = area.width.saturating_sub(1);
    if content_w == 0 || area.height == 0 {
        return Rect::default();
    }
    let x = area.x + content_w / 2;
    Rect::new(x, bottom_y, 1, 1)
}

pub(crate) fn expanded_sidebar_toggle_rect(area: Rect) -> Rect {
    if area.width <= 1 || area.height == 0 {
        return Rect::default();
    }
    Rect::new(
        area.x + area.width.saturating_sub(2),
        area.y + area.height.saturating_sub(1),
        1,
        1,
    )
}

fn render_sidebar_toggle(
    app: &AppState,
    frame: &mut Frame,
    area: Rect,
    collapsed: bool,
    p: &Palette,
) {
    let toggle_area = if collapsed {
        collapsed_sidebar_toggle_rect(area)
    } else {
        expanded_sidebar_toggle_rect(area)
    };
    if toggle_area == Rect::default() {
        return;
    }
    let icon = if collapsed { "»" } else { "«" };
    let icon_style = if collapsed && app.global_menu_attention_badge_visible() {
        Style::default().fg(p.accent).add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(p.overlay0)
    };
    frame.render_widget(Paragraph::new(Span::styled(icon, icon_style)), toggle_area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{detect::Agent, workspace::Workspace};
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn render_sidebar_toggle_draws_expanded_collapse_icon() {
        let app = crate::app::state::AppState::test_new();
        let area = Rect::new(0, 0, 26, 20);
        let mut terminal =
            Terminal::new(TestBackend::new(26, 20)).expect("test terminal should initialize");

        terminal
            .draw(|frame| render_sidebar_toggle(&app, frame, area, false, &app.palette))
            .expect("sidebar toggle should render");

        let toggle = expanded_sidebar_toggle_rect(area);
        assert_eq!(
            terminal.backend().buffer()[(toggle.x, toggle.y)].symbol(),
            "«"
        );
    }

    #[test]
    fn expanded_sidebar_toggle_sits_inside_sidebar_content() {
        let area = Rect::new(0, 0, 26, 20);
        let toggle = expanded_sidebar_toggle_rect(area);

        assert_eq!(toggle.x, area.x + area.width - 2);
        assert_eq!(toggle.y, area.y + area.height - 1);
    }

    #[test]
    fn manual_expanded_sidebar_sections_split_evenly_without_overlap() {
        let area = Rect::new(3, 2, 26, 20);

        let (workspace_area, agent_area) = expanded_sidebar_sections(area, 0.5);

        assert_eq!(workspace_area, Rect::new(3, 2, 25, 10));
        assert_eq!(agent_area, Rect::new(3, 12, 25, 10));
        assert_eq!(workspace_area.y + workspace_area.height, agent_area.y);
        assert_eq!(agent_area.y + agent_area.height, area.y + area.height);
        assert_eq!(
            sidebar_section_divider_rect(area, 0.5),
            Rect::new(3, 12, 25, 1)
        );
    }

    #[test]
    fn all_workspaces_agent_panel_entries_use_workspace_and_optional_tab_labels() {
        let mut app = crate::app::state::AppState::test_new();
        let first = Workspace::test_new("one");
        let first_pane = first.tabs[0].root_pane;
        let mut second = Workspace::test_new("two");
        let second_tab = second.test_add_tab(Some("logs"));
        let second_pane = second.tabs[second_tab].root_pane;

        app.workspaces = vec![first, second];
        app.ensure_test_terminals();
        let first_terminal_id = app.workspaces[0].tabs[0].panes[&first_pane]
            .attached_terminal_id
            .clone();
        app.terminals
            .get_mut(&first_terminal_id)
            .unwrap()
            .detected_agent = Some(Agent::Pi);
        let second_terminal_id = app.workspaces[1].tabs[second_tab].panes[&second_pane]
            .attached_terminal_id
            .clone();
        app.terminals
            .get_mut(&second_terminal_id)
            .unwrap()
            .detected_agent = Some(Agent::Claude);
        app.active = Some(0);
        app.selected = 0;

        let entries = agent_panel_entries(&app);
        assert_eq!(entries[0].primary_label, "one");
        assert!(entries[0].primary_tab_label.is_none());
        assert_eq!(entries[0].agent_label.as_deref(), Some("pi"));
        assert_eq!(entries[1].primary_label, "two");
        assert_eq!(entries[1].primary_tab_label.as_deref(), Some("logs"));
        assert_eq!(entries[1].agent_label.as_deref(), Some("claude"));
    }

    #[test]
    fn priority_agent_panel_sort_uses_attention_then_space_order() {
        let mut app = crate::app::state::AppState::test_new();
        app.workspaces = vec![
            Workspace::test_new("one"),
            Workspace::test_new("two"),
            Workspace::test_new("three"),
            Workspace::test_new("four"),
        ];
        app.ensure_test_terminals();
        app.active = Some(0);
        app.selected = 0;
        app.agent_panel_sort = crate::app::state::AgentPanelSort::Priority;

        let set_state = |app: &mut crate::app::state::AppState, ws_idx: usize, state| {
            let pane = app.workspaces[ws_idx].tabs[0].root_pane;
            let terminal_id = app.workspaces[ws_idx].tabs[0].panes[&pane]
                .attached_terminal_id
                .clone();
            let terminal = app.terminals.get_mut(&terminal_id).unwrap();
            terminal.detected_agent = Some(Agent::Claude);
            terminal.state = state;
        };
        set_state(&mut app, 0, AgentState::Working);
        set_state(&mut app, 1, AgentState::Idle);
        set_state(&mut app, 2, AgentState::Working);
        set_state(&mut app, 3, AgentState::Blocked);

        let done_pane = app.workspaces[1].tabs[0].root_pane;
        app.workspaces[1].tabs[0]
            .panes
            .get_mut(&done_pane)
            .unwrap()
            .seen = false;

        let labels: Vec<String> = agent_panel_entries(&app)
            .into_iter()
            .map(|entry| entry.primary_label)
            .collect();

        assert_eq!(labels, ["four", "two", "one", "three"]);
    }

    #[test]
    fn unified_attention_entries_use_explicit_and_agent_priority_order() {
        let mut app = crate::app::state::AppState::test_new();
        app.workspaces = vec![
            Workspace::test_new("blocked"),
            Workspace::test_new("done"),
            Workspace::test_new("working"),
            Workspace::test_new("idle"),
        ];
        app.ensure_test_terminals();
        app.active = Some(0);
        app.selected = 0;

        let set_state = |app: &mut crate::app::state::AppState, ws_idx: usize, state| {
            let pane = app.workspaces[ws_idx].tabs[0].root_pane;
            let terminal_id = app.workspaces[ws_idx].tabs[0].panes[&pane]
                .attached_terminal_id
                .clone();
            let terminal = app.terminals.get_mut(&terminal_id).unwrap();
            terminal.detected_agent = Some(Agent::Claude);
            terminal.state = state;
        };
        set_state(&mut app, 0, AgentState::Blocked);
        set_state(&mut app, 1, AgentState::Idle);
        set_state(&mut app, 2, AgentState::Working);
        set_state(&mut app, 3, AgentState::Idle);
        let done_pane = app.workspaces[1].tabs[0].root_pane;
        app.workspaces[1].tabs[0]
            .panes
            .get_mut(&done_pane)
            .unwrap()
            .seen = false;

        for (key, severity, now) in [
            ("info", crate::attention::AttentionSeverity::Info, 30),
            ("warning", crate::attention::AttentionSeverity::Warning, 20),
            (
                "critical",
                crate::attention::AttentionSeverity::Critical,
                10,
            ),
        ] {
            app.attention
                .raise(
                    crate::attention::AttentionInput {
                        source: "ci".into(),
                        key: key.into(),
                        title: key.into(),
                        body: None,
                        severity,
                    },
                    crate::attention::AttentionTarget::default(),
                    now,
                )
                .unwrap();
        }

        let labels = attention_panel_entries(&app)
            .into_iter()
            .map(|entry| match entry {
                AttentionPanelEntry::Agent(entry) => entry.primary_label,
                AttentionPanelEntry::Explicit { item, .. } => item.key,
            })
            .collect::<Vec<_>>();

        assert_eq!(
            labels,
            ["critical", "blocked", "warning", "done", "info", "working", "idle"]
        );
    }

    #[test]
    fn compact_attention_renders_unified_one_line_rows_and_configured_title() {
        let mut app = crate::app::state::AppState::test_new();
        app.attention_component.title = "attention".into();
        app.attention_component.density = UiComponentDensity::Compact;
        app.workspaces = vec![Workspace::test_new("axis")];
        app.ensure_test_terminals();
        let pane = app.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.workspaces[0].tabs[0].panes[&pane]
            .attached_terminal_id
            .clone();
        app.terminals.get_mut(&terminal_id).unwrap().detected_agent = Some(Agent::Pi);
        app.active = Some(0);
        app.selected = 0;
        app.attention
            .raise(
                crate::attention::AttentionInput {
                    source: "dotts".into(),
                    key: "idle".into(),
                    title: "idle".into(),
                    body: None,
                    severity: crate::attention::AttentionSeverity::Info,
                },
                crate::attention::AttentionTarget::default(),
                1,
            )
            .unwrap();

        let area = Rect::new(0, 0, 25, 8);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        let runtimes = TerminalRuntimeRegistry::new();
        terminal
            .draw(|frame| render_attention(&app, &runtimes, frame, area))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row = |y| {
            (0..area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_string()
        };

        assert_eq!(row(1), " attention       priority");
        assert_eq!(row(3), " ● dotts | idle");
        assert_eq!(row(4), " ○ axis | idle");
    }

    #[test]
    fn empty_attention_renders_only_its_title() {
        let app = crate::app::state::AppState::test_new();
        let area = Rect::new(0, 0, 25, 7);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        let runtimes = TerminalRuntimeRegistry::new();

        terminal
            .draw(|frame| render_attention(&app, &runtimes, frame, area))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let body = agent_panel_body_rect(area, false);
        let body_text = (body.y..body.y + body.height)
            .flat_map(|y| (body.x..body.x + body.width).map(move |x| buffer[(x, y)].symbol()))
            .collect::<String>();

        assert_eq!(buffer[(1, 1)].symbol(), "a");
        assert!(body_text.trim().is_empty());
    }

    #[test]
    fn detailed_explicit_attention_shows_source_then_wrapped_message() {
        let mut app = crate::app::state::AppState::test_new();
        app.attention_component.density = UiComponentDensity::Detailed;
        let workspace = Workspace::test_new("axis");
        let workspace_id = workspace.id.clone();
        app.workspaces = vec![workspace];
        app.active = Some(0);
        app.selected = 0;
        app.attention
            .raise(
                crate::attention::AttentionInput {
                    source: "ci".into(),
                    key: "tests".into(),
                    title: "Tests failed".into(),
                    body: Some("Inspect logs now and review every failing snapshot".into()),
                    severity: crate::attention::AttentionSeverity::Critical,
                },
                crate::attention::AttentionTarget {
                    workspace_id: Some(workspace_id),
                    tab_id: None,
                    pane_id: None,
                },
                1,
            )
            .unwrap();
        let area = Rect::new(0, 0, 25, 10);
        let body = agent_panel_body_rect(area, false);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        let runtimes = TerminalRuntimeRegistry::new();

        terminal
            .draw(|frame| render_attention(&app, &runtimes, frame, area))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row = |y| {
            (0..area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_string()
        };

        assert!(row(body.y).contains("ci"), "{}", row(body.y));
        assert!(!row(body.y).contains("axis"), "{}", row(body.y));
        assert!(
            row(body.y + 1).contains("Tests failed"),
            "{}",
            row(body.y + 1)
        );
        assert!(
            row(body.y + 2).contains("Inspect logs now"),
            "{}",
            row(body.y + 2)
        );
        assert!(row(body.y + 4).contains("snapshot"), "{}", row(body.y + 4));
        let entry = attention_panel_entries(&app).pop().unwrap();
        assert!(attention_panel_entry_height(&app, &entry, body.width) >= 5);
    }

    #[test]
    fn detailed_attention_scroll_reaches_end_of_single_wrapped_item() {
        let mut app = crate::app::state::AppState::test_new();
        app.attention_component.density = UiComponentDensity::Detailed;
        app.attention
            .raise(
                crate::attention::AttentionInput {
                    source: "ci".into(),
                    key: "logs".into(),
                    title: "Build output".into(),
                    body: Some(
                        "one two three four five six seven eight nine ten tail-marker".into(),
                    ),
                    severity: crate::attention::AttentionSeverity::Warning,
                },
                crate::attention::AttentionTarget::default(),
                1,
            )
            .unwrap();
        let area = Rect::new(0, 0, 20, 6);
        let metrics = agent_panel_scroll_metrics(&app, area);
        assert!(metrics.max_offset_from_bottom > 0);
        app.agent_panel_scroll = metrics.max_offset_from_bottom;
        let body = agent_panel_body_rect(area, true);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        let runtimes = TerminalRuntimeRegistry::new();

        terminal
            .draw(|frame| render_attention(&app, &runtimes, frame, area))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let visible = (body.y..body.y + body.height)
            .map(|y| {
                (body.x..body.x + body.width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<String>();

        assert!(visible.contains("ci"), "{visible}");
        assert!(visible.contains("tail-marker"), "{visible}");
    }

    #[test]
    fn detailed_attention_keeps_existing_two_line_agent_renderer() {
        let mut app = crate::app::state::AppState::test_new();
        app.attention_component.density = UiComponentDensity::Detailed;
        app.workspaces = vec![Workspace::test_new("axis")];
        app.ensure_test_terminals();
        let pane = app.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.workspaces[0].tabs[0].panes[&pane]
            .attached_terminal_id
            .clone();
        app.terminals.get_mut(&terminal_id).unwrap().detected_agent = Some(Agent::Pi);
        app.active = Some(0);
        app.selected = 0;
        let area = Rect::new(0, 0, 25, 8);
        let body = agent_panel_body_rect(area, false);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        let runtimes = TerminalRuntimeRegistry::new();

        terminal
            .draw(|frame| render_attention(&app, &runtimes, frame, area))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row = |y| {
            (0..area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
        };

        assert!(row(body.y).contains("axis"));
        assert!(row(body.y + 1).contains("idle · pi"));
    }

    #[test]
    fn compact_explicit_attention_overflow_uses_shared_scrollbar() {
        let mut app = crate::app::state::AppState::test_new();
        app.attention_component.density = UiComponentDensity::Compact;
        for index in 0..6 {
            app.attention
                .raise(
                    crate::attention::AttentionInput {
                        source: "ci".into(),
                        key: format!("item-{index}"),
                        title: format!("item {index}"),
                        body: None,
                        severity: crate::attention::AttentionSeverity::Warning,
                    },
                    crate::attention::AttentionTarget::default(),
                    index,
                )
                .unwrap();
        }
        let area = Rect::new(0, 0, 25, 8);
        let metrics = agent_panel_scroll_metrics(&app, area);

        assert_eq!(metrics.viewport_rows, 5);
        assert_eq!(metrics.max_offset_from_bottom, 1);
        assert_eq!(
            agent_panel_scrollbar_rect(&app, area),
            Some(Rect::new(24, 3, 1, 5))
        );
    }

    #[test]
    fn ongoing_commands_create_one_process_group_for_a_non_agent_pane() {
        let mut app = crate::app::state::AppState::test_new();
        let workspace = Workspace::test_new("dev");
        let pane_id = workspace.tabs[0].root_pane;
        app.workspaces.push(workspace);
        app.active = Some(0);
        app.attention_component.density = UiComponentDensity::Detailed;
        app.pane_process_snapshots.insert(
            pane_id,
            crate::platform::PaneProcessSnapshot {
                supported: true,
                complete: true,
                authoritative: false,
                processes: vec![
                    crate::platform::PaneProcess {
                        pid: 10,
                        parent_pid: Some(1),
                        executable: "bash".into(),
                        depth: Some(0),
                    },
                    crate::platform::PaneProcess {
                        pid: 20,
                        parent_pid: Some(10),
                        executable: "bun".into(),
                        depth: Some(1),
                    },
                    crate::platform::PaneProcess {
                        pid: 21,
                        parent_pid: Some(20),
                        executable: "node".into(),
                        depth: Some(2),
                    },
                ],
            },
        );

        let entries = agent_panel_entries(&app);

        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].agent_label, None);
        assert_eq!(
            entries[0]
                .processes
                .iter()
                .map(|process| process.executable.as_str())
                .collect::<Vec<_>>(),
            vec!["bun", "node"]
        );
        assert_eq!(
            compact_attention_label(&AttentionPanelEntry::Agent(entries[0].clone()), 40),
            "dev | running · bun +1"
        );
        assert_eq!(
            attention_panel_entry_height(&app, &AttentionPanelEntry::Agent(entries[0].clone()), 40),
            4
        );
    }

    #[test]
    fn compact_agent_attention_prefers_custom_status() {
        let entry = AttentionPanelEntry::Agent(AgentPanelEntry {
            ws_idx: 0,
            tab_idx: 0,
            pane_id: crate::layout::PaneId::from_raw(1),
            primary_label: "axis".into(),
            primary_tab_label: None,
            agent_label: Some("pi".into()),
            state: AgentState::Working,
            seen: true,
            last_agent_state_change_seq: None,
            custom_status: Some("tests".into()),
            state_labels: std::collections::HashMap::new(),
            processes: Vec::new(),
            process_snapshot_complete: true,
            process_snapshot_authoritative: false,
        });

        assert_eq!(compact_attention_label(&entry, 30), "axis | tests");
    }

    #[test]
    fn compact_attention_preserves_status_when_workspace_label_is_long() {
        let entry = AttentionPanelEntry::Agent(AgentPanelEntry {
            ws_idx: 0,
            tab_idx: 0,
            pane_id: crate::layout::PaneId::from_raw(1),
            primary_label: "agent-persist".into(),
            primary_tab_label: None,
            agent_label: Some("pi".into()),
            state: AgentState::Working,
            seen: true,
            last_agent_state_change_seq: None,
            custom_status: None,
            state_labels: std::collections::HashMap::new(),
            processes: Vec::new(),
            process_snapshot_complete: true,
            process_snapshot_authoritative: false,
        });

        let label = compact_attention_label(&entry, 22);

        assert!(label.ends_with(" | working"), "{label}");
        assert!(display_width(&label) <= 22);
    }

    #[test]
    fn compact_attention_text_strips_terminal_controls() {
        let entry = AttentionPanelEntry::Explicit {
            item: crate::attention::AttentionItem {
                source: "ci\u{1b}[31m".into(),
                key: "unsafe".into(),
                title: "failed\nnext".into(),
                body: None,
                severity: crate::attention::AttentionSeverity::Critical,
                workspace_id: None,
                tab_id: None,
                pane_id: None,
                created_at_unix_ms: 1,
                updated_at_unix_ms: 1,
            },
            primary_label: "ci\u{1b}[31m".into(),
        };

        let label = compact_attention_label(&entry, 30);

        assert_eq!(label, "ci[31m | failednext");
        assert!(!label.chars().any(char::is_control));
    }

    #[test]
    fn compact_explicit_attention_never_drops_source() {
        let entry = AttentionPanelEntry::Explicit {
            item: crate::attention::AttentionItem {
                source: "ci".into(),
                key: "build".into(),
                title: "Build passed with warnings".into(),
                body: None,
                severity: crate::attention::AttentionSeverity::Warning,
                workspace_id: None,
                tab_id: None,
                pane_id: None,
                created_at_unix_ms: 1,
                updated_at_unix_ms: 1,
            },
            primary_label: "ci".into(),
        };

        let label = compact_attention_label(&entry, 18);

        assert!(label.starts_with("ci | "), "{label}");
        assert!(display_width(&label) <= 18);
    }

    #[test]
    fn collapsed_sidebar_uses_all_workspaces_agent_panel_order() {
        let mut app = crate::app::state::AppState::test_new();
        app.workspaces = vec![Workspace::test_new("one"), Workspace::test_new("two")];
        app.ensure_test_terminals();
        app.active = Some(0);
        app.selected = 0;
        app.agent_panel_sort = crate::app::state::AgentPanelSort::Priority;

        let set_state = |app: &mut crate::app::state::AppState, ws_idx: usize, state| {
            let pane = app.workspaces[ws_idx].tabs[0].root_pane;
            let terminal_id = app.workspaces[ws_idx].tabs[0].panes[&pane]
                .attached_terminal_id
                .clone();
            let terminal = app.terminals.get_mut(&terminal_id).unwrap();
            terminal.detected_agent = Some(Agent::Claude);
            terminal.state = state;
        };
        set_state(&mut app, 0, AgentState::Working);
        set_state(&mut app, 1, AgentState::Blocked);

        app.sidebar_collapsed = true;
        app.mobile_width_threshold = 1;
        crate::ui::compute_view(&mut app, Rect::new(0, 0, 30, 12));
        let area = app.view.sidebar_rect;
        let detail_area = app.view.attention_rect;
        let first_detail_y = detail_area.y;
        let mut terminal =
            Terminal::new(TestBackend::new(30, 12)).expect("test terminal should initialize");

        terminal
            .draw(|frame| render_sidebar_collapsed(&app, frame, area))
            .expect("collapsed sidebar should render");

        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(detail_area.x + 2, first_detail_y)].symbol(), "◉");
        assert_eq!(
            buffer[(detail_area.x + 2, first_detail_y)].style().fg,
            Some(app.palette.red)
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn all_workspaces_agent_panel_entries_use_live_root_runtime_cwd_for_workspace_label() {
        let unique = format!(
            "axis-agent-panel-runtime-cwd-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        let stale_cwd = root.join("issue-264-nix-support");
        let live_cwd = root.join("axis");
        std::fs::create_dir_all(stale_cwd.join(".git")).unwrap();
        std::fs::create_dir_all(live_cwd.join(".git")).unwrap();

        let mut app = crate::app::state::AppState::test_new();
        let mut workspace = Workspace::test_new("stale-name");
        workspace.custom_name = None;
        workspace.identity_cwd = stale_cwd.clone();
        let pane = workspace.tabs[0].root_pane;

        app.workspaces = vec![workspace];
        app.ensure_test_terminals();
        let terminal_id = app.workspaces[0].tabs[0].panes[&pane]
            .attached_terminal_id
            .clone();
        let terminal = app.terminals.get_mut(&terminal_id).unwrap();
        terminal.cwd = stale_cwd;
        terminal.detected_agent = Some(Agent::Pi);
        app.active = Some(0);
        app.selected = 0;

        let (events, _) = tokio::sync::mpsc::channel(4);
        let runtime = crate::terminal::TerminalRuntime::spawn(
            pane,
            24,
            80,
            live_cwd.clone(),
            0,
            crate::terminal_theme::TerminalTheme::default(),
            crate::pane::PaneShellConfig::new("/bin/sh", crate::config::ShellModeConfig::NonLogin),
            &crate::pane::PaneLaunchEnv::default(),
            events,
            std::sync::Arc::new(tokio::sync::Notify::new()),
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        )
        .unwrap();

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while runtime.cwd() != Some(live_cwd.clone()) && std::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }

        let mut runtime_registry = TerminalRuntimeRegistry::new();
        runtime_registry.insert(terminal_id, runtime);
        let entries = agent_panel_entries_from(&app, &runtime_registry);
        let primary_label = entries[0].primary_label.clone();

        for (_, runtime) in runtime_registry.drain() {
            runtime.shutdown();
        }
        let _ = std::fs::remove_dir_all(root);

        assert_eq!(primary_label, "axis");
    }

    #[test]
    fn all_workspaces_agent_panel_entries_prefer_agent_names_for_agent_identity() {
        let mut app = crate::app::state::AppState::test_new();
        let workspace = Workspace::test_new("bridge");
        let first_pane = workspace.tabs[0].root_pane;

        app.workspaces = vec![workspace];
        app.ensure_test_terminals();
        let first_terminal_id = app.workspaces[0].tabs[0].panes[&first_pane]
            .attached_terminal_id
            .clone();
        app.terminals
            .get_mut(&first_terminal_id)
            .unwrap()
            .detected_agent = Some(Agent::Pi);
        app.terminals
            .get_mut(&first_terminal_id)
            .unwrap()
            .set_agent_name("planner".into());
        app.active = Some(0);
        app.selected = 0;

        let entries = agent_panel_entries(&app);
        assert_eq!(entries[0].primary_label, "bridge");
        assert_eq!(entries[0].agent_label.as_deref(), Some("planner"));
    }

    #[test]
    fn all_workspaces_primary_label_truncates_workspace_and_tab() {
        let entry = AgentPanelEntry {
            ws_idx: 0,
            tab_idx: 0,
            pane_id: crate::layout::PaneId::from_raw(1),
            primary_label: "agent-browser".into(),
            primary_tab_label: Some("test-escalation".into()),
            agent_label: Some("claude".into()),
            state: AgentState::Idle,
            seen: true,
            last_agent_state_change_seq: None,
            custom_status: None,
            state_labels: std::collections::HashMap::new(),
            processes: Vec::new(),
            process_snapshot_complete: true,
            process_snapshot_authoritative: false,
        };

        let label = format_agent_panel_primary_label(&entry, 18);

        assert_eq!(label, "agent-bro… · test…");
    }

    #[test]
    fn expanded_sidebar_sections_handle_tiny_heights() {
        let (ws_area, detail_area) = expanded_sidebar_sections(Rect::new(0, 0, 20, 5), 0.9);

        assert_eq!(ws_area, Rect::new(0, 0, 19, 3));
        assert_eq!(detail_area, Rect::new(0, 3, 19, 2));
    }

    #[test]
    fn sidebar_section_divider_is_hidden_for_tiny_heights() {
        let divider = sidebar_section_divider_rect(Rect::new(0, 0, 20, 5), 0.5);

        assert_eq!(divider, Rect::default());
    }

    #[test]
    fn grouped_child_label_keeps_custom_workspace_name() {
        assert_eq!(
            grouped_child_display_label("renamed issue", Some("worktree/issue-137"), true),
            "renamed issue"
        );
    }

    #[test]
    fn grouped_child_label_uses_short_branch_for_auto_named_workspace() {
        assert_eq!(
            grouped_child_display_label("axis-issue", Some("worktree/issue-137"), false),
            "issue-137"
        );
    }

    #[test]
    fn workspace_list_truncates_cjk_branch_without_panic() {
        let mut app = crate::app::state::AppState::test_new();
        let mut ws = Workspace::test_new("repo");
        ws.cached_git_branch = Some("feature/中文-分支-644".into());
        app.workspaces = vec![ws];
        app.active = Some(0);
        app.selected = 0;
        app.mode = Mode::Terminal;
        app.view.workspace_card_areas = vec![crate::app::state::WorkspaceCardArea {
            ws_idx: 0,
            rect: Rect::new(0, 1, 15, 2),
            indented: false,
        }];

        let mut terminal = Terminal::new(TestBackend::new(15, 6)).expect("test terminal");
        let runtimes = crate::terminal::TerminalRuntimeRegistry::new();

        terminal
            .draw(|frame| {
                render_workspace_list(&app, &runtimes, frame, Rect::new(0, 0, 15, 6), false)
            })
            .expect("workspace list should render");
    }

    fn workspace_with_worktree_space(
        name: &str,
        key: Option<&str>,
        checkout_key: &str,
    ) -> crate::workspace::Workspace {
        let mut ws = crate::workspace::Workspace::test_new(name);
        if let Some(key) = key {
            ws.worktree_space = Some(crate::workspace::WorktreeSpaceMembership {
                key: key.into(),
                label: "axis".into(),
                repo_root: std::path::PathBuf::from("/repo/axis"),
                checkout_path: std::path::PathBuf::from(checkout_key),
                is_linked_worktree: name != "main",
            });
        }
        ws
    }

    fn workspace_with_git_space(name: &str, key: &str) -> crate::workspace::Workspace {
        let mut ws = crate::workspace::Workspace::test_new(name);
        ws.cached_git_space = Some(crate::workspace::GitSpaceMetadata {
            key: key.into(),
            checkout_key: format!("/repo/{name}"),
            label: "axis".into(),
            repo_root: std::path::PathBuf::from(format!("/repo/{name}")),
            is_linked_worktree: false,
        });
        ws
    }

    #[test]
    fn parent_workspace_row_stays_clickable_when_grouped() {
        let mut app = AppState::test_new();
        app.workspaces = vec![
            workspace_with_worktree_space("main", Some("repo-key"), "/repo/axis"),
            workspace_with_worktree_space("issue", Some("repo-key"), "/repo/axis-issue"),
        ];

        let (cards, headers) = compute_workspace_list_areas(&app, Rect::new(0, 0, 30, 20));

        assert!(headers.is_empty());
        assert_eq!(cards[0].ws_idx, 0);
        assert!(!cards[0].indented);
        assert_eq!(cards[1].ws_idx, 1);
        assert!(cards[1].indented);
        assert_eq!(cards[1].rect.y, cards[0].rect.y + cards[0].rect.height + 1);
    }

    #[test]
    fn linked_only_worktree_members_do_not_form_parentless_group() {
        let mut app = AppState::test_new();
        app.workspaces = vec![
            workspace_with_worktree_space("issue", Some("repo-key"), "/repo/axis-issue"),
            workspace_with_worktree_space("review", Some("repo-key"), "/repo/axis-review"),
        ];

        let entries = workspace_list_entries(&app);

        assert_eq!(
            entries,
            vec![
                WorkspaceListEntry::Workspace {
                    ws_idx: 0,
                    indented: false
                },
                WorkspaceListEntry::Workspace {
                    ws_idx: 1,
                    indented: false
                },
            ]
        );
    }

    #[test]
    fn compact_space_group_scroll_offset_can_start_inside_group() {
        let mut app = AppState::test_new();
        app.workspaces = vec![
            workspace_with_worktree_space("main", Some("repo-key"), "/repo/axis"),
            workspace_with_worktree_space("one", Some("repo-key"), "/repo/axis-one"),
            workspace_with_worktree_space("two", Some("repo-key"), "/repo/axis-two"),
        ];
        let area = Rect::new(0, 0, 30, 20);
        app.workspace_scroll = normalized_workspace_scroll(&app, area, 2);

        let (cards, headers) = compute_workspace_list_areas(&app, area);

        assert!(headers.is_empty());
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].ws_idx, 2);
    }

    #[test]
    fn workspace_scroll_metrics_count_display_entries_not_raw_workspaces() {
        let mut app = AppState::test_new();
        app.workspaces = vec![
            workspace_with_worktree_space("main", Some("repo-key"), "/repo/axis"),
            workspace_with_worktree_space("issue", Some("repo-key"), "/repo/axis-issue"),
            Workspace::test_new("notes"),
        ];
        app.collapsed_space_keys.insert("repo-key".into());
        app.active = None;
        app.mode = Mode::Terminal;

        let ws_area = Rect::new(0, 0, 30, 6);
        let metrics = workspace_list_scroll_metrics(&app, ws_area);

        assert_eq!(metrics.viewport_rows, 1);
        assert_eq!(metrics.max_offset_from_bottom, 1);
        assert_eq!(metrics.offset_from_bottom, 1);
    }

    #[test]
    fn workspace_scroll_offset_applies_to_group_children() {
        let mut app = AppState::test_new();
        app.workspaces = vec![
            workspace_with_worktree_space("main", Some("repo-key"), "/repo/axis"),
            workspace_with_worktree_space("issue", Some("repo-key"), "/repo/axis-issue"),
            Workspace::test_new("notes"),
        ];
        app.collapsed_space_keys.insert("repo-key".into());
        app.active = None;
        app.mode = Mode::Terminal;
        app.workspace_scroll = 1;

        let (cards, headers) = compute_workspace_list_areas(&app, Rect::new(0, 0, 30, 12));

        assert!(headers.is_empty());
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].ws_idx, 2);
    }

    #[test]
    fn workspace_list_entries_group_multiple_workspaces_in_same_git_space() {
        let mut app = AppState::test_new();
        app.workspaces = vec![
            workspace_with_worktree_space("main", Some("repo-key"), "/repo/axis"),
            workspace_with_worktree_space("issue", Some("repo-key"), "/repo/axis-issue"),
        ];

        assert_eq!(
            workspace_list_entries(&app),
            vec![
                WorkspaceListEntry::Workspace {
                    ws_idx: 0,
                    indented: false,
                },
                WorkspaceListEntry::Workspace {
                    ws_idx: 1,
                    indented: true,
                },
            ]
        );
    }

    #[test]
    fn workspace_list_entries_group_non_contiguous_explicit_members() {
        let mut app = AppState::test_new();
        app.workspaces = vec![
            workspace_with_worktree_space("main", Some("repo-key"), "/repo/axis"),
            workspace_with_git_space("normal", "other-key"),
            workspace_with_worktree_space("issue", Some("repo-key"), "/repo/axis-issue"),
        ];

        assert_eq!(
            workspace_list_entries(&app),
            vec![
                WorkspaceListEntry::Workspace {
                    ws_idx: 0,
                    indented: false,
                },
                WorkspaceListEntry::Workspace {
                    ws_idx: 2,
                    indented: true,
                },
                WorkspaceListEntry::Workspace {
                    ws_idx: 1,
                    indented: false,
                },
            ]
        );
    }

    #[test]
    fn workspace_list_entries_do_not_group_normal_git_workspaces() {
        let mut app = AppState::test_new();
        app.workspaces = vec![
            workspace_with_git_space("one", "repo-key"),
            workspace_with_git_space("two", "repo-key"),
        ];

        assert_eq!(
            workspace_list_entries(&app),
            vec![
                WorkspaceListEntry::Workspace {
                    ws_idx: 0,
                    indented: false,
                },
                WorkspaceListEntry::Workspace {
                    ws_idx: 1,
                    indented: false,
                },
            ]
        );
    }

    #[test]
    fn workspace_list_entries_do_not_auto_attach_normal_git_workspace_to_group() {
        let mut app = AppState::test_new();
        app.workspaces = vec![
            workspace_with_worktree_space("main", Some("repo-key"), "/repo/axis"),
            workspace_with_git_space("scratch", "repo-key"),
            workspace_with_worktree_space("issue", Some("repo-key"), "/repo/axis-issue"),
        ];

        assert_eq!(
            workspace_list_entries(&app),
            vec![
                WorkspaceListEntry::Workspace {
                    ws_idx: 0,
                    indented: false,
                },
                WorkspaceListEntry::Workspace {
                    ws_idx: 2,
                    indented: true,
                },
                WorkspaceListEntry::Workspace {
                    ws_idx: 1,
                    indented: false,
                },
            ]
        );
    }

    #[test]
    fn workspace_list_entries_leave_single_git_and_non_git_workspaces_flat() {
        let mut app = AppState::test_new();
        app.workspaces = vec![
            workspace_with_git_space("one", "repo-key"),
            workspace_with_worktree_space("notes", None, "/notes"),
        ];

        assert_eq!(
            workspace_list_entries(&app),
            vec![
                WorkspaceListEntry::Workspace {
                    ws_idx: 0,
                    indented: false,
                },
                WorkspaceListEntry::Workspace {
                    ws_idx: 1,
                    indented: false,
                },
            ]
        );
    }

    #[test]
    fn collapsed_group_hides_inactive_children_but_keeps_active_visible() {
        let mut app = AppState::test_new();
        app.workspaces = vec![
            workspace_with_worktree_space("main", Some("repo-key"), "/repo/axis"),
            workspace_with_worktree_space("issue", Some("repo-key"), "/repo/axis-issue"),
        ];
        app.active = Some(1);
        app.mode = Mode::Terminal;
        app.collapsed_space_keys.insert("repo-key".into());

        assert_eq!(
            workspace_list_entries(&app),
            vec![
                WorkspaceListEntry::Workspace {
                    ws_idx: 0,
                    indented: false,
                },
                WorkspaceListEntry::Workspace {
                    ws_idx: 1,
                    indented: true,
                },
            ]
        );

        app.active = None;
        app.mode = Mode::Terminal;
        assert_eq!(
            workspace_list_entries(&app),
            vec![WorkspaceListEntry::Workspace {
                ws_idx: 0,
                indented: false,
            }]
        );
    }

    #[test]
    fn collapsed_group_keeps_selected_child_visible_in_navigate_mode() {
        let mut app = AppState::test_new();
        app.workspaces = vec![
            workspace_with_worktree_space("main", Some("repo-key"), "/repo/axis"),
            workspace_with_worktree_space("issue", Some("repo-key"), "/repo/axis-issue"),
        ];
        app.mode = Mode::Navigate;
        app.selected = 1;
        app.active = Some(1);
        app.collapsed_space_keys.insert("repo-key".into());

        assert_eq!(
            workspace_list_entries(&app),
            vec![
                WorkspaceListEntry::Workspace {
                    ws_idx: 0,
                    indented: false,
                },
                WorkspaceListEntry::Workspace {
                    ws_idx: 1,
                    indented: true,
                },
            ]
        );
    }
}
