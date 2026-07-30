use super::ScheduledOperation;
use crate::{
    api::schema::{
        PaneAgentState, PaneClearAgentAuthorityParams, PaneReleaseAgentParams, PaneRenameParams,
        PaneReportAgentParams, PaneReportAgentSessionParams, PaneReportMetadataParams,
    },
    app::App,
    protocol::axis_link_v1::{
        generated::{
            self, api_operation_arguments, api_operation_result, operation_arguments,
            operation_result, ApiOperationResult, OperationCode, OperationResult, ResultCode,
        },
        runtime::{ServiceCompletion, ServiceResult},
    },
};

const OPERATIONS: &[OperationCode] = &[
    OperationCode::OperationPaneClearAgentAuthority,
    OperationCode::OperationPaneReleaseAgent,
    OperationCode::OperationPaneRename,
    OperationCode::OperationPaneReportAgent,
    OperationCode::OperationPaneReportAgentSession,
    OperationCode::OperationPaneReportMetadata,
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
    let value = match (operation, api.value) {
        (
            OperationCode::OperationPaneClearAgentAuthority,
            Some(api_operation_arguments::Value::PaneClearAgentAuthority(params)),
        ) => {
            server
                .link_operation_app_mut()
                .link_pane_clear_agent_authority(PaneClearAgentAuthorityParams {
                    pane_id: required(params.pane_id)?,
                    source: params.source,
                    seq: params.seq,
                })
                .map_err(link_error)?;
            api_operation_result::Value::Ok(Default::default())
        }
        (
            OperationCode::OperationPaneReleaseAgent,
            Some(api_operation_arguments::Value::PaneReleaseAgent(params)),
        ) => {
            server
                .link_operation_app_mut()
                .link_pane_release_agent(PaneReleaseAgentParams {
                    pane_id: required(params.pane_id)?,
                    source: required(params.source)?,
                    agent: required(params.agent)?,
                    seq: params.seq,
                })
                .map_err(link_error)?;
            api_operation_result::Value::Ok(Default::default())
        }
        (
            OperationCode::OperationPaneRename,
            Some(api_operation_arguments::Value::PaneRename(params)),
        ) => api_operation_result::Value::PaneInfo(generated::ApiResultResponsePaneInfo {
            pane: Some(App::link_pane_info(
                server
                    .link_operation_app_mut()
                    .link_pane_rename(PaneRenameParams {
                        pane_id: required(params.pane_id)?,
                        label: params.label,
                    })
                    .map_err(link_error)?,
            )),
        }),
        (
            OperationCode::OperationPaneReportAgent,
            Some(api_operation_arguments::Value::PaneReportAgent(params)),
        ) => {
            server
                .link_operation_app_mut()
                .link_pane_report_agent(PaneReportAgentParams {
                    pane_id: required(params.pane_id)?,
                    source: required(params.source)?,
                    agent: required(params.agent)?,
                    state: agent_state(params.state)?,
                    message: params.message,
                    custom_status: params.custom_status,
                    seq: params.seq,
                    agent_session_id: params.agent_session_id,
                    agent_session_path: params.agent_session_path,
                })
                .map_err(link_error)?;
            api_operation_result::Value::Ok(Default::default())
        }
        (
            OperationCode::OperationPaneReportAgentSession,
            Some(api_operation_arguments::Value::PaneReportAgentSession(params)),
        ) => {
            server
                .link_operation_app_mut()
                .link_pane_report_agent_session(PaneReportAgentSessionParams {
                    pane_id: required(params.pane_id)?,
                    source: required(params.source)?,
                    agent: required(params.agent)?,
                    seq: params.seq,
                    agent_session_id: params.agent_session_id,
                    agent_session_path: params.agent_session_path,
                    session_start_source: params.session_start_source,
                })
                .map_err(link_error)?;
            api_operation_result::Value::Ok(Default::default())
        }
        (
            OperationCode::OperationPaneReportMetadata,
            Some(api_operation_arguments::Value::PaneReportMetadata(params)),
        ) => {
            server
                .link_operation_app_mut()
                .link_pane_report_metadata(PaneReportMetadataParams {
                    pane_id: required(params.pane_id)?,
                    source: required(params.source)?,
                    agent: params.agent,
                    applies_to_source: params.applies_to_source,
                    title: params.title,
                    display_agent: params.display_agent,
                    custom_status: params.custom_status,
                    state_labels: params.state_labels,
                    clear_title: params.clear_title.unwrap_or(false),
                    clear_display_agent: params.clear_display_agent.unwrap_or(false),
                    clear_custom_status: params.clear_custom_status.unwrap_or(false),
                    clear_state_labels: params.clear_state_labels.unwrap_or(false),
                    seq: params.seq,
                    ttl_ms: params.ttl_ms,
                })
                .map_err(link_error)?;
            api_operation_result::Value::Ok(Default::default())
        }
        _ => return Err(generated::ErrorCode::InvalidArgument),
    };
    Ok(operation_result(operation, value))
}

fn operation_result(
    operation: OperationCode,
    value: api_operation_result::Value,
) -> ServiceCompletion {
    ServiceCompletion::result(OperationResult {
        code: if operation == OperationCode::OperationPaneRename {
            ResultCode::ResultPaneInfo
        } else {
            ResultCode::ResultOk
        } as i32,
        value: Some(operation_result::Value::Api(ApiOperationResult {
            value: Some(value),
        })),
    })
}

fn required<T>(value: Option<T>) -> Result<T, generated::ErrorCode> {
    value.ok_or(generated::ErrorCode::InvalidArgument)
}

fn agent_state(value: Option<i32>) -> Result<PaneAgentState, generated::ErrorCode> {
    match value.and_then(|value| generated::ApiRequestPaneAgentState::try_from(value).ok()) {
        Some(generated::ApiRequestPaneAgentState::Idle) => Ok(PaneAgentState::Idle),
        Some(generated::ApiRequestPaneAgentState::Working) => Ok(PaneAgentState::Working),
        Some(generated::ApiRequestPaneAgentState::Blocked) => Ok(PaneAgentState::Blocked),
        Some(generated::ApiRequestPaneAgentState::Unknown) => Ok(PaneAgentState::Unknown),
        _ => Err(generated::ErrorCode::InvalidArgument),
    }
}

fn link_error(error: (String, String)) -> generated::ErrorCode {
    match error.0.as_str() {
        "pane_not_found" => generated::ErrorCode::NotFound,
        value if value.starts_with("invalid_") => generated::ErrorCode::InvalidArgument,
        _ => generated::ErrorCode::Internal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owns_exact_pane_io_operations() {
        let owned = (1..=OperationCode::OperationPortMappings as i32)
            .filter_map(|value| OperationCode::try_from(value).ok())
            .filter(|code| handles(*code))
            .collect::<Vec<_>>();
        assert_eq!(owned, OPERATIONS);
        assert!(!handles(OperationCode::OperationPaneSendText));
    }

    #[test]
    fn agent_state_rejects_missing_unspecified_and_unknown_values() {
        assert_eq!(
            agent_state(None),
            Err(generated::ErrorCode::InvalidArgument)
        );
        assert_eq!(
            agent_state(Some(
                generated::ApiRequestPaneAgentState::Unspecified as i32
            )),
            Err(generated::ErrorCode::InvalidArgument)
        );
        assert_eq!(
            agent_state(Some(i32::MAX)),
            Err(generated::ErrorCode::InvalidArgument)
        );
        assert_eq!(
            agent_state(Some(generated::ApiRequestPaneAgentState::Working as i32)),
            Ok(PaneAgentState::Working)
        );
    }

    #[test]
    fn operation_results_close_over_rename_and_ok_shapes() {
        let rename = operation_result(
            OperationCode::OperationPaneRename,
            api_operation_result::Value::PaneInfo(Default::default()),
        );
        assert_eq!(rename.result.code, ResultCode::ResultPaneInfo as i32);
        assert!(matches!(
            rename.result.value,
            Some(operation_result::Value::Api(ApiOperationResult {
                value: Some(api_operation_result::Value::PaneInfo(_))
            }))
        ));
        let ok = operation_result(
            OperationCode::OperationPaneReportMetadata,
            api_operation_result::Value::Ok(Default::default()),
        );
        assert_eq!(ok.result.code, ResultCode::ResultOk as i32);
        assert_eq!(
            link_error(("unexpected".into(), "ignored".into())),
            generated::ErrorCode::Internal
        );
    }
}
