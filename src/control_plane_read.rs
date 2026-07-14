//! UI-independent projection of the authoritative Axis session API.

use serde::{Deserialize, Serialize};

use crate::api::schema::{AgentInfo, AgentStatus, WorkspaceInfo};
use crate::connection::ConnectionService;
use crate::control_plane::{
    AgentRef, HostCapabilities, HostRequest, HostResult, SessionCandidate, SessionRecord,
    SessionRef, WorkspaceRef,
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
        runtime: Actions::NONE,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlPlaneCapabilities {
    pub connection: Actions,
    pub session: Actions,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlPlaneCatalog {
    pub connections: Vec<ConnectionView>,
    pub sessions: Vec<SessionView>,
    pub session_candidates: Vec<SessionCandidateView>,
    pub workspaces: Vec<WorkspaceView>,
    pub agents: Vec<AgentView>,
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
                    focus: (running || configured) && !root_conflict && capabilities.session.focus,
                    ..capabilities.session
                },
            }
        }));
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
        self.workspaces
            .retain(|item| item.id.connection != connection || item.id.session != session);
        self.agents
            .retain(|item| item.id.connection != connection || item.id.session != session);
        self.workspaces.extend(
            workspaces
                .into_iter()
                .map(|item| workspace_view(connection, session, item, capabilities.runtime)),
        );
        self.agents.extend(
            agents
                .into_iter()
                .map(|item| agent_view(connection, session, item, capabilities.runtime)),
        );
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
    }
}

pub struct ControlPlaneClient {
    service: ConnectionService,
    catalog: ControlPlaneCatalog,
}

impl ControlPlaneClient {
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
            self.catalog.replace_connection(
                &connection.name,
                sessions,
                candidates,
                host_actions(&host_capabilities),
            );
        }
    }

    pub fn execute_session_action(
        &self,
        session: &SessionRef,
        action: HostRequest,
    ) -> Result<HostResult, String> {
        let valid_target = match &action {
            HostRequest::SessionCreate { session: name, .. }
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
