use super::{OperationDispatch, ScheduledOperation};
use crate::api::schema::IntegrationTarget;
use crate::protocol::axis_link_v1::{
    generated::{
        self, api_operation_arguments, operation_arguments, operation_result, OperationCode,
    },
    runtime::{ServiceCompletion, ServiceResult},
};

pub(super) fn handles(code: OperationCode) -> bool {
    matches!(
        code,
        OperationCode::OperationIntegrationInstall
            | OperationCode::OperationIntegrationUninstall
            | OperationCode::OperationBrowserOpen
            | OperationCode::OperationClipboardReadText
            | OperationCode::OperationClipboardReadMedia
            | OperationCode::OperationClipboardWriteText
            | OperationCode::OperationClipboardWriteMedia
            | OperationCode::OperationClipboardContentRequestText
            | OperationCode::OperationClipboardContentRequestMedia
            | OperationCode::OperationClientWindowTitleSet
            | OperationCode::OperationClientWindowTitleClear
            | OperationCode::OperationNotificationShow
    )
}

pub(super) fn dispatch(
    server: &mut crate::server::headless::HeadlessServer,
    operation: ScheduledOperation,
) -> OperationDispatch {
    let result = match operation.operation {
        OperationCode::OperationIntegrationInstall => integration(operation, true),
        OperationCode::OperationIntegrationUninstall => integration(operation, false),
        OperationCode::OperationBrowserOpen
        | OperationCode::OperationClipboardReadText
        | OperationCode::OperationClipboardReadMedia
        | OperationCode::OperationClipboardWriteText
        | OperationCode::OperationClipboardWriteMedia
        | OperationCode::OperationClipboardContentRequestText
        | OperationCode::OperationClipboardContentRequestMedia
        | OperationCode::OperationClientWindowTitleSet
        | OperationCode::OperationClientWindowTitleClear
        | OperationCode::OperationNotificationShow => return client_effect(server, operation),
        _ => Err(generated::ErrorCode::UnsupportedOperation),
    };
    OperationDispatch::Complete(Box::new(result))
}

fn client_effect(
    server: &mut crate::server::headless::HeadlessServer,
    operation: ScheduledOperation,
) -> OperationDispatch {
    use generated::{
        api_operation_arguments::Value as ApiValue, api_operation_result::Value as ApiResultValue,
        client_effect::Effect,
    };

    let Some(argument_value) = operation.arguments.value.clone() else {
        return OperationDispatch::Complete(Box::new(Err(generated::ErrorCode::InvalidArgument)));
    };
    if let operation_arguments::Value::Clipboard(request) = argument_value {
        return clipboard_effect(server, operation, request);
    }
    let operation_arguments::Value::Api(arguments) = &argument_value else {
        return OperationDispatch::Complete(Box::new(Err(generated::ErrorCode::InvalidArgument)));
    };
    let built = match (operation.operation, arguments.value.as_ref()) {
        (OperationCode::OperationBrowserOpen, Some(ApiValue::BrowserOpen(params))) => {
            let url = match browser_url(params) {
                Ok(url) => url,
                Err(error) => return OperationDispatch::Complete(Box::new(Err(error))),
            };
            let (workspace_id, pane_id, projected_generation, target) =
                match owner_effect_target(server, &operation, arguments) {
                    Ok(Some(target)) => target,
                    Ok(None) => {
                        return OperationDispatch::Complete(Box::new(Err(
                            generated::ErrorCode::PermissionDenied,
                        )))
                    }
                    Err(error) => return OperationDispatch::Complete(Box::new(Err(error))),
                };
            (
                workspace_id.clone(),
                pane_id.clone(),
                projected_generation,
                Effect::BrowserOpen(generated::BrowserTarget {
                    url,
                    workspace_id,
                    pane_id,
                    ownership_generation: projected_generation,
                    target_attachment_id: target.to_vec(),
                }),
                ApiResultValue::Ok(generated::ApiResultResponseOk {}),
                target,
            )
        }
        (
            OperationCode::OperationClientWindowTitleSet,
            Some(ApiValue::ClientWindowTitleSet(params)),
        ) => {
            let Some(title) = params.title.clone() else {
                return OperationDispatch::Complete(Box::new(Err(
                    generated::ErrorCode::InvalidArgument,
                )));
            };
            let (workspace_id, pane_id, generation, target) =
                match owner_effect_target(server, &operation, arguments) {
                    Ok(Some(target)) => target,
                    Ok(None) => return no_foreground_client(operation),
                    Err(error) => return OperationDispatch::Complete(Box::new(Err(error))),
                };
            (
                workspace_id,
                pane_id,
                generation,
                Effect::WindowTitle(generated::WindowTitle { title: Some(title) }),
                ApiResultValue::ClientWindowTitle(generated::ApiResultResponseClientWindowTitle {
                    changed: Some(true),
                    reason: Some(generated::ApiResultClientWindowTitleReason::Set as i32),
                }),
                target,
            )
        }
        (
            OperationCode::OperationClientWindowTitleClear,
            Some(ApiValue::ClientWindowTitleClear(_)),
        ) => {
            let (workspace_id, pane_id, generation, target) =
                match owner_effect_target(server, &operation, arguments) {
                    Ok(Some(target)) => target,
                    Ok(None) => return no_foreground_client(operation),
                    Err(error) => return OperationDispatch::Complete(Box::new(Err(error))),
                };
            (
                workspace_id,
                pane_id,
                generation,
                Effect::WindowTitle(generated::WindowTitle { title: None }),
                ApiResultValue::ClientWindowTitle(generated::ApiResultResponseClientWindowTitle {
                    changed: Some(true),
                    reason: Some(generated::ApiResultClientWindowTitleReason::Cleared as i32),
                }),
                target,
            )
        }
        (OperationCode::OperationNotificationShow, Some(ApiValue::NotificationShow(params))) => {
            let Some(title) = params.title.clone() else {
                return OperationDispatch::Complete(Box::new(Err(
                    generated::ErrorCode::InvalidArgument,
                )));
            };
            let (workspace_id, pane_id, generation, target) =
                match owner_effect_target(server, &operation, arguments) {
                    Ok(Some(target)) => target,
                    Ok(None) => return no_foreground_client(operation),
                    Err(error) => return OperationDispatch::Complete(Box::new(Err(error))),
                };
            let level = params
                .sound
                .and_then(|value| generated::ApiRequestNotificationShowSound::try_from(value).ok())
                .map(|v| v.as_str_name().to_ascii_lowercase())
                .unwrap_or_else(|| "none".into());
            (
                workspace_id,
                pane_id,
                generation,
                Effect::Notification(generated::Notification {
                    title,
                    body: params.body.clone().unwrap_or_default(),
                    level,
                }),
                ApiResultValue::NotificationShow(generated::ApiResultResponseNotificationShow {
                    shown: Some(true),
                    reason: Some(generated::ApiResultNotificationShowReason::Shown as i32),
                }),
                target,
            )
        }
        _ => {
            return OperationDispatch::Complete(Box::new(Err(
                generated::ErrorCode::InvalidArgument,
            )));
        }
    };
    let (workspace_id, pane_id, ownership_generation, effect, response, target_attachment_id) =
        built;
    let mut success = ServiceCompletion::result(generated::OperationResult {
        code: operation.context.metadata.result_code as i32,
        value: Some(operation_result::Value::Api(
            generated::ApiOperationResult {
                value: Some(response),
            },
        )),
    });
    if operation.context.metadata.mutation
        == crate::protocol::axis_link_v1::operation::MutationPolicy::Required
    {
        success.mark_owner_reconciled();
    }
    let message = generated::ClientEffect {
        request_id: operation.key.request_id,
        initiating_principal: Some(operation.context.authority.principal.proto()),
        workspace_id,
        pane_id,
        ownership_generation,
        target_attachment_id: target_attachment_id.to_vec(),
        required_capability: operation.context.metadata.capability as i32,
        effect: Some(effect),
    };
    let result = server.begin_client_effect(operation.key, message, success);
    match result {
        Ok(()) => OperationDispatch::AwaitingClientEffect,
        Err(error) => OperationDispatch::Complete(Box::new(Err(error))),
    }
}

fn no_foreground_client(operation: ScheduledOperation) -> OperationDispatch {
    let Some(value) = no_foreground_client_value(operation.operation) else {
        return OperationDispatch::Complete(Box::new(Err(generated::ErrorCode::PermissionDenied)));
    };
    OperationDispatch::Complete(Box::new(Ok(ServiceCompletion::result(
        generated::OperationResult {
            code: operation.context.metadata.result_code as i32,
            value: Some(operation_result::Value::Api(
                generated::ApiOperationResult { value: Some(value) },
            )),
        },
    ))))
}

fn no_foreground_client_value(
    operation: OperationCode,
) -> Option<generated::api_operation_result::Value> {
    use generated::api_operation_result::Value;

    Some(match operation {
        OperationCode::OperationClientWindowTitleSet
        | OperationCode::OperationClientWindowTitleClear => {
            Value::ClientWindowTitle(generated::ApiResultResponseClientWindowTitle {
                changed: Some(false),
                reason: Some(
                    generated::ApiResultClientWindowTitleReason::NoForegroundClient as i32,
                ),
            })
        }
        OperationCode::OperationNotificationShow => {
            Value::NotificationShow(generated::ApiResultResponseNotificationShow {
                shown: Some(false),
                reason: Some(generated::ApiResultNotificationShowReason::NoForegroundClient as i32),
            })
        }
        _ => return None,
    })
}

fn owner_effect_target(
    server: &crate::server::headless::HeadlessServer,
    operation: &ScheduledOperation,
    arguments: &generated::ApiOperationArguments,
) -> Result<Option<(String, String, u64, [u8; 16])>, generated::ErrorCode> {
    let authority = arguments
        .authority
        .as_ref()
        .ok_or(generated::ErrorCode::InvalidArgument)?;
    let workspace_id = authority
        .workspace_id
        .clone()
        .ok_or(generated::ErrorCode::InvalidArgument)?;
    let pane_id = authority
        .pane_id
        .clone()
        .ok_or(generated::ErrorCode::InvalidArgument)?;
    let generation = authority
        .ownership_generation
        .ok_or(generated::ErrorCode::InvalidArgument)?;
    let explicit_target = authority
        .target_attachment_id
        .as_deref()
        .map(<[u8; 16]>::try_from)
        .transpose()
        .map_err(|_| generated::ErrorCode::InvalidArgument)?;
    let target = server.owner_effect_target(
        operation.key,
        &workspace_id,
        &pane_id,
        generation,
        explicit_target,
    )?;
    Ok(target.map(|(target, projected_generation)| {
        (workspace_id, pane_id, projected_generation, target)
    }))
}

fn browser_url(
    params: &generated::ApiRequestBrowserOpenParams,
) -> Result<String, generated::ErrorCode> {
    let url = params
        .url
        .clone()
        .ok_or(generated::ErrorCode::InvalidArgument)?;
    crate::browser_url::validate_browser_open_url(&url)
        .map_err(|_| generated::ErrorCode::InvalidArgument)?;
    Ok(url)
}

fn clipboard_effect(
    server: &mut crate::server::headless::HeadlessServer,
    operation: ScheduledOperation,
    request: generated::ClipboardRequest,
) -> OperationDispatch {
    use generated::{client_effect::Effect, operation_result::Value};

    if !crate::protocol::axis_link_v1::operation::valid_clipboard_request(
        operation.operation,
        &request,
    ) {
        return OperationDispatch::Complete(Box::new(Err(generated::ErrorCode::InvalidArgument)));
    }
    let attachment_id = operation.context.authority.attachment_id;
    let Ok(target) = <[u8; 16]>::try_from(request.target_attachment_id.as_slice()) else {
        return OperationDispatch::Complete(Box::new(Err(generated::ErrorCode::InvalidArgument)));
    };
    if target != attachment_id {
        return OperationDispatch::Complete(Box::new(Err(generated::ErrorCode::PermissionDenied)));
    }
    let success_value = match operation.operation {
        OperationCode::OperationClipboardWriteText
        | OperationCode::OperationClipboardWriteMedia => Value::Empty(generated::EmptyResult {}),
        _ => Value::ClipboardOffer(generated::ClipboardOffer::default()),
    };
    let success = ServiceCompletion::result(generated::OperationResult {
        code: operation.context.metadata.result_code as i32,
        value: Some(success_value),
    });
    let message = generated::ClientEffect {
        request_id: operation.key.request_id,
        initiating_principal: Some(operation.context.authority.principal.proto()),
        workspace_id: request.workspace_id.clone(),
        pane_id: request.pane_id.clone(),
        ownership_generation: request.ownership_generation,
        target_attachment_id: request.target_attachment_id.clone(),
        required_capability: operation.context.metadata.capability as i32,
        effect: Some(Effect::Clipboard(request)),
    };
    match server.begin_client_effect(operation.key, message, success) {
        Ok(()) => OperationDispatch::AwaitingClientEffect,
        Err(error) => OperationDispatch::Complete(Box::new(Err(error))),
    }
}

fn integration(operation: ScheduledOperation, install: bool) -> ServiceResult {
    let operation_arguments::Value::Api(arguments) = operation
        .arguments
        .value
        .ok_or(generated::ErrorCode::InvalidArgument)?
    else {
        return Err(generated::ErrorCode::InvalidArgument);
    };
    let target = match arguments
        .value
        .ok_or(generated::ErrorCode::InvalidArgument)?
    {
        api_operation_arguments::Value::IntegrationInstall(value) if install => value.target,
        api_operation_arguments::Value::IntegrationUninstall(value) if !install => value.target,
        _ => return Err(generated::ErrorCode::InvalidArgument),
    }
    .and_then(|value| generated::ApiRequestIntegrationTarget::try_from(value).ok())
    .and_then(integration_target)
    .ok_or(generated::ErrorCode::InvalidArgument)?;

    let messages = if install {
        crate::integration::install_target(target)
    } else {
        crate::integration::uninstall_target(target)
    }
    .map_err(|_| generated::ErrorCode::Internal)?;
    let target = target as i32;
    let value = if install {
        generated::api_operation_result::Value::IntegrationInstall(
            generated::ApiResultResponseIntegrationInstall {
                details: Some(generated::ApiResultIntegrationInstallResult { messages }),
                target: Some(target),
            },
        )
    } else {
        generated::api_operation_result::Value::IntegrationUninstall(
            generated::ApiResultResponseIntegrationUninstall {
                details: Some(generated::ApiResultIntegrationUninstallResult { messages }),
                target: Some(target),
            },
        )
    };
    let code = if install {
        generated::ResultCode::ResultIntegrationInstall
    } else {
        generated::ResultCode::ResultIntegrationUninstall
    };
    Ok(ServiceCompletion::result(generated::OperationResult {
        code: code as i32,
        value: Some(operation_result::Value::Api(
            generated::ApiOperationResult { value: Some(value) },
        )),
    }))
}

fn integration_target(value: generated::ApiRequestIntegrationTarget) -> Option<IntegrationTarget> {
    use generated::ApiRequestIntegrationTarget as Wire;
    Some(match value {
        Wire::Unspecified => return None,
        Wire::Pi => IntegrationTarget::Pi,
        Wire::Omp => IntegrationTarget::Omp,
        Wire::Claude => IntegrationTarget::Claude,
        Wire::Codex => IntegrationTarget::Codex,
        Wire::Copilot => IntegrationTarget::Copilot,
        Wire::Devin => IntegrationTarget::Devin,
        Wire::Droid => IntegrationTarget::Droid,
        Wire::Kimi => IntegrationTarget::Kimi,
        Wire::Opencode => IntegrationTarget::Opencode,
        Wire::Kilo => IntegrationTarget::Kilo,
        Wire::Hermes => IntegrationTarget::Hermes,
        Wire::Qodercli => IntegrationTarget::Qodercli,
        Wire::Cursor => IntegrationTarget::Cursor,
        Wire::Mastracode => IntegrationTarget::Mastracode,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operation_mapping_is_explicit() {
        assert!(handles(OperationCode::OperationIntegrationInstall));
        assert!(handles(OperationCode::OperationBrowserOpen));
        assert!(handles(OperationCode::OperationNotificationShow));
        assert!(!handles(OperationCode::OperationPluginPaneClose));
        for operation in [
            OperationCode::OperationClipboardReadText,
            OperationCode::OperationClipboardReadMedia,
            OperationCode::OperationClipboardWriteText,
            OperationCode::OperationClipboardWriteMedia,
            OperationCode::OperationClipboardContentRequestText,
            OperationCode::OperationClipboardContentRequestMedia,
        ] {
            assert!(handles(operation));
        }
        assert!(!handles(OperationCode::OperationPaneList));
    }

    #[test]
    fn link_client_effect_owner_correlation_rejects_invalid_browser_url() {
        assert_eq!(
            browser_url(&generated::ApiRequestBrowserOpenParams {
                url: Some("file:///not-a-browser-target".into()),
                ..Default::default()
            }),
            Err(generated::ErrorCode::InvalidArgument)
        );
    }

    #[test]
    fn no_foreground_owner_results_are_truthful_for_title_and_notification() {
        for operation in [
            OperationCode::OperationClientWindowTitleSet,
            OperationCode::OperationClientWindowTitleClear,
        ] {
            assert!(matches!(
                no_foreground_client_value(operation),
                Some(generated::api_operation_result::Value::ClientWindowTitle(
                    generated::ApiResultResponseClientWindowTitle {
                        changed: Some(false),
                        reason: Some(reason),
                    }
                )) if reason
                    == generated::ApiResultClientWindowTitleReason::NoForegroundClient as i32
            ));
        }
        assert!(matches!(
            no_foreground_client_value(OperationCode::OperationNotificationShow),
            Some(generated::api_operation_result::Value::NotificationShow(
                generated::ApiResultResponseNotificationShow {
                    shown: Some(false),
                    reason: Some(reason),
                }
            )) if reason
                == generated::ApiResultNotificationShowReason::NoForegroundClient as i32
        ));
        assert_eq!(
            no_foreground_client_value(OperationCode::OperationBrowserOpen),
            None
        );
    }
}
