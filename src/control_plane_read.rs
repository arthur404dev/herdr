//! UI-independent projection of the authoritative Axis session API.

use serde::{Deserialize, Serialize};

use crate::api::schema::{AgentInfo, AgentStatus, WorkspaceInfo};
use crate::connection::ConnectionService;
use crate::control_plane::{
    validate_session_catalog, AgentRef, HostCapabilities, HostRequest, HostResult,
    SessionActivityProjection, SessionCandidate, SessionRecord, SessionRef,
    SessionRuntimeProjection, SessionWorkspaceProjection, WorkspaceRef,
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
                            capabilities.session_start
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
    let host = service
        .host_control(connection)
        .map_err(|error| error.message)?;
    let sessions = match host
        .execute(HostRequest::SessionList {})
        .map_err(|error| error.message)?
    {
        HostResult::SessionList { sessions, .. } => sessions,
        _ => return Err("session list returned an unexpected result".into()),
    };
    if let Some(target) = select_connection_session(connection, &sessions) {
        return Ok(target);
    }

    let session = service
        .default_session(connection)
        .map_err(|error| error.message)?;
    validate_session_created(
        host.execute(HostRequest::SessionCreate {
            session: session.clone(),
            root: None,
        })
        .map_err(|error| error.message)?,
        &session,
    )?;
    Ok(SessionRef {
        connection: connection.into(),
        session,
    })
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

    pub fn refresh_sessions_only(&mut self) {
        let previous = std::mem::take(&mut self.catalog);
        for connection in self.service.list() {
            let host = match self.service.host_control(&connection.name) {
                Ok(host) => host,
                Err(_) => {
                    self.catalog.disconnect(&connection.name);
                    continue;
                }
            };
            let host_capabilities = match host.execute(HostRequest::HostStatus {}) {
                Ok(HostResult::HostStatus { capabilities, .. }) => capabilities,
                _ => {
                    self.catalog.disconnect(&connection.name);
                    continue;
                }
            };
            let (sessions, candidates) = match host.execute(HostRequest::SessionList {}) {
                Ok(HostResult::SessionList {
                    sessions,
                    candidates,
                }) => (sessions, candidates),
                _ => {
                    self.catalog.disconnect(&connection.name);
                    continue;
                }
            };
            let capabilities = host_actions(&host_capabilities);
            self.catalog
                .replace_connection(&connection.name, sessions, candidates, capabilities);
            if has_action(&host_capabilities.session, "catalog") {
                if let Ok(HostResult::SessionCatalog { sessions }) =
                    host.execute(HostRequest::SessionCatalog {})
                {
                    if validate_session_catalog(&sessions).is_ok()
                        && sessions.iter().all(|snapshot| {
                            snapshot.session.connection == connection.name
                                && self
                                    .catalog
                                    .sessions
                                    .iter()
                                    .any(|session| session.id == snapshot.session)
                        })
                    {
                        for snapshot in sessions {
                            self.catalog.replace_projection(snapshot, capabilities);
                        }
                    }
                }
            }
        }
        self.catalog.merge_stale_from(&previous);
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
        self.service
            .host_control(&session.connection)
            .map_err(|error| error.message)?
            .execute(action)
            .map_err(|error| error.message)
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
    fn persisted_unconfigured_stopped_session_is_focusable_when_start_is_supported() {
        let mut record = session("saved");
        record.running = false;
        record.configured = false;
        let mut model = ControlPlaneCatalog::default();
        model.replace_connection("local", vec![record], Vec::new(), capabilities());

        assert!(model.sessions[0].actions.focus);
    }

    #[test]
    fn stopped_session_requires_start_capability_and_no_root_conflict() {
        let mut record = session("saved");
        record.running = false;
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
