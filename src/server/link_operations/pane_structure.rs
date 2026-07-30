use super::ScheduledOperation;
use crate::{
    api::schema::{
        PaneDirection, PaneMoveDestination, PaneMoveParams, PaneMoveReason, PaneSplitParams,
        PaneSwapParams, PaneSwapReason, SplitDirection,
    },
    app::App,
    protocol::axis_link_v1::{
        generated::{
            self, api_operation_arguments, api_operation_result, api_request_pane_move_destination,
            operation_arguments, operation_result, ApiOperationResult, OperationCode,
            OperationResult, ResultCode,
        },
        runtime::{ServiceCompletion, ServiceResult},
    },
};

const OPERATIONS: &[OperationCode] = &[
    OperationCode::OperationPaneMove,
    OperationCode::OperationPaneSplit,
    OperationCode::OperationPaneSwap,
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
        (OperationCode::OperationPaneSplit, Some(api_operation_arguments::Value::PaneSplit(p))) => {
            let params = PaneSplitParams {
                workspace_id: p.workspace_id,
                target_pane_id: p.target_pane_id,
                direction: split_direction(p.direction)?,
                ratio: p.ratio.map(|value| value as f32),
                cwd: p.cwd,
                focus: p.focus.unwrap_or(false),
                env: p.env,
            };
            let pane = server
                .link_operation_app_mut()
                .link_pane_split(params)
                .map_err(link_error)?;
            api_operation_result::Value::PaneInfo(generated::ApiResultResponsePaneInfo {
                pane: Some(App::link_pane_info(pane)),
            })
        }
        (OperationCode::OperationPaneSwap, Some(api_operation_arguments::Value::PaneSwap(p))) => {
            let params = PaneSwapParams {
                pane_id: p.pane_id,
                direction: p.direction.map(pane_direction).transpose()?,
                source_pane_id: p.source_pane_id,
                target_pane_id: p.target_pane_id,
            };
            let swap = server
                .link_operation_app_mut()
                .link_pane_swap(params)
                .map_err(link_error)?;
            api_operation_result::Value::PaneSwap(generated::ApiResultResponsePaneSwap {
                swap: Some(generated::ApiResultPaneSwapResult {
                    changed: Some(swap.changed),
                    focused_pane_id: Some(swap.focused_pane_id),
                    layout: Some(App::link_layout(swap.layout)),
                    reason: swap.reason.map(swap_reason),
                    source_pane_id: Some(swap.source_pane_id),
                    target_pane_id: swap.target_pane_id,
                }),
            })
        }
        (OperationCode::OperationPaneMove, Some(api_operation_arguments::Value::PaneMove(p))) => {
            let params = PaneMoveParams {
                pane_id: p.pane_id.ok_or(generated::ErrorCode::InvalidArgument)?,
                destination: move_destination(
                    p.destination.ok_or(generated::ErrorCode::InvalidArgument)?,
                )?,
                focus: p.focus.unwrap_or(true),
            };
            let moved = server
                .link_operation_app_mut()
                .link_pane_move(params)
                .map_err(link_error)?;
            api_operation_result::Value::PaneMove(generated::ApiResultResponsePaneMove {
                move_result: Some(generated::ApiResultPaneMoveResult {
                    changed: Some(moved.changed),
                    closed_tab_id: moved.closed_tab_id,
                    closed_workspace_id: moved.closed_workspace_id,
                    created_tab: moved.created_tab.map(App::link_tab_info),
                    created_workspace: moved.created_workspace.map(App::link_workspace_info),
                    focused_pane_id: Some(moved.focused_pane_id),
                    pane: Some(App::link_pane_info(*moved.pane)),
                    previous_pane_id: Some(moved.previous_pane_id),
                    previous_tab_id: Some(moved.previous_tab_id),
                    previous_workspace_id: Some(moved.previous_workspace_id),
                    reason: moved.reason.map(move_reason),
                    source_layout: moved.source_layout.map(|layout| App::link_layout(*layout)),
                    target_layout: Some(App::link_layout(*moved.target_layout)),
                }),
            })
        }
        _ => return Err(generated::ErrorCode::InvalidArgument),
    };
    Ok(ServiceCompletion::result(OperationResult {
        code: match operation {
            OperationCode::OperationPaneMove => ResultCode::ResultPaneMove,
            OperationCode::OperationPaneSplit => ResultCode::ResultPaneInfo,
            OperationCode::OperationPaneSwap => ResultCode::ResultPaneSwap,
            _ => return Err(generated::ErrorCode::UnsupportedOperation),
        } as i32,
        value: Some(operation_result::Value::Api(ApiOperationResult {
            value: Some(value),
        })),
    }))
}

fn pane_direction(value: i32) -> Result<PaneDirection, generated::ErrorCode> {
    match generated::ApiRequestPaneDirection::try_from(value).ok() {
        Some(generated::ApiRequestPaneDirection::Left) => Ok(PaneDirection::Left),
        Some(generated::ApiRequestPaneDirection::Right) => Ok(PaneDirection::Right),
        Some(generated::ApiRequestPaneDirection::Up) => Ok(PaneDirection::Up),
        Some(generated::ApiRequestPaneDirection::Down) => Ok(PaneDirection::Down),
        _ => Err(generated::ErrorCode::InvalidArgument),
    }
}

fn split_direction(value: Option<i32>) -> Result<SplitDirection, generated::ErrorCode> {
    match value.and_then(|value| generated::ApiRequestSplitDirection::try_from(value).ok()) {
        Some(generated::ApiRequestSplitDirection::Right) => Ok(SplitDirection::Right),
        Some(generated::ApiRequestSplitDirection::Down) => Ok(SplitDirection::Down),
        _ => Err(generated::ErrorCode::InvalidArgument),
    }
}

fn move_destination(
    destination: generated::ApiRequestPaneMoveDestination,
) -> Result<PaneMoveDestination, generated::ErrorCode> {
    match destination.value {
        Some(api_request_pane_move_destination::Value::Tab(tab)) => Ok(PaneMoveDestination::Tab {
            tab_id: tab.tab_id.ok_or(generated::ErrorCode::InvalidArgument)?,
            target_pane_id: tab.target_pane_id,
            split: split_direction(tab.split)?,
            ratio: tab.ratio.map(|value| value as f32),
        }),
        Some(api_request_pane_move_destination::Value::NewTab(tab)) => {
            Ok(PaneMoveDestination::NewTab {
                workspace_id: tab.workspace_id,
                label: tab.label,
            })
        }
        Some(api_request_pane_move_destination::Value::NewWorkspace(workspace)) => {
            Ok(PaneMoveDestination::NewWorkspace {
                label: workspace.label,
                tab_label: workspace.tab_label,
            })
        }
        None => Err(generated::ErrorCode::InvalidArgument),
    }
}

fn move_reason(reason: PaneMoveReason) -> i32 {
    (match reason {
        PaneMoveReason::SameTab => generated::ApiResultPaneMoveReason::SameTab,
        PaneMoveReason::ZoomedTab => generated::ApiResultPaneMoveReason::ZoomedTab,
    }) as i32
}

fn swap_reason(reason: PaneSwapReason) -> i32 {
    (match reason {
        PaneSwapReason::NoNeighbor => generated::ApiResultPaneSwapReason::NoNeighbor,
        PaneSwapReason::SamePane => generated::ApiResultPaneSwapReason::SamePane,
        PaneSwapReason::NotFound => generated::ApiResultPaneSwapReason::NotFound,
        PaneSwapReason::CrossTab => generated::ApiResultPaneSwapReason::CrossTab,
    }) as i32
}

fn link_error(error: (String, String)) -> generated::ErrorCode {
    match error.0.as_str() {
        "pane_not_found" | "target_pane_not_found" | "tab_not_found" | "workspace_not_found" => {
            generated::ErrorCode::NotFound
        }
        "pane_layout_unavailable" => generated::ErrorCode::Unavailable,
        "pane_split_failed" | "pane_move_failed" => generated::ErrorCode::FailedPrecondition,
        _ => generated::ErrorCode::InvalidArgument,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owns_exact_pane_structure_operations() {
        let owned = (1..=OperationCode::OperationPortMappings as i32)
            .filter_map(|value| OperationCode::try_from(value).ok())
            .filter(|code| handles(*code))
            .collect::<Vec<_>>();
        assert_eq!(owned, OPERATIONS);
        assert!(!handles(OperationCode::OperationPaneResize));
    }

    #[test]
    fn typed_arguments_reject_unspecified_values() {
        assert_eq!(
            split_direction(Some(
                generated::ApiRequestSplitDirection::Unspecified as i32
            )),
            Err(generated::ErrorCode::InvalidArgument)
        );
        assert_eq!(
            pane_direction(generated::ApiRequestPaneDirection::Unspecified as i32),
            Err(generated::ErrorCode::InvalidArgument)
        );
    }

    #[test]
    fn move_destination_requires_a_typed_destination() {
        assert_eq!(
            move_destination(generated::ApiRequestPaneMoveDestination::default()),
            Err(generated::ErrorCode::InvalidArgument)
        );
    }
}
