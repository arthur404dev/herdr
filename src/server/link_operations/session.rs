use std::time::{Duration, Instant};

use prost::Message as _;

use super::{DeferredOperation, OperationDispatch, ScheduledOperation};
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
    OperationCode::OperationSessionCreate,
    OperationCode::OperationSessionDelete,
    OperationCode::OperationSessionReset,
    OperationCode::OperationSessionStart,
    OperationCode::OperationSessionStop,
    OperationCode::OperationSessionList,
    OperationCode::OperationSessionCatalog,
    OperationCode::OperationSessionInspect,
];

pub(super) fn handles(operation: OperationCode) -> bool {
    OPERATIONS.contains(&operation)
}

pub(super) fn dispatch(
    server: &mut crate::server::headless::HeadlessServer,
    scheduled: ScheduledOperation,
) -> OperationDispatch {
    if matches!(
        scheduled.operation,
        OperationCode::OperationSessionList | OperationCode::OperationSessionInspect
    ) {
        return match defer_host_query(server, scheduled) {
            Ok(deferred) => OperationDispatch::Deferred(deferred),
            Err(error) => OperationDispatch::Complete(Box::new(Err(error))),
        };
    }
    if scheduled.operation == OperationCode::OperationSessionCatalog {
        return match defer_host_session_catalog(server, scheduled) {
            Ok(deferred) => OperationDispatch::Deferred(deferred),
            Err(error) => OperationDispatch::Complete(Box::new(Err(error))),
        };
    }
    if scheduled.operation == OperationCode::OperationEventsWait {
        return match defer_event_wait(server, scheduled) {
            Ok(deferred) => OperationDispatch::Deferred(deferred),
            Err(error) => OperationDispatch::Complete(Box::new(Err(error))),
        };
    }
    if matches!(
        scheduled.operation,
        OperationCode::OperationSessionCreate
            | OperationCode::OperationSessionDelete
            | OperationCode::OperationSessionReset
            | OperationCode::OperationSessionStart
            | OperationCode::OperationSessionStop
    ) {
        return match defer_host_session_lifecycle(server, scheduled) {
            Ok(deferred) => OperationDispatch::Deferred(deferred),
            Err(error) => OperationDispatch::Complete(Box::new(Err(error))),
        };
    }
    OperationDispatch::Complete(Box::new(dispatch_complete(server, scheduled)))
}

fn dispatch_complete(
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
        OperationCode::OperationSessionList | OperationCode::OperationSessionInspect
    ) {
        return host_query(scheduled.operation, scheduled.arguments);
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

fn host_query(operation: OperationCode, arguments: generated::OperationArguments) -> ServiceResult {
    use operation_arguments::Value;

    let value = match (operation, arguments.value) {
        (OperationCode::OperationSessionList, Some(Value::Empty(_))) => {
            let (sessions, candidates) = crate::host_query::session_catalog()
                .map_err(|_| generated::ErrorCode::Unavailable)?;
            operation_result::Value::SessionList(
                crate::protocol::axis_link_v1::session_query::list_to_link(
                    sessions,
                    candidates,
                    crate::control_plane::HostCapabilities {
                        host: vec!["inspect".into(), "create".into()],
                        session: vec![
                            "inspect".into(),
                            "focus".into(),
                            "catalog".into(),
                            "start".into(),
                            "stop".into(),
                            "reset".into(),
                            "delete".into(),
                        ],
                    },
                ),
            )
        }
        (OperationCode::OperationSessionInspect, Some(Value::Selector(selector))) => {
            let session = selector
                .session_id
                .ok_or(generated::ErrorCode::InvalidArgument)?;
            let session = crate::host_query::inspect(&session).map_err(|error| {
                if error.contains("was not found") {
                    generated::ErrorCode::NotFound
                } else {
                    generated::ErrorCode::InvalidArgument
                }
            })?;
            operation_result::Value::SessionInspect(
                crate::protocol::axis_link_v1::session_query::inspect_to_link(session),
            )
        }
        _ => return Err(generated::ErrorCode::InvalidArgument),
    };
    Ok(ServiceCompletion::result(generated::OperationResult {
        code: result_code(operation) as i32,
        value: Some(value),
    }))
}

fn defer_host_query(
    server: &mut crate::server::headless::HeadlessServer,
    scheduled: ScheduledOperation,
) -> Result<DeferredOperation, generated::ErrorCode> {
    let now_ms = server.link_operation_now_ms()?;
    request_ready(
        scheduled.context.cancellation.is_cancelled(),
        scheduled.context.deadline_at_ms,
        now_ms,
    )?;
    let deadline = Instant::now()
        + Duration::from_millis(scheduled.context.deadline_at_ms.saturating_sub(now_ms));
    let cancellation = scheduled.context.cancellation;
    let operation = scheduled.operation;
    let arguments = scheduled.arguments;
    let (respond_to, response) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = if cancellation.is_cancelled() {
            Err(generated::ErrorCode::Cancelled)
        } else if Instant::now() >= deadline {
            Err(generated::ErrorCode::DeadlineExceeded)
        } else {
            host_query(operation, arguments).and_then(|result| {
                if cancellation.is_cancelled() {
                    Err(generated::ErrorCode::Cancelled)
                } else if Instant::now() >= deadline {
                    Err(generated::ErrorCode::DeadlineExceeded)
                } else {
                    Ok(result)
                }
            })
        };
        let _ = respond_to.send(result);
    });
    Ok(DeferredOperation::Link(response))
}

fn defer_event_wait(
    server: &mut crate::server::headless::HeadlessServer,
    scheduled: ScheduledOperation,
) -> Result<DeferredOperation, generated::ErrorCode> {
    let now_ms = server.link_operation_now_ms()?;
    request_ready(
        scheduled.context.cancellation.is_cancelled(),
        scheduled.context.deadline_at_ms,
        now_ms,
    )?;
    let Some(operation_arguments::Value::Api(api)) = scheduled.arguments.value else {
        return Err(generated::ErrorCode::InvalidArgument);
    };
    let Some(api_operation_arguments::Value::EventsWait(params)) = api.value else {
        return Err(generated::ErrorCode::InvalidArgument);
    };
    let predicate = params
        .match_event
        .and_then(|value| value.value)
        .ok_or(generated::ErrorCode::InvalidArgument)?;
    let domain = wait_domain_value(&predicate);
    let timeout_ms = params
        .timeout_ms
        .unwrap_or_else(|| scheduled.context.deadline_at_ms.saturating_sub(now_ms));
    if timeout_ms == 0 {
        return Err(generated::ErrorCode::DeadlineExceeded);
    }
    let deadline_ms = scheduled
        .context
        .deadline_at_ms
        .min(now_ms.saturating_add(timeout_ms));
    let deadline = Instant::now() + Duration::from_millis(deadline_ms.saturating_sub(now_ms));
    let (snapshot, updates) = server.link_begin_event_wait(scheduled.key, domain)?;
    let cancellation = scheduled.context.cancellation;
    let (respond_to, response) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let result =
            wait_for_event(snapshot, &updates, predicate, cancellation, deadline).map(|event| {
                ServiceCompletion::result(generated::OperationResult {
                    code: generated::ResultCode::ResultWaitMatched as i32,
                    value: Some(operation_result::Value::Api(
                        generated::ApiOperationResult {
                            value: Some(api_operation_result::Value::WaitMatched(
                                generated::ApiResultResponseWaitMatched { event: Some(event) },
                            )),
                        },
                    )),
                })
            });
        let _ = respond_to.send(result);
    });
    Ok(DeferredOperation::Link(response))
}

fn wait_for_event(
    snapshot: generated::Snapshot,
    updates: &crate::protocol::axis_link_v1::runtime::EventWaitReceiver,
    predicate: generated::api_request_event_match::Value,
    cancellation: crate::protocol::axis_link_v1::runtime::CancellationToken,
    deadline: Instant,
) -> Result<generated::ApiResultEventEnvelope, generated::ErrorCode> {
    let domain = Domain::try_from(snapshot.domain).map_err(|_| generated::ErrorCode::Internal)?;
    let mut projection = crate::protocol::axis_link_v1::state::ClientProjection::default();
    projection
        .apply_snapshot([1; 16], snapshot)
        .map_err(|_| generated::ErrorCode::Internal)?;
    loop {
        if cancellation.is_cancelled() {
            return Err(generated::ErrorCode::Cancelled);
        }
        let delta = updates.recv_until(deadline)?;
        let before = projection.value(domain).cloned();
        projection
            .apply_delta(delta.clone())
            .map_err(|_| generated::ErrorCode::FailedPrecondition)?;
        if let Some(event) = wait_match(
            &predicate,
            before.as_ref(),
            &delta,
            projection.value(domain),
        ) {
            return Ok(event);
        }
    }
}

fn defer_host_session_lifecycle(
    server: &mut crate::server::headless::HeadlessServer,
    scheduled: ScheduledOperation,
) -> Result<DeferredOperation, generated::ErrorCode> {
    use crate::control_plane::HostRequest;

    request_ready(
        scheduled.context.cancellation.is_cancelled(),
        scheduled.context.deadline_at_ms,
        server.link_operation_now_ms()?,
    )?;
    let Some(operation_arguments::Value::Mutation(mutation)) = scheduled.arguments.value else {
        return Err(generated::ErrorCode::InvalidArgument);
    };
    let request = match scheduled.operation {
        OperationCode::OperationSessionCreate => HostRequest::SessionCreate {
            session: mutation.name.ok_or(generated::ErrorCode::InvalidArgument)?,
            root: mutation.root,
        },
        operation => {
            let session = mutation
                .target
                .and_then(|target| target.session_id)
                .ok_or(generated::ErrorCode::InvalidArgument)?;
            match operation {
                OperationCode::OperationSessionDelete => HostRequest::SessionDelete { session },
                OperationCode::OperationSessionReset => HostRequest::SessionReset { session },
                OperationCode::OperationSessionStart => HostRequest::SessionStart { session },
                OperationCode::OperationSessionStop => HostRequest::SessionStop { session },
                _ => return Err(generated::ErrorCode::InvalidArgument),
            }
        }
    };
    scheduled.context.commit.commit()?;
    let (respond_to, response) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = match crate::host_query::execute(request) {
            Ok(_) => {
                let mut completion = ServiceCompletion::result(generated::OperationResult {
                    code: generated::ResultCode::ResultOk as i32,
                    value: Some(operation_result::Value::Empty(Default::default())),
                });
                completion.mark_owner_reconciled();
                Ok(completion)
            }
            Err(error) => Ok(ServiceCompletion::detailed_error(
                session_lifecycle_error(&error),
                error,
            )),
        };
        let _ = respond_to.send(result);
    });
    Ok(DeferredOperation::Link(response))
}

fn session_lifecycle_error(error: &str) -> generated::ErrorCode {
    if error.contains("was not found") {
        generated::ErrorCode::NotFound
    } else if error.contains("already exists") {
        generated::ErrorCode::Conflict
    } else if error.contains("running; stop it") || error.contains("default session metadata") {
        generated::ErrorCode::FailedPrecondition
    } else if error.contains("timed out") || error.contains("did not stop within") {
        generated::ErrorCode::DeadlineExceeded
    } else if error.contains("invalid")
        || error.contains("cannot resolve session root")
        || error.contains("is not a directory")
    {
        generated::ErrorCode::InvalidArgument
    } else {
        generated::ErrorCode::Unavailable
    }
}

fn defer_host_session_catalog(
    server: &mut crate::server::headless::HeadlessServer,
    scheduled: ScheduledOperation,
) -> Result<DeferredOperation, generated::ErrorCode> {
    const TOTAL_TIMEOUT: Duration = Duration::from_secs(1);

    request_ready(
        scheduled.context.cancellation.is_cancelled(),
        scheduled.context.deadline_at_ms,
        server.link_operation_now_ms()?,
    )?;
    if !matches!(
        scheduled.arguments.value,
        Some(operation_arguments::Value::Empty(_))
    ) {
        return Err(generated::ErrorCode::InvalidArgument);
    }
    let serving = match server
        .link_snapshot(Domain::Session)
        .map_err(runtime_error)?
        .value
    {
        Some(generated::snapshot::Value::Session(session)) if !session.name.is_empty() => {
            session.name
        }
        _ => return Err(generated::ErrorCode::Unavailable),
    };
    let serving_projection = server
        .link_operation_app_mut()
        .link_session_snapshot()
        .snapshot
        .ok_or(generated::ErrorCode::Unavailable)
        .and_then(|snapshot| {
            crate::protocol::axis_link_v1::session_query::api_snapshot_projection(
                &serving, snapshot,
            )
            .map_err(|_| generated::ErrorCode::Internal)
        })?;
    let cancellation = scheduled.context.cancellation;
    let (respond_to, response) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = crate::host_query::session_catalog()
            .map_err(|_| generated::ErrorCode::Unavailable)
            .and_then(|(sessions, _)| {
                build_host_session_catalog(
                    &serving,
                    serving_projection,
                    sessions,
                    cancellation,
                    Instant::now() + TOTAL_TIMEOUT,
                )
            })
            .map(|catalog| {
                ServiceCompletion::result(generated::OperationResult {
                    code: generated::ResultCode::ResultSessionCatalog as i32,
                    value: Some(operation_result::Value::SessionCatalog(catalog)),
                })
            });
        let _ = respond_to.send(result);
    });
    Ok(DeferredOperation::Link(response))
}

fn build_host_session_catalog(
    serving: &str,
    serving_projection: crate::control_plane::SessionRuntimeProjection,
    sessions: Vec<crate::control_plane::SessionRecord>,
    cancellation: crate::protocol::axis_link_v1::runtime::CancellationToken,
    deadline: Instant,
) -> Result<generated::HostSessionCatalogResult, generated::ErrorCode> {
    const PER_SESSION_TIMEOUT: Duration = Duration::from_millis(250);

    let mut projections = Vec::new();
    let mut diagnostics = Vec::new();
    for session in sessions.into_iter().filter(|session| session.running) {
        let name = session.reference.session;
        if cancellation.is_cancelled() {
            return Err(generated::ErrorCode::Cancelled);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            diagnostics.push((name, "catalog deadline exceeded".into()));
            continue;
        }
        let projection = if name == serving {
            Ok(serving_projection.clone())
        } else {
            sibling_projection(&name, remaining.min(PER_SESSION_TIMEOUT))
        };
        match projection {
            Ok(projection) => {
                let mut candidate = projections.clone();
                candidate.push(projection.clone());
                if crate::control_plane::validate_session_catalog(&candidate).is_ok() {
                    projections.push(projection);
                } else {
                    diagnostics.push((name, "runtime projection exceeds catalog bounds".into()));
                }
            }
            Err(error) => diagnostics.push((name, error)),
        }
    }
    let mut catalog =
        crate::protocol::axis_link_v1::session_query::catalog_to_link(projections, diagnostics);
    while (generated::OperationResult {
        code: generated::ResultCode::ResultSessionCatalog as i32,
        value: Some(operation_result::Value::SessionCatalog(catalog.clone())),
    })
    .encoded_len()
        > crate::protocol::axis_link_v1::core::MAX_FRAME_BYTES
    {
        if catalog.diagnostics.pop().is_none() && catalog.sessions.pop().is_none() {
            return Err(generated::ErrorCode::ResourceExhausted);
        }
    }
    Ok(catalog)
}

fn sibling_projection(
    session: &str,
    timeout: Duration,
) -> Result<crate::control_plane::SessionRuntimeProjection, String> {
    let mut client = crate::protocol::axis_link_v1::automation_client::AutomationClient::connect_named_with_timeout(
        session,
        timeout,
    )
    .map_err(|error| error.to_string())?;
    let result = client
        .request(
            OperationCode::OperationSessionSnapshot,
            generated::OperationArguments {
                value: Some(operation_arguments::Value::Api(
                    generated::ApiOperationArguments {
                        value: Some(api_operation_arguments::Value::SessionSnapshot(
                            generated::ApiRequestEmptyParams {},
                        )),
                        authority: None,
                    },
                )),
            },
            timeout,
        )
        .map_err(|error| error.to_string())?;
    let Some(operation_result::Value::Api(api)) = result.value else {
        return Err("session snapshot returned an unexpected result".into());
    };
    let Some(api_operation_result::Value::SessionSnapshot(response)) = api.value else {
        return Err("session snapshot returned an unexpected API result".into());
    };
    crate::protocol::axis_link_v1::session_query::api_snapshot_projection(
        session,
        response.snapshot.ok_or("session snapshot was empty")?,
    )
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
        OperationCode::OperationSessionList => generated::ResultCode::ResultSessionList,
        OperationCode::OperationSessionCatalog => generated::ResultCode::ResultSessionCatalog,
        OperationCode::OperationSessionInspect => generated::ResultCode::ResultSessionInspect,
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

fn wait_domain_value(value: &generated::api_request_event_match::Value) -> Domain {
    use generated::api_request_event_match::Value::*;
    match value {
        WorkspaceFocused(_) => Domain::Session,
        WorkspaceCreated(_) | WorkspaceUpdated(_) | WorkspaceClosed(_) | WorkspaceRenamed(_)
        | WorkspaceMoved(_) | TabFocused(_) => Domain::Workspaces,
        TabCreated(_) | TabClosed(_) | TabRenamed(_) | TabMoved(_) => Domain::Tabs,
        PaneOutputChanged(_) => Domain::Terminals,
        PaneAgentDetected(_) | PaneAgentStatusChanged(_) => Domain::Agents,
        PaneCreated(_) | PaneClosed(_) | PaneFocused(_) | PaneMoved(_) | PaneExited(_) => {
            Domain::Panes
        }
    }
}

fn wait_match(
    predicate: &generated::api_request_event_match::Value,
    before: Option<&generated::snapshot::Value>,
    delta: &generated::Delta,
    after: Option<&generated::snapshot::Value>,
) -> Option<generated::ApiResultEventEnvelope> {
    use generated::api_request_event_match::Value as Match;
    use generated::api_result_event_data::Value as Data;
    use generated::delta::Change;

    let (kind, data) = match (predicate, delta.change.as_ref()) {
        (Match::WorkspaceFocused(expected), Some(Change::Session(change))) => {
            let current = change.current.as_ref()?.focused_workspace_id.as_ref()?;
            let previous = match before {
                Some(generated::snapshot::Value::Session(state)) => {
                    state.focused_workspace_id.as_deref()
                }
                _ => None,
            };
            if expected.workspace_id.as_deref() != Some(current) || previous == Some(current) {
                return None;
            }
            (
                generated::ApiResultEventKind::WorkspaceFocused,
                Data::WorkspaceFocused(generated::ApiResultEventDataWorkspaceFocused {
                    workspace_id: Some(current.clone()),
                }),
            )
        }
        (Match::WorkspaceCreated(expected), Some(Change::Workspaces(change))) => {
            let prior = workspace_states(before);
            let item = change.upserted.iter().find(|item| {
                expected
                    .workspace_id
                    .as_ref()
                    .is_none_or(|id| id == &item.workspace_id)
                    && prior
                        .iter()
                        .all(|old| old.workspace_id != item.workspace_id)
            })?;
            (
                generated::ApiResultEventKind::WorkspaceCreated,
                Data::WorkspaceCreated(generated::ApiResultEventDataWorkspaceCreated {
                    workspace: Some(workspace_info(item)),
                }),
            )
        }
        (Match::WorkspaceUpdated(expected), Some(Change::Workspaces(change))) => {
            let item = change
                .upserted
                .iter()
                .find(|item| expected.workspace_id.as_deref() == Some(&item.workspace_id))?;
            (
                generated::ApiResultEventKind::WorkspaceUpdated,
                Data::WorkspaceUpdated(generated::ApiResultEventDataWorkspaceUpdated {
                    workspace: Some(workspace_info(item)),
                }),
            )
        }
        (Match::WorkspaceClosed(expected), Some(Change::Workspaces(change))) => {
            let id = expected.workspace_id.as_ref()?;
            if !change.removed_ids.contains(id) {
                return None;
            }
            (
                generated::ApiResultEventKind::WorkspaceClosed,
                Data::WorkspaceClosed(generated::ApiResultEventDataWorkspaceClosed {
                    workspace: workspace_states(before)
                        .iter()
                        .find(|item| &item.workspace_id == id)
                        .map(workspace_info),
                    workspace_id: Some(id.clone()),
                }),
            )
        }
        (Match::WorkspaceRenamed(expected), Some(Change::Workspaces(change))) => {
            let id = expected.workspace_id.as_ref()?;
            let item = change
                .upserted
                .iter()
                .find(|item| &item.workspace_id == id)?;
            let old = workspace_states(before)
                .iter()
                .find(|old| &old.workspace_id == id)?;
            if old.name == item.name
                || expected
                    .label
                    .as_ref()
                    .is_some_and(|label| label != &item.name)
            {
                return None;
            }
            (
                generated::ApiResultEventKind::WorkspaceRenamed,
                Data::WorkspaceRenamed(generated::ApiResultEventDataWorkspaceRenamed {
                    label: Some(item.name.clone()),
                    workspace_id: Some(id.clone()),
                }),
            )
        }
        (Match::WorkspaceMoved(expected), Some(Change::Workspaces(change))) => {
            let id = expected.workspace_id.as_ref()?;
            if change.upserted.iter().all(|item| &item.workspace_id != id) {
                return None;
            }
            let workspaces = workspace_states(after)
                .iter()
                .map(workspace_info)
                .collect::<Vec<_>>();
            let index = workspace_states(after)
                .iter()
                .position(|item| &item.workspace_id == id)? as u32;
            (
                generated::ApiResultEventKind::WorkspaceMoved,
                Data::WorkspaceMoved(generated::ApiResultEventDataWorkspaceMoved {
                    insert_index: Some(index),
                    workspace_id: Some(id.clone()),
                    workspaces,
                }),
            )
        }
        (Match::TabFocused(expected), Some(Change::Workspaces(change))) => {
            let id = expected.tab_id.as_ref()?;
            let item = change
                .upserted
                .iter()
                .find(|item| item.focused_tab_id.as_deref() == Some(id))?;
            let unchanged = workspace_states(before).iter().any(|old| {
                old.workspace_id == item.workspace_id && old.focused_tab_id.as_deref() == Some(id)
            });
            if unchanged {
                return None;
            }
            (
                generated::ApiResultEventKind::TabFocused,
                Data::TabFocused(generated::ApiResultEventDataTabFocused {
                    tab_id: Some(id.clone()),
                    workspace_id: Some(item.workspace_id.clone()),
                }),
            )
        }
        (Match::TabCreated(expected), Some(Change::Tabs(change))) => {
            let prior = tab_states(before);
            let item = change.upserted.iter().find(|item| {
                expected.tab_id.as_ref().is_none_or(|id| id == &item.tab_id)
                    && expected
                        .workspace_id
                        .as_ref()
                        .is_none_or(|id| id == &item.workspace_id)
                    && prior.iter().all(|old| old.tab_id != item.tab_id)
            })?;
            (
                generated::ApiResultEventKind::TabCreated,
                Data::TabCreated(generated::ApiResultEventDataTabCreated {
                    tab: Some(tab_info(item)),
                }),
            )
        }
        (Match::TabClosed(expected), Some(Change::Tabs(change))) => {
            let id = expected.tab_id.as_ref()?;
            if !change.removed_ids.contains(id) {
                return None;
            }
            let workspace_id = tab_states(before)
                .iter()
                .find(|item| &item.tab_id == id)
                .map(|item| item.workspace_id.clone());
            (
                generated::ApiResultEventKind::TabClosed,
                Data::TabClosed(generated::ApiResultEventDataTabClosed {
                    tab_id: Some(id.clone()),
                    workspace_id,
                }),
            )
        }
        (Match::TabRenamed(expected), Some(Change::Tabs(change))) => {
            let id = expected.tab_id.as_ref()?;
            let item = change.upserted.iter().find(|item| &item.tab_id == id)?;
            let old = tab_states(before).iter().find(|old| &old.tab_id == id)?;
            if old.name == item.name
                || expected
                    .label
                    .as_ref()
                    .is_some_and(|label| label != &item.name)
            {
                return None;
            }
            (
                generated::ApiResultEventKind::TabRenamed,
                Data::TabRenamed(generated::ApiResultEventDataTabRenamed {
                    label: Some(item.name.clone()),
                    tab_id: Some(id.clone()),
                    workspace_id: Some(item.workspace_id.clone()),
                }),
            )
        }
        (Match::TabMoved(expected), Some(Change::Tabs(change))) => {
            let id = expected.tab_id.as_ref()?;
            let item = change.upserted.iter().find(|item| &item.tab_id == id)?;
            let old = tab_states(before).iter().find(|old| &old.tab_id == id)?;
            if old.position == item.position && old.workspace_id == item.workspace_id {
                return None;
            }
            (
                generated::ApiResultEventKind::TabMoved,
                Data::TabMoved(generated::ApiResultEventDataTabMoved {
                    insert_index: Some(item.position.max(0) as u32),
                    tab_id: Some(id.clone()),
                    tabs: tab_states(after).iter().map(tab_info).collect(),
                    workspace_id: Some(item.workspace_id.clone()),
                }),
            )
        }
        (Match::PaneCreated(expected), Some(Change::Panes(change))) => {
            let prior = pane_states(before);
            let item = change.upserted.iter().find(|item| {
                expected
                    .pane_id
                    .as_ref()
                    .is_none_or(|id| id == &item.pane_id)
                    && expected
                        .workspace_id
                        .as_ref()
                        .is_none_or(|id| id == &item.workspace_id)
                    && prior.iter().all(|old| old.pane_id != item.pane_id)
            })?;
            (
                generated::ApiResultEventKind::PaneCreated,
                Data::PaneCreated(generated::ApiResultEventDataPaneCreated {
                    pane: Some(pane_info(item, None)),
                }),
            )
        }
        (Match::PaneClosed(expected), Some(Change::Panes(change))) => {
            let id = expected.pane_id.as_ref()?;
            if !change.removed_ids.contains(id) {
                return None;
            }
            let workspace_id = pane_states(before)
                .iter()
                .find(|item| &item.pane_id == id)
                .map(|item| item.workspace_id.clone());
            (
                generated::ApiResultEventKind::PaneClosed,
                Data::PaneClosed(generated::ApiResultEventDataPaneClosed {
                    pane_id: Some(id.clone()),
                    workspace_id,
                }),
            )
        }
        (Match::PaneFocused(expected), Some(Change::Panes(change))) => {
            let id = expected.pane_id.as_ref()?;
            let item = change
                .upserted
                .iter()
                .find(|item| &item.pane_id == id && item.focused)?;
            if pane_states(before)
                .iter()
                .any(|old| &old.pane_id == id && old.focused)
            {
                return None;
            }
            (
                generated::ApiResultEventKind::PaneFocused,
                Data::PaneFocused(generated::ApiResultEventDataPaneFocused {
                    pane_id: Some(id.clone()),
                    workspace_id: Some(item.workspace_id.clone()),
                }),
            )
        }
        (Match::PaneMoved(expected), Some(Change::Panes(change))) => {
            let id = expected.pane_id.as_ref()?;
            let item = change.upserted.iter().find(|item| &item.pane_id == id)?;
            let old = pane_states(before).iter().find(|old| &old.pane_id == id)?;
            if old.workspace_id == item.workspace_id
                && old.tab_id == item.tab_id
                && old.layout_order == item.layout_order
            {
                return None;
            }
            (
                generated::ApiResultEventKind::PaneMoved,
                Data::PaneMoved(generated::ApiResultEventDataPaneMoved {
                    pane: Some(pane_info(item, None)),
                    previous_pane_id: Some(id.clone()),
                    previous_tab_id: Some(old.tab_id.clone()),
                    previous_workspace_id: Some(old.workspace_id.clone()),
                    ..Default::default()
                }),
            )
        }
        (Match::PaneExited(expected), Some(Change::Panes(change))) => {
            let id = expected.pane_id.as_ref()?;
            let removed = change.removed_ids.contains(id);
            let item = change.upserted.iter().find(|item| &item.pane_id == id);
            if !removed && item.is_none_or(|item| item.status != "exited" && item.status != "dead")
            {
                return None;
            }
            let workspace_id = item.map(|item| item.workspace_id.clone()).or_else(|| {
                pane_states(before)
                    .iter()
                    .find(|item| &item.pane_id == id)
                    .map(|item| item.workspace_id.clone())
            });
            (
                generated::ApiResultEventKind::PaneExited,
                Data::PaneExited(generated::ApiResultEventDataPaneExited {
                    pane_id: Some(id.clone()),
                    workspace_id,
                }),
            )
        }
        (Match::PaneOutputChanged(expected), Some(Change::Terminals(change))) => {
            let id = expected.pane_id.as_ref()?;
            let item = change.upserted.iter().find(|item| &item.pane_id == id)?;
            if expected
                .min_revision
                .is_some_and(|minimum| item.model_revision < minimum)
                || terminal_states(before)
                    .iter()
                    .any(|old| &old.pane_id == id && old.model_revision == item.model_revision)
            {
                return None;
            }
            (
                generated::ApiResultEventKind::PaneOutputChanged,
                Data::PaneOutputChanged(generated::ApiResultEventDataPaneOutputChanged {
                    pane_id: Some(id.clone()),
                    revision: Some(item.model_revision),
                    workspace_id: None,
                }),
            )
        }
        (Match::PaneAgentDetected(expected), Some(Change::Agents(change))) => {
            let id = expected.pane_id.as_ref()?;
            let item = change.upserted.iter().find(|item| {
                &item.pane_id == id
                    && expected
                        .agent
                        .as_ref()
                        .is_none_or(|agent| agent == &item.name || agent == &item.agent_id)
            })?;
            if agent_states(before)
                .iter()
                .any(|old| old.pane_id == item.pane_id)
            {
                return None;
            }
            (
                generated::ApiResultEventKind::PaneAgentDetected,
                Data::PaneAgentDetected(generated::ApiResultEventDataPaneAgentDetected {
                    agent: Some(item.name.clone()),
                    pane_id: Some(id.clone()),
                    workspace_id: None,
                }),
            )
        }
        (Match::PaneAgentStatusChanged(expected), Some(Change::Agents(change))) => {
            let id = expected.pane_id.as_ref()?;
            let desired = expected.agent_status?;
            let item = change.upserted.iter().find(|item| &item.pane_id == id)?;
            let status = agent_status(&item.status)?;
            if status != desired
                || agent_states(before).iter().any(|old| {
                    old.pane_id == item.pane_id && agent_status(&old.status) == Some(status)
                })
            {
                return None;
            }
            (
                generated::ApiResultEventKind::PaneAgentStatusChanged,
                Data::PaneAgentStatusChanged(generated::ApiResultEventDataPaneAgentStatusChanged {
                    agent: Some(item.name.clone()),
                    agent_status: Some(status),
                    pane_id: Some(id.clone()),
                    ..Default::default()
                }),
            )
        }
        _ => return None,
    };
    Some(generated::ApiResultEventEnvelope {
        event: Some(kind as i32),
        data: Some(generated::ApiResultEventData { value: Some(data) }),
    })
}

fn workspace_states(value: Option<&generated::snapshot::Value>) -> &[generated::WorkspaceState] {
    match value {
        Some(generated::snapshot::Value::Workspaces(state)) => &state.workspaces,
        _ => &[],
    }
}

fn tab_states(value: Option<&generated::snapshot::Value>) -> &[generated::TabState] {
    match value {
        Some(generated::snapshot::Value::Tabs(state)) => &state.tabs,
        _ => &[],
    }
}

fn pane_states(value: Option<&generated::snapshot::Value>) -> &[generated::PaneState] {
    match value {
        Some(generated::snapshot::Value::Panes(state)) => &state.panes,
        _ => &[],
    }
}

fn terminal_states(value: Option<&generated::snapshot::Value>) -> &[generated::TerminalState] {
    match value {
        Some(generated::snapshot::Value::Terminals(state)) => &state.terminals,
        _ => &[],
    }
}

fn agent_states(value: Option<&generated::snapshot::Value>) -> &[generated::AgentState] {
    match value {
        Some(generated::snapshot::Value::Agents(state)) => &state.agents,
        _ => &[],
    }
}

fn workspace_info(value: &generated::WorkspaceState) -> generated::ApiResultWorkspaceInfo {
    generated::ApiResultWorkspaceInfo {
        active_tab_id: value.focused_tab_id.clone(),
        label: Some(value.name.clone()),
        workspace_id: Some(value.workspace_id.clone()),
        ..Default::default()
    }
}

fn tab_info(value: &generated::TabState) -> generated::ApiResultTabInfo {
    generated::ApiResultTabInfo {
        label: Some(value.name.clone()),
        number: Some(value.position.max(0) as u32),
        tab_id: Some(value.tab_id.clone()),
        workspace_id: Some(value.workspace_id.clone()),
        ..Default::default()
    }
}

fn pane_info(value: &generated::PaneState, revision: Option<u64>) -> generated::ApiResultPaneInfo {
    generated::ApiResultPaneInfo {
        focused: Some(value.focused),
        label: Some(value.name.clone()),
        pane_id: Some(value.pane_id.clone()),
        revision,
        tab_id: Some(value.tab_id.clone()),
        workspace_id: Some(value.workspace_id.clone()),
        ..Default::default()
    }
}

fn agent_status(value: &str) -> Option<i32> {
    Some(match value {
        "idle" => generated::ApiRequestAgentStatus::Idle,
        "working" => generated::ApiRequestAgentStatus::Working,
        "blocked" => generated::ApiRequestAgentStatus::Blocked,
        "done" => generated::ApiRequestAgentStatus::Done,
        "unknown" => generated::ApiRequestAgentStatus::Unknown,
        _ => return None,
    } as i32)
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
    fn session_lifecycle_error_maps_failed_launcher_to_unavailable() {
        let detail = "failed to launch managed axis server: permission denied";

        assert_eq!(
            session_lifecycle_error(detail),
            generated::ErrorCode::Unavailable
        );
        assert!(!detail.is_empty());
    }

    #[test]
    fn host_catalog_reuses_serving_projection_without_owner_thread_io() {
        let serving = crate::control_plane::SessionRuntimeProjection {
            session: crate::control_plane::SessionRef {
                connection: "local".into(),
                session: "default".into(),
            },
            workspaces: vec![crate::control_plane::SessionWorkspaceProjection {
                workspace_id: "workspace-1".into(),
                label: "Workspace".into(),
                focused: true,
                agent_status: crate::api::schema::AgentStatus::Working,
            }],
            activities: Vec::new(),
        };
        let sessions = vec![crate::control_plane::SessionRecord {
            reference: serving.session.clone(),
            running: true,
            root: None,
            configured: false,
            root_conflict: false,
        }];
        let catalog = build_host_session_catalog(
            "default",
            serving,
            sessions,
            Default::default(),
            Instant::now() + Duration::from_secs(1),
        )
        .unwrap();
        assert_eq!(catalog.sessions.len(), 1);
        assert_eq!(catalog.sessions[0].session_id, "default");
        assert_eq!(catalog.sessions[0].workspaces[0].label, "Workspace");
        assert!(catalog.diagnostics.is_empty());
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
    fn temporal_wait_blocks_until_matching_revision_and_times_out_without_polling() {
        use generated::{api_request_event_match::Value as Match, delta, snapshot};
        use std::sync::{mpsc, Barrier};

        let pane = |status: &str| generated::PaneState {
            pane_id: "pane".into(),
            tab_id: "tab".into(),
            name: "pane".into(),
            dimensions: Some(generated::Dimensions {
                columns: 80,
                rows: 24,
                ..Default::default()
            }),
            status: status.into(),
            ownership_generation: 1,
            outer_rectangle: Some(generated::PaneRectangle {
                width: 80,
                height: 24,
                ..Default::default()
            }),
            focused: true,
            workspace_id: "workspace".into(),
            layout_ownership_generation: 1,
            content_rectangle: Some(generated::PaneRectangle {
                width: 80,
                height: 24,
                ..Default::default()
            }),
            ..Default::default()
        };
        let snapshot = generated::Snapshot {
            domain: Domain::Panes as i32,
            revision: 1,
            complete: true,
            value: Some(snapshot::Value::Panes(generated::PaneCatalogState {
                panes: vec![pane("running")],
            })),
        };
        let delta = |revision, status: &str| generated::Delta {
            domain: Domain::Panes as i32,
            revision,
            change: Some(delta::Change::Panes(generated::PaneDelta {
                upserted: vec![pane(status)],
                ..Default::default()
            })),
        };
        let predicate = Match::PaneExited(generated::ApiRequestEventMatchPaneExited {
            pane_id: Some("pane".into()),
        });
        let updates = crate::protocol::axis_link_v1::runtime::EventWaitReceiver::test_new();
        let entered = Barrier::new(2);
        let (finished_tx, finished_rx) = mpsc::sync_channel(1);

        std::thread::scope(|scope| {
            let wait = scope.spawn(|| {
                entered.wait();
                finished_tx
                    .send(wait_for_event(
                        snapshot,
                        &updates,
                        predicate,
                        Default::default(),
                        Instant::now() + Duration::from_secs(1),
                    ))
                    .unwrap();
            });
            entered.wait();
            assert!(
                finished_rx.try_recv().is_err(),
                "wait completed before an event"
            );
            updates.test_push(delta(2, "running"));
            assert!(
                finished_rx.try_recv().is_err(),
                "non-matching revision completed the wait"
            );
            updates.test_push(delta(3, "exited"));
            let event = finished_rx
                .recv_timeout(Duration::from_secs(1))
                .expect("matching revision completes wait")
                .unwrap();
            assert_eq!(
                event.event,
                Some(generated::ApiResultEventKind::PaneExited as i32)
            );
            assert!(matches!(
                event.data.and_then(|data| data.value),
                Some(generated::api_result_event_data::Value::PaneExited(value))
                    if value.pane_id.as_deref() == Some("pane")
            ));
            wait.join().unwrap();
        });

        let updates = crate::protocol::axis_link_v1::runtime::EventWaitReceiver::test_new();
        assert_eq!(
            wait_for_event(
                generated::Snapshot {
                    domain: Domain::Panes as i32,
                    revision: 1,
                    complete: true,
                    value: Some(snapshot::Value::Panes(Default::default())),
                },
                &updates,
                Match::PaneExited(generated::ApiRequestEventMatchPaneExited {
                    pane_id: Some("pane".into()),
                }),
                Default::default(),
                Instant::now(),
            ),
            Err(generated::ErrorCode::DeadlineExceeded)
        );
    }
}
