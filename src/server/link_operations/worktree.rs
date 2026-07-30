use super::ScheduledOperation;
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
        OperationCode::OperationWorktreeList | OperationCode::OperationWorktreeOpen
    )
}

pub(super) fn dispatch(
    server: &mut crate::server::headless::HeadlessServer,
    scheduled: ScheduledOperation,
) -> ServiceResult {
    match (scheduled.operation, scheduled.arguments.value) {
        (
            OperationCode::OperationWorktreeList,
            Some(operation_arguments::Value::WorktreeList(params)),
        ) => {
            let result = server
                .link_operation_app_mut()
                .link_worktree_list(crate::api::schema::WorktreeListParams {
                    workspace_id: params.workspace_id,
                    cwd: params.cwd,
                })
                .map_err(|error| error_code(error.code))?;
            Ok(ServiceCompletion::result(OperationResult {
                code: ResultCode::ResultWorktreeList as i32,
                value: Some(operation_result::Value::WorktreeList(
                    generated::WorktreeListResult {
                        source: Some(crate::app::App::link_worktree_list_source(result.source)),
                        worktrees: result
                            .worktrees
                            .into_iter()
                            .map(crate::app::App::link_worktree_list_info)
                            .collect(),
                    },
                )),
            }))
        }
        (OperationCode::OperationWorktreeOpen, Some(operation_arguments::Value::Api(api))) => {
            let Some(api_operation_arguments::Value::WorktreeOpen(params)) = api.value else {
                return Err(generated::ErrorCode::InvalidArgument);
            };
            let result = server
                .link_operation_app_mut()
                .link_worktree_open(crate::api::schema::WorktreeOpenParams {
                    workspace_id: params.workspace_id,
                    cwd: params.cwd,
                    path: params.path,
                    branch: params.branch,
                    label: params.label,
                    focus: params.focus.unwrap_or(false),
                })
                .map_err(|error| error_code(error.code))?;
            Ok(ServiceCompletion::result(OperationResult {
                code: ResultCode::ResultWorktreeOpened as i32,
                value: Some(operation_result::Value::Api(ApiOperationResult {
                    value: Some(api_operation_result::Value::WorktreeOpened(
                        generated::ApiResultResponseWorktreeOpened {
                            already_open: Some(result.already_open),
                            root_pane: Some(crate::app::App::link_pane_info(result.root_pane)),
                            tab: Some(crate::app::App::link_tab_info(result.tab)),
                            workspace: Some(crate::app::App::link_workspace_info(result.workspace)),
                            worktree: Some(crate::app::App::link_worktree_info(result.worktree)),
                        },
                    )),
                })),
            }))
        }
        _ => Err(generated::ErrorCode::InvalidArgument),
    }
}

fn error_code(code: &str) -> generated::ErrorCode {
    match code {
        "invalid_request" => generated::ErrorCode::InvalidArgument,
        "workspace_not_found" | "worktree_not_found" => generated::ErrorCode::NotFound,
        "linked_worktree_source" | "not_git_worktree" | "ambiguous_worktree_branch" => {
            generated::ErrorCode::FailedPrecondition
        }
        _ => generated::ErrorCode::Internal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owns_only_direct_worktree_reads_and_open() {
        assert!(handles(OperationCode::OperationWorktreeList));
        assert!(handles(OperationCode::OperationWorktreeOpen));
        assert!(!handles(OperationCode::OperationWorktreeCreate));
        assert!(!handles(OperationCode::OperationWorktreeRemove));
    }

    #[test]
    fn maps_typed_worktree_errors() {
        assert_eq!(
            error_code("worktree_not_found"),
            generated::ErrorCode::NotFound
        );
        assert_eq!(
            error_code("linked_worktree_source"),
            generated::ErrorCode::FailedPrecondition
        );
        assert_eq!(
            error_code("worktree_list_failed"),
            generated::ErrorCode::Internal
        );
    }
}
