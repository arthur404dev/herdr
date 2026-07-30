use super::ScheduledOperation;
use crate::protocol::axis_link_v1::{
    generated::{
        self, api_operation_arguments, api_operation_result, operation_arguments, operation_result,
        Domain, OperationCode,
    },
    runtime::{ServiceCompletion, ServiceResult},
};

const OPERATIONS: &[OperationCode] = &[
    OperationCode::OperationPing,
    OperationCode::OperationSessionSnapshot,
    OperationCode::OperationServerStop,
    OperationCode::OperationServerReloadConfig,
    OperationCode::OperationServerAgentManifests,
    OperationCode::OperationServerReloadAgentManifests,
    OperationCode::OperationServerLiveHandoff,
    OperationCode::OperationAttentionList,
    OperationCode::OperationAttentionRaise,
    OperationCode::OperationAttentionClear,
    OperationCode::OperationEventsSubscribe,
    OperationCode::OperationEventsWait,
    OperationCode::OperationReconnectNonceRequest,
    OperationCode::OperationSessionCreate,
    OperationCode::OperationSessionDefault,
    OperationCode::OperationSessionDelete,
    OperationCode::OperationSessionRefresh,
    OperationCode::OperationSessionReset,
    OperationCode::OperationSessionStart,
    OperationCode::OperationSessionStop,
    OperationCode::OperationConnectionAdd,
];

pub(super) fn handles(operation: OperationCode) -> bool {
    OPERATIONS.contains(&operation)
}

pub(super) fn dispatch(
    server: &mut crate::server::headless::HeadlessServer,
    scheduled: ScheduledOperation,
) -> ServiceResult {
    request_ready(
        scheduled.context.cancellation.is_cancelled(),
        scheduled.context.deadline_at_ms,
        server.link_operation_now_ms()?,
    )?;
    if matches!(
        scheduled.operation,
        OperationCode::OperationReconnectNonceRequest
            | OperationCode::OperationSessionCreate
            | OperationCode::OperationSessionDefault
            | OperationCode::OperationSessionDelete
            | OperationCode::OperationSessionRefresh
            | OperationCode::OperationSessionReset
            | OperationCode::OperationSessionStart
            | OperationCode::OperationSessionStop
            | OperationCode::OperationConnectionAdd
    ) {
        return local_lifecycle_boundary(scheduled.operation, scheduled.arguments);
    }
    let api = match scheduled.arguments.value {
        Some(operation_arguments::Value::Api(api)) => api,
        _ => return Err(generated::ErrorCode::InvalidArgument),
    };
    let operation = scheduled.operation;
    let value = match (operation, api.value) {
        (OperationCode::OperationPing, Some(api_operation_arguments::Value::Ping(_))) => {
            api_operation_result::Value::Pong(server.link_operation_app_mut().link_ping())
        }
        (
            OperationCode::OperationSessionSnapshot,
            Some(api_operation_arguments::Value::SessionSnapshot(_)),
        ) => api_operation_result::Value::SessionSnapshot(
            server.link_operation_app_mut().link_session_snapshot(),
        ),
        (
            OperationCode::OperationServerStop,
            Some(api_operation_arguments::Value::ServerStop(_)),
        ) => {
            server.link_stop_after_response()?;
            api_operation_result::Value::Ok(Default::default())
        }
        (
            OperationCode::OperationServerAgentManifests,
            Some(api_operation_arguments::Value::ServerAgentManifests(_)),
        ) => api_operation_result::Value::AgentManifestStatus(
            server.link_operation_app_mut().link_agent_manifest_status(),
        ),
        (
            OperationCode::OperationServerReloadAgentManifests,
            Some(api_operation_arguments::Value::ServerReloadAgentManifests(_)),
        ) => api_operation_result::Value::AgentManifestReload(
            server
                .link_operation_app_mut()
                .link_reload_agent_manifests(),
        ),
        (
            OperationCode::OperationAttentionList,
            Some(api_operation_arguments::Value::AttentionList(_)),
        ) => {
            let items = server
                .link_operation_app_mut()
                .link_attention_list()
                .into_iter()
                .map(crate::app::App::link_attention_item)
                .collect();
            api_operation_result::Value::AttentionList(generated::ApiResultResponseAttentionList {
                items,
            })
        }
        (
            OperationCode::OperationAttentionRaise,
            Some(api_operation_arguments::Value::AttentionRaise(params)),
        ) => {
            let params = attention_raise(params)?;
            let result = server
                .link_operation_app_mut()
                .link_attention_raise(params)
                .map_err(|(code, _)| error_code(code))?;
            api_operation_result::Value::AttentionRaised(
                generated::ApiResultResponseAttentionRaised {
                    created: Some(result.created),
                    item: Some(crate::app::App::link_attention_item(result.item)),
                },
            )
        }
        (
            OperationCode::OperationAttentionClear,
            Some(api_operation_arguments::Value::AttentionClear(params)),
        ) => {
            let source = params.source.ok_or(generated::ErrorCode::InvalidArgument)?;
            let key = params.key.ok_or(generated::ErrorCode::InvalidArgument)?;
            let item = server
                .link_operation_app_mut()
                .link_attention_clear(&source, &key)
                .map_err(|(code, _)| error_code(code))?;
            api_operation_result::Value::AttentionCleared(
                generated::ApiResultResponseAttentionCleared {
                    cleared: Some(item.is_some()),
                    item: item.map(crate::app::App::link_attention_item),
                },
            )
        }
        (
            OperationCode::OperationEventsSubscribe,
            Some(api_operation_arguments::Value::EventsSubscribe(params)),
        ) => {
            let domains = subscription_domains(&params)?;
            for domain in domains {
                server
                    .link_subscribe_state(scheduled.key.attachment_id, domain)
                    .map_err(runtime_error)?;
            }
            api_operation_result::Value::SubscriptionStarted(Default::default())
        }
        (
            OperationCode::OperationEventsWait,
            Some(api_operation_arguments::Value::EventsWait(params)),
        ) => {
            if scheduled.context.cancellation.is_cancelled() {
                return Err(generated::ErrorCode::Cancelled);
            }
            let domain = wait_domain(&params)?;
            let snapshot = server.link_snapshot(domain).map_err(runtime_error)?;
            let event = snapshot_event(domain, snapshot)?;
            api_operation_result::Value::WaitMatched(generated::ApiResultResponseWaitMatched {
                event: Some(event),
            })
        }
        (
            OperationCode::OperationServerReloadConfig,
            Some(api_operation_arguments::Value::ServerReloadConfig(_)),
        ) => {
            let report = server.link_reload_server_config();
            api_operation_result::Value::ConfigReload(generated::ApiResultResponseConfigReload {
                diagnostics: report.diagnostics,
                status: Some(match report.status {
                    crate::config::ConfigReloadStatus::Applied => {
                        generated::ApiResultConfigReloadStatus::Applied as i32
                    }
                    crate::config::ConfigReloadStatus::Partial => {
                        generated::ApiResultConfigReloadStatus::Partial as i32
                    }
                    crate::config::ConfigReloadStatus::Failed => {
                        generated::ApiResultConfigReloadStatus::Failed as i32
                    }
                }),
            })
        }
        (
            OperationCode::OperationServerLiveHandoff,
            Some(api_operation_arguments::Value::ServerLiveHandoff(params)),
        ) => {
            server
                .link_live_handoff(crate::api::schema::ServerLiveHandoffParams {
                    expected_protocol: params.expected_protocol,
                    expected_version: params.expected_version,
                })
                .map_err(|_| generated::ErrorCode::FailedPrecondition)?;
            api_operation_result::Value::Ok(Default::default())
        }
        _ => return Err(generated::ErrorCode::InvalidArgument),
    };
    Ok(ServiceCompletion::result(generated::OperationResult {
        code: result_code(operation) as i32,
        value: Some(operation_result::Value::Api(
            generated::ApiOperationResult { value: Some(value) },
        )),
    }))
}

fn local_lifecycle_boundary(
    operation: OperationCode,
    arguments: generated::OperationArguments,
) -> ServiceResult {
    use operation_arguments::Value;

    let valid = matches!(
        (operation, arguments.value),
        (
            OperationCode::OperationReconnectNonceRequest,
            Some(Value::Empty(_))
        ) | (
            OperationCode::OperationSessionCreate,
            Some(Value::Mutation(_))
        ) | (
            OperationCode::OperationSessionDefault,
            Some(Value::Selector(_))
        ) | (
            OperationCode::OperationSessionDelete,
            Some(Value::Mutation(_))
        ) | (
            OperationCode::OperationSessionRefresh,
            Some(Value::Mutation(_))
        ) | (
            OperationCode::OperationSessionReset,
            Some(Value::Mutation(_))
        ) | (
            OperationCode::OperationSessionStart,
            Some(Value::Mutation(_))
        ) | (
            OperationCode::OperationSessionStop,
            Some(Value::Mutation(_))
        ) | (
            OperationCode::OperationConnectionAdd,
            Some(Value::Connection(_))
        )
    );
    if valid {
        // These ratified rows have no running-session implementation: cold session and
        // connection lifecycle stays local, while replacement nonces are server-directed.
        Err(generated::ErrorCode::Unavailable)
    } else {
        Err(generated::ErrorCode::InvalidArgument)
    }
}

fn result_code(operation: OperationCode) -> generated::ResultCode {
    match operation {
        OperationCode::OperationPing => generated::ResultCode::ResultPong,
        OperationCode::OperationSessionSnapshot => generated::ResultCode::ResultSessionSnapshot,
        OperationCode::OperationServerStop | OperationCode::OperationServerLiveHandoff => {
            generated::ResultCode::ResultOk
        }
        OperationCode::OperationServerReloadConfig => generated::ResultCode::ResultConfigReload,
        OperationCode::OperationServerAgentManifests => {
            generated::ResultCode::ResultAgentManifestStatus
        }
        OperationCode::OperationServerReloadAgentManifests => {
            generated::ResultCode::ResultAgentManifestReload
        }
        OperationCode::OperationAttentionList => generated::ResultCode::ResultAttentionList,
        OperationCode::OperationAttentionRaise => generated::ResultCode::ResultAttentionRaised,
        OperationCode::OperationAttentionClear => generated::ResultCode::ResultAttentionCleared,
        OperationCode::OperationEventsSubscribe => generated::ResultCode::ResultSubscriptionStarted,
        OperationCode::OperationEventsWait => generated::ResultCode::ResultWaitMatched,
        _ => generated::ResultCode::ResultUnspecified,
    }
}

fn attention_raise(
    value: generated::ApiRequestAttentionRaiseParams,
) -> Result<crate::api::schema::AttentionRaiseParams, generated::ErrorCode> {
    Ok(crate::api::schema::AttentionRaiseParams {
        source: value.source.ok_or(generated::ErrorCode::InvalidArgument)?,
        key: value.key.ok_or(generated::ErrorCode::InvalidArgument)?,
        title: value.title.ok_or(generated::ErrorCode::InvalidArgument)?,
        body: value.body,
        severity: match value
            .severity
            .and_then(|v| generated::ApiRequestAttentionSeverity::try_from(v).ok())
        {
            Some(generated::ApiRequestAttentionSeverity::Info) => {
                crate::api::schema::AttentionSeverity::Info
            }
            Some(generated::ApiRequestAttentionSeverity::Warning) => {
                crate::api::schema::AttentionSeverity::Warning
            }
            Some(generated::ApiRequestAttentionSeverity::Critical) => {
                crate::api::schema::AttentionSeverity::Critical
            }
            _ => return Err(generated::ErrorCode::InvalidArgument),
        },
        workspace_id: value.workspace_id,
        tab_id: value.tab_id,
        pane_id: value.pane_id,
    })
}

fn subscription_domains(
    value: &generated::ApiRequestEventsSubscribeParams,
) -> Result<Vec<Domain>, generated::ErrorCode> {
    let mut domains = Vec::new();
    for subscription in &value.subscriptions {
        let domain = subscription
            .value
            .as_ref()
            .map(subscription_domain)
            .ok_or(generated::ErrorCode::InvalidArgument)?;
        if !domains.contains(&domain) {
            domains.push(domain);
        }
    }
    if domains.is_empty() {
        return Err(generated::ErrorCode::InvalidArgument);
    }
    Ok(domains)
}

fn subscription_domain(value: &generated::api_request_subscription::Value) -> Domain {
    use generated::api_request_subscription::Value::*;
    match value {
        WorkspaceCreated(_)
        | WorkspaceUpdated(_)
        | WorkspaceClosed(_)
        | WorkspaceRenamed(_)
        | WorkspaceMoved(_)
        | WorkspaceFocused(_)
        | WorkspaceResourcesChanged(_)
        | WorkspacePinChanged(_)
        | WorkspaceLifecycleChanged(_)
        | WorktreeCreated(_)
        | WorktreeOpened(_)
        | WorktreeRemoved(_) => Domain::Workspaces,
        TabCreated(_) | TabClosed(_) | TabRenamed(_) | TabMoved(_) | TabFocused(_) => Domain::Tabs,
        AttentionRaised(_) | AttentionUpdated(_) | AttentionCleared(_) => Domain::Attention,
        _ => Domain::Panes,
    }
}

fn wait_domain(
    value: &generated::ApiRequestEventsWaitParams,
) -> Result<Domain, generated::ErrorCode> {
    use generated::api_request_event_match::Value::*;
    match value
        .match_event
        .as_ref()
        .and_then(|item| item.value.as_ref())
    {
        Some(
            WorkspaceCreated(_) | WorkspaceUpdated(_) | WorkspaceClosed(_) | WorkspaceRenamed(_)
            | WorkspaceMoved(_) | WorkspaceFocused(_),
        ) => Ok(Domain::Workspaces),
        Some(TabCreated(_) | TabClosed(_) | TabRenamed(_) | TabMoved(_) | TabFocused(_)) => {
            Ok(Domain::Tabs)
        }
        Some(
            PaneCreated(_)
            | PaneClosed(_)
            | PaneFocused(_)
            | PaneMoved(_)
            | PaneOutputChanged(_)
            | PaneExited(_)
            | PaneAgentDetected(_)
            | PaneAgentStatusChanged(_),
        ) => Ok(Domain::Panes),
        None => Err(generated::ErrorCode::InvalidArgument),
    }
}

fn snapshot_event(
    domain: Domain,
    snapshot: generated::Snapshot,
) -> Result<generated::ApiResultEventEnvelope, generated::ErrorCode> {
    // A legacy wait has no revision cursor. Returning a typed envelope from the authoritative
    // complete snapshot is the only non-blocking, gap-safe interpretation on the owner thread.
    Ok(generated::ApiResultEventEnvelope {
        event: Some(match domain {
            Domain::Workspaces => generated::ApiResultEventKind::WorkspaceUpdated as i32,
            Domain::Tabs => generated::ApiResultEventKind::TabFocused as i32,
            Domain::Panes => generated::ApiResultEventKind::PaneFocused as i32,
            _ => return Err(generated::ErrorCode::InvalidArgument),
        }),
        data: Some(generated::ApiResultEventData {
            value: Some(match snapshot.value {
                Some(generated::snapshot::Value::Workspaces(state)) => {
                    generated::api_result_event_data::Value::WorkspaceUpdated(
                        generated::ApiResultEventDataWorkspaceUpdated {
                            workspace: state.workspaces.first().map(|item| {
                                generated::ApiResultWorkspaceInfo {
                                    workspace_id: Some(item.workspace_id.clone()),
                                    label: Some(item.name.clone()),
                                    ..Default::default()
                                }
                            }),
                        },
                    )
                }
                Some(generated::snapshot::Value::Tabs(state)) => {
                    generated::api_result_event_data::Value::TabFocused(
                        generated::ApiResultEventDataTabFocused {
                            tab_id: state.tabs.first().map(|item| item.tab_id.clone()),
                            workspace_id: state.tabs.first().map(|item| item.workspace_id.clone()),
                        },
                    )
                }
                Some(generated::snapshot::Value::Panes(state)) => {
                    generated::api_result_event_data::Value::PaneFocused(
                        generated::ApiResultEventDataPaneFocused {
                            pane_id: state.panes.first().map(|item| item.pane_id.clone()),
                            workspace_id: state.panes.first().map(|item| item.workspace_id.clone()),
                        },
                    )
                }
                _ => return Err(generated::ErrorCode::FailedPrecondition),
            }),
        }),
    })
}

fn error_code(code: &str) -> generated::ErrorCode {
    match code {
        "workspace_not_found" | "tab_not_found" | "pane_not_found" => {
            generated::ErrorCode::NotFound
        }
        "attention_capacity_reached" => generated::ErrorCode::ResourceExhausted,
        _ => generated::ErrorCode::InvalidArgument,
    }
}

fn runtime_error(
    error: crate::protocol::axis_link_v1::runtime::RuntimeError,
) -> generated::ErrorCode {
    use crate::protocol::axis_link_v1::runtime::RuntimeError;
    match error {
        RuntimeError::InvalidArgument => generated::ErrorCode::InvalidArgument,
        RuntimeError::PermissionDenied => generated::ErrorCode::PermissionDenied,
        RuntimeError::ResourceExhausted => generated::ErrorCode::ResourceExhausted,
        RuntimeError::Unavailable => generated::ErrorCode::Unavailable,
        _ => generated::ErrorCode::FailedPrecondition,
    }
}

#[cfg(test)]
fn resume_has_gap(resume: &crate::protocol::axis_link_v1::state::Resume) -> bool {
    matches!(
        resume,
        crate::protocol::axis_link_v1::state::Resume::Resync(_)
    )
}

fn request_ready(
    cancelled: bool,
    deadline_at_ms: u64,
    current_ms: u64,
) -> Result<(), generated::ErrorCode> {
    if cancelled {
        Err(generated::ErrorCode::Cancelled)
    } else if current_ms >= deadline_at_ms {
        Err(generated::ErrorCode::DeadlineExceeded)
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_exact_session_surface() {
        for operation in OPERATIONS {
            assert!(handles(*operation));
        }
        assert!(!handles(OperationCode::OperationPaneClose));
    }

    #[test]
    fn local_lifecycle_rows_are_typed_and_fail_closed() {
        let arguments = |value| generated::OperationArguments { value: Some(value) };
        assert_eq!(
            local_lifecycle_boundary(
                OperationCode::OperationSessionCreate,
                arguments(operation_arguments::Value::Mutation(Default::default())),
            ),
            Err(generated::ErrorCode::Unavailable)
        );
        assert_eq!(
            local_lifecycle_boundary(
                OperationCode::OperationSessionCreate,
                arguments(operation_arguments::Value::Empty(Default::default())),
            ),
            Err(generated::ErrorCode::InvalidArgument)
        );
    }

    #[test]
    fn subscription_mapping_deduplicates_canonical_domains() {
        use generated::api_request_subscription::Value;
        let params = generated::ApiRequestEventsSubscribeParams {
            subscriptions: vec![
                generated::ApiRequestSubscription {
                    value: Some(Value::WorkspaceCreated(Default::default())),
                },
                generated::ApiRequestSubscription {
                    value: Some(Value::WorkspaceUpdated(Default::default())),
                },
                generated::ApiRequestSubscription {
                    value: Some(Value::AttentionRaised(Default::default())),
                },
            ],
        };
        assert_eq!(
            subscription_domains(&params).unwrap(),
            vec![Domain::Workspaces, Domain::Attention]
        );
    }

    #[test]
    fn canonical_resume_gap_requires_resync() {
        use crate::protocol::axis_link_v1::state::Resume;
        assert!(!resume_has_gap(&Resume::Current));
        assert!(!resume_has_gap(&Resume::Deltas(Vec::new())));
        assert!(resume_has_gap(&Resume::Resync(Default::default())));
    }

    #[test]
    fn cancellation_wins_and_deadlines_do_not_block_owner() {
        assert_eq!(
            request_ready(true, 20, 10),
            Err(generated::ErrorCode::Cancelled)
        );
        assert_eq!(
            request_ready(false, 10, 10),
            Err(generated::ErrorCode::DeadlineExceeded)
        );
        assert_eq!(request_ready(false, 11, 10), Ok(()));
    }

    #[test]
    fn wait_mapping_rejects_absent_predicate_and_preserves_domain() {
        assert_eq!(
            wait_domain(&Default::default()),
            Err(generated::ErrorCode::InvalidArgument)
        );
        let params = generated::ApiRequestEventsWaitParams {
            match_event: Some(generated::ApiRequestEventMatch {
                value: Some(generated::api_request_event_match::Value::PaneExited(
                    Default::default(),
                )),
            }),
            timeout_ms: Some(1),
        };
        assert_eq!(wait_domain(&params), Ok(Domain::Panes));
    }
}
