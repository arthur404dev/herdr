use crate::control_plane::{AgentRef, ReconnectTarget, RemoteTransport, SessionRef, WorkspaceRef};
use crate::control_plane_read::{
    Actions, AgentView, ConnectionView, ControlPlaneCatalog, Freshness, SessionCandidateView,
    SessionView, WorkspaceView, MAX_CATALOG_ITEMS,
};
use crate::protocol::axis_link_v1::generated;
use crate::protocol::ClientControlPlaneOperation;

const MAX_TEXT_BYTES: usize = 4096;
pub(crate) const RECONNECT_REQUEST_ID: u64 = u64::MAX;
const RECONNECT_ACCEPT_REQUEST_ID: u64 = u64::MAX - 1;

pub(crate) fn reconnect_request_to_link(
    client_id: u64,
    epoch: u64,
    target: ReconnectTarget,
) -> generated::ClientControlPlaneRequest {
    generated::ClientControlPlaneRequest {
        client_id,
        epoch,
        request_id: RECONNECT_REQUEST_ID,
        operation: Some(generated::ClientControlPlaneOperation {
            operation: Some(
                generated::client_control_plane_operation::Operation::CreateSession(
                    generated::ClientControlPlaneCreateSession {
                        connection: target.session.connection,
                        session: target.session.session,
                        root: target.workspace_id,
                    },
                ),
            ),
        }),
    }
}

pub(crate) fn reconnect_request_from_link(
    request: &generated::ClientControlPlaneRequest,
) -> Option<ReconnectTarget> {
    if request.request_id != RECONNECT_REQUEST_ID {
        return None;
    }
    let generated::client_control_plane_operation::Operation::CreateSession(target) =
        request.operation.as_ref()?.operation.as_ref()?
    else {
        return None;
    };
    let target = ReconnectTarget {
        session: SessionRef {
            connection: target.connection.clone(),
            session: target.session.clone(),
        },
        workspace_id: target.root.clone(),
    };
    target.validate().ok().map(|()| target)
}

pub(crate) fn reconnect_accept_to_link(
    client_id: u64,
    epoch: u64,
) -> generated::ClientControlPlaneRequest {
    generated::ClientControlPlaneRequest {
        client_id,
        epoch,
        request_id: RECONNECT_ACCEPT_REQUEST_ID,
        operation: Some(operation_to_link(ClientControlPlaneOperation::Refresh)),
    }
}

pub(crate) fn is_reconnect_accept(request: &generated::ClientControlPlaneRequest) -> bool {
    request.request_id == RECONNECT_ACCEPT_REQUEST_ID
        && matches!(
            request
                .operation
                .as_ref()
                .and_then(|operation| operation.operation.as_ref()),
            Some(generated::client_control_plane_operation::Operation::Refresh(_))
        )
}

pub(crate) fn reconnect_result_to_link(
    client_id: u64,
    epoch: u64,
    target: &ReconnectTarget,
    error: Option<String>,
) -> generated::ClientControlPlaneResult {
    let catalog =
        target
            .workspace_id
            .as_ref()
            .map(|workspace_id| generated::ClientSessionCatalog {
                workspaces: vec![generated::ClientWorkspaceView {
                    id: Some(generated::ControlPlaneWorkspaceRef {
                        connection: target.session.connection.clone(),
                        session: target.session.session.clone(),
                        workspace_id: workspace_id.clone(),
                    }),
                    ..Default::default()
                }],
                ..Default::default()
            });
    generated::ClientControlPlaneResult {
        client_id,
        epoch,
        request_id: RECONNECT_REQUEST_ID,
        catalog,
        reconnect_session: Some(session_ref_to_link(target.session.clone())),
        error,
    }
}

pub(crate) fn reconnect_target_from_result(
    result: &generated::ClientControlPlaneResult,
) -> Option<ReconnectTarget> {
    if result.request_id != RECONNECT_REQUEST_ID {
        return None;
    }
    let session = session_ref_from_link(result.reconnect_session.clone()?).ok()?;
    let workspace_id = match result.catalog.as_ref() {
        None => None,
        Some(catalog)
            if catalog.connections.is_empty()
                && catalog.sessions.is_empty()
                && catalog.session_candidates.is_empty()
                && catalog.agents.is_empty()
                && catalog.runtime_snapshots.is_empty()
                && catalog.workspaces.len() == 1 =>
        {
            let workspace = catalog.workspaces[0].id.as_ref()?;
            if workspace.connection != session.connection || workspace.session != session.session {
                return None;
            }
            Some(workspace.workspace_id.clone())
        }
        Some(_) => return None,
    };
    let target = ReconnectTarget {
        session,
        workspace_id,
    };
    target.validate().ok().map(|()| target)
}

fn text(field: &str, value: String) -> Result<String, String> {
    if value.is_empty() || value.len() > MAX_TEXT_BYTES {
        Err(format!("invalid {field}"))
    } else {
        Ok(value)
    }
}

fn optional_text(field: &str, value: Option<String>) -> Result<Option<String>, String> {
    value.map(|value| text(field, value)).transpose()
}

fn bounded_text(field: &str, value: String) -> Result<String, String> {
    if value.len() > MAX_TEXT_BYTES {
        Err(format!("invalid {field}"))
    } else {
        Ok(value)
    }
}

pub(crate) fn operation_to_link(
    operation: ClientControlPlaneOperation,
) -> generated::ClientControlPlaneOperation {
    use generated::client_control_plane_operation::Operation;

    let operation = match operation {
        ClientControlPlaneOperation::Refresh => Operation::Refresh(generated::EmptyResult {}),
        ClientControlPlaneOperation::DefaultSession { connection } => {
            Operation::DefaultSession(generated::ClientControlPlaneConnection { connection })
        }
        ClientControlPlaneOperation::CreateSession {
            connection,
            session,
            root,
        } => Operation::CreateSession(generated::ClientControlPlaneCreateSession {
            connection,
            session,
            root,
        }),
        ClientControlPlaneOperation::StopSession(session) => {
            Operation::StopSession(session_ref_to_link(session))
        }
        ClientControlPlaneOperation::ResetSession { session, reconnect } => {
            Operation::ResetSession(generated::ClientControlPlaneResetSession {
                session: Some(session_ref_to_link(session)),
                reconnect,
            })
        }
        ClientControlPlaneOperation::DeleteSession(session) => {
            Operation::DeleteSession(session_ref_to_link(session))
        }
        ClientControlPlaneOperation::AddConnection {
            name,
            transport,
            target,
            propagate_keybindings,
        } => Operation::AddConnection(generated::ClientControlPlaneAddConnection {
            name,
            transport: match transport {
                RemoteTransport::Openssh => generated::ClientRemoteTransport::Openssh as i32,
                RemoteTransport::Netbird => generated::ClientRemoteTransport::Netbird as i32,
            },
            target,
            propagate_keybindings,
        }),
        ClientControlPlaneOperation::StartSession(session) => {
            Operation::StartSession(session_ref_to_link(session))
        }
    };
    generated::ClientControlPlaneOperation {
        operation: Some(operation),
    }
}

pub(crate) fn operation_from_link(
    operation: generated::ClientControlPlaneOperation,
) -> Result<ClientControlPlaneOperation, String> {
    use generated::client_control_plane_operation::Operation;

    match operation
        .operation
        .ok_or("missing control-plane operation")?
    {
        Operation::Refresh(_) => Ok(ClientControlPlaneOperation::Refresh),
        Operation::DefaultSession(value) => Ok(ClientControlPlaneOperation::DefaultSession {
            connection: text("connection", value.connection)?,
        }),
        Operation::CreateSession(value) => Ok(ClientControlPlaneOperation::CreateSession {
            connection: text("connection", value.connection)?,
            session: text("session", value.session)?,
            root: optional_text("session root", value.root)?,
        }),
        Operation::StopSession(value) => Ok(ClientControlPlaneOperation::StopSession(
            session_ref_from_link(value)?,
        )),
        Operation::ResetSession(value) => Ok(ClientControlPlaneOperation::ResetSession {
            session: session_ref_from_link(value.session.ok_or("missing reset session")?)?,
            reconnect: value.reconnect,
        }),
        Operation::DeleteSession(value) => Ok(ClientControlPlaneOperation::DeleteSession(
            session_ref_from_link(value)?,
        )),
        Operation::AddConnection(value) => Ok(ClientControlPlaneOperation::AddConnection {
            name: text("connection name", value.name)?,
            transport: match generated::ClientRemoteTransport::try_from(value.transport)
                .map_err(|_| "invalid remote transport")?
            {
                generated::ClientRemoteTransport::Openssh => RemoteTransport::Openssh,
                generated::ClientRemoteTransport::Netbird => RemoteTransport::Netbird,
                generated::ClientRemoteTransport::Unspecified => {
                    return Err("invalid remote transport".into())
                }
            },
            target: text("connection target", value.target)?,
            propagate_keybindings: value.propagate_keybindings,
        }),
        Operation::StartSession(value) => Ok(ClientControlPlaneOperation::StartSession(
            session_ref_from_link(value)?,
        )),
    }
}

pub(crate) fn session_ref_to_link(session: SessionRef) -> generated::ControlPlaneSessionRef {
    generated::ControlPlaneSessionRef {
        connection: session.connection,
        session: session.session,
    }
}

pub(crate) fn session_ref_from_link(
    session: generated::ControlPlaneSessionRef,
) -> Result<SessionRef, String> {
    Ok(SessionRef {
        connection: text("session connection", session.connection)?,
        session: text("session", session.session)?,
    })
}

pub(crate) fn catalog_to_link(catalog: ControlPlaneCatalog) -> generated::ClientSessionCatalog {
    generated::ClientSessionCatalog {
        connections: catalog
            .connections
            .into_iter()
            .map(|value| generated::ClientConnectionView {
                id: value.id,
                freshness: freshness_to_link(value.health),
                actions: Some(actions_to_link(value.actions)),
            })
            .collect(),
        sessions: catalog
            .sessions
            .into_iter()
            .map(|value| generated::ClientSessionView {
                id: Some(session_ref_to_link(value.id)),
                running: value.running,
                configured: value.configured,
                root: value.root,
                root_conflict: value.root_conflict,
                freshness: freshness_to_link(value.freshness),
                actions: Some(actions_to_link(value.actions)),
            })
            .collect(),
        session_candidates: catalog
            .session_candidates
            .into_iter()
            .map(|value| generated::ClientSessionCandidateView {
                connection: value.connection,
                suggested_name: value.suggested_name,
                root: value.root,
            })
            .collect(),
        workspaces: catalog
            .workspaces
            .into_iter()
            .map(|value| generated::ClientWorkspaceView {
                id: Some(generated::ControlPlaneWorkspaceRef {
                    connection: value.id.connection,
                    session: value.id.session,
                    workspace_id: value.id.workspace_id,
                }),
                label: value.label,
                agent_status: crate::protocol::axis_link_v1::session_query::status_to_wire(
                    value.agent_status,
                ),
                freshness: freshness_to_link(value.freshness),
                actions: Some(actions_to_link(value.actions)),
            })
            .collect(),
        agents: catalog
            .agents
            .into_iter()
            .map(|value| generated::ClientAgentView {
                id: Some(generated::ControlPlaneAgentRef {
                    connection: value.id.connection,
                    session: value.id.session,
                    workspace_id: value.id.workspace_id,
                    tab_id: value.id.tab_id,
                    pane_id: value.id.pane_id,
                    agent_id: value.id.agent_id,
                }),
                label: value.label,
                context: value.context,
                state: crate::protocol::axis_link_v1::session_query::status_to_wire(value.state),
                freshness: freshness_to_link(value.freshness),
                actions: Some(actions_to_link(value.actions)),
            })
            .collect(),
        runtime_snapshots: catalog
            .runtime_snapshots
            .into_iter()
            .map(session_ref_to_link)
            .collect(),
    }
}

pub(crate) fn catalog_from_link(
    catalog: generated::ClientSessionCatalog,
) -> Result<ControlPlaneCatalog, String> {
    if catalog.connections.len() > MAX_CATALOG_ITEMS
        || catalog.sessions.len() > MAX_CATALOG_ITEMS
        || catalog.session_candidates.len() > MAX_CATALOG_ITEMS
        || catalog.workspaces.len() > MAX_CATALOG_ITEMS
        || catalog.agents.len() > MAX_CATALOG_ITEMS
        || catalog.runtime_snapshots.len() > MAX_CATALOG_ITEMS
    {
        return Err("control-plane catalog is too large".into());
    }

    Ok(ControlPlaneCatalog {
        connections: catalog
            .connections
            .into_iter()
            .map(|value| {
                Ok(ConnectionView {
                    id: text("connection id", value.id)?,
                    health: freshness_from_link(value.freshness)?,
                    actions: actions_from_link(value.actions)?,
                })
            })
            .collect::<Result<_, String>>()?,
        sessions: catalog
            .sessions
            .into_iter()
            .map(|value| {
                Ok(SessionView {
                    id: session_ref_from_link(value.id.ok_or("missing session id")?)?,
                    running: value.running,
                    configured: value.configured,
                    root: optional_text("session root", value.root)?,
                    root_conflict: value.root_conflict,
                    freshness: freshness_from_link(value.freshness)?,
                    actions: actions_from_link(value.actions)?,
                })
            })
            .collect::<Result<_, String>>()?,
        session_candidates: catalog
            .session_candidates
            .into_iter()
            .map(|value| {
                Ok(SessionCandidateView {
                    connection: text("candidate connection", value.connection)?,
                    suggested_name: text("candidate session", value.suggested_name)?,
                    root: text("candidate root", value.root)?,
                })
            })
            .collect::<Result<_, String>>()?,
        workspaces: catalog
            .workspaces
            .into_iter()
            .map(|value| {
                let id = value.id.ok_or("missing workspace id")?;
                Ok(WorkspaceView {
                    id: WorkspaceRef {
                        connection: text("workspace connection", id.connection)?,
                        session: text("workspace session", id.session)?,
                        workspace_id: text("workspace id", id.workspace_id)?,
                    },
                    label: text("workspace label", value.label)?,
                    agent_status: crate::protocol::axis_link_v1::session_query::status_from_link(
                        value.agent_status,
                    )?,
                    freshness: freshness_from_link(value.freshness)?,
                    actions: actions_from_link(value.actions)?,
                })
            })
            .collect::<Result<_, String>>()?,
        agents: catalog
            .agents
            .into_iter()
            .map(|value| {
                let id = value.id.ok_or("missing agent id")?;
                Ok(AgentView {
                    id: AgentRef {
                        connection: text("agent connection", id.connection)?,
                        session: text("agent session", id.session)?,
                        workspace_id: text("agent workspace", id.workspace_id)?,
                        tab_id: text("agent tab", id.tab_id)?,
                        pane_id: text("agent pane", id.pane_id)?,
                        agent_id: text("agent id", id.agent_id)?,
                    },
                    label: text("agent label", value.label)?,
                    context: bounded_text("agent context", value.context)?,
                    state: crate::protocol::axis_link_v1::session_query::status_from_link(
                        value.state,
                    )?,
                    freshness: freshness_from_link(value.freshness)?,
                    actions: actions_from_link(value.actions)?,
                })
            })
            .collect::<Result<_, String>>()?,
        runtime_snapshots: catalog
            .runtime_snapshots
            .into_iter()
            .map(session_ref_from_link)
            .collect::<Result<_, String>>()?,
    })
}

fn actions_to_link(actions: Actions) -> generated::ClientControlActions {
    generated::ClientControlActions {
        inspect: actions.inspect,
        focus: actions.focus,
        stop: actions.stop,
    }
}

fn actions_from_link(actions: Option<generated::ClientControlActions>) -> Result<Actions, String> {
    let actions = actions.ok_or("missing control-plane actions")?;
    Ok(Actions {
        inspect: actions.inspect,
        focus: actions.focus,
        stop: actions.stop,
    })
}

fn freshness_to_link(freshness: Freshness) -> i32 {
    match freshness {
        Freshness::Fresh => generated::ClientCatalogFreshness::Fresh as i32,
        Freshness::Stale => generated::ClientCatalogFreshness::Stale as i32,
        Freshness::Disconnected => generated::ClientCatalogFreshness::Disconnected as i32,
    }
}

fn freshness_from_link(freshness: i32) -> Result<Freshness, String> {
    match generated::ClientCatalogFreshness::try_from(freshness)
        .map_err(|_| "invalid catalog freshness")?
    {
        generated::ClientCatalogFreshness::Fresh => Ok(Freshness::Fresh),
        generated::ClientCatalogFreshness::Stale => Ok(Freshness::Stale),
        generated::ClientCatalogFreshness::Disconnected => Ok(Freshness::Disconnected),
        generated::ClientCatalogFreshness::Unspecified => Err("invalid catalog freshness".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reconnect_messages_retain_the_exact_typed_target() {
        for target in [
            ReconnectTarget::session_only(SessionRef {
                connection: "local".into(),
                session: "main".into(),
            }),
            ReconnectTarget {
                session: SessionRef {
                    connection: "mesh".into(),
                    session: "work".into(),
                },
                workspace_id: Some("workspace-7".into()),
            },
        ] {
            let request = reconnect_request_to_link(7, 3, target.clone());
            assert_eq!(reconnect_request_from_link(&request), Some(target.clone()));

            let result = reconnect_result_to_link(7, 3, &target, Some("retry".into()));
            assert_eq!(reconnect_target_from_result(&result), Some(target));
            assert_eq!(result.error.as_deref(), Some("retry"));
            assert!(is_reconnect_accept(&reconnect_accept_to_link(7, 3)));
        }
    }

    #[test]
    fn operations_and_session_catalog_round_trip() {
        let session = SessionRef {
            connection: "local".into(),
            session: "personal".into(),
        };
        let operations = [
            ClientControlPlaneOperation::Refresh,
            ClientControlPlaneOperation::DefaultSession {
                connection: "local".into(),
            },
            ClientControlPlaneOperation::CreateSession {
                connection: "local".into(),
                session: "personal".into(),
                root: Some("/tmp/personal".into()),
            },
            ClientControlPlaneOperation::StopSession(session.clone()),
            ClientControlPlaneOperation::ResetSession {
                session: session.clone(),
                reconnect: true,
            },
            ClientControlPlaneOperation::DeleteSession(session.clone()),
            ClientControlPlaneOperation::AddConnection {
                name: "dev".into(),
                transport: RemoteTransport::Openssh,
                target: "dev.example".into(),
                propagate_keybindings: true,
            },
            ClientControlPlaneOperation::StartSession(session.clone()),
        ];
        for operation in operations {
            assert_eq!(
                operation_from_link(operation_to_link(operation.clone())),
                Ok(operation)
            );
        }

        let catalog = ControlPlaneCatalog {
            connections: vec![ConnectionView {
                id: "local".into(),
                health: Freshness::Fresh,
                actions: Actions {
                    inspect: true,
                    focus: false,
                    stop: false,
                },
            }],
            sessions: vec![SessionView {
                id: session,
                running: true,
                configured: true,
                root: Some("/tmp/personal".into()),
                root_conflict: false,
                freshness: Freshness::Fresh,
                actions: Actions {
                    inspect: true,
                    focus: true,
                    stop: true,
                },
            }],
            session_candidates: Vec::new(),
            workspaces: vec![WorkspaceView {
                id: WorkspaceRef {
                    connection: "local".into(),
                    session: "personal".into(),
                    workspace_id: "workspace-1".into(),
                },
                label: "Workspace".into(),
                agent_status: crate::api::schema::AgentStatus::Working,
                freshness: Freshness::Fresh,
                actions: Actions {
                    inspect: true,
                    focus: true,
                    stop: false,
                },
            }],
            agents: vec![AgentView {
                id: AgentRef {
                    connection: "local".into(),
                    session: "personal".into(),
                    workspace_id: "workspace-1".into(),
                    tab_id: "tab-1".into(),
                    pane_id: "pane-1".into(),
                    agent_id: "agent-1".into(),
                },
                label: "Pi".into(),
                context: "workspace-1 · tab-1".into(),
                state: crate::api::schema::AgentStatus::Working,
                freshness: Freshness::Fresh,
                actions: Actions {
                    inspect: true,
                    focus: true,
                    stop: false,
                },
            }],
            runtime_snapshots: vec![SessionRef {
                connection: "local".into(),
                session: "personal".into(),
            }],
        };
        assert_eq!(
            catalog_from_link(catalog_to_link(catalog.clone())),
            Ok(catalog)
        );
    }
}
