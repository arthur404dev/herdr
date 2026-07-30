use super::ScheduledOperation;
use crate::api::schema::{
    PluginPaneInfo, PluginPaneOpenParams, PluginPanePlacement, SplitDirection,
};
use crate::protocol::axis_link_v1::{
    generated::{
        self, api_operation_arguments, api_operation_result, operation_arguments, operation_result,
        ApiOperationResult, OperationCode, OperationResult, ResultCode,
    },
    runtime::{ServiceCompletion, ServiceResult},
};

const OPERATIONS: &[OperationCode] = &[
    OperationCode::OperationPluginPaneClose,
    OperationCode::OperationPluginPaneFocus,
    OperationCode::OperationPluginPaneOpen,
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
            OperationCode::OperationPluginPaneOpen,
            Some(api_operation_arguments::Value::PluginPaneOpen(params)),
        ) => api_operation_result::Value::PluginPaneOpened(
            generated::ApiResultResponsePluginPaneOpened {
                plugin_pane: Some(plugin_pane(
                    app.link_plugin_pane_open(open_params(params)?)
                        .map_err(|error| error_code(&error.code))?,
                )),
            },
        ),
        (
            OperationCode::OperationPluginPaneFocus,
            Some(api_operation_arguments::Value::PluginPaneFocus(params)),
        ) => api_operation_result::Value::PluginPaneFocused(
            generated::ApiResultResponsePluginPaneFocused {
                plugin_pane: Some(plugin_pane(
                    app.link_plugin_pane_focus(required(params.pane_id)?)
                        .map_err(|error| error_code(&error.code))?,
                )),
            },
        ),
        (
            OperationCode::OperationPluginPaneClose,
            Some(api_operation_arguments::Value::PluginPaneClose(params)),
        ) => api_operation_result::Value::PluginPaneClosed(
            generated::ApiResultResponsePluginPaneClosed {
                pane_id: Some(
                    app.link_plugin_pane_close(required(params.pane_id)?)
                        .map_err(|error| error_code(&error.code))?,
                ),
            },
        ),
        _ => return Err(generated::ErrorCode::InvalidArgument),
    };
    Ok(ServiceCompletion::result(OperationResult {
        code: result_code(operation) as i32,
        value: Some(operation_result::Value::Api(ApiOperationResult {
            value: Some(value),
        })),
    }))
}

fn open_params(
    value: generated::ApiRequestPluginPaneOpenParams,
) -> Result<PluginPaneOpenParams, generated::ErrorCode> {
    Ok(PluginPaneOpenParams {
        plugin_id: required(value.plugin_id)?,
        entrypoint: required(value.entrypoint)?,
        placement: value.placement.map(placement).transpose()?,
        workspace_id: value.workspace_id,
        target_pane_id: value.target_pane_id,
        direction: value.direction.map(direction).transpose()?,
        cwd: value.cwd,
        focus: value.focus.unwrap_or(false),
        env: value.env,
    })
}

fn placement(value: i32) -> Result<PluginPanePlacement, generated::ErrorCode> {
    match generated::ApiRequestPluginPanePlacement::try_from(value).ok() {
        Some(generated::ApiRequestPluginPanePlacement::Overlay) => Ok(PluginPanePlacement::Overlay),
        Some(generated::ApiRequestPluginPanePlacement::Split) => Ok(PluginPanePlacement::Split),
        Some(generated::ApiRequestPluginPanePlacement::Tab) => Ok(PluginPanePlacement::Tab),
        Some(generated::ApiRequestPluginPanePlacement::Zoomed) => Ok(PluginPanePlacement::Zoomed),
        _ => Err(generated::ErrorCode::InvalidArgument),
    }
}

fn direction(value: i32) -> Result<SplitDirection, generated::ErrorCode> {
    match generated::ApiRequestSplitDirection::try_from(value).ok() {
        Some(generated::ApiRequestSplitDirection::Right) => Ok(SplitDirection::Right),
        Some(generated::ApiRequestSplitDirection::Down) => Ok(SplitDirection::Down),
        _ => Err(generated::ErrorCode::InvalidArgument),
    }
}

fn plugin_pane(value: PluginPaneInfo) -> generated::ApiResultPluginPaneInfo {
    generated::ApiResultPluginPaneInfo {
        entrypoint: Some(value.entrypoint),
        pane: Some(crate::app::App::link_pane_info(value.pane)),
        plugin_id: Some(value.plugin_id),
    }
}

fn required<T>(value: Option<T>) -> Result<T, generated::ErrorCode> {
    value.ok_or(generated::ErrorCode::InvalidArgument)
}

fn error_code(code: &str) -> generated::ErrorCode {
    match code {
        value if value.starts_with("invalid_") => generated::ErrorCode::InvalidArgument,
        value if value.ends_with("_not_found") => generated::ErrorCode::NotFound,
        "confirmation_required" => generated::ErrorCode::FailedPrecondition,
        "plugin_disabled"
        | "plugin_manifest_unavailable"
        | "no_active_pane"
        | "no_active_workspace" => generated::ErrorCode::FailedPrecondition,
        _ => generated::ErrorCode::Internal,
    }
}

fn result_code(operation: OperationCode) -> ResultCode {
    match operation {
        OperationCode::OperationPluginPaneOpen => ResultCode::ResultPluginPaneOpened,
        OperationCode::OperationPluginPaneFocus => ResultCode::ResultPluginPaneFocused,
        OperationCode::OperationPluginPaneClose => ResultCode::ResultPluginPaneClosed,
        _ => ResultCode::ResultUnspecified,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owns_exact_plugin_pane_operations() {
        let owned = (1..=OperationCode::OperationPortMappings as i32)
            .filter_map(|value| OperationCode::try_from(value).ok())
            .filter(|operation| handles(*operation))
            .collect::<Vec<_>>();
        assert_eq!(owned, OPERATIONS);
        assert!(!handles(OperationCode::OperationPluginActionList));
    }

    #[test]
    fn generated_plugin_pane_arguments_and_enums_are_mapped_directly() {
        let params = open_params(generated::ApiRequestPluginPaneOpenParams {
            plugin_id: Some("example.plugin".into()),
            entrypoint: Some("board".into()),
            placement: Some(generated::ApiRequestPluginPanePlacement::Zoomed as i32),
            direction: Some(generated::ApiRequestSplitDirection::Down as i32),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(params.placement, Some(PluginPanePlacement::Zoomed));
        assert_eq!(params.direction, Some(SplitDirection::Down));
        assert!(!params.focus);
        assert_eq!(
            result_code(OperationCode::OperationPluginPaneClose),
            ResultCode::ResultPluginPaneClosed
        );
    }
}
