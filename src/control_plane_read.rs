//! UI-independent projection of the authoritative Axis session API.

use serde::{Deserialize, Serialize};

use crate::api::schema::{AgentInfo, AgentStatus, WorkspaceInfo};
use crate::connection::ConnectionService;
use crate::control_plane::{
    AgentRef, HostCapabilities, HostRequest, HostResult, SessionActivityProjection,
    SessionCandidate, SessionRecord, SessionRef, SessionRuntimeProjection,
    SessionWorkspaceProjection, WorkspaceRef,
};

pub const MAX_CATALOG_ITEMS: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Freshness {
    Fresh,
    Stale,
    Disconnected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Actions {
    pub inspect: bool,
    pub focus: bool,
    pub stop: bool,
}

impl Actions {
    const NONE: Self = Self {
        inspect: false,
        focus: false,
        stop: false,
    };
}

fn has_action(actions: &[String], action: &str) -> bool {
    actions.iter().any(|candidate| candidate == action)
}

fn host_actions(capabilities: &HostCapabilities) -> ControlPlaneCapabilities {
    ControlPlaneCapabilities {
        connection: Actions {
            inspect: has_action(&capabilities.host, "inspect"),
            focus: false,
            stop: false,
        },
        session: Actions {
            inspect: has_action(&capabilities.session, "inspect"),
            focus: has_action(&capabilities.session, "focus"),
            stop: has_action(&capabilities.session, "stop"),
        },
        session_start: has_action(&capabilities.session, "start"),
        runtime: Actions {
            inspect: has_action(&capabilities.session, "inspect"),
            focus: has_action(&capabilities.session, "focus"),
            stop: false,
        },
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlPlaneCapabilities {
    pub connection: Actions,
    pub session: Actions,
    pub session_start: bool,
    pub runtime: Actions,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionView {
    pub id: String,
    pub health: Freshness,
    pub actions: Actions,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionView {
    pub id: SessionRef,
    pub running: bool,
    #[serde(default)]
    pub configured: bool,
    #[serde(default)]
    pub root: Option<String>,
    #[serde(default)]
    pub root_conflict: bool,
    pub freshness: Freshness,
    pub actions: Actions,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCandidateView {
    pub connection: String,
    pub suggested_name: String,
    pub root: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceView {
    pub id: WorkspaceRef,
    pub label: String,
    pub agent_status: AgentStatus,
    pub freshness: Freshness,
    pub actions: Actions,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentView {
    pub id: AgentRef,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub context: String,
    pub state: AgentStatus,
    pub freshness: Freshness,
    pub actions: Actions,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ControlPlaneCatalog {
    pub connections: Vec<ConnectionView>,
    pub sessions: Vec<SessionView>,
    pub session_candidates: Vec<SessionCandidateView>,
    pub workspaces: Vec<WorkspaceView>,
    pub agents: Vec<AgentView>,
    #[serde(default)]
    pub(crate) runtime_snapshots: Vec<SessionRef>,
}

impl Serialize for ControlPlaneCatalog {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeStruct as _;

        let include_snapshots =
            !serializer.is_human_readable() || !self.runtime_snapshots.is_empty();
        let mut state = serializer
            .serialize_struct("ControlPlaneCatalog", 5 + usize::from(include_snapshots))?;
        state.serialize_field("connections", &self.connections)?;
        state.serialize_field("sessions", &self.sessions)?;
        state.serialize_field("session_candidates", &self.session_candidates)?;
        state.serialize_field("workspaces", &self.workspaces)?;
        state.serialize_field("agents", &self.agents)?;
        if include_snapshots {
            state.serialize_field("runtime_snapshots", &self.runtime_snapshots)?;
        }
        state.end()
    }
}

impl ControlPlaneCatalog {
    pub fn replace_connection(
        &mut self,
        connection: &str,
        sessions: Vec<SessionRecord>,
        candidates: Vec<SessionCandidate>,
        capabilities: ControlPlaneCapabilities,
    ) {
        self.connections.retain(|item| item.id != connection);
        self.connections.push(ConnectionView {
            id: connection.into(),
            health: Freshness::Fresh,
            actions: capabilities.connection,
        });
        self.sessions
            .retain(|item| item.id.connection != connection);
        self.session_candidates
            .retain(|item| item.connection != connection);
        self.session_candidates
            .extend(
                candidates
                    .into_iter()
                    .map(|candidate| SessionCandidateView {
                        connection: connection.into(),
                        suggested_name: candidate.suggested_name,
                        root: candidate.root,
                    }),
            );
        self.sessions.extend(sessions.into_iter().map(|item| {
            let running = item.running;
            let configured = item.configured;
            let root_conflict = item.root_conflict;
            let has_root = item.root.is_some();
            SessionView {
                id: item.reference,
                running,
                configured,
                root: item.root,
                root_conflict,
                freshness: Freshness::Fresh,
                actions: Actions {
                    focus: !root_conflict
                        && if running {
                            capabilities.session.focus
                        } else {
                            has_root && capabilities.session_start
                        },
                    ..capabilities.session
                },
            }
        }));
        self.workspaces.retain(|item| {
            item.id.connection != connection
                || self.sessions.iter().any(|session| {
                    session.id.connection == item.id.connection
                        && session.id.session == item.id.session
                })
        });
        self.agents.retain(|item| {
            item.id.connection != connection
                || self.sessions.iter().any(|session| {
                    session.id.connection == item.id.connection
                        && session.id.session == item.id.session
                })
        });
        self.runtime_snapshots
            .retain(|item| item.connection != connection);
        self.normalize();
    }

    pub fn replace_runtime(
        &mut self,
        connection: &str,
        session: &str,
        workspaces: Vec<WorkspaceInfo>,
        agents: Vec<AgentInfo>,
        capabilities: ControlPlaneCapabilities,
    ) {
        self.replace_runtime_views(
            connection,
            session,
            workspaces
                .into_iter()
                .map(|item| workspace_view(connection, session, item, capabilities.runtime)),
            agents
                .into_iter()
                .map(|item| agent_view(connection, session, item, capabilities.runtime)),
        );
    }

    fn replace_projection(
        &mut self,
        projection: SessionRuntimeProjection,
        capabilities: ControlPlaneCapabilities,
    ) {
        let connection = projection.session.connection;
        let session = projection.session.session;
        self.replace_runtime_views(
            &connection,
            &session,
            projection.workspaces.into_iter().map(|item| {
                workspace_projection_view(&connection, &session, item, capabilities.runtime)
            }),
            projection.activities.into_iter().map(|item| {
                activity_projection_view(&connection, &session, item, capabilities.runtime)
            }),
        );
        self.runtime_snapshots.push(SessionRef {
            connection,
            session,
        });
        self.normalize();
    }

    fn replace_runtime_views(
        &mut self,
        connection: &str,
        session: &str,
        workspaces: impl IntoIterator<Item = WorkspaceView>,
        agents: impl IntoIterator<Item = AgentView>,
    ) {
        self.workspaces
            .retain(|item| item.id.connection != connection || item.id.session != session);
        self.agents
            .retain(|item| item.id.connection != connection || item.id.session != session);
        self.workspaces.extend(workspaces);
        self.agents.extend(agents);
        self.normalize();
    }

    fn merge_stale_from(&mut self, previous: &Self) {
        for connection in &self.connections {
            let disconnected = connection.health == Freshness::Disconnected;
            if disconnected {
                let missing: Vec<_> = previous
                    .sessions
                    .iter()
                    .filter(|item| {
                        item.id.connection == connection.id
                            && !self.sessions.iter().any(|new| new.id == item.id)
                    })
                    .cloned()
                    .collect();
                for old in missing {
                    let mut stale = old;
                    stale.freshness = Freshness::Stale;
                    stale.actions = Actions::NONE;
                    self.sessions.push(stale);
                }
            }
            for old in previous.workspaces.iter().filter(|item| {
                item.id.connection == connection.id
                    && (disconnected
                        || (self.sessions.iter().any(|session| {
                            session.id.connection == item.id.connection
                                && session.id.session == item.id.session
                        }) && !self.runtime_snapshots.iter().any(|snapshot| {
                            snapshot.connection == item.id.connection
                                && snapshot.session == item.id.session
                        })))
            }) {
                if !self.workspaces.iter().any(|new| new.id == old.id) {
                    let mut stale = old.clone();
                    stale.freshness = Freshness::Stale;
                    stale.actions = Actions::NONE;
                    self.workspaces.push(stale);
                }
            }
            for old in previous.agents.iter().filter(|item| {
                item.id.connection == connection.id
                    && (disconnected
                        || (self.sessions.iter().any(|session| {
                            session.id.connection == item.id.connection
                                && session.id.session == item.id.session
                        }) && !self.runtime_snapshots.iter().any(|snapshot| {
                            snapshot.connection == item.id.connection
                                && snapshot.session == item.id.session
                        })))
            }) {
                if !self.agents.iter().any(|new| new.id == old.id) {
                    let mut stale = old.clone();
                    stale.freshness = Freshness::Stale;
                    stale.actions = Actions::NONE;
                    self.agents.push(stale);
                }
            }
        }
        self.normalize();
    }

    /// Preserve the last known runtime when a query fails.
    pub fn disconnect(&mut self, connection: &str) {
        if let Some(item) = self
            .connections
            .iter_mut()
            .find(|item| item.id == connection)
        {
            item.health = Freshness::Disconnected;
            item.actions = Actions::NONE;
        } else {
            self.connections.push(ConnectionView {
                id: connection.into(),
                health: Freshness::Disconnected,
                actions: Actions::NONE,
            });
        }
        for item in &mut self.sessions {
            if item.id.connection == connection {
                item.freshness = Freshness::Stale;
                item.actions = Actions::NONE;
            }
        }
        self.session_candidates
            .retain(|item| item.connection != connection);
        for item in &mut self.workspaces {
            if item.id.connection == connection {
                item.freshness = Freshness::Stale;
                item.actions = Actions::NONE;
            }
        }
        for item in &mut self.agents {
            if item.id.connection == connection {
                item.freshness = Freshness::Stale;
                item.actions = Actions::NONE;
            }
        }
    }

    fn normalize(&mut self) {
        self.connections.sort_by(|a, b| a.id.cmp(&b.id));
        self.connections.dedup_by(|a, b| a.id == b.id);
        self.connections.truncate(MAX_CATALOG_ITEMS);
        self.sessions.sort_by(|a, b| {
            let rank = |session: &SessionView| {
                if session.running {
                    0
                } else if session.configured {
                    1
                } else {
                    2
                }
            };
            rank(a)
                .cmp(&rank(b))
                .then_with(|| key_session(&a.id).cmp(&key_session(&b.id)))
        });
        self.sessions.dedup_by(|a, b| a.id == b.id);
        self.sessions.truncate(MAX_CATALOG_ITEMS);
        self.session_candidates
            .sort_by(|a, b| (&a.connection, &a.root).cmp(&(&b.connection, &b.root)));
        self.session_candidates
            .dedup_by(|a, b| a.connection == b.connection && a.root == b.root);
        self.session_candidates.truncate(MAX_CATALOG_ITEMS);
        self.workspaces
            .sort_by(|a, b| key_workspace(&a.id).cmp(&key_workspace(&b.id)));
        self.workspaces.dedup_by(|a, b| a.id == b.id);
        self.workspaces.truncate(MAX_CATALOG_ITEMS);
        self.agents
            .sort_by(|a, b| key_agent(&a.id).cmp(&key_agent(&b.id)));
        self.agents.dedup_by(|a, b| a.id == b.id);
        self.agents.truncate(MAX_CATALOG_ITEMS);
        self.runtime_snapshots
            .sort_by(|a, b| key_session(a).cmp(&key_session(b)));
        self.runtime_snapshots.dedup();
        self.runtime_snapshots.truncate(MAX_CATALOG_ITEMS);
    }
}

pub struct ControlPlaneClient {
    service: ConnectionService,
    catalog: ControlPlaneCatalog,
}

fn select_session<I>(connection: &str, sessions: I) -> Option<SessionRef>
where
    I: IntoIterator<Item = (String, bool)>,
{
    let mut first = None;
    for (session, running) in sessions {
        if first.is_none() {
            first = Some(session.clone());
        }
        if running {
            return Some(SessionRef {
                connection: connection.into(),
                session,
            });
        }
    }
    first.map(|session| SessionRef {
        connection: connection.into(),
        session,
    })
}

pub(crate) fn select_connection_session(
    connection: &str,
    sessions: &[SessionRecord],
) -> Option<SessionRef> {
    select_session(
        connection,
        sessions
            .iter()
            .map(|session| (session.reference.session.clone(), session.running)),
    )
}

pub(crate) fn select_catalog_session(
    connection: &str,
    sessions: &[SessionView],
) -> Option<SessionRef> {
    select_session(
        connection,
        sessions
            .iter()
            .filter(|session| session.id.connection == connection)
            .map(|session| (session.id.session.clone(), session.running)),
    )
}

pub(crate) fn validate_session_started(result: HostResult, expected: &str) -> Result<(), String> {
    match result {
        HostResult::SessionStarted { session }
            if session.reference.session == expected && session.running =>
        {
            Ok(())
        }
        HostResult::SessionStarted { session } => Err(format!(
            "session start returned unexpected session {}",
            session.reference.session
        )),
        _ => Err("session start returned an unexpected result".into()),
    }
}

pub(crate) fn validate_session_created(result: HostResult, expected: &str) -> Result<(), String> {
    match result {
        HostResult::SessionCreated { session } if session.reference.session == expected => Ok(()),
        HostResult::SessionCreated { session } => Err(format!(
            "session create returned unexpected session {}",
            session.reference.session
        )),
        _ => Err("session create returned an unexpected result".into()),
    }
}

fn activate_connection_for_service(
    service: &ConnectionService,
    connection: &str,
) -> Result<SessionRef, String> {
    if connection != "local" {
        let session = service
            .default_session(connection)
            .map_err(|error| error.message)?;
        service
            .runtime_api(connection, &session)
            .map_err(|error| error.message)?;
        return Ok(SessionRef {
            connection: connection.into(),
            session,
        });
    }
    let (sessions, _) = local_session_catalog()?;
    if let Some(target) = select_connection_session(connection, &sessions) {
        return Ok(target);
    }
    let session = service
        .default_session(connection)
        .map_err(|error| error.message)?;
    local_session_action(
        &SessionRef {
            connection: connection.into(),
            session: session.clone(),
        },
        HostRequest::SessionCreate {
            session: session.clone(),
            root: None,
        },
    )?;
    Ok(SessionRef {
        connection: connection.into(),
        session,
    })
}

pub(crate) fn local_session_catalog() -> Result<(Vec<SessionRecord>, Vec<SessionCandidate>), String>
{
    crate::host_query::session_catalog()
}

pub(crate) fn local_session_action(
    session: &SessionRef,
    action: HostRequest,
) -> Result<HostResult, String> {
    if session.connection != "local" {
        return Err("local session action received a remote target".into());
    }
    let target_matches = match &action {
        HostRequest::SessionCreate { session: name, .. }
        | HostRequest::SessionStart { session: name }
        | HostRequest::SessionInspect { session: name }
        | HostRequest::SessionStop { session: name }
        | HostRequest::SessionReset { session: name }
        | HostRequest::SessionDelete { session: name } => name == &session.session,
        _ => false,
    };
    if !target_matches {
        return Err("session action target does not match selection".into());
    }
    crate::host_query::execute(action)
}

fn linked_session_inspect(
    service: &ConnectionService,
    session: &SessionRef,
) -> Result<HostResult, String> {
    use crate::protocol::axis_link_v1::generated::{
        operation_arguments, operation_result, OperationArguments, OperationCode, ResourceSelector,
    };

    let serving_session = service
        .default_session(&session.connection)
        .map_err(|error| error.message)?;
    let mut client = service
        .runtime_api(&session.connection, &serving_session)
        .map_err(|error| error.message)?;
    let result = client
        .request(
            OperationCode::OperationSessionInspect,
            OperationArguments {
                value: Some(operation_arguments::Value::Selector(ResourceSelector {
                    session_id: Some(session.session.clone()),
                    ..Default::default()
                })),
            },
            std::time::Duration::from_secs(5),
        )
        .map_err(linked_session_error)?;
    let Some(operation_result::Value::SessionInspect(inspect)) = result.value else {
        return Err("session inspect returned an unexpected result".into());
    };
    crate::protocol::axis_link_v1::session_query::inspect_from_link(inspect, &session.connection)
        .map(|session| HostResult::SessionInspected { session })
}

fn linked_session_error(
    error: crate::protocol::axis_link_v1::automation_client::AutomationClientError,
) -> String {
    match error {
        crate::protocol::axis_link_v1::automation_client::AutomationClientError::Remote(remote)
            if remote.code
                == crate::protocol::axis_link_v1::generated::ErrorCode::NotFound as i32 =>
        {
            "session not found".into()
        }
        error => error.to_string(),
    }
}

fn linked_session_mutation(
    service: &ConnectionService,
    session: &SessionRef,
    action: HostRequest,
) -> Result<HostResult, String> {
    use crate::protocol::axis_link_v1::generated::{
        operation_arguments, operation_result, OperationArguments, OperationCode, ResourceMutation,
        ResourceSelector,
    };

    let before = match action {
        HostRequest::SessionStop { .. }
        | HostRequest::SessionReset { .. }
        | HostRequest::SessionDelete { .. } => match linked_session_inspect(service, session) {
            Ok(HostResult::SessionInspected { session }) => Some(session),
            Ok(_) => return Err("session inspect returned an unexpected result".into()),
            Err(error) if error == "session not found" => None,
            Err(error) => return Err(error),
        },
        _ => None,
    };
    let (operation, mutation) = match &action {
        HostRequest::SessionCreate { session, root } => (
            OperationCode::OperationSessionCreate,
            ResourceMutation {
                name: Some(session.clone()),
                root: root.clone(),
                ..Default::default()
            },
        ),
        HostRequest::SessionStart { session }
        | HostRequest::SessionStop { session }
        | HostRequest::SessionReset { session }
        | HostRequest::SessionDelete { session } => {
            let operation = match &action {
                HostRequest::SessionStart { .. } => OperationCode::OperationSessionStart,
                HostRequest::SessionStop { .. } => OperationCode::OperationSessionStop,
                HostRequest::SessionReset { .. } => OperationCode::OperationSessionReset,
                HostRequest::SessionDelete { .. } => OperationCode::OperationSessionDelete,
                _ => unreachable!(),
            };
            (
                operation,
                ResourceMutation {
                    target: Some(ResourceSelector {
                        session_id: Some(session.clone()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
            )
        }
        _ => return Err("request is not a session mutation".into()),
    };
    let serving_session = service
        .default_session(&session.connection)
        .map_err(|error| error.message)?;
    let mut client = service
        .runtime_api(&session.connection, &serving_session)
        .map_err(|error| error.message)?;
    let result = client
        .request(
            operation,
            OperationArguments {
                value: Some(operation_arguments::Value::Mutation(mutation)),
            },
            std::time::Duration::from_secs(30),
        )
        .map_err(linked_session_error)?;
    if !matches!(result.value, Some(operation_result::Value::Empty(_))) {
        return Err("session mutation returned an unexpected result".into());
    }
    match action {
        HostRequest::SessionCreate { .. } => match linked_session_inspect(service, session)? {
            HostResult::SessionInspected { session } => Ok(HostResult::SessionCreated { session }),
            _ => Err("session inspect returned an unexpected result".into()),
        },
        HostRequest::SessionStart { .. } => match linked_session_inspect(service, session)? {
            HostResult::SessionInspected { session } => Ok(HostResult::SessionStarted { session }),
            _ => Err("session inspect returned an unexpected result".into()),
        },
        HostRequest::SessionStop { .. } => Ok(HostResult::SessionStopped {
            session: session.clone(),
            already_stopped: before.is_some_and(|session| !session.running),
        }),
        HostRequest::SessionReset { .. } => Ok(HostResult::SessionReset {
            session: session.clone(),
            already_stopped: before.is_some_and(|session| !session.running),
        }),
        HostRequest::SessionDelete { .. } => Ok(HostResult::SessionDeleted {
            session: session.clone(),
            already_absent: before.is_none(),
        }),
        _ => unreachable!(),
    }
}

pub(crate) fn linked_session_catalog(
    service: &ConnectionService,
    connection: &str,
) -> Result<
    (
        Vec<SessionRecord>,
        Vec<SessionCandidate>,
        HostCapabilities,
        Vec<SessionRuntimeProjection>,
        Vec<String>,
    ),
    String,
> {
    use crate::protocol::axis_link_v1::generated::{
        operation_arguments, operation_result, EmptyArguments, OperationArguments, OperationCode,
    };

    let serving_session = service
        .default_session(connection)
        .map_err(|error| error.message)?;
    let mut client = service
        .runtime_api(connection, &serving_session)
        .map_err(|error| error.message)?;
    let empty = || OperationArguments {
        value: Some(operation_arguments::Value::Empty(EmptyArguments {})),
    };
    let list = client
        .request(
            OperationCode::OperationSessionList,
            empty(),
            std::time::Duration::from_secs(5),
        )
        .map_err(linked_session_error)?;
    let Some(operation_result::Value::SessionList(list)) = list.value else {
        return Err("session list returned an unexpected result".into());
    };
    let (sessions, candidates, capabilities) =
        crate::protocol::axis_link_v1::session_query::list_from_link(list, connection)?;
    let catalog = client
        .request(
            OperationCode::OperationSessionCatalog,
            empty(),
            std::time::Duration::from_secs(5),
        )
        .map_err(linked_session_error)?;
    let Some(operation_result::Value::SessionCatalog(catalog)) = catalog.value else {
        return Err("session catalog returned an unexpected result".into());
    };
    let (projections, diagnostics) =
        crate::protocol::axis_link_v1::session_query::catalog_from_link(catalog, connection)?;
    Ok((sessions, candidates, capabilities, projections, diagnostics))
}

impl ControlPlaneClient {
    pub(crate) fn activate_connection(&self, connection: &str) -> Result<SessionRef, String> {
        activate_connection_for_service(&self.service, connection)
    }

    pub fn new(service: ConnectionService) -> Self {
        Self {
            service,
            catalog: ControlPlaneCatalog::default(),
        }
    }

    pub fn catalog(&self) -> &ControlPlaneCatalog {
        &self.catalog
    }

    pub fn refresh_sessions_only(&mut self) -> Vec<String> {
        let previous = std::mem::take(&mut self.catalog);
        let mut diagnostics = Vec::new();
        for connection in self.service.list() {
            let result = if connection.name == "local" {
                local_session_catalog().map(|(sessions, candidates)| {
                    (
                        sessions,
                        candidates,
                        HostCapabilities {
                            host: vec!["inspect".into()],
                            session: vec![
                                "inspect".into(),
                                "focus".into(),
                                "start".into(),
                                "stop".into(),
                                "reset".into(),
                            ],
                        },
                        Vec::new(),
                        Vec::new(),
                    )
                })
            } else {
                linked_session_catalog(&self.service, &connection.name)
            };
            let (sessions, candidates, host, projections, query_diagnostics) = match result {
                Ok(result) => result,
                Err(error) => {
                    self.catalog.disconnect(&connection.name);
                    diagnostics.push(format!("{}: {}", connection.name, error));
                    continue;
                }
            };
            let capabilities = host_actions(&host);
            self.catalog
                .replace_connection(&connection.name, sessions, candidates, capabilities);
            for projection in projections {
                self.catalog.replace_projection(projection, capabilities);
            }
            diagnostics.extend(
                query_diagnostics
                    .into_iter()
                    .map(|error| format!("{}: {}", connection.name, error)),
            );
        }
        self.catalog.merge_stale_from(&previous);
        diagnostics
    }

    pub fn execute_session_action(
        &self,
        session: &SessionRef,
        action: HostRequest,
    ) -> Result<HostResult, String> {
        let valid_target = match &action {
            HostRequest::SessionCreate { session: name, .. }
            | HostRequest::SessionStart { session: name }
            | HostRequest::SessionInspect { session: name }
            | HostRequest::SessionStop { session: name }
            | HostRequest::SessionReset { session: name }
            | HostRequest::SessionDelete { session: name } => name == &session.session,
            _ => false,
        };
        if !valid_target {
            return Err("session action target does not match selection".into());
        }
        if session.connection == "local" {
            local_session_action(session, action)
        } else if matches!(action, HostRequest::SessionInspect { .. }) {
            linked_session_inspect(&self.service, session)
        } else {
            linked_session_mutation(&self.service, session, action)
        }
    }
}

fn workspace_view(
    connection: &str,
    session: &str,
    item: WorkspaceInfo,
    actions: Actions,
) -> WorkspaceView {
    WorkspaceView {
        id: WorkspaceRef {
            connection: connection.into(),
            session: session.into(),
            workspace_id: item.workspace_id,
        },
        label: item.label,
        agent_status: item.agent_status,
        freshness: Freshness::Fresh,
        actions,
    }
}

fn agent_view(connection: &str, session: &str, item: AgentInfo, actions: Actions) -> AgentView {
    let label = item
        .display_agent
        .or(item.name)
        .or(item.agent)
        .unwrap_or_else(|| item.terminal_id.clone());
    let context = format!("{} · {}", item.workspace_id, item.tab_id);
    AgentView {
        id: AgentRef {
            connection: connection.into(),
            session: session.into(),
            workspace_id: item.workspace_id,
            tab_id: item.tab_id,
            pane_id: item.pane_id,
            agent_id: item.terminal_id,
        },
        label,
        context,
        state: item.agent_status,
        freshness: Freshness::Fresh,
        actions,
    }
}

fn workspace_projection_view(
    connection: &str,
    session: &str,
    item: SessionWorkspaceProjection,
    actions: Actions,
) -> WorkspaceView {
    WorkspaceView {
        id: WorkspaceRef {
            connection: connection.into(),
            session: session.into(),
            workspace_id: item.workspace_id,
        },
        label: item.label,
        agent_status: item.agent_status,
        freshness: Freshness::Fresh,
        actions,
    }
}

fn activity_projection_view(
    connection: &str,
    session: &str,
    item: SessionActivityProjection,
    actions: Actions,
) -> AgentView {
    AgentView {
        id: AgentRef {
            connection: connection.into(),
            session: session.into(),
            workspace_id: item.workspace_id,
            tab_id: item.tab_id,
            pane_id: item.pane_id,
            agent_id: item.agent_id,
        },
        label: item.label,
        context: String::new(),
        state: item.agent_status,
        freshness: Freshness::Fresh,
        actions,
    }
}

fn key_session(id: &SessionRef) -> (&str, &str) {
    (&id.connection, &id.session)
}
fn key_workspace(id: &WorkspaceRef) -> (&str, &str, &str) {
    (&id.connection, &id.session, &id.workspace_id)
}
fn key_agent(id: &AgentRef) -> (&str, &str, &str, &str, &str, &str) {
    (
        &id.connection,
        &id.session,
        &id.workspace_id,
        &id.tab_id,
        &id.pane_id,
        &id.agent_id,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_lifecycle_error_detail_crosses_shared_cli_ui_boundary() {
        let detail = "failed to launch managed axis server: permission denied";
        let error = crate::protocol::axis_link_v1::automation_client::AutomationClientError::Remote(
            crate::protocol::axis_link_v1::generated::Error {
                code: crate::protocol::axis_link_v1::generated::ErrorCode::Unavailable as i32,
                detail: detail.into(),
            },
        );

        assert_eq!(linked_session_error(error), detail);
    }

    fn capabilities() -> ControlPlaneCapabilities {
        ControlPlaneCapabilities {
            connection: Actions {
                inspect: true,
                focus: true,
                stop: false,
            },
            session: Actions {
                inspect: true,
                focus: true,
                stop: true,
            },
            session_start: true,
            runtime: Actions {
                inspect: true,
                focus: true,
                stop: true,
            },
        }
    }

    fn session(name: &str) -> SessionRecord {
        SessionRecord {
            reference: SessionRef {
                connection: "local".into(),
                session: name.into(),
            },
            running: true,
            root: None,
            configured: false,
            root_conflict: false,
        }
    }

    fn workspace(id: &str, label: &str) -> WorkspaceInfo {
        WorkspaceInfo {
            workspace_id: id.into(),
            number: 1,
            label: label.into(),
            focused: false,
            pane_count: 1,
            tab_count: 1,
            active_tab_id: "t".into(),
            agent_status: AgentStatus::Idle,
            worktree: None,
        }
    }

    #[test]
    fn local_stopped_session_inspect_and_delete_bypass_runtime_hook() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        let base = std::env::temp_dir().join(format!(
            "axis-local-boundary-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        unsafe { std::env::set_var("XDG_CONFIG_HOME", &base) };
        std::fs::create_dir_all(crate::session::data_dir_for(Some("saved"))).unwrap();
        let reference = SessionRef {
            connection: "local".into(),
            session: "saved".into(),
        };

        assert!(matches!(
            local_session_action(&reference, HostRequest::SessionInspect { session: "saved".into() }),
            Ok(HostResult::SessionInspected { session }) if !session.running
        ));
        assert!(matches!(
            local_session_action(
                &reference,
                HostRequest::SessionDelete {
                    session: "saved".into()
                }
            ),
            Ok(HostResult::SessionDeleted {
                already_absent: false,
                ..
            })
        ));

        match previous {
            Some(value) => unsafe { std::env::set_var("XDG_CONFIG_HOME", value) },
            None => unsafe { std::env::remove_var("XDG_CONFIG_HOME") },
        }
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn remote_cold_operations_are_explicitly_unsupported() {
        let error = activate_connection_for_service(
            &ConnectionService::from_config(&crate::config::Config::default()).unwrap(),
            "remote",
        )
        .unwrap_err();
        assert!(error.contains("unsupported"));
        assert!(error.contains("Automation Link"));

        let reference = SessionRef {
            connection: "remote".into(),
            session: "saved".into(),
        };
        let error = local_session_action(
            &reference,
            HostRequest::SessionInspect {
                session: "saved".into(),
            },
        )
        .unwrap_err();
        assert!(error.contains("unsupported"));
        assert!(error.contains("Automation Link"));
    }

    #[test]
    fn persisted_unconfigured_stopped_session_is_focusable_when_start_is_supported() {
        let mut record = session("saved");
        record.running = false;
        record.root = Some("/work/saved".into());
        record.configured = false;
        let mut model = ControlPlaneCatalog::default();
        model.replace_connection("local", vec![record], Vec::new(), capabilities());

        assert!(model.sessions[0].actions.focus);
    }

    #[test]
    fn persisted_stopped_session_without_saved_root_is_visible_but_not_activatable() {
        let mut record = session("residue");
        record.running = false;
        record.root = None;
        let mut model = ControlPlaneCatalog::default();
        model.replace_connection("local", vec![record], Vec::new(), capabilities());

        assert_eq!(model.sessions[0].id.session, "residue");
        assert!(model.sessions[0].actions.inspect);
        assert!(!model.sessions[0].actions.focus);
    }

    #[test]
    fn stopped_session_requires_start_capability_and_no_root_conflict() {
        let mut record = session("saved");
        record.running = false;
        record.root = Some("/work/saved".into());
        let mut no_start = capabilities();
        no_start.session_start = false;
        let mut model = ControlPlaneCatalog::default();
        model.replace_connection("local", vec![record.clone()], Vec::new(), no_start);
        assert!(!model.sessions[0].actions.focus);

        record.root_conflict = true;
        model.replace_connection("local", vec![record], Vec::new(), capabilities());
        assert!(!model.sessions[0].actions.focus);
    }

    #[test]
    fn session_start_requires_exact_running_confirmation() {
        let record = session("main");
        assert!(validate_session_started(
            HostResult::SessionStarted {
                session: record.clone(),
            },
            "main"
        )
        .is_ok());
        assert!(validate_session_started(
            HostResult::SessionStarted {
                session: SessionRecord {
                    running: false,
                    ..record.clone()
                },
            },
            "main"
        )
        .is_err());
        assert!(
            validate_session_started(HostResult::SessionStarted { session: record }, "other")
                .is_err()
        );
        assert!(validate_session_started(
            HostResult::SessionCreated {
                session: session("main")
            },
            "main"
        )
        .is_err());
    }

    #[test]
    fn empty_session_create_requires_matching_session_created_result() {
        let record = session("main");
        assert!(validate_session_created(
            HostResult::SessionCreated {
                session: record.clone(),
            },
            "main"
        )
        .is_ok());
        assert!(
            validate_session_created(HostResult::SessionCreated { session: record }, "other")
                .is_err()
        );
        assert!(validate_session_created(
            HostResult::SessionList {
                sessions: Vec::new(),
                candidates: Vec::new(),
            },
            "main"
        )
        .is_err());
    }

    #[test]
    fn connection_activation_prefers_running_then_list_order() {
        let stopped = SessionRecord {
            reference: SessionRef {
                connection: "remote".into(),
                session: "first".into(),
            },
            running: false,
            root: None,
            configured: false,
            root_conflict: false,
        };
        let running = SessionRecord {
            reference: SessionRef {
                connection: "remote".into(),
                session: "second".into(),
            },
            running: true,
            ..stopped.clone()
        };
        assert_eq!(
            select_connection_session("remote", &[stopped.clone(), running]),
            Some(SessionRef {
                connection: "remote".into(),
                session: "second".into()
            })
        );
        assert_eq!(
            select_connection_session("remote", &[stopped]),
            Some(SessionRef {
                connection: "remote".into(),
                session: "first".into()
            })
        );
        assert_eq!(select_connection_session("remote", &[]), None);
    }

    #[test]
    fn disconnect_preserves_known_runtime_as_stale() {
        let mut model = ControlPlaneCatalog::default();
        model.replace_connection("local", vec![session("main")], Vec::new(), capabilities());
        model.replace_runtime(
            "local",
            "main",
            vec![workspace("w", "known")],
            vec![],
            capabilities(),
        );
        model.disconnect("local");
        assert_eq!(model.connections[0].health, Freshness::Disconnected);
        assert_eq!(model.workspaces[0].label, "known");
        assert_eq!(model.workspaces[0].freshness, Freshness::Stale);
    }

    fn projection(session: &str, workspace: &str, label: &str) -> SessionRuntimeProjection {
        SessionRuntimeProjection {
            session: SessionRef {
                connection: "local".into(),
                session: session.into(),
            },
            workspaces: vec![SessionWorkspaceProjection {
                workspace_id: workspace.into(),
                label: label.into(),
                focused: false,
                agent_status: AgentStatus::Idle,
            }],
            activities: Vec::new(),
        }
    }

    #[test]
    fn fresh_runtime_replaces_rows_and_missing_snapshot_retains_stale_inert_rows() {
        let mut previous = ControlPlaneCatalog::default();
        previous.replace_connection("local", vec![session("main")], Vec::new(), capabilities());
        previous.replace_projection(projection("main", "old", "old"), capabilities());

        let mut fresh = ControlPlaneCatalog::default();
        fresh.replace_connection("local", vec![session("main")], Vec::new(), capabilities());
        fresh.merge_stale_from(&previous);
        assert_eq!(fresh.workspaces[0].label, "old");
        assert_eq!(fresh.workspaces[0].freshness, Freshness::Stale);
        assert_eq!(fresh.workspaces[0].actions, Actions::NONE);

        fresh.replace_projection(projection("main", "new", "new"), capabilities());
        fresh.merge_stale_from(&previous);
        assert_eq!(fresh.workspaces.len(), 1);
        assert_eq!(fresh.workspaces[0].label, "new");
        assert_eq!(fresh.workspaces[0].freshness, Freshness::Fresh);
    }

    #[test]
    fn empty_session_refresh_deletes_runtime_and_disconnect_preserves_it() {
        let mut previous = ControlPlaneCatalog::default();
        previous.replace_connection("local", vec![session("main")], Vec::new(), capabilities());
        previous.replace_projection(projection("main", "w", "known"), capabilities());

        let mut empty = ControlPlaneCatalog::default();
        empty.replace_connection("local", Vec::new(), Vec::new(), capabilities());
        empty.merge_stale_from(&previous);
        assert!(empty.sessions.is_empty());
        assert!(empty.workspaces.is_empty());

        let mut disconnected = ControlPlaneCatalog::default();
        disconnected.disconnect("local");
        disconnected.merge_stale_from(&previous);
        assert_eq!(disconnected.sessions[0].freshness, Freshness::Stale);
        assert_eq!(disconnected.workspaces[0].freshness, Freshness::Stale);
        assert_eq!(disconnected.workspaces[0].actions, Actions::NONE);
    }

    #[test]
    fn duplicate_workspace_ids_across_sessions_remain_distinct() {
        let mut model = ControlPlaneCatalog::default();
        model.replace_connection(
            "local",
            vec![session("one"), session("two")],
            Vec::new(),
            capabilities(),
        );
        model.replace_projection(projection("one", "same", "one"), capabilities());
        model.replace_projection(projection("two", "same", "two"), capabilities());
        assert_eq!(model.workspaces.len(), 2);
    }

    #[test]
    fn action_discovery_requires_explicit_capabilities() {
        let host = HostCapabilities {
            host: vec!["inspect".into()],
            session: vec!["inspect".into(), "focus".into()],
        };
        let actions = host_actions(&host);
        assert_eq!(
            actions.connection,
            Actions {
                inspect: true,
                focus: false,
                stop: false,
            }
        );
        assert_eq!(
            actions.session,
            Actions {
                inspect: true,
                focus: true,
                stop: false,
            }
        );
    }

    #[test]
    fn projection_actions_follow_explicit_capabilities() {
        let mut model = ControlPlaneCatalog::default();
        let capabilities = ControlPlaneCapabilities {
            connection: Actions {
                inspect: true,
                focus: false,
                stop: false,
            },
            session: Actions::NONE,
            session_start: false,
            runtime: Actions {
                inspect: true,
                focus: false,
                stop: false,
            },
        };
        model.replace_connection("local", vec![session("main")], Vec::new(), capabilities);
        model.replace_runtime(
            "local",
            "main",
            vec![workspace("w", "known")],
            vec![],
            capabilities,
        );
        assert_eq!(model.connections[0].actions, capabilities.connection);
        assert_eq!(model.sessions[0].actions, Actions::NONE);
        assert_eq!(model.workspaces[0].actions, capabilities.runtime);
    }
}
