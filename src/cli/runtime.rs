use serde::{de::DeserializeOwned, Serialize};

use crate::api::schema::{
    TabCreateParams, TabListParams, TabRenameParams, WorktreeCreateParams, WorktreeListParams,
    WorktreeOpenParams, WorktreeRemoveParams,
};
use crate::protocol::axis_link_v1::generated::{
    api_operation_arguments::Value, operation_arguments, ApiRequestTabTarget, OperationArguments,
    OperationCode, WorktreeListArguments,
};

fn converted<T: Serialize, U: DeserializeOwned>(value: T) -> std::io::Result<U> {
    serde_json::from_value(serde_json::to_value(value).map_err(std::io::Error::other)?)
        .map_err(std::io::Error::other)
}

fn run<T: Serialize, U: DeserializeOwned>(
    operation: OperationCode,
    wrap: impl FnOnce(U) -> Value,
    params: T,
) -> std::io::Result<i32> {
    super::print_api_operation(operation, wrap(converted(params)?))
}

fn run_typed(operation: OperationCode, value: operation_arguments::Value) -> std::io::Result<i32> {
    super::print_operation(operation, OperationArguments { value: Some(value) })
}

pub(super) fn tab_list(params: TabListParams) -> std::io::Result<i32> {
    run(OperationCode::OperationTabList, Value::TabList, params)
}
pub(super) fn tab_create(params: TabCreateParams) -> std::io::Result<i32> {
    run(OperationCode::OperationTabCreate, Value::TabCreate, params)
}
pub(super) fn tab_get(tab_id: String) -> std::io::Result<i32> {
    run(
        OperationCode::OperationTabGet,
        Value::TabGet,
        ApiRequestTabTarget {
            tab_id: Some(tab_id),
        },
    )
}
pub(super) fn tab_focus(tab_id: String) -> std::io::Result<i32> {
    run(
        OperationCode::OperationTabFocus,
        Value::TabFocus,
        ApiRequestTabTarget {
            tab_id: Some(tab_id),
        },
    )
}
pub(super) fn tab_rename(params: TabRenameParams) -> std::io::Result<i32> {
    run(OperationCode::OperationTabRename, Value::TabRename, params)
}
pub(super) fn tab_close(tab_id: String) -> std::io::Result<i32> {
    run(
        OperationCode::OperationTabClose,
        Value::TabClose,
        ApiRequestTabTarget {
            tab_id: Some(tab_id),
        },
    )
}
pub(super) fn worktree_list(params: WorktreeListParams) -> std::io::Result<i32> {
    run_typed(
        OperationCode::OperationWorktreeList,
        operation_arguments::Value::WorktreeList(WorktreeListArguments {
            workspace_id: params.workspace_id,
            cwd: params.cwd,
        }),
    )
}
pub(super) fn worktree_create(params: WorktreeCreateParams) -> std::io::Result<i32> {
    run(
        OperationCode::OperationWorktreeCreate,
        Value::WorktreeCreate,
        params,
    )
}
pub(super) fn worktree_open(params: WorktreeOpenParams) -> std::io::Result<i32> {
    run(
        OperationCode::OperationWorktreeOpen,
        Value::WorktreeOpen,
        params,
    )
}
pub(super) fn worktree_remove(params: WorktreeRemoveParams) -> std::io::Result<i32> {
    run(
        OperationCode::OperationWorktreeRemove,
        Value::WorktreeRemove,
        params,
    )
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedicated_list_arguments_preserve_optional_scope() {
        let params = WorktreeListParams {
            workspace_id: Some("workspace-7".into()),
            cwd: None,
        };
        let arguments = WorktreeListArguments {
            workspace_id: params.workspace_id,
            cwd: params.cwd,
        };
        assert_eq!(arguments.workspace_id.as_deref(), Some("workspace-7"));
        assert_eq!(arguments.cwd, None);
    }
}
