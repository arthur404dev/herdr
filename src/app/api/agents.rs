use bytes::Bytes;

use crate::api::schema::{
    AgentInfo, AgentReadParams, AgentRenameParams, AgentSendParams, AgentStartParams, AgentTarget,
    ErrorBody, PaneReadResult, ReadFormat, ReadSource, ResponseResult,
};
use crate::app::App;
use crate::protocol::axis_link_v1::generated;

use super::responses::{encode_error_body, encode_success};

impl App {
    pub(crate) fn link_agent_list(&self) -> Vec<AgentInfo> {
        self.collect_agent_infos()
    }

    pub(crate) fn link_agent_get(&self, target: &str) -> Result<AgentInfo, ErrorBody> {
        self.agent_info_for_target(target)
            .map_err(|err| self.agent_target_error_body(err))
    }

    pub(crate) fn link_agent_focus(&mut self, target: &str) -> Result<AgentInfo, ErrorBody> {
        self.focus_agent_target(target)
            .map_err(|err| self.agent_target_error_body(err))
    }

    pub(crate) fn link_agent_rename(
        &mut self,
        target: &str,
        name: Option<String>,
    ) -> Result<AgentInfo, ErrorBody> {
        self.rename_agent_target(target, name)
            .map_err(|err| self.agent_rename_error_body(err))
    }

    pub(crate) fn link_agent_start(
        &mut self,
        params: AgentStartParams,
    ) -> Result<(AgentInfo, Vec<String>), ErrorBody> {
        let extra_env = super::env::normalize_launch_env(params.env.clone())
            .map_err(|(code, message)| ErrorBody { code, message })?;
        self.start_agent(params, extra_env)
            .map_err(|err| self.agent_start_error_body(err))
    }

    pub(crate) fn link_agent_read(
        &mut self,
        params: AgentReadParams,
    ) -> Result<PaneReadResult, ErrorBody> {
        let resolved = self
            .resolve_terminal_target(&params.target)
            .map_err(|err| self.agent_target_error_body(err))?;
        let Some((pane, workspace_id)) = self.lookup_runtime(resolved.ws_idx, resolved.pane_id)
        else {
            return Err(agent_not_found_body(&params.target));
        };
        let requested_lines = params.lines.unwrap_or(80).min(1000) as usize;
        let text = match params.format {
            ReadFormat::Text => match params.source {
                ReadSource::Visible => pane.visible_text(),
                ReadSource::Recent => pane.recent_text(requested_lines),
                ReadSource::RecentUnwrapped => pane.recent_unwrapped_text(requested_lines),
                ReadSource::Detection => pane.detection_text(),
            },
            ReadFormat::Ansi => match params.source {
                ReadSource::Visible => pane.visible_ansi(),
                ReadSource::Recent => pane.recent_ansi(requested_lines),
                ReadSource::RecentUnwrapped => pane.recent_unwrapped_ansi(requested_lines),
                ReadSource::Detection => pane.detection_text(),
            },
        };

        Ok(PaneReadResult {
            pane_id: self
                .public_pane_id(resolved.ws_idx, resolved.pane_id)
                .unwrap_or_else(|| params.target.clone()),
            workspace_id,
            tab_id: self
                .public_tab_id(resolved.ws_idx, resolved.tab_idx)
                .expect("resolved terminal target has a public tab"),
            source: params.source,
            format: params.format,
            text,
            revision: 0,
            truncated: false,
        })
    }

    pub(crate) fn link_agent_explain(
        &mut self,
        target: &str,
    ) -> Result<(generated::AgentExplainResult, serde_json::Value), ErrorBody> {
        let resolved = self
            .resolve_terminal_target(target)
            .map_err(|err| self.agent_target_error_body(err))?;
        let Some((pane, _)) = self.lookup_runtime(resolved.ws_idx, resolved.pane_id) else {
            return Err(agent_not_found_body(target));
        };
        let Some(terminal_id) =
            self.state.workspaces[resolved.ws_idx].terminal_id(resolved.pane_id)
        else {
            return Err(agent_not_found_body(target));
        };
        let Some(terminal) = self.state.terminals.get(terminal_id) else {
            return Err(agent_not_found_body(target));
        };
        if terminal.full_lifecycle_hook_authority_active() {
            let state = terminal.state;
            let agent = terminal.effective_agent_label().map(str::to_owned);
            let value = serde_json::json!({
                "agent": agent.as_deref().unwrap_or("unknown"),
                "state": crate::detect::manifest::agent_state_label(state),
                "manifest_source": null,
                "manifest_version": null,
                "cached_remote_version": null,
                "local_override_shadowing_remote": false,
                "remote_update_status": null,
                "remote_update_error": null,
                "matched_rule": null,
                "visible_idle": false,
                "visible_blocker": false,
                "visible_working": false,
                "screen_detection_skipped": true,
                "screen_detection_skip_reason": "full_lifecycle_hook_authority",
                "skip_state_update": false,
                "skipped_update_reason": null,
                "fallback_reason": null,
                "warning": null,
                "evaluated_rules": [],
            });
            return Ok((
                generated::AgentExplainResult {
                    agent,
                    state: link_detection_state(state),
                    screen_detection_skipped: true,
                    screen_detection_skip_reason: Some("full_lifecycle_hook_authority".into()),
                    ..Default::default()
                },
                value,
            ));
        }
        let Some(agent) = terminal.effective_known_agent().or(terminal.detected_agent) else {
            return Err(ErrorBody {
                code: "agent_explain_unavailable".into(),
                message: format!("agent target {target} does not have a detected agent label"),
            });
        };
        let screen = pane.detection_text();
        let osc_title = pane.agent_osc_title();
        let osc_progress = pane.agent_osc_progress();
        let explain = crate::detect::manifest::explain_with_input(
            agent,
            crate::detect::manifest::DetectionInput {
                screen: &screen,
                osc_title: &osc_title,
                osc_progress: &osc_progress,
            },
        );
        let value = crate::detect::manifest::explain_to_json_value(&explain);
        Ok((link_explain(&explain), value))
    }

    pub(crate) fn link_agent_send(&mut self, params: AgentSendParams) -> Result<(), ErrorBody> {
        let resolved = self
            .resolve_terminal_target(&params.target)
            .map_err(|err| self.agent_target_error_body(err))?;
        let Some(runtime) = self.lookup_runtime_sender(resolved.ws_idx, resolved.pane_id) else {
            return Err(agent_not_found_body(&params.target));
        };
        runtime
            .try_send_bytes(Bytes::from(params.text))
            .map_err(|err| ErrorBody {
                code: "agent_send_failed".into(),
                message: err.to_string(),
            })
    }

    pub(super) fn handle_agent_list(&mut self, id: String) -> String {
        encode_success(
            id,
            ResponseResult::AgentList {
                agents: self.link_agent_list(),
            },
        )
    }

    pub(super) fn handle_agent_get(&mut self, id: String, target: AgentTarget) -> String {
        match self.link_agent_get(&target.target) {
            Ok(agent) => encode_success(id, ResponseResult::AgentInfo { agent }),
            Err(err) => encode_error_body(id, err),
        }
    }

    pub(super) fn handle_agent_focus(&mut self, id: String, target: AgentTarget) -> String {
        match self.link_agent_focus(&target.target) {
            Ok(agent) => encode_success(id, ResponseResult::AgentInfo { agent }),
            Err(err) => encode_error_body(id, err),
        }
    }

    pub(super) fn handle_agent_rename(&mut self, id: String, params: AgentRenameParams) -> String {
        match self.link_agent_rename(&params.target, params.name) {
            Ok(agent) => encode_success(id, ResponseResult::AgentInfo { agent }),
            Err(err) => encode_error_body(id, err),
        }
    }

    pub(super) fn handle_agent_start(&mut self, id: String, params: AgentStartParams) -> String {
        match self.link_agent_start(params) {
            Ok((agent, argv)) => encode_success(id, ResponseResult::AgentStarted { agent, argv }),
            Err(err) => encode_error_body(id, err),
        }
    }

    pub(super) fn handle_agent_read(&mut self, id: String, params: AgentReadParams) -> String {
        match self.link_agent_read(params) {
            Ok(read) => encode_success(id, ResponseResult::PaneRead { read }),
            Err(err) => encode_error_body(id, err),
        }
    }

    pub(super) fn handle_agent_explain(&mut self, id: String, target: AgentTarget) -> String {
        match self.link_agent_explain(&target.target) {
            Ok((_, explain)) => encode_success(id, ResponseResult::AgentExplain { explain }),
            Err(err) => encode_error_body(id, err),
        }
    }

    pub(super) fn handle_agent_send(&mut self, id: String, params: AgentSendParams) -> String {
        match self.link_agent_send(params) {
            Ok(()) => encode_success(id, ResponseResult::Ok {}),
            Err(err) => encode_error_body(id, err),
        }
    }
}

fn agent_not_found_body(target: &str) -> ErrorBody {
    ErrorBody {
        code: "agent_not_found".into(),
        message: format!("agent target {target} not found"),
    }
}

fn link_detection_state(state: crate::detect::AgentState) -> i32 {
    (match state {
        crate::detect::AgentState::Idle => generated::AgentDetectionState::Idle,
        crate::detect::AgentState::Working => generated::AgentDetectionState::Working,
        crate::detect::AgentState::Blocked => generated::AgentDetectionState::Blocked,
        crate::detect::AgentState::Unknown => generated::AgentDetectionState::Unknown,
    }) as i32
}

fn link_explain(
    value: &crate::detect::manifest::DetectionExplain,
) -> generated::AgentExplainResult {
    generated::AgentExplainResult {
        agent: value.agent.clone(),
        state: link_detection_state(value.state),
        manifest_source: value.source.as_ref().map(|source| source.label()),
        manifest_version: value.manifest_version.clone(),
        cached_remote_version: value.cached_remote_version.clone(),
        local_override_shadowing_remote: value.local_override_shadowing_remote,
        remote_update_status: value.remote_update_status.clone(),
        remote_update_error: value.remote_update_error.clone(),
        matched_rule: value
            .matched_rule
            .as_ref()
            .map(|rule| generated::AgentMatchedRule {
                id: rule.id.clone(),
                priority: rule.priority,
                region: rule.region.clone(),
                state: link_detection_state(rule.state),
            }),
        visible_idle: value.visible_idle,
        visible_blocker: value.visible_blocker,
        visible_working: value.visible_working,
        screen_detection_skipped: value.screen_detection_skipped,
        skip_state_update: value.skip_state_update,
        skipped_update_reason: value.skipped_update_reason.clone(),
        fallback_reason: value.fallback_reason.clone(),
        warning: value.warning.clone(),
        evaluated_rules: value
            .evaluated_rules
            .iter()
            .map(|rule| generated::AgentEvaluatedRule {
                id: rule.id.clone(),
                priority: rule.priority,
                region: rule.region.clone(),
                state: link_detection_state(rule.state),
                matched: rule.matched,
                evidence: Some(generated::AgentRuleEvidence {
                    contains: rule.evidence.contains.clone(),
                    regex: rule.evidence.regex.clone(),
                    line_regex: rule.evidence.line_regex.clone(),
                    all_count: rule.evidence.all_count as u32,
                    any_count: rule.evidence.any_count as u32,
                    not_count: rule.evidence.not_count as u32,
                    region_bytes: rule.evidence.region_bytes as u32,
                    region_preview: rule.evidence.region_preview.clone(),
                }),
            })
            .collect(),
        screen_detection_skip_reason: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        api::schema::{AgentStatus, SuccessResponse},
        app::Mode,
        config::Config,
        detect::{Agent, AgentState},
        workspace::Workspace,
    };

    fn app_with_agent() -> App {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            true,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        app.state.workspaces = vec![Workspace::test_new("agent")];
        app.state.ensure_test_terminals();
        app.state.active = Some(0);
        app.state.selected = 0;
        app.state.mode = Mode::Terminal;
        app
    }

    #[test]
    fn agent_focus_marks_already_focused_done_agent_seen() {
        let mut app = app_with_agent();
        app.state.outer_terminal_focus = Some(false);
        let pane_id = app.state.workspaces[0].tabs[0].root_pane;
        let terminal_id = app.state.workspaces[0].tabs[0].panes[&pane_id]
            .attached_terminal_id
            .clone();
        app.state
            .terminals
            .get_mut(&terminal_id)
            .unwrap()
            .set_detected_state(Some(Agent::Pi), AgentState::Idle);
        app.state.workspaces[0].tabs[0]
            .panes
            .get_mut(&pane_id)
            .unwrap()
            .seen = false;
        app.state.workspaces[0].tabs[0].layout.focus_pane(pane_id);

        let response = app.handle_agent_focus(
            "req".into(),
            AgentTarget {
                target: "pi".into(),
            },
        );
        let success: SuccessResponse = serde_json::from_str(&response).unwrap();
        let ResponseResult::AgentInfo { agent } = success.result else {
            panic!("expected agent info response");
        };
        assert_eq!(agent.agent_status, AgentStatus::Idle);
    }
}
