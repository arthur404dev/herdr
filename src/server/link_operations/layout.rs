use super::ScheduledOperation;
use crate::api::schema::{
    LayoutApplyParams, LayoutDescription, LayoutExportParams, LayoutNode, LayoutPane,
    LayoutSetSplitRatioParams, SplitDirection,
};
use crate::protocol::axis_link_v1::{
    generated::{
        self, api_operation_arguments, api_operation_result, api_request_layout_node,
        api_result_layout_node, operation_arguments, operation_result, ApiOperationResult,
        OperationCode, OperationResult, ResultCode,
    },
    runtime::{ServiceCompletion, ServiceResult},
};

pub(super) fn handles(code: OperationCode) -> bool {
    matches!(
        code,
        OperationCode::OperationLayoutExport
            | OperationCode::OperationLayoutApply
            | OperationCode::OperationLayoutSetSplitRatio
    )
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
            OperationCode::OperationLayoutExport,
            Some(api_operation_arguments::Value::LayoutExport(params)),
        ) => api_operation_result::Value::LayoutExport(generated::ApiResultResponseLayoutExport {
            layout: Some(layout(
                app.link_layout_export(LayoutExportParams {
                    pane_id: params.pane_id,
                    tab_id: params.tab_id,
                })
                .map_err(|error| error_code(&error.0))?,
            )),
        }),
        (
            OperationCode::OperationLayoutApply,
            Some(api_operation_arguments::Value::LayoutApply(params)),
        ) => api_operation_result::Value::LayoutApply(generated::ApiResultResponseLayoutApply {
            layout: Some(layout(
                app.link_layout_apply(layout_apply(params)?)
                    .map_err(|error| error_code(&error.0))?,
            )),
        }),
        (
            OperationCode::OperationLayoutSetSplitRatio,
            Some(api_operation_arguments::Value::LayoutSetSplitRatio(params)),
        ) => api_operation_result::Value::LayoutSplitRatioSet(
            generated::ApiResultResponseLayoutSplitRatioSet {
                layout: Some(layout(
                    app.link_layout_set_split_ratio(LayoutSetSplitRatioParams {
                        pane_id: params.pane_id,
                        path: params.path,
                        ratio: params.ratio.ok_or(generated::ErrorCode::InvalidArgument)? as f32,
                        tab_id: params.tab_id,
                    })
                    .map_err(|error| error_code(&error.0))?,
                )),
            },
        ),
        _ => return Err(generated::ErrorCode::InvalidArgument),
    };
    Ok(ServiceCompletion::result(OperationResult {
        code: match operation {
            OperationCode::OperationLayoutApply => ResultCode::ResultLayoutApply,
            OperationCode::OperationLayoutExport => ResultCode::ResultLayoutExport,
            OperationCode::OperationLayoutSetSplitRatio => ResultCode::ResultLayoutSplitRatioSet,
            _ => return Err(generated::ErrorCode::UnsupportedOperation),
        } as i32,
        value: Some(operation_result::Value::Api(ApiOperationResult {
            value: Some(value),
        })),
    }))
}

fn layout_apply(
    params: generated::ApiRequestLayoutApplyParams,
) -> Result<LayoutApplyParams, generated::ErrorCode> {
    Ok(LayoutApplyParams {
        workspace_id: params.workspace_id,
        tab_id: params.tab_id,
        tab_label: params.tab_label,
        focus: params.focus.unwrap_or(false),
        root: request_node(params.root.ok_or(generated::ErrorCode::InvalidArgument)?)?,
    })
}

fn request_node(node: generated::ApiRequestLayoutNode) -> Result<LayoutNode, generated::ErrorCode> {
    match node.value {
        Some(api_request_layout_node::Value::Pane(pane)) => Ok(LayoutNode::Pane {
            pane: LayoutPane {
                pane_id: pane.pane_id,
                label: pane.label,
                cwd: pane.cwd,
                command: (!pane.command.is_empty()).then_some(pane.command),
                env: pane.env,
            },
        }),
        Some(api_request_layout_node::Value::Split(split)) => Ok(LayoutNode::Split {
            direction: match split
                .direction
                .and_then(|value| generated::ApiRequestSplitDirection::try_from(value).ok())
            {
                Some(generated::ApiRequestSplitDirection::Right) => SplitDirection::Right,
                Some(generated::ApiRequestSplitDirection::Down) => SplitDirection::Down,
                _ => return Err(generated::ErrorCode::InvalidArgument),
            },
            ratio: split.ratio.ok_or(generated::ErrorCode::InvalidArgument)? as f32,
            first: Box::new(request_node(
                *split.first.ok_or(generated::ErrorCode::InvalidArgument)?,
            )?),
            second: Box::new(request_node(
                *split.second.ok_or(generated::ErrorCode::InvalidArgument)?,
            )?),
        }),
        None => Err(generated::ErrorCode::InvalidArgument),
    }
}

fn layout(value: LayoutDescription) -> generated::ApiResultLayoutDescription {
    generated::ApiResultLayoutDescription {
        focused_pane_id: Some(value.focused_pane_id),
        root: Some(result_node(value.root)),
        tab_id: Some(value.tab_id),
        workspace_id: Some(value.workspace_id),
        zoomed: Some(value.zoomed),
    }
}

fn result_node(node: LayoutNode) -> generated::ApiResultLayoutNode {
    let value = match node {
        LayoutNode::Pane { pane } => {
            api_result_layout_node::Value::Pane(generated::ApiResultLayoutNodePane {
                command: pane.command.unwrap_or_default(),
                cwd: pane.cwd,
                env: pane.env,
                label: pane.label,
                pane_id: pane.pane_id,
            })
        }
        LayoutNode::Split {
            direction,
            ratio,
            first,
            second,
        } => api_result_layout_node::Value::Split(Box::new(generated::ApiResultLayoutNodeSplit {
            direction: Some(match direction {
                SplitDirection::Right => generated::ApiResultSplitDirection::Right,
                SplitDirection::Down => generated::ApiResultSplitDirection::Down,
            } as i32),
            first: Some(Box::new(result_node(*first))),
            ratio: Some(ratio as f64),
            second: Some(Box::new(result_node(*second))),
        })),
    };
    generated::ApiResultLayoutNode { value: Some(value) }
}

fn error_code(code: &str) -> generated::ErrorCode {
    match code {
        "invalid_target" | "invalid_layout" | "invalid_ratio" | "invalid_env" => {
            generated::ErrorCode::InvalidArgument
        }
        "workspace_not_found" | "tab_not_found" | "layout_not_found" | "split_not_found" => {
            generated::ErrorCode::NotFound
        }
        "layout_apply_failed" => generated::ErrorCode::Internal,
        _ => generated::ErrorCode::Internal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owns_exact_layout_operations() {
        assert!(handles(OperationCode::OperationLayoutExport));
        assert!(handles(OperationCode::OperationLayoutApply));
        assert!(handles(OperationCode::OperationLayoutSetSplitRatio));
        assert!(!handles(OperationCode::OperationTabCreate));
    }

    #[test]
    fn layout_node_conversion_preserves_tree() {
        let node = LayoutNode::Split {
            direction: SplitDirection::Right,
            ratio: 0.7,
            first: Box::new(LayoutNode::Pane {
                pane: LayoutPane::default(),
            }),
            second: Box::new(LayoutNode::Pane {
                pane: LayoutPane {
                    label: Some("tests".into()),
                    ..Default::default()
                },
            }),
        };
        let converted = result_node(node);
        let Some(api_result_layout_node::Value::Split(split)) = converted.value else {
            panic!("expected split");
        };
        assert_eq!(
            split.direction,
            Some(generated::ApiResultSplitDirection::Right as i32)
        );
        assert_eq!(split.ratio, Some(0.7_f32 as f64));
    }
}
