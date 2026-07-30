use super::ScheduledOperation;
use crate::protocol::axis_link_v1::{
    generated::{
        self, operation_arguments, operation_result, OperationCode, OperationResult, ResultCode,
    },
    runtime::{ServiceCompletion, ServiceResult},
};

const OPERATIONS: &[OperationCode] = &[
    OperationCode::OperationPaneFocusDirection,
    OperationCode::OperationPaneResize,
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
    let ownership_generation = server
        .link_snapshot(generated::Domain::Panes)
        .map_err(|_| generated::ErrorCode::Unavailable)?
        .revision;
    if ownership_generation == 0 {
        return Err(generated::ErrorCode::Internal);
    }

    let result = match (scheduled.operation, scheduled.arguments.value) {
        (
            OperationCode::OperationPaneFocusDirection,
            Some(operation_arguments::Value::PaneFocusDirection(params)),
        ) => {
            let direction = direction(params.direction)?;
            let pane_id = params
                .target
                .as_ref()
                .and_then(|target| target.pane_id.as_deref());
            let focus = server
                .link_operation_app_mut()
                .link_pane_focus_direction(pane_id, direction)
                .map_err(link_error)?;
            OperationResult {
                code: ResultCode::ResultPaneFocusDirection as i32,
                value: Some(operation_result::Value::PaneFocusDirection(
                    generated::PaneFocusDirectionResult {
                        changed: focus.changed,
                        reason: focus.reason.map(|_| "no_neighbor".into()),
                        source_pane_id: focus.source_pane_id,
                        focused_pane_id: focus.focused_pane_id,
                        layout: Some(super::pane_query::layout_state(
                            focus.layout,
                            ownership_generation,
                        )?),
                    },
                )),
            }
        }
        (
            OperationCode::OperationPaneResize,
            Some(operation_arguments::Value::PaneDirectionalResize(params)),
        ) => {
            let direction = direction(params.direction)?;
            let pane_id = params
                .target
                .as_ref()
                .and_then(|target| target.pane_id.as_deref());
            let resize = server
                .link_operation_app_mut()
                .link_pane_resize(pane_id, direction, params.amount)
                .map_err(link_error)?;
            OperationResult {
                code: ResultCode::ResultPaneResize as i32,
                value: Some(operation_result::Value::PaneResize(
                    generated::PaneResizeResult {
                        changed: resize.changed,
                        reason: resize.reason.map(|_| "unchanged".into()),
                        pane_id: resize.pane_id,
                        focused_pane_id: resize.focused_pane_id,
                        layout: Some(super::pane_query::layout_state(
                            resize.layout,
                            ownership_generation,
                        )?),
                    },
                )),
            }
        }
        _ => return Err(generated::ErrorCode::InvalidArgument),
    };
    Ok(ServiceCompletion::result(result))
}

fn direction(value: i32) -> Result<crate::api::schema::PaneDirection, generated::ErrorCode> {
    match generated::Direction::try_from(value).ok() {
        Some(generated::Direction::Left) => Ok(crate::api::schema::PaneDirection::Left),
        Some(generated::Direction::Right) => Ok(crate::api::schema::PaneDirection::Right),
        Some(generated::Direction::Up) => Ok(crate::api::schema::PaneDirection::Up),
        Some(generated::Direction::Down) => Ok(crate::api::schema::PaneDirection::Down),
        _ => Err(generated::ErrorCode::InvalidArgument),
    }
}

fn link_error(error: (&str, &str)) -> generated::ErrorCode {
    match error.0 {
        "pane_not_found" => generated::ErrorCode::NotFound,
        "pane_layout_unavailable" => generated::ErrorCode::Unavailable,
        _ => generated::ErrorCode::InvalidArgument,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owns_exact_pane_geometry_operations() {
        let owned = (1..=OperationCode::OperationPortMappings as i32)
            .filter_map(|value| OperationCode::try_from(value).ok())
            .filter(|code| handles(*code))
            .collect::<Vec<_>>();
        assert_eq!(
            owned,
            vec![
                OperationCode::OperationPaneFocusDirection,
                OperationCode::OperationPaneResize,
            ]
        );
    }

    #[test]
    fn accepts_only_dedicated_direction_values() {
        assert_eq!(
            direction(generated::Direction::Left as i32),
            Ok(crate::api::schema::PaneDirection::Left)
        );
        assert_eq!(
            direction(generated::Direction::Unspecified as i32),
            Err(generated::ErrorCode::InvalidArgument)
        );
    }
}
