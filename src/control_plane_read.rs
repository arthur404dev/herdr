//! UI-independent projection of the authoritative Axis session API.

// Public event/action seams are consumed by selector clients, not the read-only diagnostic CLI.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::api::schema::{
    AgentInfo, AgentStatus, EmptyParams, EventData, EventEnvelope, EventsSubscribeParams, Method,
    ResponseResult, Subscription, WorkspaceCandidate, WorkspaceCandidatesParams,
    WorkspaceCreateParams, WorkspaceInfo,
};
use crate::connection::{ConnectionError, ConnectionService, RuntimeApiClient};
use crate::control_plane::{
    AgentRef, HostCapabilities, HostRequest, HostResult, SessionRecord, SessionRef, WorkspaceRef,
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

fn runtime_actions(methods: &[String]) -> Actions {
    Actions {
        inspect: has_action(methods, "workspace.get") && has_action(methods, "agent.get"),
        focus: has_action(methods, "workspace.focus") && has_action(methods, "agent.focus"),
        stop: has_action(methods, "workspace.stop") && has_action(methods, "pane.close"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlPlaneCapabilities {
    pub connection: Actions,
    pub session: Actions,
    pub runtime: Actions,
}

impl ControlPlaneCapabilities {
    const NONE: Self = Self {
        connection: Actions::NONE,
        session: Actions::NONE,
        runtime: Actions::NONE,
    };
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
    pub freshness: Freshness,
    pub actions: Actions,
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
    pub state: AgentStatus,
    pub freshness: Freshness,
    pub actions: Actions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectionEffect {
    Converged,
    RefreshRequired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // Public selector action vocabulary; the diagnostic catalog command is read-only.
pub enum RuntimeAction {
    Inspect,
    Focus,
    Stop,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlPlaneCatalog {
    pub connections: Vec<ConnectionView>,
    pub sessions: Vec<SessionView>,
    pub workspaces: Vec<WorkspaceView>,
    pub agents: Vec<AgentView>,
}

fn workspace_action_method(
    action: RuntimeAction,
    target: crate::api::schema::WorkspaceTarget,
) -> crate::api::schema::Method {
    match action {
        RuntimeAction::Inspect => crate::api::schema::Method::WorkspaceGet(target),
        RuntimeAction::Focus => crate::api::schema::Method::WorkspaceFocus(target),
        RuntimeAction::Stop => crate::api::schema::Method::WorkspaceStop(target),
    }
}

impl ControlPlaneCatalog {
    pub fn replace_connection(
        &mut self,
        connection: &str,
        sessions: Vec<SessionRecord>,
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
        self.sessions.extend(sessions.into_iter().map(|item| {
            let running = item.running;
            SessionView {
                id: item.reference,
                running,
                freshness: Freshness::Fresh,
                actions: Actions {
                    focus: running && capabilities.session.focus,
                    ..capabilities.session
                },
            }
        }));
        self.normalize();
    }

    /// Replace one successful API snapshot. Call `runtime_failed` instead on an error.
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
    pub fn runtime_failed(&mut self, connection: &str, session: &str) {
        for item in &mut self.workspaces {
            if item.id.connection == connection && item.id.session == session {
                item.freshness = Freshness::Stale;
                item.actions = Actions::NONE;
            }
        }
        for item in &mut self.agents {
            if item.id.connection == connection && item.id.session == session {
                item.freshness = Freshness::Stale;
                item.actions = Actions::NONE;
            }
        }
    }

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

    /// Project events emitted by `events.subscribe`. Events lacking a complete entity ask the
    /// caller for one bounded authoritative refresh instead of inventing missing fields.
    pub fn apply_api_event(
        &mut self,
        connection: &str,
        session: &str,
        event: EventEnvelope,
    ) -> ProjectionEffect {
        let effect = match event.data {
            EventData::WorkspaceCreated { workspace }
            | EventData::WorkspaceUpdated { workspace } => {
                let actions = self
                    .workspaces
                    .iter()
                    .find(|item| {
                        workspace_matches(&item.id, connection, session, &workspace.workspace_id)
                    })
                    .map_or(Actions::NONE, |item| item.actions);
                let view = workspace_view(connection, session, workspace, actions);
                self.workspaces.retain(|item| item.id != view.id);
                self.workspaces.push(view);
                ProjectionEffect::Converged
            }
            EventData::WorkspaceRenamed {
                workspace_id,
                label,
            } => {
                if let Some(item) = self.workspace_mut(connection, session, &workspace_id) {
                    item.label = label;
                    item.freshness = Freshness::Fresh;
                    ProjectionEffect::Converged
                } else {
                    ProjectionEffect::RefreshRequired
                }
            }
            EventData::WorkspaceClosed { workspace_id, .. } => {
                self.workspaces.retain(|item| {
                    !workspace_matches(&item.id, connection, session, &workspace_id)
                });
                self.agents.retain(|item| {
                    !agent_workspace_matches(&item.id, connection, session, &workspace_id)
                });
                ProjectionEffect::Converged
            }
            EventData::PaneClosed { pane_id, .. } => {
                self.agents.retain(|item| {
                    !(item.id.connection == connection
                        && item.id.session == session
                        && item.id.pane_id == pane_id)
                });
                ProjectionEffect::Converged
            }
            EventData::PaneAgentStatusChanged {
                pane_id,
                agent_status,
                ..
            } => {
                if let Some(item) = self.agents.iter_mut().find(|item| {
                    item.id.connection == connection
                        && item.id.session == session
                        && item.id.pane_id == pane_id
                }) {
                    item.state = agent_status;
                    item.freshness = Freshness::Fresh;
                    ProjectionEffect::Converged
                } else {
                    ProjectionEffect::RefreshRequired
                }
            }
            EventData::PaneCreated { .. }
            | EventData::PaneAgentDetected { .. }
            | EventData::PaneMoved { .. } => ProjectionEffect::RefreshRequired,
            _ => ProjectionEffect::Converged,
        };
        self.normalize();
        effect
    }

    #[allow(dead_code)] // Called by selector clients; the diagnostic catalog command only serializes availability.
    pub fn execute_workspace_action(
        &self,
        client: &crate::connection::RuntimeApiClient,
        workspace: &WorkspaceRef,
        action: RuntimeAction,
    ) -> Result<crate::api::schema::SuccessResponse, String> {
        let view = self
            .workspaces
            .iter()
            .find(|item| &item.id == workspace)
            .ok_or_else(|| "workspace is not in the catalog".to_string())?;
        let allowed = match action {
            RuntimeAction::Inspect => view.actions.inspect,
            RuntimeAction::Focus => view.actions.focus,
            RuntimeAction::Stop => view.actions.stop,
        };
        if !allowed {
            return Err("action is unavailable".into());
        }
        let target = crate::api::schema::WorkspaceTarget {
            workspace_id: workspace.workspace_id.clone(),
        };
        let method = workspace_action_method(action, target);
        client
            .request("catalog:workspace-action", method)
            .map_err(|error| error.to_string())
    }

    #[allow(dead_code)] // Called by selector clients; the diagnostic catalog command only serializes availability.
    pub fn execute_agent_action(
        &self,
        client: &crate::connection::RuntimeApiClient,
        agent: &AgentRef,
        action: RuntimeAction,
    ) -> Result<crate::api::schema::SuccessResponse, String> {
        let view = self
            .agents
            .iter()
            .find(|item| &item.id == agent)
            .ok_or_else(|| "agent is not in the catalog".to_string())?;
        let allowed = match action {
            RuntimeAction::Inspect => view.actions.inspect,
            RuntimeAction::Focus => view.actions.focus,
            RuntimeAction::Stop => view.actions.stop,
        };
        if !allowed {
            return Err("action is unavailable".into());
        }
        let method = match action {
            RuntimeAction::Inspect => {
                crate::api::schema::Method::AgentGet(crate::api::schema::AgentTarget {
                    target: agent.agent_id.clone(),
                })
            }
            RuntimeAction::Focus => {
                crate::api::schema::Method::AgentFocus(crate::api::schema::AgentTarget {
                    target: agent.agent_id.clone(),
                })
            }
            RuntimeAction::Stop => {
                crate::api::schema::Method::PaneClose(crate::api::schema::PaneTarget {
                    pane_id: agent.pane_id.clone(),
                })
            }
        };
        client
            .request("catalog:agent-action", method)
            .map_err(|error| error.to_string())
    }

    fn workspace_mut(
        &mut self,
        connection: &str,
        session: &str,
        id: &str,
    ) -> Option<&mut WorkspaceView> {
        self.workspaces
            .iter_mut()
            .find(|item| workspace_matches(&item.id, connection, session, id))
    }

    fn normalize(&mut self) {
        self.connections.sort_by(|a, b| a.id.cmp(&b.id));
        self.connections.dedup_by(|a, b| a.id == b.id);
        self.connections.truncate(MAX_CATALOG_ITEMS);
        self.sessions
            .sort_by(|a, b| key_session(&a.id).cmp(&key_session(&b.id)));
        self.sessions.dedup_by(|a, b| a.id == b.id);
        self.sessions.truncate(MAX_CATALOG_ITEMS);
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
    attachment: Option<crate::connection::ClientAttachment>,
    subscription_rebuild_requested: bool,
}

pub(crate) struct ControlPlaneSubscription {
    connection: String,
    session: String,
    cancelled: Arc<AtomicBool>,
    dirty: Arc<AtomicBool>,
    events: mpsc::Receiver<Result<EventEnvelope, String>>,
    worker: Option<JoinHandle<()>>,
}

fn send_subscription_event(
    tx: &mpsc::SyncSender<Result<EventEnvelope, String>>,
    dirty: &AtomicBool,
    event: EventEnvelope,
) -> bool {
    match tx.try_send(Ok(event)) {
        Ok(()) => true,
        Err(mpsc::TrySendError::Full(_)) => {
            dirty.store(true, Ordering::Release);
            true
        }
        Err(mpsc::TrySendError::Disconnected(_)) => false,
    }
}

impl Drop for ControlPlaneSubscription {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl ControlPlaneClient {
    pub fn new(service: ConnectionService) -> Self {
        Self {
            service,
            catalog: ControlPlaneCatalog::default(),
            attachment: None,
            subscription_rebuild_requested: false,
        }
    }

    pub fn catalog(&self) -> &ControlPlaneCatalog {
        &self.catalog
    }

    pub(crate) fn seed_runtime(
        &mut self,
        target: &SessionRef,
        workspaces: Vec<WorkspaceInfo>,
        agents: Vec<AgentInfo>,
    ) {
        self.catalog.replace_runtime(
            &target.connection,
            &target.session,
            workspaces,
            agents,
            ControlPlaneCapabilities {
                connection: Actions::NONE,
                session: Actions::NONE,
                runtime: Actions {
                    inspect: true,
                    focus: true,
                    stop: true,
                },
            },
        );
    }

    pub(crate) fn reconnect_target(
        &self,
        connection: &str,
        session: Option<&str>,
    ) -> Result<SessionRef, String> {
        Ok(SessionRef {
            connection: connection.into(),
            session: session
                .map(str::to_owned)
                .map(Ok)
                .unwrap_or_else(|| self.service.default_session(connection))
                .map_err(|error| error.message)?,
        })
    }

    pub(crate) fn activate(
        &mut self,
        connection: &str,
        session: Option<&str>,
    ) -> Result<SessionRef, String> {
        if let Some(attachment) = &mut self.attachment {
            attachment
                .switch(&self.service, connection, session)
                .map_err(|error| error.message)?;
        } else {
            self.attachment = Some(
                self.service
                    .begin_attachment(connection, session)
                    .map_err(|error| error.message)?,
            );
        }
        let Some(attachment) = self.attachment.as_ref() else {
            return Err("attachment was not retained".into());
        };
        let crate::connection::AttachmentState::Connected {
            connection,
            session,
        } = attachment.state()
        else {
            return Err("attachment remained disconnected".into());
        };
        Ok(SessionRef {
            connection: connection.clone(),
            session: session.clone(),
        })
    }

    pub(crate) fn disconnect(&mut self) {
        if let Some(mut attachment) = self.attachment.take() {
            attachment.disconnect();
        }
    }

    pub(crate) fn retry_attachment(&mut self) -> Result<SessionRef, String> {
        let attachment = self
            .attachment
            .as_mut()
            .ok_or_else(|| "there is no attachment to retry".to_string())?;
        attachment
            .retry(&self.service)
            .map_err(|error| error.message)?;
        let crate::connection::AttachmentState::Connected {
            connection,
            session,
        } = attachment.state()
        else {
            return Err("attachment remained disconnected".into());
        };
        Ok(SessionRef {
            connection: connection.clone(),
            session: session.clone(),
        })
    }

    pub(crate) fn start_subscription(
        &self,
        target: &SessionRef,
    ) -> Result<ControlPlaneSubscription, String> {
        let client = self
            .service
            .runtime_api(&target.connection, &target.session)
            .map_err(|error| error.message)?;
        let connection = target.connection.clone();
        let session = target.session.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        let dirty = Arc::new(AtomicBool::new(false));
        let worker_dirty = Arc::clone(&dirty);
        let (tx, events) = mpsc::sync_channel(64);
        let pane_ids: Vec<_> = self
            .catalog
            .agents
            .iter()
            .filter(|agent| agent.id.connection == connection && agent.id.session == session)
            .map(|agent| agent.id.pane_id.clone())
            .collect();
        let worker = std::thread::spawn(move || {
            const MAX_ATTEMPTS: usize = 3;
            for attempt in 1..=MAX_ATTEMPTS {
                let mut subscriptions = vec![
                    Subscription::WorkspaceCreated {},
                    Subscription::WorkspaceUpdated {},
                    Subscription::WorkspaceRenamed {},
                    Subscription::WorkspaceClosed {},
                    Subscription::PaneCreated {},
                    Subscription::PaneClosed {},
                    Subscription::PaneMoved {},
                    Subscription::PaneAgentDetected {},
                ];
                subscriptions.extend(pane_ids.iter().cloned().map(|pane_id| {
                    Subscription::PaneAgentStatusChanged {
                        pane_id,
                        agent_status: None,
                    }
                }));
                let result = client.subscribe(
                    "control-plane:production-events",
                    EventsSubscribeParams { subscriptions },
                    Some(Duration::from_millis(100)),
                );
                let mut stream = match result {
                    Ok(stream) => stream,
                    Err(_) if attempt < MAX_ATTEMPTS => {
                        std::thread::sleep(Duration::from_millis(50 * attempt as u64));
                        continue;
                    }
                    Err(error) => {
                        let _ = tx.try_send(Err(error.to_string()));
                        return;
                    }
                };
                let error = loop {
                    if worker_cancelled.load(Ordering::Acquire) {
                        return;
                    }
                    match stream.next_value() {
                        Ok(Some(value)) => match serde_json::from_value(value) {
                            Ok(event) => {
                                if !send_subscription_event(&tx, &worker_dirty, event) {
                                    return;
                                }
                            }
                            Err(error) => break error.to_string(),
                        },
                        Ok(None) => break "event subscription disconnected".to_string(),
                        Err(crate::api::client::ApiClientError::Io(error))
                            if matches!(
                                error.kind(),
                                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                            ) => {}
                        Err(error) => break error.to_string(),
                    }
                };
                if attempt == MAX_ATTEMPTS {
                    let _ = tx.try_send(Err(error));
                    return;
                }
                std::thread::sleep(Duration::from_millis(50 * attempt as u64));
            }
        });
        Ok(ControlPlaneSubscription {
            connection,
            session,
            cancelled,
            dirty,
            events,
            worker: Some(worker),
        })
    }

    pub(crate) fn drain_subscription(
        &mut self,
        subscription: &ControlPlaneSubscription,
        limit: usize,
    ) -> Result<usize, String> {
        let mut count = 0;
        if subscription.dirty.swap(false, Ordering::AcqRel) {
            self.subscription_rebuild_requested = true;
        }
        while count < limit {
            match subscription.events.try_recv() {
                Ok(Ok(event)) => {
                    self.apply_event(&subscription.connection, &subscription.session, event);
                    count += 1;
                }
                Ok(Err(error)) => {
                    self.catalog
                        .runtime_failed(&subscription.connection, &subscription.session);
                    return Err(error);
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.catalog
                        .runtime_failed(&subscription.connection, &subscription.session);
                    return Err("event subscription disconnected".into());
                }
            }
        }
        Ok(count)
    }

    pub fn refresh(&mut self) {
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
            let sessions = match host.execute(HostRequest::SessionList {}) {
                Ok(HostResult::SessionList { sessions }) => sessions,
                _ => {
                    self.catalog.disconnect(&connection.name);
                    continue;
                }
            };
            let capabilities = host_actions(&host_capabilities);
            self.catalog
                .replace_connection(&connection.name, sessions.clone(), capabilities);
            for session in sessions.into_iter().filter(|session| session.running) {
                self.refresh_runtime(&connection.name, &session.reference.session, capabilities);
            }
        }
    }

    fn apply_runtime_refresh(
        &mut self,
        connection: &str,
        session: &str,
        result: Result<(Vec<WorkspaceInfo>, Vec<AgentInfo>), ConnectionError>,
        capabilities: ControlPlaneCapabilities,
    ) {
        match result {
            Ok((workspaces, agents)) => {
                self.catalog
                    .replace_runtime(connection, session, workspaces, agents, capabilities)
            }
            Err(_) => self.catalog.runtime_failed(connection, session),
        }
    }

    pub fn apply_event(
        &mut self,
        connection: &str,
        session: &str,
        event: EventEnvelope,
    ) -> ProjectionEffect {
        let actions = self
            .catalog
            .workspaces
            .iter()
            .find(|item| item.id.connection == connection && item.id.session == session)
            .map(|item| item.actions)
            .or_else(|| {
                self.catalog
                    .agents
                    .iter()
                    .find(|item| item.id.connection == connection && item.id.session == session)
                    .map(|item| item.actions)
            })
            .unwrap_or(Actions::NONE);
        let effect = self.catalog.apply_api_event(connection, session, event);
        self.subscription_rebuild_requested |= effect == ProjectionEffect::RefreshRequired;
        for workspace in &mut self.catalog.workspaces {
            if workspace.id.connection == connection && workspace.id.session == session {
                workspace.actions = actions;
            }
        }
        for agent in &mut self.catalog.agents {
            if agent.id.connection == connection && agent.id.session == session {
                agent.actions = actions;
            }
        }
        effect
    }

    pub(crate) fn take_subscription_rebuild_requested(&mut self) -> bool {
        std::mem::take(&mut self.subscription_rebuild_requested)
    }

    pub(crate) fn refresh_active_runtime(&mut self, target: &SessionRef) {
        self.refresh_runtime(
            &target.connection,
            &target.session,
            ControlPlaneCapabilities::NONE,
        );
    }

    fn refresh_runtime(
        &mut self,
        connection: &str,
        session: &str,
        mut capabilities: ControlPlaneCapabilities,
    ) {
        let result = self
            .service
            .runtime_api(connection, session)
            .and_then(|client| {
                let status = client.status().map_err(api_error)?;
                capabilities.runtime = status
                    .capabilities
                    .as_ref()
                    .map(|capabilities| runtime_actions(&capabilities.methods))
                    .unwrap_or(Actions::NONE);
                runtime_snapshot(&client)
            });
        self.apply_runtime_refresh(connection, session, result, capabilities);
    }

    /// Own one bounded subscription lifetime. Task 10 calls this from its UI event loop.
    pub fn subscribe(
        &mut self,
        connection: &str,
        session: &str,
        cancelled: &AtomicBool,
        max_events: usize,
    ) -> Result<usize, String> {
        let result = self
            .service
            .runtime_api(connection, session)
            .map_err(|error| error.message)
            .and_then(|client| {
                pump_api_events(&client, self, connection, session, cancelled, max_events)
            });
        if result.is_err() {
            self.catalog.runtime_failed(connection, session);
        }
        result
    }

    pub fn execute_session_action(
        &self,
        session: &SessionRef,
        action: HostRequest,
    ) -> Result<HostResult, String> {
        let valid_target = match &action {
            HostRequest::SessionCreate { session: name }
            | HostRequest::SessionInspect { session: name }
            | HostRequest::SessionStop { session: name }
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

    pub fn workspace_candidates(
        &self,
        connection: &str,
        session: &str,
        params: WorkspaceCandidatesParams,
    ) -> Result<Vec<WorkspaceCandidate>, String> {
        let response = self
            .service
            .runtime_api(connection, session)
            .map_err(|error| error.message)?
            .request(
                "control-plane:candidates",
                Method::WorkspaceCandidates(params),
            )
            .map_err(|error| error.to_string())?;
        match response.result {
            ResponseResult::WorkspaceCandidates { candidates } => Ok(candidates),
            _ => Err("unexpected workspace candidates response".into()),
        }
    }

    pub fn create_focused_candidate(
        &self,
        connection: &str,
        session: &str,
        candidate: &WorkspaceCandidate,
    ) -> Result<crate::api::schema::SuccessResponse, String> {
        self.service
            .runtime_api(connection, session)
            .map_err(|error| error.message)?
            .request(
                "control-plane:candidate:create",
                candidate_create_method(candidate),
            )
            .map_err(|error| error.to_string())
    }

    pub fn execute_workspace_method(
        &self,
        workspace: &WorkspaceRef,
        method: Method,
    ) -> Result<crate::api::schema::SuccessResponse, String> {
        self.service
            .runtime_api(&workspace.connection, &workspace.session)
            .map_err(|error| error.message)?
            .request("control-plane:workspace:action", method)
            .map_err(|error| error.to_string())
    }

    pub fn execute_workspace_action(
        &self,
        workspace: &WorkspaceRef,
        action: RuntimeAction,
    ) -> Result<crate::api::schema::SuccessResponse, String> {
        let client = self
            .service
            .runtime_api(&workspace.connection, &workspace.session)
            .map_err(|error| error.message)?;
        self.catalog
            .execute_workspace_action(&client, workspace, action)
    }

    pub fn execute_agent_action(
        &self,
        agent: &AgentRef,
        action: RuntimeAction,
    ) -> Result<crate::api::schema::SuccessResponse, String> {
        let client = self
            .service
            .runtime_api(&agent.connection, &agent.session)
            .map_err(|error| error.message)?;
        self.catalog.execute_agent_action(&client, agent, action)
    }
}

fn candidate_create_method(candidate: &WorkspaceCandidate) -> Method {
    Method::WorkspaceCreate(WorkspaceCreateParams {
        cwd: Some(candidate.path.clone()),
        focus: true,
        label: Some(candidate.suggested_name.clone()),
        env: Default::default(),
    })
}

fn api_error(error: crate::api::client::ApiClientError) -> ConnectionError {
    ConnectionError {
        code: "api",
        message: error.to_string(),
    }
}

fn runtime_snapshot(
    client: &RuntimeApiClient,
) -> Result<(Vec<WorkspaceInfo>, Vec<AgentInfo>), ConnectionError> {
    let request = |id, method| client.request(id, method).map_err(api_error);
    let workspaces = match request(
        "catalog:workspaces",
        Method::WorkspaceList(EmptyParams::default()),
    )?
    .result
    {
        ResponseResult::WorkspaceList { workspaces } => workspaces,
        _ => {
            return Err(ConnectionError {
                code: "api",
                message: "unexpected workspace response".into(),
            })
        }
    };
    let agents = match request("catalog:agents", Method::AgentList(EmptyParams::default()))?.result
    {
        ResponseResult::AgentList { agents } => agents,
        _ => {
            return Err(ConnectionError {
                code: "api",
                message: "unexpected agent response".into(),
            })
        }
    };
    Ok((workspaces, agents))
}

/// Feed at most `max_events` API events into a persistent client. The short read timeout makes
/// cancellation observable even while the server is quiet; callers may invoke this again.
fn pump_api_events(
    client: &RuntimeApiClient,
    control_plane: &mut ControlPlaneClient,
    connection: &str,
    session: &str,
    cancelled: &AtomicBool,
    max_events: usize,
) -> Result<usize, String> {
    if max_events == 0 || cancelled.load(Ordering::Acquire) {
        return Ok(0);
    }
    let mut subscriptions = vec![
        Subscription::WorkspaceCreated {},
        Subscription::WorkspaceUpdated {},
        Subscription::WorkspaceRenamed {},
        Subscription::WorkspaceClosed {},
        Subscription::PaneCreated {},
        Subscription::PaneClosed {},
        Subscription::PaneMoved {},
        Subscription::PaneAgentDetected {},
    ];
    subscriptions.extend(
        control_plane
            .catalog()
            .agents
            .iter()
            .filter(|agent| agent.id.connection == connection && agent.id.session == session)
            .map(|agent| Subscription::PaneAgentStatusChanged {
                pane_id: agent.id.pane_id.clone(),
                agent_status: None,
            }),
    );
    let mut stream = client
        .subscribe(
            "control-plane:events",
            EventsSubscribeParams { subscriptions },
            Some(Duration::from_millis(100)),
        )
        .map_err(|error| error.to_string())?;
    pump_events(
        control_plane,
        connection,
        session,
        cancelled,
        max_events,
        || match stream.next_value() {
            Ok(Some(value)) => serde_json::from_value(value)
                .map(Some)
                .map_err(|error| error.to_string()),
            Ok(None) => Ok(None),
            Err(crate::api::client::ApiClientError::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(error.to_string()),
        },
        |control_plane| {
            let capabilities = control_plane
                .catalog
                .connections
                .iter()
                .find(|item| item.id == connection)
                .map_or(ControlPlaneCapabilities::NONE, |connection| {
                    ControlPlaneCapabilities {
                        connection: connection.actions,
                        session: Actions::NONE,
                        runtime: Actions::NONE,
                    }
                });
            control_plane.refresh_runtime(connection, session, capabilities);
        },
    )
}

fn pump_events(
    control_plane: &mut ControlPlaneClient,
    connection: &str,
    session: &str,
    cancelled: &AtomicBool,
    max_events: usize,
    mut next: impl FnMut() -> Result<Option<EventEnvelope>, String>,
    mut refresh: impl FnMut(&mut ControlPlaneClient),
) -> Result<usize, String> {
    let mut applied = 0;
    let mut refresh_required = false;
    while applied < max_events && !cancelled.load(Ordering::Acquire) {
        let Some(event) = next()? else { break };
        refresh_required |= control_plane.apply_event(connection, session, event)
            == ProjectionEffect::RefreshRequired;
        applied += 1;
    }
    if refresh_required && !cancelled.load(Ordering::Acquire) {
        refresh(control_plane);
    }
    Ok(applied)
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
    AgentView {
        id: AgentRef {
            connection: connection.into(),
            session: session.into(),
            workspace_id: item.workspace_id,
            tab_id: item.tab_id,
            pane_id: item.pane_id,
            agent_id: item.terminal_id,
        },
        state: item.agent_status,
        freshness: Freshness::Fresh,
        actions,
    }
}

fn workspace_matches(id: &WorkspaceRef, connection: &str, session: &str, workspace: &str) -> bool {
    id.connection == connection && id.session == session && id.workspace_id == workspace
}
fn agent_workspace_matches(
    id: &AgentRef,
    connection: &str,
    session: &str,
    workspace: &str,
) -> bool {
    id.connection == connection && id.session == session && id.workspace_id == workspace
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
    use crate::api::schema::EventKind;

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
    fn candidate_projects_to_focused_workspace_creation() {
        let candidate = WorkspaceCandidate {
            path: "/projects/axis-feature".into(),
            suggested_name: "axis/feature".into(),
            source: crate::api::schema::WorkspaceCandidateSource::Directory,
            rank: None,
        };
        let Method::WorkspaceCreate(params) = candidate_create_method(&candidate) else {
            panic!("candidate should project to workspace.create");
        };
        assert_eq!(params.cwd.as_deref(), Some("/projects/axis-feature"));
        assert_eq!(params.label.as_deref(), Some("axis/feature"));
        assert!(params.focus);
    }

    #[test]
    fn failure_and_disconnect_preserve_known_runtime_as_stale() {
        let mut model = ControlPlaneCatalog::default();
        model.replace_connection("local", vec![session("main")], capabilities());
        model.replace_runtime(
            "local",
            "main",
            vec![workspace("w", "known")],
            vec![],
            capabilities(),
        );
        model.runtime_failed("local", "main");
        assert_eq!(model.workspaces[0].label, "known");
        assert_eq!(model.workspaces[0].freshness, Freshness::Stale);
        model.disconnect("local");
        assert_eq!(model.connections[0].health, Freshness::Disconnected);
        assert_eq!(model.workspaces.len(), 1);
    }

    fn client() -> ControlPlaneClient {
        ControlPlaneClient::new(
            ConnectionService::from_config(&crate::config::Config::default()).unwrap(),
        )
    }

    #[test]
    fn saturated_subscription_queue_forces_authoritative_refresh() {
        let (tx, events) = mpsc::sync_channel(1);
        let dirty = Arc::new(AtomicBool::new(false));
        let event = |label: &str| EventEnvelope {
            event: EventKind::WorkspaceCreated,
            data: EventData::WorkspaceCreated {
                workspace: workspace(label, label),
            },
        };
        assert!(send_subscription_event(&tx, &dirty, event("queued")));
        assert!(send_subscription_event(&tx, &dirty, event("dropped")));
        assert!(dirty.load(Ordering::Acquire));
        let subscription = ControlPlaneSubscription {
            connection: "local".into(),
            session: "main".into(),
            cancelled: Arc::new(AtomicBool::new(false)),
            dirty,
            events,
            worker: None,
        };
        let mut client = client();

        assert_eq!(client.drain_subscription(&subscription, 64).unwrap(), 1);
        assert!(client.take_subscription_rebuild_requested());
        assert!(!client.take_subscription_rebuild_requested());
    }

    #[test]
    fn persistent_client_keeps_snapshot_when_refresh_fails() {
        let mut client = client();
        let capabilities = capabilities();
        client
            .catalog
            .replace_connection("local", vec![session("main")], capabilities);
        client.apply_runtime_refresh(
            "local",
            "main",
            Ok((vec![workspace("w", "known")], vec![])),
            capabilities,
        );
        client.apply_runtime_refresh(
            "local",
            "main",
            Err(ConnectionError {
                code: "api",
                message: "offline".into(),
            }),
            capabilities,
        );
        assert_eq!(client.catalog().workspaces[0].label, "known");
        assert_eq!(client.catalog().workspaces[0].freshness, Freshness::Stale);
    }

    #[test]
    fn event_adapter_is_bounded_cancellable_and_applies_fake_stream() {
        let mut client = client();
        let events = ["one", "two", "three"]
            .into_iter()
            .map(|label| EventEnvelope {
                event: EventKind::WorkspaceCreated,
                data: EventData::WorkspaceCreated {
                    workspace: workspace(label, label),
                },
            });
        let mut events = events.map(Some);
        let cancelled = AtomicBool::new(false);
        let mut refreshes = 0;
        let applied = pump_events(
            &mut client,
            "local",
            "main",
            &cancelled,
            2,
            || Ok(events.next().flatten()),
            |_| refreshes += 1,
        )
        .unwrap();
        assert_eq!(applied, 2);
        assert_eq!(client.catalog().workspaces.len(), 2);

        cancelled.store(true, Ordering::Release);
        assert_eq!(
            pump_events(
                &mut client,
                "local",
                "main",
                &cancelled,
                2,
                || panic!("cancelled pumps must not read the stream"),
                |_| panic!("cancelled pumps must not refresh"),
            )
            .unwrap(),
            0
        );
    }

    #[test]
    fn refresh_required_events_coalesce_to_one_bounded_refresh() {
        let mut client = client();
        let events = (0..3).map(|_| {
            Some(EventEnvelope {
                event: EventKind::PaneAgentDetected,
                data: EventData::PaneAgentDetected {
                    pane_id: "p".into(),
                    workspace_id: "w".into(),
                    agent: Some("pi".into()),
                },
            })
        });
        let mut events = events;
        let mut refreshes = 0;
        let applied = pump_events(
            &mut client,
            "local",
            "main",
            &AtomicBool::new(false),
            2,
            || Ok(events.next().flatten()),
            |_| refreshes += 1,
        )
        .unwrap();
        assert_eq!(applied, 2);
        assert_eq!(refreshes, 1);
    }

    #[test]
    fn workspace_stop_targets_owned_processes_without_closing_the_record() {
        let target = crate::api::schema::WorkspaceTarget {
            workspace_id: "workspace-id".into(),
        };
        assert!(matches!(
            workspace_action_method(RuntimeAction::Stop, target),
            crate::api::schema::Method::WorkspaceStop(crate::api::schema::WorkspaceTarget {
                workspace_id
            }) if workspace_id == "workspace-id"
        ));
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
        assert_eq!(
            runtime_actions(&[
                "workspace.get".into(),
                "agent.get".into(),
                "workspace.focus".into(),
            ]),
            Actions {
                inspect: true,
                focus: false,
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
        model.replace_connection("local", vec![session("main")], capabilities);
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

    #[test]
    fn authoritative_workspace_events_converge_create_update_delete() {
        let mut model = ControlPlaneCatalog::default();
        model.apply_api_event(
            "local",
            "main",
            EventEnvelope {
                event: EventKind::WorkspaceCreated,
                data: EventData::WorkspaceCreated {
                    workspace: workspace("w", "one"),
                },
            },
        );
        model.apply_api_event(
            "local",
            "main",
            EventEnvelope {
                event: EventKind::WorkspaceUpdated,
                data: EventData::WorkspaceUpdated {
                    workspace: workspace("w", "two"),
                },
            },
        );
        assert_eq!(model.workspaces[0].label, "two");
        model.apply_api_event(
            "local",
            "main",
            EventEnvelope {
                event: EventKind::WorkspaceClosed,
                data: EventData::WorkspaceClosed {
                    workspace_id: "w".into(),
                    workspace: None,
                },
            },
        );
        assert!(model.workspaces.is_empty());
    }

    #[test]
    fn incomplete_agent_creation_event_requires_authoritative_refresh() {
        let mut model = ControlPlaneCatalog::default();
        let effect = model.apply_api_event(
            "local",
            "main",
            EventEnvelope {
                event: EventKind::PaneAgentDetected,
                data: EventData::PaneAgentDetected {
                    pane_id: "p".into(),
                    workspace_id: "w".into(),
                    agent: Some("pi".into()),
                },
            },
        );
        assert_eq!(effect, ProjectionEffect::RefreshRequired);
        assert!(model.agents.is_empty());
    }
}
