use super::ScheduledOperation;
use crate::app::App;
use crate::protocol::axis_link_v1::{
    generated::{
        self, api_operation_arguments, api_operation_result, operation_arguments, operation_result,
        ApiOperationResult, OperationCode, OperationResult, ResultCode,
    },
    runtime::{ServiceCompletion, ServiceResult},
};

const OPERATIONS: &[OperationCode] = &[
    OperationCode::OperationWorkspaceCandidates,
    OperationCode::OperationWorkspaceClose,
    OperationCode::OperationWorkspaceCollect,
    OperationCode::OperationWorkspaceCreate,
    OperationCode::OperationWorkspaceExtend,
    OperationCode::OperationWorkspaceFocus,
    OperationCode::OperationWorkspaceGet,
    OperationCode::OperationWorkspaceList,
    OperationCode::OperationWorkspaceMove,
    OperationCode::OperationWorkspacePin,
    OperationCode::OperationWorkspaceRename,
    OperationCode::OperationWorkspaceResources,
    OperationCode::OperationWorkspaceStop,
    OperationCode::OperationWorkspaceUnpin,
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
    let app = server.link_operation_app_mut();
    let value = match (operation, scheduled.arguments.value) {
        (
            OperationCode::OperationWorkspaceCandidates,
            Some(operation_arguments::Value::WorkspaceCandidates(p)),
        ) => {
            let candidates = app
                .link_workspace_candidates(crate::api::schema::WorkspaceCandidatesParams {
                    roots: p.roots,
                    max_depth: p.max_depth.map(|v| v as usize),
                    limit: p.limit.map(|v| v as usize),
                })
                .map_err(link_error)?;
            return Ok(ServiceCompletion::result(OperationResult {
                code: ResultCode::ResultWorkspaceCandidates as i32,
                value: Some(operation_result::Value::WorkspaceCandidates(
                    generated::WorkspaceCandidatesResult {
                        candidates: candidates
                            .into_iter()
                            .map(|v| generated::WorkspaceCandidate {
                                path: v.path,
                                suggested_name: v.suggested_name,
                            })
                            .collect(),
                    },
                )),
            }));
        }
        (
            OperationCode::OperationWorkspaceResources,
            Some(operation_arguments::Value::Selector(p)),
        ) => {
            let workspace_id = p
                .workspace_id
                .ok_or(generated::ErrorCode::InvalidArgument)?;
            let resources = app
                .link_workspace_resources(&workspace_id)
                .map_err(link_error)?;
            return Ok(ServiceCompletion::result(OperationResult {
                code: ResultCode::ResultWorkspaceResources as i32,
                value: Some(operation_result::Value::WorkspaceResources(
                    workspace_resources(resources),
                )),
            }));
        }
        (operation, Some(operation_arguments::Value::Api(api))) => match (operation, api.value) {
            (
                OperationCode::OperationWorkspaceList,
                Some(api_operation_arguments::Value::WorkspaceList(_)),
            ) => api_operation_result::Value::WorkspaceList(
                generated::ApiResultResponseWorkspaceList {
                    workspaces: app
                        .link_workspace_list()
                        .into_iter()
                        .map(App::link_workspace_info)
                        .collect(),
                },
            ),
            (
                OperationCode::OperationWorkspaceGet,
                Some(api_operation_arguments::Value::WorkspaceGet(p)),
            ) => workspace_info(
                app.link_workspace_get(&required(p.workspace_id)?)
                    .map_err(link_error)?,
            ),
            (
                OperationCode::OperationWorkspaceFocus,
                Some(api_operation_arguments::Value::WorkspaceFocus(p)),
            ) => workspace_info(
                app.link_workspace_focus(&required(p.workspace_id)?)
                    .map_err(link_error)?,
            ),
            (
                OperationCode::OperationWorkspaceRename,
                Some(api_operation_arguments::Value::WorkspaceRename(p)),
            ) => workspace_info(
                app.link_workspace_rename(&required(p.workspace_id)?, required(p.label)?)
                    .map_err(link_error)?,
            ),
            (
                OperationCode::OperationWorkspaceMove,
                Some(api_operation_arguments::Value::WorkspaceMove(p)),
            ) => api_operation_result::Value::WorkspaceList(
                generated::ApiResultResponseWorkspaceList {
                    workspaces: app
                        .link_workspace_move(
                            &required(p.workspace_id)?,
                            p.insert_index
                                .ok_or(generated::ErrorCode::InvalidArgument)?
                                as usize,
                        )
                        .map_err(link_error)?
                        .into_iter()
                        .map(App::link_workspace_info)
                        .collect(),
                },
            ),
            (
                OperationCode::OperationWorkspaceCreate,
                Some(api_operation_arguments::Value::WorkspaceCreate(p)),
            ) => {
                let created = app
                    .link_workspace_create(crate::api::schema::WorkspaceCreateParams {
                        cwd: p.cwd,
                        focus: p.focus.unwrap_or(false),
                        label: p.label,
                        env: p.env,
                    })
                    .map_err(link_error)?;
                api_operation_result::Value::WorkspaceCreated(
                    generated::ApiResultResponseWorkspaceCreated {
                        workspace: Some(App::link_workspace_info(created.workspace)),
                        tab: Some(App::link_tab_info(created.tab)),
                        root_pane: Some(App::link_pane_info(created.root_pane)),
                    },
                )
            }
            (
                OperationCode::OperationWorkspaceClose,
                Some(api_operation_arguments::Value::WorkspaceClose(p)),
            ) => {
                app.link_workspace_close(&required(p.workspace_id)?)
                    .map_err(link_error)?;
                ok()
            }
            (
                OperationCode::OperationWorkspaceStop,
                Some(api_operation_arguments::Value::WorkspaceStop(p)),
            ) => {
                app.link_workspace_stop(&required(p.workspace_id)?)
                    .map_err(link_error)?;
                ok()
            }
            (
                OperationCode::OperationWorkspacePin,
                Some(api_operation_arguments::Value::WorkspacePin(p)),
            ) => workspace_resources_api(
                app.link_workspace_pin(&required(p.workspace_id)?, true)
                    .map_err(link_error)?,
            ),
            (
                OperationCode::OperationWorkspaceUnpin,
                Some(api_operation_arguments::Value::WorkspaceUnpin(p)),
            ) => workspace_resources_api(
                app.link_workspace_pin(&required(p.workspace_id)?, false)
                    .map_err(link_error)?,
            ),
            (
                OperationCode::OperationWorkspaceExtend,
                Some(api_operation_arguments::Value::WorkspaceExtend(p)),
            ) => workspace_resources_api(
                app.link_workspace_extend(
                    &required(p.workspace_id)?,
                    p.seconds.ok_or(generated::ErrorCode::InvalidArgument)?,
                )
                .map_err(link_error)?,
            ),
            (
                OperationCode::OperationWorkspaceCollect,
                Some(api_operation_arguments::Value::WorkspaceCollect(p)),
            ) => {
                app.link_workspace_collect(&required(p.workspace_id)?)
                    .map_err(link_error)?;
                ok()
            }
            _ => return Err(generated::ErrorCode::InvalidArgument),
        },
        _ => return Err(generated::ErrorCode::InvalidArgument),
    };
    Ok(ServiceCompletion::result(api_result(
        result_code(operation),
        value,
    )))
}

fn required<T>(value: Option<T>) -> Result<T, generated::ErrorCode> {
    value.ok_or(generated::ErrorCode::InvalidArgument)
}
fn workspace_info(value: crate::api::schema::WorkspaceInfo) -> api_operation_result::Value {
    api_operation_result::Value::WorkspaceInfo(generated::ApiResultResponseWorkspaceInfo {
        workspace: Some(App::link_workspace_info(value)),
    })
}
fn workspace_resources_api(
    value: crate::api::schema::WorkspaceResources,
) -> api_operation_result::Value {
    api_operation_result::Value::WorkspaceResources(
        generated::ApiResultResponseWorkspaceResources {
            resources: Some(resources_api(value)),
        },
    )
}
fn ok() -> api_operation_result::Value {
    api_operation_result::Value::Ok(Default::default())
}
fn api_result(code: ResultCode, value: api_operation_result::Value) -> OperationResult {
    OperationResult {
        code: code as i32,
        value: Some(operation_result::Value::Api(ApiOperationResult {
            value: Some(value),
        })),
    }
}
fn result_code(operation: OperationCode) -> ResultCode {
    match operation {
        OperationCode::OperationWorkspaceList | OperationCode::OperationWorkspaceMove => {
            ResultCode::ResultWorkspaceList
        }
        OperationCode::OperationWorkspaceCreate => ResultCode::ResultWorkspaceCreated,
        OperationCode::OperationWorkspaceGet
        | OperationCode::OperationWorkspaceFocus
        | OperationCode::OperationWorkspaceRename => ResultCode::ResultWorkspaceInfo,
        OperationCode::OperationWorkspacePin
        | OperationCode::OperationWorkspaceUnpin
        | OperationCode::OperationWorkspaceExtend => ResultCode::ResultWorkspaceResources,
        _ => ResultCode::ResultOk,
    }
}
fn link_error(error: crate::api::schema::ErrorBody) -> generated::ErrorCode {
    match error.code.as_str() {
        "workspace_not_found" => generated::ErrorCode::NotFound,
        "workspace_collection_claimed"
        | "workspace_pinned"
        | "workspace_not_eligible"
        | "workspace_preserved" => generated::ErrorCode::FailedPrecondition,
        "resource_governance_unavailable" => generated::ErrorCode::Unavailable,
        "workspace_move_failed" => generated::ErrorCode::InvalidArgument,
        "workspace_create_failed" => generated::ErrorCode::Internal,
        _ => generated::ErrorCode::InvalidArgument,
    }
}

fn resources_api(
    v: crate::api::schema::WorkspaceResources,
) -> generated::ApiResultWorkspaceResources {
    generated::ApiResultWorkspaceResources {
        workspace_id: Some(v.workspace_id),
        supported: Some(v.supported),
        measurement: Some(v.measurement),
        enforcement: Some(v.enforcement),
        stop: Some(v.stop),
        reason: v.reason,
        placement_error: v.placement_error,
        cgroup: v.cgroup,
        cpu_usec: v.cpu_usec,
        memory_bytes: v.memory_bytes,
        process_count: v.process_count,
        pane_count: Some(v.pane_count as u32),
        sample_truncated: Some(v.sample_truncated),
        pinned: Some(v.pinned),
        lifecycle: Some(lifecycle_api(v.lifecycle)),
    }
}
fn workspace_resources(
    v: crate::api::schema::WorkspaceResources,
) -> generated::WorkspaceResourcesResult {
    generated::WorkspaceResourcesResult {
        workspace_id: v.workspace_id,
        supported: v.supported,
        measurement: v.measurement,
        enforcement: v.enforcement,
        stop: v.stop,
        reason: v.reason,
        placement_error: v.placement_error,
        cgroup: v.cgroup,
        cpu_usec: v.cpu_usec,
        memory_bytes: v.memory_bytes,
        process_count: v.process_count,
        pane_count: v.pane_count as u32,
        sample_truncated: v.sample_truncated,
        pinned: v.pinned,
        lifecycle: Some(lifecycle(v.lifecycle)),
    }
}
fn phase(v: crate::workspace_lifecycle::LifecyclePhase) -> i32 {
    use crate::workspace_lifecycle::LifecyclePhase::*;
    (match v {
        Active => generated::WorkspaceLifecyclePhase::Active,
        Idle => generated::WorkspaceLifecyclePhase::Idle,
        Warning => generated::WorkspaceLifecyclePhase::Warning,
        Eligible => generated::WorkspaceLifecyclePhase::Eligible,
        Collecting => generated::WorkspaceLifecyclePhase::Collecting,
        Stopped => generated::WorkspaceLifecyclePhase::Stopped,
        PreservedOrphan => generated::WorkspaceLifecyclePhase::PreservedOrphan,
    }) as i32
}
fn lifecycle(
    v: crate::workspace_lifecycle::WorkspaceLifecycle,
) -> generated::WorkspaceLifecycleRecord {
    generated::WorkspaceLifecycleRecord {
        phase: phase(v.phase),
        last_activity_unix: v.last_activity_unix,
        deadline_unix: v.deadline_unix,
        pinned: v.pinned,
        explicit_pin: v.explicit_pin,
        preservation_reason: v.preservation_reason,
        retry_count: v.retry_count,
    }
}
fn lifecycle_api(
    v: crate::workspace_lifecycle::WorkspaceLifecycle,
) -> generated::ApiResultWorkspaceLifecycle {
    let phase = match v.phase {
        crate::workspace_lifecycle::LifecyclePhase::Active => {
            generated::ApiResultLifecyclePhase::Active
        }
        crate::workspace_lifecycle::LifecyclePhase::Idle => {
            generated::ApiResultLifecyclePhase::Idle
        }
        crate::workspace_lifecycle::LifecyclePhase::Warning => {
            generated::ApiResultLifecyclePhase::Warning
        }
        crate::workspace_lifecycle::LifecyclePhase::Eligible => {
            generated::ApiResultLifecyclePhase::Eligible
        }
        crate::workspace_lifecycle::LifecyclePhase::Collecting => {
            generated::ApiResultLifecyclePhase::Collecting
        }
        crate::workspace_lifecycle::LifecyclePhase::Stopped => {
            generated::ApiResultLifecyclePhase::Stopped
        }
        crate::workspace_lifecycle::LifecyclePhase::PreservedOrphan => {
            generated::ApiResultLifecyclePhase::PreservedOrphan
        }
    };
    generated::ApiResultWorkspaceLifecycle {
        phase: Some(phase as i32),
        last_activity_unix: Some(v.last_activity_unix),
        deadline_unix: v.deadline_unix,
        pinned: Some(v.pinned),
        explicit_pin: v.explicit_pin,
        preservation_reason: v.preservation_reason,
        retry_count: Some(v.retry_count),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handles_exact_workspace_core() {
        let owned = (1..=OperationCode::OperationPortMappings as i32)
            .filter_map(|v| OperationCode::try_from(v).ok())
            .filter(|v| handles(*v))
            .collect::<Vec<_>>();
        assert_eq!(owned, OPERATIONS);
        assert!(!handles(OperationCode::OperationWorktreeList));
    }
}
