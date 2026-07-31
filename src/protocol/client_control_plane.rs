use crate::control_plane::{RemoteTransport, SessionRef};
use crate::control_plane_read::{
    Actions, ConnectionView, ControlPlaneCatalog, Freshness, SessionCandidateView, SessionView,
    MAX_CATALOG_ITEMS,
};
use crate::protocol::axis_link_v1::generated;
use crate::protocol::ClientControlPlaneOperation;

const MAX_TEXT_BYTES: usize = 4096;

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
    }
}

pub(crate) fn catalog_from_link(
    catalog: generated::ClientSessionCatalog,
) -> Result<ControlPlaneCatalog, String> {
    if catalog.connections.len() > MAX_CATALOG_ITEMS
        || catalog.sessions.len() > MAX_CATALOG_ITEMS
        || catalog.session_candidates.len() > MAX_CATALOG_ITEMS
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
        workspaces: Vec::new(),
        agents: Vec::new(),
        runtime_snapshots: Vec::new(),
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
            workspaces: Vec::new(),
            agents: Vec::new(),
            runtime_snapshots: Vec::new(),
        };
        assert_eq!(
            catalog_from_link(catalog_to_link(catalog.clone())),
            Ok(catalog)
        );
    }
}
