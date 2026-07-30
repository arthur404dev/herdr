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
    OperationCode::OperationTabList,
    OperationCode::OperationTabGet,
    OperationCode::OperationTabCreate,
    OperationCode::OperationTabFocus,
    OperationCode::OperationTabRename,
    OperationCode::OperationTabMove,
    OperationCode::OperationTabClose,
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
        (OperationCode::OperationTabList, Some(api_operation_arguments::Value::TabList(p))) => {
            api_operation_result::Value::TabList(generated::ApiResultResponseTabList {
                tabs: app
                    .link_tab_list(p.workspace_id.as_deref())
                    .map_err(link_error)?
                    .into_iter()
                    .map(App::link_tab_info)
                    .collect(),
            })
        }
        (OperationCode::OperationTabGet, Some(api_operation_arguments::Value::TabGet(p))) => {
            tab_info(app.link_tab_get(&required(p.tab_id)?).map_err(link_error)?)
        }
        (OperationCode::OperationTabCreate, Some(api_operation_arguments::Value::TabCreate(p))) => {
            let created = app
                .link_tab_create(crate::api::schema::TabCreateParams {
                    workspace_id: p.workspace_id,
                    cwd: p.cwd,
                    focus: p.focus.unwrap_or(false),
                    label: p.label,
                    env: p.env,
                })
                .map_err(link_error)?;
            api_operation_result::Value::TabCreated(generated::ApiResultResponseTabCreated {
                tab: Some(App::link_tab_info(created.tab)),
                root_pane: Some(App::link_pane_info(created.root_pane)),
            })
        }
        (OperationCode::OperationTabFocus, Some(api_operation_arguments::Value::TabFocus(p))) => {
            tab_info(
                app.link_tab_focus(&required(p.tab_id)?)
                    .map_err(link_error)?,
            )
        }
        (OperationCode::OperationTabRename, Some(api_operation_arguments::Value::TabRename(p))) => {
            tab_info(
                app.link_tab_rename(&required(p.tab_id)?, required(p.label)?)
                    .map_err(link_error)?,
            )
        }
        (OperationCode::OperationTabMove, Some(api_operation_arguments::Value::TabMove(p))) => {
            api_operation_result::Value::TabList(generated::ApiResultResponseTabList {
                tabs: app
                    .link_tab_move(
                        &required(p.tab_id)?,
                        p.insert_index
                            .ok_or(generated::ErrorCode::InvalidArgument)?
                            as usize,
                    )
                    .map_err(link_error)?
                    .into_iter()
                    .map(App::link_tab_info)
                    .collect(),
            })
        }
        (OperationCode::OperationTabClose, Some(api_operation_arguments::Value::TabClose(p))) => {
            app.link_tab_close(&required(p.tab_id)?)
                .map_err(link_error)?;
            api_operation_result::Value::Ok(Default::default())
        }
        _ => return Err(generated::ErrorCode::InvalidArgument),
    };
    Ok(ServiceCompletion::result(OperationResult {
        code: result_code(operation) as i32,
        value: Some(operation_result::Value::Api(ApiOperationResult {
            value: Some(value),
        })),
    }))
}

fn required<T>(value: Option<T>) -> Result<T, generated::ErrorCode> {
    value.ok_or(generated::ErrorCode::InvalidArgument)
}

fn tab_info(value: crate::api::schema::TabInfo) -> api_operation_result::Value {
    api_operation_result::Value::TabInfo(generated::ApiResultResponseTabInfo {
        tab: Some(App::link_tab_info(value)),
    })
}

fn result_code(operation: OperationCode) -> ResultCode {
    match operation {
        OperationCode::OperationTabList | OperationCode::OperationTabMove => {
            ResultCode::ResultTabList
        }
        OperationCode::OperationTabCreate => ResultCode::ResultTabCreated,
        OperationCode::OperationTabGet
        | OperationCode::OperationTabFocus
        | OperationCode::OperationTabRename => ResultCode::ResultTabInfo,
        _ => ResultCode::ResultOk,
    }
}

fn link_error(error: crate::api::schema::ErrorBody) -> generated::ErrorCode {
    match error.code.as_str() {
        "workspace_not_found" | "tab_not_found" => generated::ErrorCode::NotFound,
        "tab_close_failed" => generated::ErrorCode::FailedPrecondition,
        "tab_move_failed" => generated::ErrorCode::InvalidArgument,
        "tab_create_failed" => generated::ErrorCode::Internal,
        _ => generated::ErrorCode::InvalidArgument,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owns_exact_tab_operations() {
        let owned = (1..=OperationCode::OperationPortMappings as i32)
            .filter_map(|value| OperationCode::try_from(value).ok())
            .filter(|code| handles(*code))
            .collect::<Vec<_>>();
        assert_eq!(owned.len(), OPERATIONS.len());
        assert!(OPERATIONS.iter().all(|operation| owned.contains(operation)));
        assert!(!handles(OperationCode::OperationWorkspaceList));
        assert!(!handles(OperationCode::OperationPaneList));
    }
}
