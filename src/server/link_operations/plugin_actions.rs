use super::ScheduledOperation;
use crate::api::schema::{
    AgentStatus, PluginActionContext, PluginActionInfo, PluginActionInvokeParams,
    PluginCommandLogInfo, PluginCommandStatus, PluginInvocationContext, PluginPlatform,
    WorkspaceWorktreeInfo,
};
use crate::protocol::axis_link_v1::{
    generated::{
        self, api_operation_arguments, api_operation_result, operation_arguments, operation_result,
        ApiOperationResult, OperationCode, OperationResult, ResultCode,
    },
    runtime::{ServiceCompletion, ServiceResult},
};

const OPERATIONS: &[OperationCode] = &[
    OperationCode::OperationPluginActionInvoke,
    OperationCode::OperationPluginActionList,
    OperationCode::OperationPluginLogList,
];

pub(super) fn handles(operation: OperationCode) -> bool {
    OPERATIONS.contains(&operation)
}

pub(super) fn dispatch(
    server: &mut crate::server::headless::HeadlessServer,
    scheduled: ScheduledOperation,
) -> ServiceResult {
    if !handles(scheduled.operation) {
        return Err(generated::ErrorCode::UnsupportedOperation);
    }
    let operation = scheduled.operation;
    let Some(operation_arguments::Value::Api(api)) = scheduled.arguments.value else {
        return Err(generated::ErrorCode::InvalidArgument);
    };
    let app = server.link_operation_app_mut();
    let value = match (operation, api.value) {
        (
            OperationCode::OperationPluginActionList,
            Some(api_operation_arguments::Value::PluginActionList(params)),
        ) => api_operation_result::Value::PluginActionList(
            generated::ApiResultResponsePluginActionList {
                actions: app
                    .link_plugin_action_list(params.plugin_id)
                    .map_err(|error| error_code(&error.code))?
                    .into_iter()
                    .map(action)
                    .collect(),
            },
        ),
        (
            OperationCode::OperationPluginActionInvoke,
            Some(api_operation_arguments::Value::PluginActionInvoke(params)),
        ) => {
            let (action_value, context, log) = app
                .link_plugin_action_invoke(
                    PluginActionInvokeParams {
                        action_id: required(params.action_id)?,
                        plugin_id: params.plugin_id,
                        context: params.context.map(invocation_context).transpose()?,
                    },
                    &scheduled.key.request_id.to_string(),
                )
                .map_err(|error| error_code(&error.code))?;
            api_operation_result::Value::PluginActionInvoked(
                generated::ApiResultResponsePluginActionInvoked {
                    action: Some(action(action_value)),
                    context: Some(result_context(context)),
                    log: Some(command_log(log)),
                },
            )
        }
        (
            OperationCode::OperationPluginLogList,
            Some(api_operation_arguments::Value::PluginLogList(params)),
        ) => {
            api_operation_result::Value::PluginLogList(generated::ApiResultResponsePluginLogList {
                logs: app
                    .link_plugin_log_list(
                        params.plugin_id,
                        params.limit.map(|limit| limit as usize),
                    )
                    .map_err(|error| error_code(&error.code))?
                    .into_iter()
                    .map(command_log)
                    .collect(),
            })
        }
        _ => return Err(generated::ErrorCode::InvalidArgument),
    };
    Ok(ServiceCompletion::result(OperationResult {
        code: result_code(operation) as i32,
        value: Some(operation_result::Value::Api(ApiOperationResult {
            value: Some(value),
        })),
    }))
}

fn invocation_context(
    value: generated::ApiRequestPluginInvocationContext,
) -> Result<PluginInvocationContext, generated::ErrorCode> {
    Ok(PluginInvocationContext {
        workspace_id: value.workspace_id,
        workspace_label: value.workspace_label,
        workspace_cwd: value.workspace_cwd,
        worktree: value
            .worktree
            .map(|worktree| {
                Ok(WorkspaceWorktreeInfo {
                    repo_key: required(worktree.repo_key)?,
                    repo_name: required(worktree.repo_name)?,
                    repo_root: required(worktree.repo_root)?,
                    checkout_path: required(worktree.checkout_path)?,
                    is_linked_worktree: required(worktree.is_linked_worktree)?,
                })
            })
            .transpose()?,
        tab_id: value.tab_id,
        tab_label: value.tab_label,
        focused_pane_id: value.focused_pane_id,
        focused_pane_cwd: value.focused_pane_cwd,
        focused_pane_agent: value.focused_pane_agent,
        focused_pane_status: value
            .focused_pane_status
            .map(request_agent_status)
            .transpose()?,
        selected_text: value.selected_text,
        invocation_source: value.invocation_source,
        correlation_id: value.correlation_id,
        clicked_url: value.clicked_url,
        link_handler_id: value.link_handler_id,
    })
}

fn request_agent_status(value: i32) -> Result<AgentStatus, generated::ErrorCode> {
    match generated::ApiRequestAgentStatus::try_from(value).ok() {
        Some(generated::ApiRequestAgentStatus::Idle) => Ok(AgentStatus::Idle),
        Some(generated::ApiRequestAgentStatus::Working) => Ok(AgentStatus::Working),
        Some(generated::ApiRequestAgentStatus::Blocked) => Ok(AgentStatus::Blocked),
        Some(generated::ApiRequestAgentStatus::Done) => Ok(AgentStatus::Done),
        Some(generated::ApiRequestAgentStatus::Unknown) => Ok(AgentStatus::Unknown),
        _ => Err(generated::ErrorCode::InvalidArgument),
    }
}

fn action(value: PluginActionInfo) -> generated::ApiResultPluginActionInfo {
    generated::ApiResultPluginActionInfo {
        action_id: Some(value.action_id),
        command: value.command,
        contexts: value.contexts.into_iter().map(action_context).collect(),
        description: value.description,
        platforms: value
            .platforms
            .unwrap_or_default()
            .into_iter()
            .map(platform)
            .collect(),
        plugin_id: Some(value.plugin_id),
        title: Some(value.title),
    }
}

fn command_log(value: PluginCommandLogInfo) -> generated::ApiResultPluginCommandLogInfo {
    generated::ApiResultPluginCommandLogInfo {
        action_id: value.action_id,
        command: value.command,
        error: value.error,
        event: value.event,
        exit_code: value.exit_code,
        finished_unix_ms: value.finished_unix_ms,
        log_id: Some(value.log_id),
        plugin_id: Some(value.plugin_id),
        started_unix_ms: Some(value.started_unix_ms),
        status: Some(match value.status {
            PluginCommandStatus::Running => generated::ApiResultPluginCommandStatus::Running,
            PluginCommandStatus::Succeeded => generated::ApiResultPluginCommandStatus::Succeeded,
            PluginCommandStatus::Failed => generated::ApiResultPluginCommandStatus::Failed,
        } as i32),
        stderr: value.stderr,
        stdout: value.stdout,
    }
}

fn result_context(value: PluginInvocationContext) -> generated::ApiResultPluginInvocationContext {
    generated::ApiResultPluginInvocationContext {
        clicked_url: value.clicked_url,
        correlation_id: value.correlation_id,
        focused_pane_agent: value.focused_pane_agent,
        focused_pane_cwd: value.focused_pane_cwd,
        focused_pane_id: value.focused_pane_id,
        focused_pane_status: value.focused_pane_status.map(result_agent_status),
        invocation_source: value.invocation_source,
        link_handler_id: value.link_handler_id,
        selected_text: value.selected_text,
        tab_id: value.tab_id,
        tab_label: value.tab_label,
        workspace_cwd: value.workspace_cwd,
        workspace_id: value.workspace_id,
        workspace_label: value.workspace_label,
        worktree: value
            .worktree
            .map(|worktree| generated::ApiResultWorkspaceWorktreeInfo {
                checkout_path: Some(worktree.checkout_path),
                is_linked_worktree: Some(worktree.is_linked_worktree),
                repo_key: Some(worktree.repo_key),
                repo_name: Some(worktree.repo_name),
                repo_root: Some(worktree.repo_root),
            }),
    }
}

fn result_agent_status(value: AgentStatus) -> i32 {
    (match value {
        AgentStatus::Idle => generated::ApiResultAgentStatus::Idle,
        AgentStatus::Working => generated::ApiResultAgentStatus::Working,
        AgentStatus::Blocked => generated::ApiResultAgentStatus::Blocked,
        AgentStatus::Done => generated::ApiResultAgentStatus::Done,
        AgentStatus::Unknown => generated::ApiResultAgentStatus::Unknown,
    }) as i32
}

fn action_context(value: PluginActionContext) -> i32 {
    (match value {
        PluginActionContext::Global => generated::ApiResultPluginActionContext::Global,
        PluginActionContext::Workspace => generated::ApiResultPluginActionContext::Workspace,
        PluginActionContext::Tab => generated::ApiResultPluginActionContext::Tab,
        PluginActionContext::Pane => generated::ApiResultPluginActionContext::Pane,
        PluginActionContext::Selection => generated::ApiResultPluginActionContext::Selection,
    }) as i32
}

fn platform(value: PluginPlatform) -> i32 {
    (match value {
        PluginPlatform::Linux => generated::ApiResultPluginPlatform::Linux,
        PluginPlatform::Macos => generated::ApiResultPluginPlatform::Macos,
        PluginPlatform::Windows => generated::ApiResultPluginPlatform::Windows,
    }) as i32
}

fn required<T>(value: Option<T>) -> Result<T, generated::ErrorCode> {
    value.ok_or(generated::ErrorCode::InvalidArgument)
}

fn error_code(code: &str) -> generated::ErrorCode {
    match code {
        value if value.starts_with("invalid_") => generated::ErrorCode::InvalidArgument,
        value if value.ends_with("_not_found") => generated::ErrorCode::NotFound,
        "ambiguous_plugin_action" => generated::ErrorCode::Conflict,
        _ => generated::ErrorCode::Internal,
    }
}

fn result_code(operation: OperationCode) -> ResultCode {
    match operation {
        OperationCode::OperationPluginActionList => ResultCode::ResultPluginActionList,
        OperationCode::OperationPluginActionInvoke => ResultCode::ResultPluginActionInvoked,
        OperationCode::OperationPluginLogList => ResultCode::ResultPluginLogList,
        _ => ResultCode::ResultUnspecified,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owns_exact_plugin_action_operations() {
        let owned = (1..=OperationCode::OperationPortMappings as i32)
            .filter_map(|value| OperationCode::try_from(value).ok())
            .filter(|operation| handles(*operation))
            .collect::<Vec<_>>();
        assert_eq!(owned, OPERATIONS);
        assert!(!handles(OperationCode::OperationPluginList));
    }

    #[test]
    fn generated_plugin_action_enums_are_mapped_directly() {
        assert_eq!(
            request_agent_status(generated::ApiRequestAgentStatus::Working as i32).unwrap(),
            AgentStatus::Working
        );
        assert_eq!(
            action_context(PluginActionContext::Selection),
            generated::ApiResultPluginActionContext::Selection as i32
        );
        assert_eq!(
            platform(PluginPlatform::Windows),
            generated::ApiResultPluginPlatform::Windows as i32
        );
    }
}
