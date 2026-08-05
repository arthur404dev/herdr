use super::{DeferredOperation, OperationDispatch, ScheduledOperation};
use crate::events::{DeferredWorktreeError, DeferredWorktreeOutcome, DeferredWorktreeResponse};
use crate::protocol::axis_link_v1::{
    generated::{
        self, api_operation_arguments, api_operation_result, operation_arguments, operation_result,
        ApiOperationResult, OperationCode, OperationResult, ResultCode,
    },
    runtime::{ServiceCompletion, ServiceResult},
};

pub(super) fn handles(operation: OperationCode) -> bool {
    matches!(
        operation,
        OperationCode::OperationWorktreeCreate | OperationCode::OperationWorktreeRemove
    )
}

pub(super) fn dispatch(
    server: &mut crate::server::headless::HeadlessServer,
    scheduled: ScheduledOperation,
) -> OperationDispatch {
    let Some(operation_arguments::Value::Api(api)) = scheduled.arguments.value else {
        return complete(Err(generated::ErrorCode::InvalidArgument));
    };
    let (respond_to, response) = std::sync::mpsc::channel();
    match (scheduled.operation, api.value) {
        (
            OperationCode::OperationWorktreeCreate,
            Some(api_operation_arguments::Value::WorktreeCreate(params)),
        ) => server.link_operation_app_mut().start_link_worktree_create(
            crate::api::schema::WorktreeCreateParams {
                workspace_id: params.workspace_id,
                cwd: params.cwd,
                branch: params.branch,
                base: params.base,
                path: params.path,
                label: params.label,
                focus: params.focus.unwrap_or(false),
            },
            respond_to,
        ),
        (
            OperationCode::OperationWorktreeRemove,
            Some(api_operation_arguments::Value::WorktreeRemove(params)),
        ) => {
            let Some(workspace_id) = params.workspace_id else {
                return complete(Err(generated::ErrorCode::InvalidArgument));
            };
            server.link_operation_app_mut().start_link_worktree_remove(
                crate::api::schema::WorktreeRemoveParams {
                    workspace_id,
                    force: params.force.unwrap_or(false),
                },
                respond_to,
            );
        }
        _ => return complete(Err(generated::ErrorCode::InvalidArgument)),
    }
    OperationDispatch::Deferred(DeferredOperation::Worktree(response))
}

pub(crate) fn complete_response(response: DeferredWorktreeResponse) -> ServiceResult {
    let result = match response.map_err(map_error)? {
        DeferredWorktreeOutcome::Created {
            workspace,
            tab,
            root_pane,
            worktree,
        } => OperationResult {
            code: ResultCode::ResultWorktreeCreated as i32,
            value: Some(operation_result::Value::Api(ApiOperationResult {
                value: Some(api_operation_result::Value::WorktreeCreated(
                    generated::ApiResultResponseWorktreeCreated {
                        workspace: Some(crate::app::App::link_workspace_info(*workspace)),
                        tab: Some(crate::app::App::link_tab_info(tab)),
                        root_pane: Some(crate::app::App::link_pane_info(*root_pane)),
                        worktree: Some(crate::app::App::link_worktree_info(worktree)),
                    },
                )),
            })),
        },
        DeferredWorktreeOutcome::Removed {
            workspace_id,
            path,
            forced,
        } => OperationResult {
            code: ResultCode::ResultWorktreeRemoved as i32,
            value: Some(operation_result::Value::Api(ApiOperationResult {
                value: Some(api_operation_result::Value::WorktreeRemoved(
                    generated::ApiResultResponseWorktreeRemoved {
                        workspace_id: Some(workspace_id),
                        path: Some(path),
                        forced: Some(forced),
                    },
                )),
            })),
        },
    };
    let mut completion = ServiceCompletion::result(result);
    completion.mark_owner_reconciled();
    Ok(completion)
}

fn complete(result: ServiceResult) -> OperationDispatch {
    OperationDispatch::Complete(Box::new(result))
}

fn map_error(error: DeferredWorktreeError) -> generated::ErrorCode {
    match error.code.as_str() {
        "invalid_request" => generated::ErrorCode::InvalidArgument,
        "workspace_not_found" => generated::ErrorCode::NotFound,
        "dirty_worktree_requires_force" => generated::ErrorCode::FailedPrecondition,
        _ => generated::ErrorCode::Internal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owns_only_deferred_worktree_mutations() {
        assert!(handles(OperationCode::OperationWorktreeCreate));
        assert!(handles(OperationCode::OperationWorktreeRemove));
        assert!(!handles(OperationCode::OperationWorktreeOpen));
    }

    #[test]
    fn typed_outcomes_build_closed_link_results() {
        let removed = complete_response(Ok(DeferredWorktreeOutcome::Removed {
            workspace_id: "w_1".into(),
            path: "/tmp/worktree".into(),
            forced: true,
        }))
        .unwrap();
        assert_eq!(
            removed.result.code,
            ResultCode::ResultWorktreeRemoved as i32
        );
        assert!(crate::protocol::axis_link_v1::operation::validate_result(
            crate::protocol::axis_link_v1::operation::metadata(
                OperationCode::OperationWorktreeRemove
            )
            .unwrap(),
            &removed.result,
        ));
        assert_eq!(
            map_error(DeferredWorktreeError {
                code: "workspace_not_found".into(),
                message: String::new(),
            }),
            generated::ErrorCode::NotFound
        );
    }
}
