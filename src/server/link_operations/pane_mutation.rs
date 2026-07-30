use super::ScheduledOperation;
use crate::{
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
    OperationCode::OperationPaneClose,
    OperationCode::OperationPaneFocus,
    OperationCode::OperationPaneZoom,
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
        (OperationCode::OperationPaneClose, Some(api_operation_arguments::Value::PaneClose(p))) => {
            app.link_pane_close(&required(p.pane_id)?)
                .map_err(link_error)?;
            api_operation_result::Value::Ok(Default::default())
        }
        (OperationCode::OperationPaneFocus, Some(api_operation_arguments::Value::PaneFocus(p))) => {
            let pane = app
                .link_pane_focus(&required(p.pane_id)?)
                .map_err(link_error)?;
            api_operation_result::Value::PaneInfo(generated::ApiResultResponsePaneInfo {
                pane: Some(App::link_pane_info(pane)),
            })
        }
        (OperationCode::OperationPaneZoom, Some(api_operation_arguments::Value::PaneZoom(p))) => {
            let zoom = app
                .link_pane_zoom(p.pane_id.as_deref(), zoom_mode(p.mode)?)
                .map_err(link_error)?;
            api_operation_result::Value::PaneZoom(generated::ApiResultResponsePaneZoom {
                zoom: Some(generated::ApiResultPaneZoomResult {
                    changed: Some(zoom.changed),
                    focus_changed: Some(zoom.focus_changed),
                    focused_pane_id: Some(zoom.focused_pane_id),
                    layout: Some(App::link_layout(zoom.layout)),
                    pane_id: Some(zoom.pane_id),
                    reason: zoom.reason.map(|reason| match reason {
                        crate::api::schema::PaneZoomReason::SinglePane => {
                            generated::ApiResultPaneZoomReason::SinglePane as i32
                        }
                        crate::api::schema::PaneZoomReason::AlreadyZoomed => {
                            generated::ApiResultPaneZoomReason::AlreadyZoomed as i32
                        }
                        crate::api::schema::PaneZoomReason::AlreadyUnzoomed => {
                            generated::ApiResultPaneZoomReason::AlreadyUnzoomed as i32
                        }
                    }),
                    zoom_changed: Some(zoom.zoom_changed),
                    zoomed: Some(zoom.zoomed),
                }),
            })
        }
        _ => return Err(generated::ErrorCode::InvalidArgument),
    };
    Ok(ServiceCompletion::result(OperationResult {
        code: match operation {
            OperationCode::OperationPaneFocus => ResultCode::ResultPaneInfo,
            OperationCode::OperationPaneZoom => ResultCode::ResultPaneZoom,
            _ => ResultCode::ResultOk,
        } as i32,
        value: Some(operation_result::Value::Api(ApiOperationResult {
            value: Some(value),
        })),
    }))
}

fn required<T>(value: Option<T>) -> Result<T, generated::ErrorCode> {
    value.ok_or(generated::ErrorCode::InvalidArgument)
}

fn zoom_mode(value: Option<i32>) -> Result<crate::api::schema::PaneZoomMode, generated::ErrorCode> {
    match value
        .map(generated::ApiRequestPaneZoomMode::try_from)
        .transpose()
    {
        Ok(None | Some(generated::ApiRequestPaneZoomMode::Toggle)) => {
            Ok(crate::api::schema::PaneZoomMode::Toggle)
        }
        Ok(Some(generated::ApiRequestPaneZoomMode::On)) => Ok(crate::api::schema::PaneZoomMode::On),
        Ok(Some(generated::ApiRequestPaneZoomMode::Off)) => {
            Ok(crate::api::schema::PaneZoomMode::Off)
        }
        Ok(Some(generated::ApiRequestPaneZoomMode::Unspecified)) | Err(_) => {
            Err(generated::ErrorCode::InvalidArgument)
        }
    }
}

fn link_error(error: (String, String)) -> generated::ErrorCode {
    match error.0.as_str() {
        "pane_not_found" => generated::ErrorCode::NotFound,
        "confirmation_required" => generated::ErrorCode::FailedPrecondition,
        "pane_layout_unavailable" => generated::ErrorCode::Unavailable,
        _ => generated::ErrorCode::InvalidArgument,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owns_exact_pane_mutations() {
        let owned = (1..=OperationCode::OperationPortMappings as i32)
            .filter_map(|value| OperationCode::try_from(value).ok())
            .filter(|code| handles(*code))
            .collect::<Vec<_>>();
        assert_eq!(owned, OPERATIONS);
        assert!(!handles(OperationCode::OperationPaneFocusDirection));
        assert!(!handles(OperationCode::OperationPaneRename));
    }

    #[test]
    fn zoom_mode_preserves_default_and_rejects_unspecified() {
        assert_eq!(
            zoom_mode(None),
            Ok(crate::api::schema::PaneZoomMode::Toggle)
        );
        assert_eq!(
            zoom_mode(Some(generated::ApiRequestPaneZoomMode::Unspecified as i32)),
            Err(generated::ErrorCode::InvalidArgument)
        );
    }
}
