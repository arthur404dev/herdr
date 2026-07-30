use super::ScheduledOperation;
use crate::api::schema::{
    AgentReadParams, AgentSendParams, AgentStartParams, ReadFormat, ReadSource, SplitDirection,
};
use crate::protocol::axis_link_v1::{
    generated::{
        self, api_operation_arguments, api_operation_result, operation_arguments, operation_result,
        ApiOperationResult, OperationCode, OperationResult, ResultCode,
    },
    runtime::{ServiceCompletion, ServiceResult},
};

const OPERATIONS: &[OperationCode] = &[
    OperationCode::OperationAgentExplain,
    OperationCode::OperationAgentFocus,
    OperationCode::OperationAgentGet,
    OperationCode::OperationAgentList,
    OperationCode::OperationAgentRead,
    OperationCode::OperationAgentRename,
    OperationCode::OperationAgentSend,
    OperationCode::OperationAgentStart,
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
    let app = server.link_operation_app_mut();
    let value = match (operation, scheduled.arguments.value) {
        (
            OperationCode::OperationAgentExplain,
            Some(operation_arguments::Value::AgentExplain(params)),
        ) => operation_result::Value::AgentExplain(
            app.link_agent_explain(&params.target)
                .map_err(|error| error_code(&error.code))?
                .0,
        ),
        (operation, Some(operation_arguments::Value::Api(api))) => {
            let value = match (operation, api.value) {
                (
                    OperationCode::OperationAgentFocus,
                    Some(api_operation_arguments::Value::AgentFocus(params)),
                ) => api_operation_result::Value::AgentInfo(agent_info(
                    app.link_agent_focus(&required(params.target)?)
                        .map_err(|error| error_code(&error.code))?,
                )),
                (
                    OperationCode::OperationAgentGet,
                    Some(api_operation_arguments::Value::AgentGet(params)),
                ) => api_operation_result::Value::AgentInfo(agent_info(
                    app.link_agent_get(&required(params.target)?)
                        .map_err(|error| error_code(&error.code))?,
                )),
                (
                    OperationCode::OperationAgentList,
                    Some(api_operation_arguments::Value::AgentList(_)),
                ) => {
                    api_operation_result::Value::AgentList(generated::ApiResultResponseAgentList {
                        agents: app
                            .link_agent_list()
                            .into_iter()
                            .map(crate::app::App::link_agent_info)
                            .collect(),
                    })
                }
                (
                    OperationCode::OperationAgentRead,
                    Some(api_operation_arguments::Value::AgentRead(params)),
                ) => {
                    let read = app
                        .link_agent_read(agent_read(params)?)
                        .map_err(|error| error_code(&error.code))?;
                    api_operation_result::Value::PaneRead(generated::ApiResultResponsePaneRead {
                        read: Some(link_read(read)),
                    })
                }
                (
                    OperationCode::OperationAgentRename,
                    Some(api_operation_arguments::Value::AgentRename(params)),
                ) => api_operation_result::Value::AgentInfo(agent_info(
                    app.link_agent_rename(&required(params.target)?, params.name)
                        .map_err(|error| error_code(&error.code))?,
                )),
                (
                    OperationCode::OperationAgentSend,
                    Some(api_operation_arguments::Value::AgentSend(params)),
                ) => {
                    app.link_agent_send(AgentSendParams {
                        target: required(params.target)?,
                        text: required(params.text)?,
                    })
                    .map_err(|error| error_code(&error.code))?;
                    api_operation_result::Value::Ok(Default::default())
                }
                (
                    OperationCode::OperationAgentStart,
                    Some(api_operation_arguments::Value::AgentStart(params)),
                ) => {
                    let (agent, argv) = app
                        .link_agent_start(agent_start(params)?)
                        .map_err(|error| error_code(&error.code))?;
                    api_operation_result::Value::AgentStarted(
                        generated::ApiResultResponseAgentStarted {
                            agent: Some(crate::app::App::link_agent_info(agent)),
                            argv,
                        },
                    )
                }
                _ => return Err(generated::ErrorCode::InvalidArgument),
            };
            operation_result::Value::Api(ApiOperationResult { value: Some(value) })
        }
        _ => return Err(generated::ErrorCode::InvalidArgument),
    };
    Ok(ServiceCompletion::result(OperationResult {
        code: result_code(operation) as i32,
        value: Some(value),
    }))
}

fn agent_info(agent: crate::api::schema::AgentInfo) -> generated::ApiResultResponseAgentInfo {
    generated::ApiResultResponseAgentInfo {
        agent: Some(crate::app::App::link_agent_info(agent)),
    }
}

fn agent_read(
    params: generated::ApiRequestAgentReadParams,
) -> Result<AgentReadParams, generated::ErrorCode> {
    Ok(AgentReadParams {
        target: required(params.target)?,
        source: match params
            .source
            .and_then(|value| generated::ApiRequestReadSource::try_from(value).ok())
        {
            Some(generated::ApiRequestReadSource::Visible) => ReadSource::Visible,
            Some(generated::ApiRequestReadSource::Recent) => ReadSource::Recent,
            Some(generated::ApiRequestReadSource::RecentUnwrapped) => ReadSource::RecentUnwrapped,
            Some(generated::ApiRequestReadSource::Detection) => ReadSource::Detection,
            _ => return Err(generated::ErrorCode::InvalidArgument),
        },
        lines: params.lines,
        format: match params
            .format
            .and_then(|value| generated::ApiRequestReadFormat::try_from(value).ok())
        {
            None | Some(generated::ApiRequestReadFormat::Text) => ReadFormat::Text,
            Some(generated::ApiRequestReadFormat::Ansi) => ReadFormat::Ansi,
            _ => return Err(generated::ErrorCode::InvalidArgument),
        },
        strip_ansi: params.strip_ansi.unwrap_or(true),
    })
}

fn agent_start(
    params: generated::ApiRequestAgentStartParams,
) -> Result<AgentStartParams, generated::ErrorCode> {
    Ok(AgentStartParams {
        name: required(params.name)?,
        cwd: params.cwd,
        workspace_id: params.workspace_id,
        tab_id: params.tab_id,
        split: match params
            .split
            .and_then(|value| generated::ApiRequestSplitDirection::try_from(value).ok())
        {
            None => None,
            Some(generated::ApiRequestSplitDirection::Right) => Some(SplitDirection::Right),
            Some(generated::ApiRequestSplitDirection::Down) => Some(SplitDirection::Down),
            _ => return Err(generated::ErrorCode::InvalidArgument),
        },
        focus: params.focus.unwrap_or(false),
        argv: params.argv,
        env: params.env,
    })
}

fn link_read(value: crate::api::schema::PaneReadResult) -> generated::ApiResultPaneReadResult {
    generated::ApiResultPaneReadResult {
        pane_id: Some(value.pane_id),
        workspace_id: Some(value.workspace_id),
        tab_id: Some(value.tab_id),
        source: Some(match value.source {
            ReadSource::Visible => generated::ApiResultReadSource::Visible as i32,
            ReadSource::Recent => generated::ApiResultReadSource::Recent as i32,
            ReadSource::RecentUnwrapped => generated::ApiResultReadSource::RecentUnwrapped as i32,
            ReadSource::Detection => generated::ApiResultReadSource::Detection as i32,
        }),
        format: Some(match value.format {
            ReadFormat::Text => generated::ApiResultReadFormat::Text as i32,
            ReadFormat::Ansi => generated::ApiResultReadFormat::Ansi as i32,
        }),
        text: Some(value.text),
        revision: Some(value.revision),
        truncated: Some(value.truncated),
    }
}

fn required<T>(value: Option<T>) -> Result<T, generated::ErrorCode> {
    value.ok_or(generated::ErrorCode::InvalidArgument)
}

fn error_code(code: &str) -> generated::ErrorCode {
    match code {
        value if value.starts_with("invalid_") => generated::ErrorCode::InvalidArgument,
        value if value == "not_found" || value.ends_with("_not_found") => {
            generated::ErrorCode::NotFound
        }
        value
            if value.ends_with("_taken")
                || value.ends_with("_conflict")
                || value.ends_with("_ambiguous") =>
        {
            generated::ErrorCode::Conflict
        }
        _ => generated::ErrorCode::Internal,
    }
}

fn result_code(operation: OperationCode) -> ResultCode {
    match operation {
        OperationCode::OperationAgentExplain => ResultCode::ResultAgentExplain,
        OperationCode::OperationAgentFocus
        | OperationCode::OperationAgentGet
        | OperationCode::OperationAgentRename => ResultCode::ResultAgentInfo,
        OperationCode::OperationAgentList => ResultCode::ResultAgentList,
        OperationCode::OperationAgentRead => ResultCode::ResultPaneRead,
        OperationCode::OperationAgentSend => ResultCode::ResultOk,
        OperationCode::OperationAgentStart => ResultCode::ResultAgentStarted,
        _ => ResultCode::ResultUnspecified,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owns_exact_agent_operations() {
        let owned = (1..=OperationCode::OperationPortMappings as i32)
            .filter_map(|value| OperationCode::try_from(value).ok())
            .filter(|operation| handles(*operation))
            .collect::<Vec<_>>();
        assert_eq!(owned, OPERATIONS);
        assert!(!handles(OperationCode::OperationPaneClose));
    }

    #[test]
    fn generated_agent_arguments_are_decoded_directly() {
        assert_eq!(
            agent_read(generated::ApiRequestAgentReadParams {
                target: Some("agent".into()),
                source: Some(generated::ApiRequestReadSource::Detection as i32),
                ..Default::default()
            })
            .unwrap()
            .source,
            ReadSource::Detection
        );
        assert_eq!(
            agent_start(generated::ApiRequestAgentStartParams {
                name: Some("agent".into()),
                split: Some(generated::ApiRequestSplitDirection::Down as i32),
                ..Default::default()
            })
            .unwrap()
            .split,
            Some(SplitDirection::Down)
        );
    }
}
