mod lifecycle_runtime;

use std::path::PathBuf;

use crate::api::schema::{
    EventData, EventEnvelope, EventKind, ResponseResult, WorkspaceCandidatesParams,
    WorkspaceCreateParams, WorkspaceMoveParams, WorkspaceRenameParams, WorkspaceTarget,
};
use crate::app::App;

use super::responses::{encode_error, encode_success};

pub(crate) struct WorkspaceCreated {
    pub(crate) workspace: crate::api::schema::WorkspaceInfo,
    pub(crate) tab: crate::api::schema::TabInfo,
    pub(crate) root_pane: crate::api::schema::PaneInfo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkspaceFocusError {
    NotFound,
    CollectionClaimed,
}

impl App {
    pub(super) fn handle_workspace_list(&mut self, id: String) -> String {
        encode_success(
            id,
            ResponseResult::WorkspaceList {
                workspaces: self.link_workspace_list(),
            },
        )
    }

    pub(super) fn handle_workspace_candidates(
        &mut self,
        id: String,
        params: WorkspaceCandidatesParams,
    ) -> String {
        match self.link_workspace_candidates(params) {
            Ok(candidates) => {
                encode_success(id, ResponseResult::WorkspaceCandidates { candidates })
            }
            Err(error) => encode_error(id, &error.code, error.message),
        }
    }

    pub(super) fn handle_workspace_get(&mut self, id: String, target: WorkspaceTarget) -> String {
        match self.link_workspace_get(&target.workspace_id) {
            Ok(workspace) => encode_success(id, ResponseResult::WorkspaceInfo { workspace }),
            Err(error) => encode_error(id, &error.code, error.message),
        }
    }

    pub(super) fn handle_workspace_create(
        &mut self,
        id: String,
        params: WorkspaceCreateParams,
    ) -> String {
        match self.link_workspace_create(params) {
            Ok(created) => encode_success(
                id,
                ResponseResult::WorkspaceCreated {
                    workspace: created.workspace,
                    tab: created.tab,
                    root_pane: created.root_pane,
                },
            ),
            Err(error) => encode_error(id, &error.code, error.message),
        }
    }

    pub(crate) fn focus_workspace_by_id(
        &mut self,
        workspace_id: &str,
    ) -> Result<usize, WorkspaceFocusError> {
        let index = self
            .parse_workspace_id(workspace_id)
            .filter(|&index| self.state.workspaces.get(index).is_some())
            .ok_or(WorkspaceFocusError::NotFound)?;
        let workspace_id = self.state.workspaces[index].id.clone();
        if !self.renew_workspace_lifecycle(&workspace_id, unix_now(), "workspace_focus") {
            return Err(WorkspaceFocusError::CollectionClaimed);
        }
        self.state.switch_workspace(index);
        Ok(index)
    }

    pub(super) fn handle_workspace_focus(&mut self, id: String, target: WorkspaceTarget) -> String {
        match self.link_workspace_focus(&target.workspace_id) {
            Ok(workspace) => encode_success(id, ResponseResult::WorkspaceInfo { workspace }),
            Err(error) => encode_error(id, &error.code, error.message),
        }
    }

    pub(super) fn handle_workspace_rename(
        &mut self,
        id: String,
        params: WorkspaceRenameParams,
    ) -> String {
        match self.link_workspace_rename(&params.workspace_id, params.label) {
            Ok(workspace) => encode_success(id, ResponseResult::WorkspaceInfo { workspace }),
            Err(error) => encode_error(id, &error.code, error.message),
        }
    }

    pub(super) fn handle_workspace_move(
        &mut self,
        id: String,
        params: WorkspaceMoveParams,
    ) -> String {
        match self.link_workspace_move(&params.workspace_id, params.insert_index) {
            Ok(workspaces) => encode_success(id, ResponseResult::WorkspaceList { workspaces }),
            Err(error) => encode_error(id, &error.code, error.message),
        }
    }

    pub(super) fn handle_workspace_resources(
        &mut self,
        id: String,
        target: WorkspaceTarget,
    ) -> String {
        match self.link_workspace_resources(&target.workspace_id) {
            Ok(resources) => encode_success(id, ResponseResult::WorkspaceResources { resources }),
            Err(error) => encode_error(id, &error.code, error.message),
        }
    }

    pub(super) fn handle_workspace_pin(
        &mut self,
        id: String,
        target: WorkspaceTarget,
        pinned: bool,
    ) -> String {
        match self.link_workspace_pin(&target.workspace_id, pinned) {
            Ok(resources) => encode_success(id, ResponseResult::WorkspaceResources { resources }),
            Err(error) => encode_error(id, &error.code, error.message),
        }
    }

    pub(super) fn handle_workspace_extend(
        &mut self,
        id: String,
        params: crate::api::schema::WorkspaceExtendParams,
    ) -> String {
        match self.link_workspace_extend(&params.workspace_id, params.seconds) {
            Ok(resources) => encode_success(id, ResponseResult::WorkspaceResources { resources }),
            Err(error) => encode_error(id, &error.code, error.message),
        }
    }

    pub(super) fn handle_workspace_collect(
        &mut self,
        id: String,
        target: WorkspaceTarget,
    ) -> String {
        match self.link_workspace_collect(&target.workspace_id) {
            Ok(()) => encode_success(id, ResponseResult::Ok {}),
            Err(error) => encode_error(id, &error.code, error.message),
        }
    }

    pub(super) fn handle_workspace_stop(&mut self, id: String, target: WorkspaceTarget) -> String {
        match self.link_workspace_stop(&target.workspace_id) {
            Ok(()) => encode_success(id, ResponseResult::Ok {}),
            Err(error) => encode_error(id, &error.code, error.message),
        }
    }

    pub(super) fn handle_workspace_close(&mut self, id: String, target: WorkspaceTarget) -> String {
        match self.link_workspace_close(&target.workspace_id) {
            Ok(()) => encode_success(id, ResponseResult::Ok {}),
            Err(error) => encode_error(id, &error.code, error.message),
        }
    }

    pub(crate) fn link_workspace_candidates(
        &self,
        params: WorkspaceCandidatesParams,
    ) -> Result<Vec<crate::api::schema::WorkspaceCandidate>, crate::api::schema::ErrorBody> {
        crate::workspace_discovery::discover(params)
            .map_err(|message| link_error("invalid_request", message))
    }

    pub(crate) fn link_workspace_list(&self) -> Vec<crate::api::schema::WorkspaceInfo> {
        self.workspace_list_info()
    }

    pub(crate) fn link_workspace_get(
        &self,
        workspace_id: &str,
    ) -> Result<crate::api::schema::WorkspaceInfo, crate::api::schema::ErrorBody> {
        let index = self.link_workspace_index(workspace_id)?;
        Ok(self.workspace_info(index))
    }

    pub(crate) fn link_workspace_create(
        &mut self,
        params: WorkspaceCreateParams,
    ) -> Result<WorkspaceCreated, crate::api::schema::ErrorBody> {
        let cwd = params.cwd.map(PathBuf::from).unwrap_or_else(|| {
            let follow_cwd = self.workspace_creation_source().and_then(|ws_idx| {
                self.focused_pane_cwd_in_workspace(ws_idx)
                    .or_else(|| self.seed_cwd_from_workspace(ws_idx))
            });
            self.resolve_new_terminal_cwd(follow_cwd)
        });
        let extra_env = super::env::normalize_launch_env(params.env)
            .map_err(|(code, message)| link_error(&code, message))?;
        let index = self
            .create_workspace_with_launch_env(cwd, params.focus, extra_env)
            .map_err(|err| link_error("workspace_create_failed", err.to_string()))?;
        if let Some(label) = params.label {
            if let Some(workspace) = self.state.workspaces.get_mut(index) {
                workspace.set_custom_name(label);
                crate::logging::workspace_renamed(&workspace.id);
            }
        }
        self.emit_workspace_open_events(index);
        Ok(WorkspaceCreated {
            workspace: self.workspace_info(index),
            tab: self.tab_info(index, 0).ok_or_else(|| {
                link_error("workspace_create_failed", "created workspace has no tab")
            })?,
            root_pane: self.root_pane_info(index, 0).ok_or_else(|| {
                link_error(
                    "workspace_create_failed",
                    "created workspace has no root pane",
                )
            })?,
        })
    }

    pub(crate) fn link_workspace_focus(
        &mut self,
        workspace_id: &str,
    ) -> Result<crate::api::schema::WorkspaceInfo, crate::api::schema::ErrorBody> {
        let index = self
            .focus_workspace_by_id(workspace_id)
            .map_err(|error| match error {
                WorkspaceFocusError::NotFound => workspace_missing(workspace_id),
                WorkspaceFocusError::CollectionClaimed => link_error(
                    "workspace_collection_claimed",
                    "workspace collection has already started",
                ),
            })?;
        Ok(self.workspace_info(index))
    }

    pub(crate) fn link_workspace_rename(
        &mut self,
        workspace_id: &str,
        label: String,
    ) -> Result<crate::api::schema::WorkspaceInfo, crate::api::schema::ErrorBody> {
        let index = self.link_workspace_index(workspace_id)?;
        let workspace = &mut self.state.workspaces[index];
        workspace.set_custom_name(label.clone());
        crate::logging::workspace_renamed(&workspace.id);
        self.schedule_session_save();
        self.emit_event(EventEnvelope {
            event: EventKind::WorkspaceRenamed,
            data: EventData::WorkspaceRenamed {
                workspace_id: self.public_workspace_id(index),
                label,
            },
        });
        Ok(self.workspace_info(index))
    }

    pub(crate) fn link_workspace_move(
        &mut self,
        workspace_id: &str,
        insert_index: usize,
    ) -> Result<Vec<crate::api::schema::WorkspaceInfo>, crate::api::schema::ErrorBody> {
        let index = self.link_workspace_index(workspace_id)?;
        if insert_index > self.state.workspaces.len() {
            return Err(link_error(
                "workspace_move_failed",
                format!("insert_index {insert_index} is out of bounds"),
            ));
        }
        let public_id = self.public_workspace_id(index);
        let moved = self.state.move_workspace(index, insert_index);
        let workspaces = self.workspace_list_info();
        if moved {
            self.emit_event(EventEnvelope {
                event: EventKind::WorkspaceMoved,
                data: EventData::WorkspaceMoved {
                    workspace_id: public_id,
                    insert_index,
                    workspaces: workspaces.clone(),
                },
            });
        }
        Ok(workspaces)
    }

    pub(crate) fn link_workspace_resources(
        &self,
        workspace_id: &str,
    ) -> Result<crate::api::schema::WorkspaceResources, crate::api::schema::ErrorBody> {
        let index = self.link_workspace_index(workspace_id)?;
        let workspace_id = self.state.workspaces[index].id.clone();
        Ok(workspace_resources(&workspace_id))
    }

    pub(crate) fn link_workspace_pin(
        &mut self,
        workspace_id: &str,
        pinned: bool,
    ) -> Result<crate::api::schema::WorkspaceResources, crate::api::schema::ErrorBody> {
        let index = self.link_workspace_index(workspace_id)?;
        let workspace_id = self.state.workspaces[index].id.clone();
        if !self.cancel_workspace_collection(&workspace_id) {
            return Err(link_error(
                "workspace_collection_claimed",
                "workspace collection has already started",
            ));
        }
        crate::platform::set_workspace_pinned(&workspace_id, pinned);
        let now = unix_now();
        let _ = crate::workspace_lifecycle::state(&workspace_id, now);
        let before = crate::workspace_lifecycle::state(&workspace_id, now);
        let after = crate::workspace_lifecycle::update(&workspace_id, |state, policy| {
            state.pin(pinned, now, policy)
        });
        if before.phase != crate::workspace_lifecycle::LifecyclePhase::PreservedOrphan {
            self.clear_lifecycle_attention(&workspace_id);
        }
        if let Some(after) = after.filter(|after| *after != before) {
            self.emit_lifecycle_event(
                &workspace_id,
                before.phase,
                after,
                if pinned { "pin" } else { "unpin" },
            );
        }
        self.state.mark_session_dirty();
        self.emit_event(EventEnvelope {
            event: EventKind::WorkspacePinChanged,
            data: EventData::WorkspacePinChanged {
                workspace_id: workspace_id.clone(),
                pinned,
            },
        });
        Ok(workspace_resources(&workspace_id))
    }

    pub(crate) fn link_workspace_extend(
        &mut self,
        workspace_id: &str,
        seconds: u64,
    ) -> Result<crate::api::schema::WorkspaceResources, crate::api::schema::ErrorBody> {
        if seconds == 0 || seconds > crate::control_plane::MAX_EXTEND_SECONDS {
            return Err(link_error(
                "invalid_request",
                "seconds must be between 1 and 2592000",
            ));
        }
        let index = self.link_workspace_index(workspace_id)?;
        let workspace_id = self.state.workspaces[index].id.clone();
        if !self.cancel_workspace_collection(&workspace_id) {
            return Err(link_error(
                "workspace_collection_claimed",
                "workspace collection has already started",
            ));
        }
        let now = unix_now();
        let _ = crate::workspace_lifecycle::state(&workspace_id, now);
        let before = crate::workspace_lifecycle::state(&workspace_id, now);
        let after = crate::workspace_lifecycle::update(&workspace_id, |state, _| {
            state.extend(now, seconds)
        });
        if before.phase != crate::workspace_lifecycle::LifecyclePhase::PreservedOrphan {
            self.clear_lifecycle_attention(&workspace_id);
        }
        if let Some(after) = after.filter(|after| *after != before) {
            self.emit_lifecycle_event(&workspace_id, before.phase, after, "extend");
        }
        self.state.mark_session_dirty();
        Ok(workspace_resources(&workspace_id))
    }

    pub(crate) fn link_workspace_collect(
        &mut self,
        workspace_id: &str,
    ) -> Result<(), crate::api::schema::ErrorBody> {
        let index = self.link_workspace_index(workspace_id)?;
        let workspace_id = self.state.workspaces[index].id.clone();
        let workspace_cwd = self.state.workspaces[index].identity_cwd.clone();
        let now = unix_now();
        let lifecycle = crate::workspace_lifecycle::state(&workspace_id, now);
        if lifecycle.pinned {
            return Err(link_error(
                "workspace_pinned",
                "pinned workspace cannot be collected",
            ));
        }
        if lifecycle.phase != crate::workspace_lifecycle::LifecyclePhase::Eligible {
            return Err(link_error(
                "workspace_not_eligible",
                "workspace is not eligible for collection",
            ));
        }
        if let crate::workspace_lifecycle::GitPreservation::Preserve(reason) =
            crate::workspace_lifecycle::inspect_git_fresh(&workspace_cwd)
        {
            if let Some(state) = crate::workspace_lifecycle::update(&workspace_id, |state, _| {
                state.preserve(now, reason.clone())
            }) {
                self.emit_lifecycle_event(
                    &workspace_id,
                    lifecycle.phase,
                    state,
                    "manual_collect_preserved",
                );
            }
            self.raise_lifecycle_attention(&workspace_id, now, "Workspace preserved", &reason);
            return Err(link_error("workspace_preserved", reason));
        }
        if let Some(state) = crate::workspace_lifecycle::update(&workspace_id, |state, _| {
            state.phase = crate::workspace_lifecycle::LifecyclePhase::Collecting
        }) {
            self.emit_lifecycle_event(&workspace_id, lifecycle.phase, state, "manual_collect");
        }
        match crate::platform::stop_workspace(&workspace_id) {
            Ok(()) => {
                if let Some(state) =
                    crate::workspace_lifecycle::update(&workspace_id, |state, _| {
                        state.phase = crate::workspace_lifecycle::LifecyclePhase::Stopped;
                        state.deadline_unix = None;
                    })
                {
                    self.emit_lifecycle_event(
                        &workspace_id,
                        crate::workspace_lifecycle::LifecyclePhase::Collecting,
                        state,
                        "collected",
                    );
                }
                self.clear_lifecycle_attention(&workspace_id);
                Ok(())
            }
            Err(message) => {
                if let Some(state) =
                    crate::workspace_lifecycle::update(&workspace_id, |state, _| {
                        state.preserve(now, format!("collection failed: {message}"))
                    })
                {
                    self.emit_lifecycle_event(
                        &workspace_id,
                        crate::workspace_lifecycle::LifecyclePhase::Collecting,
                        state,
                        "collection_failed",
                    );
                }
                Err(link_error("resource_governance_unavailable", message))
            }
        }
    }

    pub(crate) fn link_workspace_stop(
        &mut self,
        workspace_id: &str,
    ) -> Result<(), crate::api::schema::ErrorBody> {
        let index = self.link_workspace_index(workspace_id)?;
        let workspace_id = self.state.workspaces[index].id.clone();
        let _ = self.cancel_workspace_collection(&workspace_id);
        crate::platform::stop_workspace(&workspace_id)
            .map_err(|message| link_error("resource_governance_unavailable", message))?;
        let before = crate::workspace_lifecycle::state(&workspace_id, unix_now());
        if let Some(stopped) = crate::workspace_lifecycle::update(&workspace_id, |state, _| {
            state.phase = crate::workspace_lifecycle::LifecyclePhase::Stopped;
            state.deadline_unix = None;
            state.preservation_reason = None;
        }) {
            self.emit_lifecycle_event(&workspace_id, before.phase, stopped, "explicit_stop");
        }
        self.clear_lifecycle_attention(&workspace_id);
        let resources = workspace_resources(&workspace_id);
        self.emit_event(EventEnvelope {
            event: EventKind::WorkspaceResourcesChanged,
            data: EventData::WorkspaceResourcesChanged {
                resources,
                action: "stopped".into(),
            },
        });
        Ok(())
    }

    pub(crate) fn link_workspace_close(
        &mut self,
        workspace_id: &str,
    ) -> Result<(), crate::api::schema::ErrorBody> {
        let index = self.link_workspace_index(workspace_id)?;
        let workspace_id = self.public_workspace_id(index);
        let workspace = self.workspace_info(index);
        let pane_ids = self.state.workspaces[index]
            .tabs
            .iter()
            .flat_map(|tab| tab.layout.pane_ids())
            .collect::<Vec<_>>();
        self.state.selected = index;
        self.state.close_selected_workspace();
        self.state.remove_plugin_pane_records(pane_ids);
        self.shutdown_detached_terminal_runtimes();
        self.emit_event(EventEnvelope {
            event: EventKind::WorkspaceClosed,
            data: EventData::WorkspaceClosed {
                workspace_id,
                workspace: Some(workspace),
            },
        });
        Ok(())
    }

    fn link_workspace_index(
        &self,
        workspace_id: &str,
    ) -> Result<usize, crate::api::schema::ErrorBody> {
        self.parse_workspace_id(workspace_id)
            .filter(|&index| self.state.workspaces.get(index).is_some())
            .ok_or_else(|| workspace_missing(workspace_id))
    }

    pub(crate) fn workspace_list_info(&self) -> Vec<crate::api::schema::WorkspaceInfo> {
        self.state
            .workspaces
            .iter()
            .enumerate()
            .map(|(idx, _)| self.workspace_info(idx))
            .collect()
    }
}

fn link_error(code: &str, message: impl Into<String>) -> crate::api::schema::ErrorBody {
    crate::api::schema::ErrorBody {
        code: code.into(),
        message: message.into(),
    }
}

fn workspace_missing(workspace_id: &str) -> crate::api::schema::ErrorBody {
    link_error(
        "workspace_not_found",
        format!("workspace {workspace_id} not found"),
    )
}

fn workspace_resources(workspace_id: &str) -> crate::api::schema::WorkspaceResources {
    let usage = crate::platform::workspace_resources(workspace_id);
    crate::api::schema::WorkspaceResources {
        workspace_id: workspace_id.into(),
        supported: usage.supported,
        measurement: usage.measurement,
        enforcement: usage.enforcement,
        stop: usage.stop,
        reason: usage.reason,
        placement_error: usage.placement_error,
        cgroup: usage.cgroup,
        cpu_usec: usage.cpu_usec,
        memory_bytes: usage.memory_bytes,
        process_count: usage.process_count,
        pane_count: usage.pane_count,
        sample_truncated: usage.sample_truncated,
        pinned: usage.pinned,
        lifecycle: crate::workspace_lifecycle::state(workspace_id, unix_now()),
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |value| value.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{api::schema::SuccessResponse, config::Config, workspace::Workspace};

    // `new_cwd = follow` must anchor on the focused pane for every creation
    // surface. Splits and tabs already do; a new workspace must follow the
    // focused pane too, not the source workspace's first-tab root pane.
    #[tokio::test]
    async fn workspace_create_follows_focused_pane_cwd_not_first_tab_root() {
        use super::super::test_support::{exiting_test_command, shutdown_test_runtimes};
        use crate::config::ShellModeConfig;

        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            true,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.default_shell = exiting_test_command().into();
        app.state.shell_mode = ShellModeConfig::NonLogin;
        app.state.workspaces = vec![Workspace::test_new("spaces")];
        app.state.active = Some(0);
        app.state.selected = 0;
        app.state.ensure_test_terminals();

        // Second tab becomes the focused pane, away from tab 1's root pane.
        let response = app.handle_tab_create(
            "tab".into(),
            crate::api::schema::TabCreateParams {
                workspace_id: None,
                cwd: None,
                focus: true,
                label: None,
                env: Default::default(),
            },
        );
        let _: SuccessResponse = serde_json::from_str(&response).unwrap();
        // Drop runtimes so cwd resolution deterministically uses cached state.
        shutdown_test_runtimes(&mut app);

        let focused_cwd = std::env::temp_dir().join(format!(
            "axis-ws-follow-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&focused_cwd).unwrap();
        let ws = &app.state.workspaces[0];
        let root_cwd = ws.identity_cwd.clone();
        let focused_pane = ws.focused_pane_id().unwrap();
        assert_ne!(focused_pane, ws.tabs[0].root_pane);
        let terminal_id = ws.terminal_id(focused_pane).cloned().unwrap();
        app.state.terminals.get_mut(&terminal_id).unwrap().cwd = focused_cwd.clone();

        let response = app.handle_workspace_create(
            "req".into(),
            WorkspaceCreateParams {
                cwd: None,
                focus: false,
                label: None,
                env: Default::default(),
            },
        );

        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        assert!(matches!(
            success.result,
            ResponseResult::WorkspaceCreated { .. }
        ));
        let created_cwd = &app.state.workspaces[1].identity_cwd;
        assert_eq!(
            crate::worktree::canonical_or_original(created_cwd),
            crate::worktree::canonical_or_original(&focused_cwd)
        );
        assert_ne!(
            crate::worktree::canonical_or_original(created_cwd),
            crate::worktree::canonical_or_original(&root_cwd)
        );
        shutdown_test_runtimes(&mut app);
        let _ = std::fs::remove_dir_all(&focused_cwd);
    }

    fn app_with_linked_worktree() -> App {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            true,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![Workspace::test_new("issue")];
        app.state.workspaces[0].worktree_space = Some(crate::workspace::WorktreeSpaceMembership {
            key: "repo-key".into(),
            label: "axis".into(),
            repo_root: "/repo/axis".into(),
            checkout_path: "/repo/axis-issue".into(),
            is_linked_worktree: true,
        });
        app
    }

    #[test]
    fn api_workspace_pin_persists_and_emits_event() {
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(&Config::default(), true, None, api_rx, event_hub.clone());
        app.state.workspaces = vec![Workspace::test_new("pin-test")];
        let workspace_id = app.state.workspaces[0].id.clone();

        let response = app.handle_workspace_pin(
            "req".into(),
            WorkspaceTarget {
                workspace_id: workspace_id.clone(),
            },
            true,
        );

        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(success.id, "req");
        assert!(crate::platform::workspace_resource_state(&workspace_id).0);
        assert!(app.state.session_dirty);
        assert!(event_hub.events_after(0).iter().any(|(_, event)| matches!(
            &event.data,
            EventData::WorkspacePinChanged { workspace_id: id, pinned: true } if id == &workspace_id
        )));
        crate::platform::set_workspace_pinned(&workspace_id, false);
    }

    #[test]
    fn claimed_collection_refuses_pin_extend_and_focus_mutations() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            true,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![Workspace::test_new("claimed")];
        let workspace_id = app.state.workspaces[0].id.clone();
        let now = unix_now();
        let expected = crate::workspace_lifecycle::WorkspaceLifecycle {
            phase: crate::workspace_lifecycle::LifecyclePhase::Collecting,
            last_activity_unix: now,
            deadline_unix: Some(now),
            pinned: false,
            explicit_pin: None,
            preservation_reason: None,
            retry_count: 0,
        };
        crate::workspace_lifecycle::restore(&workspace_id, expected.clone());
        let permit = std::sync::Arc::new(crate::workspace_lifecycle::CollectionPermit::pending());
        assert!(crate::workspace_lifecycle::claim_collection(
            &workspace_id,
            &permit,
            &expected,
            now,
        ));
        app.workspace_collections_in_flight
            .insert(workspace_id.clone(), permit);
        let target = WorkspaceTarget {
            workspace_id: workspace_id.clone(),
        };

        for response in [
            app.handle_workspace_pin("pin".into(), target.clone(), true),
            app.handle_workspace_extend(
                "extend".into(),
                crate::api::schema::WorkspaceExtendParams {
                    workspace_id: workspace_id.clone(),
                    seconds: 60,
                },
            ),
            app.handle_workspace_focus("focus".into(), target),
        ] {
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&response).unwrap()["error"]["code"],
                "workspace_collection_claimed"
            );
        }
        assert_eq!(
            crate::workspace_lifecycle::state(&workspace_id, now),
            expected
        );
        crate::workspace_lifecycle::remove(&workspace_id);
    }

    #[test]
    fn api_workspace_close_closes_linked_worktree_workspace_only() {
        let mut app = app_with_linked_worktree();

        let response = app.handle_workspace_close(
            "req".into(),
            WorkspaceTarget {
                workspace_id: app.state.workspaces[0].id.clone(),
            },
        );

        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(success.id, "req");
        assert_eq!(app.state.request_remove_linked_worktree, None);
        assert!(app.state.workspaces.is_empty());
    }

    #[test]
    fn api_workspace_close_event_includes_final_worktree_snapshot() {
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(&Config::default(), true, None, api_rx, event_hub.clone());
        app.state.workspaces = app_with_linked_worktree().state.workspaces;
        let workspace_id = app.state.workspaces[0].id.clone();

        let response = app.handle_workspace_close(
            "req".into(),
            WorkspaceTarget {
                workspace_id: workspace_id.clone(),
            },
        );

        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(success.id, "req");
        let events = event_hub.events_after(0);
        assert!(events.iter().any(|(_, event)| {
            matches!(
                &event.data,
                EventData::WorkspaceClosed {
                    workspace_id: closed_id,
                    workspace: Some(workspace),
                } if closed_id == &workspace_id
                    && workspace
                        .worktree
                        .as_ref()
                        .is_some_and(|worktree| worktree.is_linked_worktree)
            )
        }));
    }

    #[test]
    fn api_workspace_move_reorders_workspaces() {
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(&Config::default(), true, None, api_rx, event_hub.clone());
        app.state.workspaces = vec![
            Workspace::test_new("one"),
            Workspace::test_new("two"),
            Workspace::test_new("three"),
        ];
        app.state.active = Some(0);
        app.state.selected = 0;
        let moved_id = app.public_workspace_id(0);

        let response = app.handle_workspace_move(
            "req".into(),
            WorkspaceMoveParams {
                workspace_id: moved_id.clone(),
                insert_index: 3,
            },
        );

        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        let ResponseResult::WorkspaceList { workspaces } = success.result else {
            panic!("expected workspace list");
        };
        assert_eq!(workspaces[2].workspace_id, moved_id);
        assert_eq!(app.state.workspaces[2].display_name(), "one");
        let events = event_hub.events_after(0);
        assert!(events.iter().any(|(_, event)| {
            matches!(
                &event.data,
                EventData::WorkspaceMoved {
                    workspace_id,
                    insert_index: 3,
                    workspaces,
                } if workspace_id == &moved_id
                    && workspaces[2].workspace_id == moved_id
            )
        }));
    }

    #[test]
    fn workspace_get_is_read_only_and_pane_creation_renews_activity() {
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(&Config::default(), true, None, api_rx, event_hub);
        app.state.workspaces = vec![Workspace::test_new("activity")];
        app.state.ensure_test_terminals();
        let workspace_id = app.state.workspaces[0].id.clone();
        let warning = crate::workspace_lifecycle::WorkspaceLifecycle {
            phase: crate::workspace_lifecycle::LifecyclePhase::Warning,
            last_activity_unix: 1,
            deadline_unix: Some(2),
            pinned: false,
            explicit_pin: None,
            preservation_reason: None,
            retry_count: 0,
        };
        crate::workspace_lifecycle::restore(&workspace_id, warning.clone());
        let _ = app.handle_workspace_get(
            "get".into(),
            WorkspaceTarget {
                workspace_id: workspace_id.clone(),
            },
        );
        assert_eq!(
            crate::workspace_lifecycle::state(&workspace_id, unix_now()).phase,
            crate::workspace_lifecycle::LifecyclePhase::Warning
        );

        crate::workspace_lifecycle::restore(&workspace_id, warning);
        let pane = app
            .pane_info(0, app.state.workspaces[0].tabs[0].root_pane)
            .unwrap();
        app.emit_event(EventEnvelope {
            event: EventKind::PaneCreated,
            data: EventData::PaneCreated { pane },
        });
        assert_eq!(
            crate::workspace_lifecycle::state(&workspace_id, unix_now()).phase,
            crate::workspace_lifecycle::LifecyclePhase::Active
        );
        crate::workspace_lifecycle::remove(&workspace_id);
    }

    #[test]
    fn preserved_orphan_tick_is_stable_with_lifecycle_enabled_or_disabled() {
        for enabled in [true, false] {
            let _policy = crate::platform::ResourcePolicyTestGuard::set(
                crate::config::ResourcePolicyConfig {
                    enabled,
                    ..Default::default()
                },
            );
            let event_hub = crate::api::EventHub::default();
            let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
            let mut app = App::new(&Config::default(), true, None, api_rx, event_hub.clone());
            app.state.workspaces = vec![Workspace::test_new(if enabled {
                "enabled-orphan"
            } else {
                "disabled-orphan"
            })];
            let workspace_id = app.state.workspaces[0].id.clone();
            let mut orphan = crate::workspace_lifecycle::WorkspaceLifecycle::new(
                1,
                crate::workspace_lifecycle::LifecyclePolicy::default(),
            );
            orphan.preserve_populated_orphan();
            crate::workspace_lifecycle::restore(&workspace_id, orphan.clone());

            assert!(app.tick_workspace_lifecycle(100));
            assert!(app.tick_workspace_lifecycle(200));
            assert_eq!(
                crate::workspace_lifecycle::state(&workspace_id, 200),
                orphan
            );
            assert!(!event_hub.events_after(0).iter().any(|(_, event)| matches!(
                event.data,
                EventData::WorkspaceLifecycleChanged { .. }
            )));
            let attention = app
                .state
                .attention
                .list()
                .into_iter()
                .find(|item| item.source == "workspace_lifecycle" && item.key == workspace_id)
                .expect("orphan attention");
            assert_eq!(attention.title, "Populated orphan requires explicit stop");
            let body = attention.body.expect("orphan attention body");
            assert!(body.contains("never be collected automatically"));
            assert!(!body.contains("pin") && !body.contains("extend"));
            assert!(event_hub.events_after(0).iter().any(|(_, event)| matches!(
                event.data,
                EventData::AttentionRaised { .. } | EventData::AttentionUpdated { .. }
            )));
            crate::workspace_lifecycle::remove(&workspace_id);
        }
    }

    #[test]
    fn overdue_lifecycle_tick_emits_every_transition_in_order() {
        let _policy =
            crate::platform::ResourcePolicyTestGuard::set(crate::config::ResourcePolicyConfig {
                enabled: true,
                ..Default::default()
            });
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(&Config::default(), true, None, api_rx, event_hub.clone());
        app.state.workspaces = vec![Workspace::test_new("overdue-events")];
        let workspace_id = app.state.workspaces[0].id.clone();
        let repo = std::env::temp_dir().join(format!(
            "axis-overdue-events-{}-{workspace_id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(&repo).unwrap();
        assert!(std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["init", "-q"])
            .status()
            .unwrap()
            .success());
        std::fs::write(repo.join("sentinel"), "preserve").unwrap();
        app.state.workspaces[0].identity_cwd = repo.clone();
        crate::workspace_lifecycle::restore(
            &workspace_id,
            crate::workspace_lifecycle::WorkspaceLifecycle::new(
                1,
                crate::workspace_lifecycle::LifecyclePolicy {
                    idle_seconds: 1,
                    warning_seconds: 1,
                },
            ),
        );

        assert!(
            app.tick_workspace_lifecycle(crate::workspace_lifecycle::DEFAULT_WARNING_SECONDS + 10)
        );
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let result = loop {
            if let Ok(result) = app.event_rx.try_recv() {
                break result;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "background collection result"
            );
            std::thread::yield_now();
        };
        app.handle_internal_event(result);
        let transitions = event_hub
            .events_after(0)
            .into_iter()
            .filter_map(|(_, event)| match event.data {
                EventData::WorkspaceLifecycleChanged {
                    from, lifecycle, ..
                } => Some((from, lifecycle.phase)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(
            transitions,
            [
                (
                    crate::workspace_lifecycle::LifecyclePhase::Active,
                    crate::workspace_lifecycle::LifecyclePhase::Idle,
                ),
                (
                    crate::workspace_lifecycle::LifecyclePhase::Idle,
                    crate::workspace_lifecycle::LifecyclePhase::Warning,
                ),
                (
                    crate::workspace_lifecycle::LifecyclePhase::Warning,
                    crate::workspace_lifecycle::LifecyclePhase::Eligible,
                ),
                (
                    crate::workspace_lifecycle::LifecyclePhase::Eligible,
                    crate::workspace_lifecycle::LifecyclePhase::Collecting,
                ),
                (
                    crate::workspace_lifecycle::LifecyclePhase::Collecting,
                    crate::workspace_lifecycle::LifecyclePhase::Warning,
                ),
            ]
        );
        crate::workspace_lifecycle::remove(&workspace_id);
        std::fs::remove_dir_all(repo).unwrap();
    }

    #[test]
    fn async_collect_does_not_overwrite_a_concurrent_pin() {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            true,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![Workspace::test_new("async-collect")];
        let workspace_id = app.state.workspaces[0].id.clone();
        let repo = std::env::temp_dir().join(format!(
            "axis-async-collect-{}-{workspace_id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(&repo).unwrap();
        assert!(std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["init", "-q"])
            .status()
            .unwrap()
            .success());
        std::fs::write(repo.join("sentinel"), "survives").unwrap();
        app.state.workspaces[0].identity_cwd = repo.clone();
        let now = unix_now();
        crate::workspace_lifecycle::restore(
            &workspace_id,
            crate::workspace_lifecycle::WorkspaceLifecycle {
                phase: crate::workspace_lifecycle::LifecyclePhase::Eligible,
                last_activity_unix: now,
                deadline_unix: Some(now),
                pinned: false,
                explicit_pin: None,
                preservation_reason: None,
                retry_count: 0,
            },
        );
        let (respond_to, response_rx) = std::sync::mpsc::channel();
        let started = std::time::Instant::now();
        assert!(
            app.handle_api_request_message(crate::api::ApiRequestMessage {
                request: crate::api::schema::Request {
                    id: "collect".into(),
                    method: crate::api::schema::Method::WorkspaceCollect(WorkspaceTarget {
                        workspace_id: workspace_id.clone(),
                    }),
                },
                respond_to,
                response_written: None,
            })
        );
        assert!(started.elapsed() < std::time::Duration::from_millis(100));
        assert!(response_rx.try_recv().is_err());
        let _ = app.handle_workspace_pin(
            "pin".into(),
            WorkspaceTarget {
                workspace_id: workspace_id.clone(),
            },
            true,
        );

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            if let Ok(event) = app.event_rx.try_recv() {
                app.handle_internal_event(event);
                break;
            }
            assert!(std::time::Instant::now() < deadline, "collection result");
            std::thread::yield_now();
        }
        let response = response_rx
            .recv_timeout(std::time::Duration::from_secs(1))
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&response).unwrap()["error"]["code"],
            "workspace_collection_refused"
        );
        let lifecycle = crate::workspace_lifecycle::state(&workspace_id, unix_now());
        assert!(lifecycle.pinned);
        assert_eq!(
            lifecycle.phase,
            crate::workspace_lifecycle::LifecyclePhase::Active
        );
        assert_eq!(
            std::fs::read_to_string(repo.join("sentinel")).unwrap(),
            "survives"
        );
        crate::workspace_lifecycle::remove(&workspace_id);
        std::fs::remove_dir_all(repo).unwrap();
    }

    #[test]
    fn lifecycle_manual_actions_emit_events_and_preserve_dirty_files() {
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(&Config::default(), true, None, api_rx, event_hub.clone());
        app.state.workspaces = vec![Workspace::test_new("lifecycle-actions")];
        let workspace_id = app.state.workspaces[0].id.clone();
        let repo = std::env::temp_dir().join(format!(
            "axis-lifecycle-actions-{}-{workspace_id}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir_all(&repo).unwrap();
        assert!(std::process::Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["init", "-q"])
            .status()
            .unwrap()
            .success());
        std::fs::write(repo.join("sentinel"), "survives").unwrap();
        app.state.workspaces[0].identity_cwd = repo.clone();

        let now = unix_now();
        crate::workspace_lifecycle::restore(
            &workspace_id,
            crate::workspace_lifecycle::WorkspaceLifecycle {
                phase: crate::workspace_lifecycle::LifecyclePhase::Eligible,
                last_activity_unix: now,
                deadline_unix: Some(now),
                pinned: false,
                explicit_pin: None,
                preservation_reason: None,
                retry_count: 0,
            },
        );
        let target = WorkspaceTarget {
            workspace_id: workspace_id.clone(),
        };
        let response = app.handle_workspace_collect("collect".into(), target.clone());
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&response).unwrap()["error"]["code"],
            "workspace_preserved"
        );
        assert_eq!(
            std::fs::read_to_string(repo.join("sentinel")).unwrap(),
            "survives"
        );

        let _ = app.handle_workspace_pin("pin".into(), target.clone(), true);
        let _ = app.handle_workspace_pin("unpin".into(), target.clone(), false);
        let _ = app.handle_workspace_extend(
            "extend".into(),
            crate::api::schema::WorkspaceExtendParams {
                workspace_id: workspace_id.clone(),
                seconds: 60,
            },
        );

        let events = event_hub.events_after(0);
        assert!(events.iter().any(|(_, event)| matches!(
            &event.data,
            EventData::WorkspaceLifecycleChanged { reason, .. }
                if reason == "manual_collect_preserved"
        )));
        assert!(events.iter().any(|(_, event)| matches!(
            &event.data,
            EventData::AttentionRaised { item }
                if item.source == "workspace_lifecycle" && item.key == workspace_id
        )));
        for reason in ["pin", "unpin", "extend"] {
            assert!(
                events.iter().any(|(_, event)| matches!(
                    &event.data,
                    EventData::WorkspaceLifecycleChanged { reason: actual, .. } if actual == reason
                )),
                "missing lifecycle event sample for {reason}"
            );
        }
        std::fs::remove_dir_all(repo).unwrap();
        crate::workspace_lifecycle::remove(&workspace_id);
        crate::platform::set_workspace_pinned(&workspace_id, false);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn live_lifecycle_tick_collects_only_clean_owned_workspace() {
        if std::env::var_os("AXIS_LIVE_SYSTEMD_TEST").is_none() {
            eprintln!("skipped: set AXIS_LIVE_SYSTEMD_TEST=1 for live lifecycle integration");
            return;
        }
        let _policy =
            crate::platform::ResourcePolicyTestGuard::set(crate::config::ResourcePolicyConfig {
                enabled: true,
                ..Default::default()
            });

        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(&Config::default(), true, None, api_rx, event_hub.clone());
        app.state.workspaces = vec![Workspace::test_new("clean"), Workspace::test_new("dirty")];
        let clean_id = app.state.workspaces[0].id.clone();
        let dirty_id = app.state.workspaces[1].id.clone();
        let root = std::env::temp_dir().join(format!("axis-live-lifecycle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let init_repo = |name: &str| {
            let repo = root.join(name);
            let remote = root.join(format!("{name}.git"));
            std::fs::create_dir(&repo).unwrap();
            let git = |cwd: &std::path::Path, args: &[&str]| {
                assert!(std::process::Command::new("git")
                    .arg("-C")
                    .arg(cwd)
                    .args(args)
                    .status()
                    .unwrap()
                    .success());
            };
            git(&repo, &["init", "-q"]);
            git(&repo, &["config", "user.email", "axis@example.invalid"]);
            git(&repo, &["config", "user.name", "Axis Test"]);
            std::fs::write(repo.join("tracked"), "clean").unwrap();
            git(&repo, &["add", "tracked"]);
            git(&repo, &["commit", "-qm", "initial"]);
            assert!(std::process::Command::new("git")
                .args(["init", "--bare", "-q"])
                .arg(&remote)
                .status()
                .unwrap()
                .success());
            git(
                &repo,
                &["remote", "add", "origin", remote.to_str().unwrap()],
            );
            git(&repo, &["push", "-qu", "origin", "HEAD"]);
            repo
        };
        let clean_repo = init_repo("clean");
        let dirty_repo = init_repo("dirty");
        std::fs::write(dirty_repo.join("sentinel"), "survives").unwrap();
        let clean_sentinel = root.join("clean-sentinel");
        std::fs::write(&clean_sentinel, "survives").unwrap();
        app.state.workspaces[0].identity_cwd = clean_repo.clone();
        app.state.workspaces[1].identity_cwd = dirty_repo.clone();

        use portable_pty::{native_pty_system, CommandBuilder, PtySize};
        let spawn = |workspace_id: &str| {
            let mut command = CommandBuilder::new("/bin/sh");
            command.args(["-c", "sleep 120 & wait"]);
            crate::platform::prepare_pane(&mut command, workspace_id, "pane");
            let pair = native_pty_system()
                .openpty(PtySize {
                    rows: 2,
                    cols: 2,
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .unwrap();
            let child = pair.slave.spawn_command(command).unwrap();
            (pair, child)
        };
        let (_clean_pty, mut clean) = spawn(&clean_id);
        let (_dirty_pty, mut dirty) = spawn(&dirty_id);
        let mut foreign = std::process::Command::new("/bin/sleep")
            .arg("120")
            .spawn()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        if !crate::platform::workspace_resources(&clean_id).stop {
            let _ = clean.kill();
            let _ = dirty.kill();
            let _ = foreign.kill();
            let _ = clean.wait();
            let _ = dirty.wait();
            let _ = foreign.wait();
            let _ = std::fs::remove_dir_all(root);
            panic!("AXIS_LIVE_SYSTEMD_TEST requires delegated cgroup stop capability");
        }

        let now = unix_now();
        for id in [&clean_id, &dirty_id] {
            crate::workspace_lifecycle::restore(
                id,
                crate::workspace_lifecycle::WorkspaceLifecycle {
                    phase: crate::workspace_lifecycle::LifecyclePhase::Eligible,
                    last_activity_unix: now,
                    deadline_unix: Some(now),
                    pinned: false,
                    explicit_pin: None,
                    preservation_reason: None,
                    retry_count: 0,
                },
            );
        }
        assert!(app.tick_workspace_lifecycle(now));
        for _ in 0..100 {
            if clean.try_wait().unwrap().is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            clean.try_wait().unwrap().is_some(),
            "clean lifecycle {:?}, resources {:?}",
            crate::workspace_lifecycle::state(&clean_id, now),
            crate::platform::workspace_resources(&clean_id)
        );
        assert!(dirty.try_wait().unwrap().is_none());
        assert!(foreign.try_wait().unwrap().is_none());
        assert_eq!(std::fs::read_to_string(clean_sentinel).unwrap(), "survives");
        assert_eq!(
            std::fs::read_to_string(dirty_repo.join("sentinel")).unwrap(),
            "survives"
        );
        assert_eq!(
            crate::workspace_lifecycle::state(&clean_id, now).phase,
            crate::workspace_lifecycle::LifecyclePhase::Stopped
        );
        assert!(matches!(
            crate::workspace_lifecycle::state(&dirty_id, now).preservation_reason,
            Some(reason) if reason.contains("dirty or untracked")
        ));
        let events = event_hub.events_after(0);
        for reason in [
            "automatic_collect",
            "collected",
            "automatic_collect_preserved",
        ] {
            assert!(
                events.iter().any(|(_, event)| matches!(
                    &event.data,
                    EventData::WorkspaceLifecycleChanged { reason: actual, .. } if actual == reason
                )),
                "missing {reason} event"
            );
        }
        assert!(events.iter().any(|(_, event)| matches!(
            &event.data,
            EventData::AttentionRaised { item } if item.key == dirty_id
        )));

        let _ = dirty.kill();
        let _ = foreign.kill();
        let _ = dirty.wait();
        let _ = foreign.wait();
        for id in [&clean_id, &dirty_id] {
            crate::workspace_lifecycle::remove(id);
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn api_workspace_move_noop_does_not_emit_event() {
        let event_hub = crate::api::EventHub::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(&Config::default(), true, None, api_rx, event_hub.clone());
        app.state.workspaces = vec![Workspace::test_new("one"), Workspace::test_new("two")];
        let moved_id = app.public_workspace_id(0);

        let response = app.handle_workspace_move(
            "req".into(),
            WorkspaceMoveParams {
                workspace_id: moved_id.clone(),
                insert_index: 1,
            },
        );

        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        let ResponseResult::WorkspaceList { workspaces } = success.result else {
            panic!("expected workspace list");
        };
        assert_eq!(workspaces[0].workspace_id, moved_id);
        assert!(event_hub.events_after(0).is_empty());
    }
}
