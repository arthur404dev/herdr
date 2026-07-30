use crate::api::schema::{ResponseResult, SessionSnapshot};
use crate::app::App;

use super::responses::encode_success;

#[path = "link_session/mod.rs"]
mod link_session;

impl App {
    pub(super) fn handle_session_snapshot(&mut self, id: String) -> String {
        encode_success(
            id,
            ResponseResult::SessionSnapshot {
                snapshot: Box::new(self.session_snapshot()),
            },
        )
    }

    pub(crate) fn link_ping(
        &self,
    ) -> crate::protocol::axis_link_v1::generated::ApiResultResponsePong {
        crate::protocol::axis_link_v1::generated::ApiResultResponsePong {
            capabilities: Some(
                crate::protocol::axis_link_v1::generated::ApiResultServerCapabilities {
                    live_handoff: Some(cfg!(unix)),
                    detached_server_daemon: Some(true),
                    methods: Vec::new(),
                },
            ),
            protocol: Some(crate::protocol::axis_link_v1::generated::PROTOCOL_MAJOR),
            version: Some(crate::build_info::version()),
        }
    }

    pub(crate) fn link_session_snapshot(
        &self,
    ) -> crate::protocol::axis_link_v1::generated::ApiResultResponseSessionSnapshot {
        crate::protocol::axis_link_v1::generated::ApiResultResponseSessionSnapshot {
            snapshot: Some(link_session::snapshot(self.session_snapshot())),
        }
    }

    pub(crate) fn link_agent_manifest_status(
        &mut self,
    ) -> crate::protocol::axis_link_v1::generated::ApiResultResponseAgentManifestStatus {
        self.state.refresh_agent_manifest_summaries();
        let status = crate::detect::manifest_update::load_status();
        crate::protocol::axis_link_v1::generated::ApiResultResponseAgentManifestStatus {
            last_check_unix: status.last_check_unix,
            last_result: status.last_result.clone(),
            manifests: self
                .state
                .agent_manifest_summaries
                .clone()
                .into_iter()
                .map(|summary| link_session::manifest(agent_manifest_info(summary, &status)))
                .collect(),
        }
    }

    pub(crate) fn link_reload_agent_manifests(
        &mut self,
    ) -> crate::protocol::axis_link_v1::generated::ApiResultResponseAgentManifestReload {
        let summaries = crate::detect::manifest::reload_manifests();
        self.state.agent_manifest_summaries = summaries.clone();
        let status = crate::detect::manifest_update::load_status();
        for runtime in self.terminal_runtimes.values() {
            runtime.reset_agent_detection();
        }
        crate::protocol::axis_link_v1::generated::ApiResultResponseAgentManifestReload {
            manifests: summaries
                .into_iter()
                .map(|summary| link_session::manifest(agent_manifest_info(summary, &status)))
                .collect(),
        }
    }

    pub(crate) fn link_attention_item(
        item: crate::api::schema::AttentionItem,
    ) -> crate::protocol::axis_link_v1::generated::ApiResultAttentionItem {
        link_session::attention(item)
    }

    pub(crate) fn link_workspace_info(
        item: crate::api::schema::WorkspaceInfo,
    ) -> crate::protocol::axis_link_v1::generated::ApiResultWorkspaceInfo {
        link_session::workspace(item)
    }

    pub(crate) fn link_tab_info(
        item: crate::api::schema::TabInfo,
    ) -> crate::protocol::axis_link_v1::generated::ApiResultTabInfo {
        link_session::tab(item)
    }

    pub(crate) fn link_pane_info(
        item: crate::api::schema::PaneInfo,
    ) -> crate::protocol::axis_link_v1::generated::ApiResultPaneInfo {
        link_session::pane(item)
    }

    pub(crate) fn link_agent_info(
        item: crate::api::schema::AgentInfo,
    ) -> crate::protocol::axis_link_v1::generated::ApiResultAgentInfo {
        link_session::agent(item)
    }

    pub(crate) fn link_layout(
        item: crate::api::schema::PaneLayoutSnapshot,
    ) -> crate::protocol::axis_link_v1::generated::ApiResultPaneLayoutSnapshot {
        link_session::layout(item)
    }

    pub(crate) fn link_worktree_info(
        item: crate::api::schema::WorktreeInfo,
    ) -> crate::protocol::axis_link_v1::generated::ApiResultWorktreeInfo {
        link_session::worktree(item)
    }

    fn session_snapshot(&self) -> SessionSnapshot {
        let focused_workspace_id = self
            .state
            .active
            .map(|ws_idx| self.public_workspace_id(ws_idx));
        let focused_tab_id = self.state.active.and_then(|ws_idx| {
            let ws = self.state.workspaces.get(ws_idx)?;
            self.public_tab_id(ws_idx, ws.active_tab)
        });
        let focused_pane_id = self.state.active.and_then(|ws_idx| {
            let ws = self.state.workspaces.get(ws_idx)?;
            self.public_pane_id(ws_idx, ws.focused_pane_id()?)
        });

        let mut workspaces = Vec::new();
        let mut tabs = Vec::new();
        let mut layouts = Vec::new();
        for (ws_idx, ws) in self.state.workspaces.iter().enumerate() {
            workspaces.push(self.workspace_info(ws_idx));
            for tab_idx in 0..ws.tabs.len() {
                if let Some(tab) = self.tab_info(ws_idx, tab_idx) {
                    tabs.push(tab);
                }
                if let Some(layout) = self.pane_layout_snapshot(ws_idx, tab_idx) {
                    layouts.push(layout);
                }
            }
        }

        SessionSnapshot {
            version: crate::build_info::version(),
            protocol: crate::protocol::axis_link_v1::generated::PROTOCOL_MAJOR,
            focused_workspace_id,
            focused_tab_id,
            focused_pane_id,
            workspaces,
            tabs,
            panes: self.collect_panes_for_workspace(None).unwrap_or_default(),
            layouts,
            agents: self.collect_agent_infos(),
        }
    }
}

fn agent_manifest_info(
    summary: crate::detect::manifest::AgentManifestSummary,
    update_status: &crate::detect::manifest_update::ManifestUpdateStatus,
) -> crate::api::schema::AgentManifestInfo {
    let remote = update_status.agent_status(summary.agent);
    crate::api::schema::AgentManifestInfo {
        agent: crate::detect::agent_label(summary.agent).to_string(),
        source: summary.active_source.label(),
        source_kind: summary.active_source.kind().to_string(),
        active_version: summary.active_version,
        cached_remote_version: summary.cached_remote_version,
        local_override_shadowing_remote: summary.local_override_shadowing_remote,
        remote_update_result: remote.as_ref().map(|status| status.last_result.clone()),
        remote_update_error: remote.as_ref().and_then(|status| status.last_error.clone()),
        remote_last_checked_unix: remote.and_then(|status| status.last_checked_unix),
        warning: summary.warning,
    }
}

#[cfg(test)]
mod tests {
    use crate::api::schema::{EmptyParams, Method, ResponseResult, SuccessResponse};
    use crate::{config::Config, workspace::Workspace};

    fn app_with_two_tabs() -> crate::app::App {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = crate::app::App::new(
            &Config::default(),
            true,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        let mut workspace = Workspace::test_new("snapshot");
        workspace.test_add_tab(None);
        app.state.workspaces = vec![workspace];
        app.state.ensure_test_terminals();
        app.state.active = Some(0);
        app
    }

    #[test]
    fn session_snapshot_bootstraps_runtime_resources() {
        let mut app = app_with_two_tabs();
        let response = app.handle_api_request(crate::api::schema::Request {
            id: "req_snapshot".into(),
            method: Method::SessionSnapshot(EmptyParams::default()),
        });

        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        let ResponseResult::SessionSnapshot { snapshot } = success.result else {
            panic!("expected session snapshot response");
        };
        assert_eq!(success.id, "req_snapshot");
        assert_eq!(snapshot.workspaces.len(), 1);
        assert_eq!(snapshot.tabs.len(), 2);
        assert_eq!(snapshot.panes.len(), 2);
        assert_eq!(snapshot.layouts.len(), 2);
        assert_eq!(
            snapshot.focused_workspace_id.as_deref(),
            Some(snapshot.workspaces[0].workspace_id.as_str())
        );
        assert_eq!(
            snapshot.focused_tab_id.as_deref(),
            Some(snapshot.tabs[0].tab_id.as_str())
        );
        assert_eq!(
            snapshot.focused_pane_id.as_deref(),
            Some(snapshot.panes[0].pane_id.as_str())
        );
    }
}
