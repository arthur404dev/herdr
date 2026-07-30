use super::ScheduledOperation;
use crate::api::schema::{
    InstalledPluginInfo, PluginActionContext, PluginLinkParams, PluginPanePlacement,
    PluginPlatform, PluginSourceInfo, PluginSourceKind,
};
use crate::protocol::axis_link_v1::{
    generated::{
        self, api_operation_arguments, api_operation_result, operation_arguments, operation_result,
        ApiOperationResult, OperationCode, OperationResult, ResultCode,
    },
    runtime::{ServiceCompletion, ServiceResult},
};

const OPERATIONS: &[OperationCode] = &[
    OperationCode::OperationPluginDisable,
    OperationCode::OperationPluginEnable,
    OperationCode::OperationPluginLink,
    OperationCode::OperationPluginList,
    OperationCode::OperationPluginUnlink,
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
        (
            OperationCode::OperationPluginLink,
            Some(api_operation_arguments::Value::PluginLink(params)),
        ) => api_operation_result::Value::PluginLinked(generated::ApiResultResponsePluginLinked {
            plugin: Some(plugin(
                app.link_plugin_link(link_params(params)?)
                    .map_err(|error| error_code(&error.code))?,
            )),
        }),
        (
            OperationCode::OperationPluginList,
            Some(api_operation_arguments::Value::PluginList(params)),
        ) => api_operation_result::Value::PluginList(generated::ApiResultResponsePluginList {
            plugins: app
                .link_plugin_list(params.plugin_id)
                .map_err(|error| error_code(&error.code))?
                .into_iter()
                .map(plugin)
                .collect(),
        }),
        (
            OperationCode::OperationPluginUnlink,
            Some(api_operation_arguments::Value::PluginUnlink(params)),
        ) => {
            let (plugin_id, removed) = app
                .link_plugin_unlink(required(params.plugin_id)?)
                .map_err(|error| error_code(&error.code))?;
            api_operation_result::Value::PluginUnlinked(
                generated::ApiResultResponsePluginUnlinked {
                    plugin_id: Some(plugin_id),
                    removed: Some(removed),
                },
            )
        }
        (
            OperationCode::OperationPluginEnable,
            Some(api_operation_arguments::Value::PluginEnable(params)),
        ) => {
            api_operation_result::Value::PluginEnabled(generated::ApiResultResponsePluginEnabled {
                plugin: Some(plugin(
                    app.link_plugin_set_enabled(required(params.plugin_id)?, true)
                        .map_err(|error| error_code(&error.code))?,
                )),
            })
        }
        (
            OperationCode::OperationPluginDisable,
            Some(api_operation_arguments::Value::PluginDisable(params)),
        ) => api_operation_result::Value::PluginDisabled(
            generated::ApiResultResponsePluginDisabled {
                plugin: Some(plugin(
                    app.link_plugin_set_enabled(required(params.plugin_id)?, false)
                        .map_err(|error| error_code(&error.code))?,
                )),
            },
        ),
        _ => return Err(generated::ErrorCode::InvalidArgument),
    };
    Ok(ServiceCompletion::result(OperationResult {
        code: result_code(operation) as i32,
        value: Some(operation_result::Value::Api(ApiOperationResult {
            value: Some(value),
        })),
    }))
}

fn link_params(
    params: generated::ApiRequestPluginLinkParams,
) -> Result<PluginLinkParams, generated::ErrorCode> {
    Ok(PluginLinkParams {
        path: required(params.path)?,
        enabled: params.enabled.unwrap_or(true),
        source: params.source.map(source).transpose()?,
    })
}

fn source(
    value: generated::ApiRequestPluginSourceInfo,
) -> Result<PluginSourceInfo, generated::ErrorCode> {
    let kind = match value
        .kind
        .and_then(|kind| generated::ApiRequestPluginSourceKind::try_from(kind).ok())
    {
        Some(generated::ApiRequestPluginSourceKind::Local) => PluginSourceKind::Local,
        Some(generated::ApiRequestPluginSourceKind::Github) => PluginSourceKind::Github,
        _ => return Err(generated::ErrorCode::InvalidArgument),
    };
    Ok(PluginSourceInfo {
        kind,
        owner: value.owner,
        repo: value.repo,
        subdir: value.subdir,
        requested_ref: value.requested_ref,
        resolved_commit: value.resolved_commit,
        managed_path: value.managed_path,
        installed_unix_ms: value.installed_unix_ms,
    })
}

fn plugin(value: InstalledPluginInfo) -> generated::ApiResultInstalledPluginInfo {
    generated::ApiResultInstalledPluginInfo {
        actions: value
            .actions
            .into_iter()
            .map(|action| generated::ApiResultPluginManifestAction {
                command: action.command,
                contexts: action.contexts.into_iter().map(action_context).collect(),
                description: action.description,
                id: Some(action.id),
                platforms: platforms(action.platforms),
                title: Some(action.title),
            })
            .collect(),
        build: value
            .build
            .into_iter()
            .map(|build| generated::ApiResultPluginManifestBuild {
                command: build.command,
                platforms: platforms(build.platforms),
            })
            .collect(),
        description: value.description,
        enabled: Some(value.enabled),
        events: value
            .events
            .into_iter()
            .map(|event| generated::ApiResultPluginManifestEventHook {
                command: event.command,
                on: Some(event.on),
                platforms: platforms(event.platforms),
            })
            .collect(),
        link_handlers: value
            .link_handlers
            .into_iter()
            .map(|handler| generated::ApiResultPluginManifestLinkHandler {
                action: Some(handler.action),
                id: Some(handler.id),
                pattern: Some(handler.pattern),
                platforms: platforms(handler.platforms),
                title: Some(handler.title),
            })
            .collect(),
        manifest_path: Some(value.manifest_path),
        min_axis_version: Some(value.min_axis_version),
        name: Some(value.name),
        panes: value
            .panes
            .into_iter()
            .map(|pane| generated::ApiResultPluginManifestPane {
                command: pane.command,
                description: pane.description,
                id: Some(pane.id),
                placement: Some(match pane.placement {
                    PluginPanePlacement::Overlay => {
                        generated::ApiResultPluginPanePlacement::Overlay
                    }
                    PluginPanePlacement::Split => generated::ApiResultPluginPanePlacement::Split,
                    PluginPanePlacement::Tab => generated::ApiResultPluginPanePlacement::Tab,
                    PluginPanePlacement::Zoomed => generated::ApiResultPluginPanePlacement::Zoomed,
                } as i32),
                platforms: platforms(pane.platforms),
                title: Some(pane.title),
            })
            .collect(),
        platforms: platforms(value.platforms),
        plugin_id: Some(value.plugin_id),
        plugin_root: Some(value.plugin_root),
        source: Some(generated::ApiResultPluginSourceInfo {
            installed_unix_ms: value.source.installed_unix_ms,
            kind: Some(match value.source.kind {
                PluginSourceKind::Local => generated::ApiResultPluginSourceKind::Local,
                PluginSourceKind::Github => generated::ApiResultPluginSourceKind::Github,
            } as i32),
            managed_path: value.source.managed_path,
            owner: value.source.owner,
            repo: value.source.repo,
            requested_ref: value.source.requested_ref,
            resolved_commit: value.source.resolved_commit,
            subdir: value.source.subdir,
        }),
        version: Some(value.version),
        warnings: value.warnings,
    }
}

fn platforms(values: Option<Vec<PluginPlatform>>) -> Vec<i32> {
    values
        .unwrap_or_default()
        .into_iter()
        .map(|value| match value {
            PluginPlatform::Linux => generated::ApiResultPluginPlatform::Linux as i32,
            PluginPlatform::Macos => generated::ApiResultPluginPlatform::Macos as i32,
            PluginPlatform::Windows => generated::ApiResultPluginPlatform::Windows as i32,
        })
        .collect()
}

fn action_context(value: PluginActionContext) -> i32 {
    (match value {
        PluginActionContext::Global => generated::ApiResultPluginActionContext::Global,
        PluginActionContext::Workspace => generated::ApiResultPluginActionContext::Workspace,
        PluginActionContext::Tab => generated::ApiResultPluginActionContext::Tab,
        PluginActionContext::Pane => generated::ApiResultPluginActionContext::Pane,
        PluginActionContext::Selection => generated::ApiResultPluginActionContext::Selection,
    }) as i32
}

fn required<T>(value: Option<T>) -> Result<T, generated::ErrorCode> {
    value.ok_or(generated::ErrorCode::InvalidArgument)
}

fn error_code(code: &str) -> generated::ErrorCode {
    if code.starts_with("invalid_") {
        generated::ErrorCode::InvalidArgument
    } else if code.ends_with("_not_found") {
        generated::ErrorCode::NotFound
    } else {
        generated::ErrorCode::Internal
    }
}

fn result_code(operation: OperationCode) -> ResultCode {
    match operation {
        OperationCode::OperationPluginLink => ResultCode::ResultPluginLinked,
        OperationCode::OperationPluginList => ResultCode::ResultPluginList,
        OperationCode::OperationPluginUnlink => ResultCode::ResultPluginUnlinked,
        OperationCode::OperationPluginEnable => ResultCode::ResultPluginEnabled,
        OperationCode::OperationPluginDisable => ResultCode::ResultPluginDisabled,
        _ => ResultCode::ResultUnspecified,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owns_exact_plugin_management_operations() {
        let owned = (1..=OperationCode::OperationPortMappings as i32)
            .filter_map(|value| OperationCode::try_from(value).ok())
            .filter(|operation| handles(*operation))
            .collect::<Vec<_>>();
        assert_eq!(owned, OPERATIONS);
        assert!(!handles(OperationCode::OperationPluginActionList));
    }

    #[test]
    fn generated_plugin_arguments_and_enums_are_mapped_directly() {
        let params = link_params(generated::ApiRequestPluginLinkParams {
            path: Some("plugin".into()),
            source: Some(generated::ApiRequestPluginSourceInfo {
                kind: Some(generated::ApiRequestPluginSourceKind::Github as i32),
                ..Default::default()
            }),
            ..Default::default()
        })
        .unwrap();
        assert!(params.enabled);
        assert_eq!(params.source.unwrap().kind, PluginSourceKind::Github);
        assert_eq!(
            platforms(Some(vec![PluginPlatform::Macos])),
            vec![generated::ApiResultPluginPlatform::Macos as i32]
        );
    }
}
