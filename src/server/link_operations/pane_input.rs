use super::ScheduledOperation;
use crate::{
    api::schema::{PaneSendInputParams, PaneSendKeysParams, PaneSendTextParams},
    protocol::axis_link_v1::{
        generated::{
            self, api_operation_arguments, api_operation_result, operation_arguments,
            operation_result, ApiOperationResult, OperationCode, OperationResult, ResultCode,
        },
        runtime::{ServiceCompletion, ServiceResult},
    },
};

const OPERATIONS: &[OperationCode] = &[
    OperationCode::OperationPaneSendInput,
    OperationCode::OperationPaneSendKeys,
    OperationCode::OperationPaneSendText,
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
    match (operation, api.value) {
        (
            OperationCode::OperationPaneSendInput,
            Some(api_operation_arguments::Value::PaneSendInput(params)),
        ) => server
            .link_operation_app_mut()
            .link_pane_send_input(PaneSendInputParams {
                pane_id: required(params.pane_id)?,
                text: params.text.unwrap_or_default(),
                keys: params.keys,
            })
            .map_err(link_error)?,
        (
            OperationCode::OperationPaneSendKeys,
            Some(api_operation_arguments::Value::PaneSendKeys(params)),
        ) => server
            .link_operation_app_mut()
            .link_pane_send_keys(PaneSendKeysParams {
                pane_id: required(params.pane_id)?,
                keys: params.keys,
            })
            .map_err(link_error)?,
        (
            OperationCode::OperationPaneSendText,
            Some(api_operation_arguments::Value::PaneSendText(params)),
        ) => server
            .link_operation_app_mut()
            .link_pane_send_text(PaneSendTextParams {
                pane_id: required(params.pane_id)?,
                text: required(params.text)?,
            })
            .map_err(link_error)?,
        _ => return Err(generated::ErrorCode::InvalidArgument),
    }
    Ok(ok_result())
}

fn required<T>(value: Option<T>) -> Result<T, generated::ErrorCode> {
    value.ok_or(generated::ErrorCode::InvalidArgument)
}

fn link_error(error: (String, String)) -> generated::ErrorCode {
    match error.0.as_str() {
        "pane_not_found" => generated::ErrorCode::NotFound,
        "invalid_key" => generated::ErrorCode::InvalidArgument,
        "pane_send_failed" => generated::ErrorCode::Internal,
        _ => generated::ErrorCode::Internal,
    }
}

fn ok_result() -> ServiceCompletion {
    ServiceCompletion::result(OperationResult {
        code: ResultCode::ResultOk as i32,
        value: Some(operation_result::Value::Api(ApiOperationResult {
            value: Some(api_operation_result::Value::Ok(Default::default())),
        })),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owns_exact_pane_input_operations() {
        let owned = (1..=OperationCode::OperationPortMappings as i32)
            .filter_map(|value| OperationCode::try_from(value).ok())
            .filter(|code| handles(*code))
            .collect::<Vec<_>>();
        assert_eq!(owned, OPERATIONS);
        assert!(!handles(OperationCode::OperationPaneRename));
    }

    #[test]
    fn required_arguments_and_errors_fail_closed() {
        assert_eq!(
            required::<String>(None),
            Err(generated::ErrorCode::InvalidArgument)
        );
        assert_eq!(
            link_error(("invalid_key".into(), "ignored".into())),
            generated::ErrorCode::InvalidArgument
        );
        assert_eq!(
            link_error(("unexpected".into(), "ignored".into())),
            generated::ErrorCode::Internal
        );
    }

    #[test]
    fn successful_input_returns_typed_ok() {
        let completion = ok_result();
        let result = completion.result;
        assert_eq!(result.code, ResultCode::ResultOk as i32);
        assert!(matches!(
            result.value,
            Some(operation_result::Value::Api(ApiOperationResult {
                value: Some(api_operation_result::Value::Ok(_))
            }))
        ));
    }
}
