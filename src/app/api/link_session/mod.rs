use crate::api::schema;
use crate::protocol::axis_link_v1::generated as link;

pub(crate) fn snapshot(value: schema::SessionSnapshot) -> link::ApiResultSessionSnapshot {
    link::ApiResultSessionSnapshot {
        version: Some(value.version),
        protocol: Some(value.protocol),
        focused_workspace_id: value.focused_workspace_id,
        focused_tab_id: value.focused_tab_id,
        focused_pane_id: value.focused_pane_id,
        workspaces: value.workspaces.into_iter().map(workspace).collect(),
        tabs: value.tabs.into_iter().map(tab).collect(),
        panes: value.panes.into_iter().map(pane).collect(),
        layouts: value.layouts.into_iter().map(layout).collect(),
        agents: value.agents.into_iter().map(agent).collect(),
    }
}

pub(crate) fn attention(value: schema::AttentionItem) -> link::ApiResultAttentionItem {
    link::ApiResultAttentionItem {
        body: value.body,
        created_at_unix_ms: Some(value.created_at_unix_ms),
        key: Some(value.key),
        pane_id: value.pane_id,
        severity: Some(attention_severity(value.severity)),
        source: Some(value.source),
        tab_id: value.tab_id,
        title: Some(value.title),
        updated_at_unix_ms: Some(value.updated_at_unix_ms),
        workspace_id: value.workspace_id,
    }
}

pub(crate) fn manifest(value: schema::AgentManifestInfo) -> link::ApiResultAgentManifestInfo {
    link::ApiResultAgentManifestInfo {
        active_version: value.active_version,
        agent: Some(value.agent),
        cached_remote_version: value.cached_remote_version,
        local_override_shadowing_remote: Some(value.local_override_shadowing_remote),
        remote_last_checked_unix: value.remote_last_checked_unix,
        remote_update_error: value.remote_update_error,
        remote_update_result: value.remote_update_result,
        source: Some(value.source),
        source_kind: Some(value.source_kind),
        warning: value.warning,
    }
}

pub(crate) fn workspace(value: schema::WorkspaceInfo) -> link::ApiResultWorkspaceInfo {
    link::ApiResultWorkspaceInfo {
        active_tab_id: Some(value.active_tab_id),
        agent_status: Some(agent_status(value.agent_status)),
        focused: Some(value.focused),
        label: Some(value.label),
        number: Some(value.number as u32),
        pane_count: Some(value.pane_count as u32),
        tab_count: Some(value.tab_count as u32),
        workspace_id: Some(value.workspace_id),
        worktree: value
            .worktree
            .map(|item| link::ApiResultWorkspaceWorktreeInfo {
                checkout_path: Some(item.checkout_path),
                is_linked_worktree: Some(item.is_linked_worktree),
                repo_key: Some(item.repo_key),
                repo_name: Some(item.repo_name),
                repo_root: Some(item.repo_root),
            }),
    }
}

pub(crate) fn tab(value: schema::TabInfo) -> link::ApiResultTabInfo {
    link::ApiResultTabInfo {
        agent_status: Some(agent_status(value.agent_status)),
        focused: Some(value.focused),
        label: Some(value.label),
        number: Some(value.number as u32),
        pane_count: Some(value.pane_count as u32),
        tab_id: Some(value.tab_id),
        workspace_id: Some(value.workspace_id),
    }
}

pub(crate) fn pane(value: schema::PaneInfo) -> link::ApiResultPaneInfo {
    link::ApiResultPaneInfo {
        agent: value.agent,
        agent_session: value.agent_session.map(agent_session),
        agent_status: Some(agent_status(value.agent_status)),
        custom_status: value.custom_status,
        cwd: value.cwd,
        display_agent: value.display_agent,
        focused: Some(value.focused),
        foreground_cwd: value.foreground_cwd,
        label: value.label,
        pane_id: Some(value.pane_id),
        revision: Some(value.revision),
        scroll: value.scroll.map(|item| link::ApiResultPaneScrollInfo {
            max_offset_from_bottom: Some(item.max_offset_from_bottom),
            offset_from_bottom: Some(item.offset_from_bottom),
            viewport_rows: Some(item.viewport_rows),
        }),
        state_labels: value.state_labels,
        tab_id: Some(value.tab_id),
        terminal_id: Some(value.terminal_id),
        title: value.title,
        workspace_id: Some(value.workspace_id),
    }
}

pub(crate) fn agent(value: schema::AgentInfo) -> link::ApiResultAgentInfo {
    link::ApiResultAgentInfo {
        agent: value.agent,
        agent_session: value.agent_session.map(agent_session),
        agent_status: Some(agent_status(value.agent_status)),
        custom_status: value.custom_status,
        cwd: value.cwd,
        display_agent: value.display_agent,
        focused: Some(value.focused),
        foreground_cwd: value.foreground_cwd,
        name: value.name,
        pane_id: Some(value.pane_id),
        revision: Some(value.revision),
        screen_detection_skipped: Some(value.screen_detection_skipped),
        state_labels: value.state_labels,
        tab_id: Some(value.tab_id),
        terminal_id: Some(value.terminal_id),
        title: value.title,
        workspace_id: Some(value.workspace_id),
    }
}

fn agent_session(value: schema::AgentSessionInfo) -> link::ApiResultAgentSessionInfo {
    link::ApiResultAgentSessionInfo {
        agent: Some(value.agent),
        kind: Some(match value.kind {
            crate::agent_resume::AgentSessionRefKind::Id => {
                link::ApiResultAgentSessionRefKind::Id as i32
            }
            crate::agent_resume::AgentSessionRefKind::Path => {
                link::ApiResultAgentSessionRefKind::Path as i32
            }
        }),
        source: Some(value.source),
        value: Some(value.value),
    }
}

pub(crate) fn layout(value: schema::PaneLayoutSnapshot) -> link::ApiResultPaneLayoutSnapshot {
    link::ApiResultPaneLayoutSnapshot {
        area: Some(rect(value.area)),
        focused_pane_id: Some(value.focused_pane_id),
        panes: value
            .panes
            .into_iter()
            .map(|item| link::ApiResultPaneLayoutPane {
                focused: Some(item.focused),
                pane_id: Some(item.pane_id),
                rect: Some(rect(item.rect)),
            })
            .collect(),
        splits: value
            .splits
            .into_iter()
            .map(|item| link::ApiResultPaneLayoutSplit {
                direction: Some(match item.direction {
                    schema::SplitDirection::Right => link::ApiResultSplitDirection::Right as i32,
                    schema::SplitDirection::Down => link::ApiResultSplitDirection::Down as i32,
                }),
                id: Some(item.id),
                ratio: Some(f64::from(item.ratio)),
                rect: Some(rect(item.rect)),
            })
            .collect(),
        tab_id: Some(value.tab_id),
        workspace_id: Some(value.workspace_id),
        zoomed: Some(value.zoomed),
    }
}

pub(crate) fn rect(value: schema::PaneLayoutRect) -> link::ApiResultPaneLayoutRect {
    link::ApiResultPaneLayoutRect {
        height: Some(value.height.into()),
        width: Some(value.width.into()),
        x: Some(value.x.into()),
        y: Some(value.y.into()),
    }
}

pub(crate) fn worktree(value: schema::WorktreeInfo) -> link::ApiResultWorktreeInfo {
    link::ApiResultWorktreeInfo {
        branch: value.branch,
        is_bare: Some(value.is_bare),
        is_detached: Some(value.is_detached),
        is_linked_worktree: Some(value.is_linked_worktree),
        is_prunable: Some(value.is_prunable),
        label: Some(value.label),
        open_workspace_id: value.open_workspace_id,
        path: Some(value.path),
    }
}

pub(crate) fn agent_status(value: schema::AgentStatus) -> i32 {
    (match value {
        schema::AgentStatus::Idle => link::ApiResultAgentStatus::Idle,
        schema::AgentStatus::Working => link::ApiResultAgentStatus::Working,
        schema::AgentStatus::Blocked => link::ApiResultAgentStatus::Blocked,
        schema::AgentStatus::Done => link::ApiResultAgentStatus::Done,
        schema::AgentStatus::Unknown => link::ApiResultAgentStatus::Unknown,
    }) as i32
}

pub(crate) fn attention_severity(value: schema::AttentionSeverity) -> i32 {
    (match value {
        schema::AttentionSeverity::Info => link::ApiResultAttentionSeverity::Info,
        schema::AttentionSeverity::Warning => link::ApiResultAttentionSeverity::Warning,
        schema::AttentionSeverity::Critical => link::ApiResultAttentionSeverity::Critical,
    }) as i32
}
