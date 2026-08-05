use std::collections::VecDeque;
use std::panic::{catch_unwind, AssertUnwindSafe};
#[cfg(test)]
use std::sync::Mutex;
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::api::schema::{
    AgentTarget, Method, PaneTarget, WorkspaceCandidatesParams, WorkspaceCreateParams,
    WorkspaceExtendParams, WorkspaceTarget,
};
use crate::app::control_plane::{ControlPlaneRequest, ControlPlaneTarget};
use crate::app::{App, Mode};
use crate::control_plane::{HostRequest, ReconnectTarget, SessionRef};
use crate::control_plane_read::{
    validate_session_created, validate_session_started, ControlPlaneCatalog, ControlPlaneClient,
};
use crate::protocol::ClientControlPlaneOperation;

const CONTROL_PLANE_QUEUE_CAPACITY: usize = 8;
const CONTROL_PLANE_WORKER_TIMEOUT: Duration = Duration::from_secs(30);

struct ControlPlaneJob {
    generation: u64,
    operation: ControlPlaneOperation,
}

#[derive(Debug)]
enum ControlPlaneOperation {
    Open,
    Request(ControlPlaneRequest),
    ActivateConnection { connection: String },
    Poll,
    Close,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ControlPlaneResultKind {
    Snapshot,
    Mutation,
}

struct ControlPlaneJobResult {
    generation: u64,
    kind: ControlPlaneResultKind,
    changed: bool,
    catalog: Option<ControlPlaneCatalog>,
    reconnect: Option<SessionRef>,
    error: Option<Option<String>>,
}

impl ControlPlaneJobResult {
    fn unchanged(generation: u64) -> Self {
        Self {
            generation,
            kind: ControlPlaneResultKind::Snapshot,
            changed: false,
            catalog: None,
            reconnect: None,
            error: None,
        }
    }

    fn failed(generation: u64, kind: ControlPlaneResultKind, error: String) -> Self {
        Self {
            generation,
            kind,
            changed: true,
            catalog: None,
            reconnect: None,
            error: Some(Some(error)),
        }
    }
}

trait ControlPlaneJobExecutor: Send + 'static {
    fn execute(&mut self, operation: ControlPlaneOperation) -> ControlPlaneJobResult;
}

type ExecutorFactory = Arc<dyn Fn() -> Box<dyn ControlPlaneJobExecutor> + Send + Sync>;

struct RealControlPlaneJobExecutor {
    client: ControlPlaneClient,
}

impl RealControlPlaneJobExecutor {
    fn new(client: ControlPlaneClient) -> Self {
        Self { client }
    }

    fn refresh(&mut self, error: Option<String>) -> ControlPlaneJobResult {
        let diagnostics = self.client.refresh_sessions_only();
        let error = error.or_else(|| {
            (!diagnostics.is_empty()).then(|| {
                diagnostics
                    .join("; ")
                    .chars()
                    .take(4096)
                    .collect::<String>()
            })
        });
        ControlPlaneJobResult {
            generation: 0,
            kind: ControlPlaneResultKind::Snapshot,
            changed: true,
            catalog: Some(self.client.catalog().clone()),
            reconnect: None,
            error: Some(error),
        }
    }

    fn activate_connection(&mut self, connection: String) -> ControlPlaneJobResult {
        match self.client.activate_connection(&connection) {
            Ok(target) => ControlPlaneJobResult {
                generation: 0,
                kind: ControlPlaneResultKind::Mutation,
                changed: true,
                catalog: None,
                reconnect: Some(target),
                error: Some(None),
            },
            Err(error) => ControlPlaneJobResult::failed(0, ControlPlaneResultKind::Mutation, error),
        }
    }

    fn request(&mut self, request: ControlPlaneRequest) -> ControlPlaneJobResult {
        let kind = if matches!(
            &request,
            ControlPlaneRequest::Refresh | ControlPlaneRequest::Retry
        ) {
            ControlPlaneResultKind::Snapshot
        } else {
            ControlPlaneResultKind::Mutation
        };
        let reconnect = match &request {
            ControlPlaneRequest::CreateSession {
                connection,
                session,
                ..
            } => Some(SessionRef {
                connection: connection.clone(),
                session: session.clone(),
            }),
            ControlPlaneRequest::StartSession(session) => Some(session.clone()),
            _ => None,
        };
        let result = match request {
            ControlPlaneRequest::Refresh | ControlPlaneRequest::Retry => Ok(()),
            ControlPlaneRequest::CreateSession {
                connection,
                session,
                root,
            } => self
                .client
                .execute_session_action(
                    &SessionRef {
                        connection,
                        session: session.clone(),
                    },
                    HostRequest::SessionCreate {
                        session: session.clone(),
                        root,
                    },
                )
                .and_then(|result| validate_session_created(result, &session)),
            ControlPlaneRequest::StartSession(session) => self
                .client
                .execute_session_action(
                    &session,
                    HostRequest::SessionStart {
                        session: session.session.clone(),
                    },
                )
                .and_then(|result| validate_session_started(result, &session.session)),
            ControlPlaneRequest::Stop(ControlPlaneTarget::Session(session)) => self
                .client
                .execute_session_action(
                    &session,
                    HostRequest::SessionStop {
                        session: session.session.clone(),
                    },
                )
                .map(|_| ()),
            ControlPlaneRequest::ResetSession(session) => self
                .client
                .execute_session_action(
                    &session,
                    HostRequest::SessionReset {
                        session: session.session.clone(),
                    },
                )
                .map(|_| ()),
            ControlPlaneRequest::DeleteSession(session) => self
                .client
                .execute_session_action(
                    &session,
                    HostRequest::SessionDelete {
                        session: session.session.clone(),
                    },
                )
                .map(|_| ()),
            _ => Err("action is unavailable in Sessions".into()),
        };
        let mut refreshed = self.refresh(result.err());
        refreshed.kind = kind;
        if refreshed.error == Some(None) {
            refreshed.reconnect = reconnect;
        }
        refreshed
    }
}

impl ControlPlaneJobExecutor for RealControlPlaneJobExecutor {
    fn execute(&mut self, operation: ControlPlaneOperation) -> ControlPlaneJobResult {
        match operation {
            ControlPlaneOperation::Open | ControlPlaneOperation::Poll => self.refresh(None),
            ControlPlaneOperation::Request(request) => self.request(request),
            ControlPlaneOperation::ActivateConnection { connection } => {
                self.activate_connection(connection)
            }
            ControlPlaneOperation::Close => ControlPlaneJobResult::unchanged(0),
        }
    }
}

pub(crate) fn execute_client_control_plane_operation(
    operation: ClientControlPlaneOperation,
) -> (
    Option<ControlPlaneCatalog>,
    Option<SessionRef>,
    Option<String>,
) {
    if let ClientControlPlaneOperation::AddConnection {
        name,
        transport,
        target,
        propagate_keybindings,
    } = &operation
    {
        if let Err(error) = crate::config::create_remote_connection(
            name,
            *transport,
            target,
            *propagate_keybindings,
            false,
        ) {
            return (None, None, Some(error));
        }
    }

    let service = match crate::connection::ConnectionService::from_config(
        &crate::config::Config::load().config,
    ) {
        Ok(service) => service,
        Err(error) => return (None, None, Some(error.message)),
    };
    let mut executor = RealControlPlaneJobExecutor::new(ControlPlaneClient::new(service));
    let reconnect_after_reset = match &operation {
        ClientControlPlaneOperation::ResetSession {
            session,
            reconnect: true,
        } => Some(session.clone()),
        _ => None,
    };
    let mut result = match operation {
        ClientControlPlaneOperation::Refresh
        | ClientControlPlaneOperation::AddConnection { .. } => executor.refresh(None),
        ClientControlPlaneOperation::DefaultSession { connection } => {
            executor.activate_connection(connection)
        }
        ClientControlPlaneOperation::CreateSession {
            connection,
            session,
            root,
        } => executor.request(ControlPlaneRequest::CreateSession {
            connection,
            session,
            root,
        }),
        ClientControlPlaneOperation::StopSession(session) => executor.request(
            ControlPlaneRequest::Stop(ControlPlaneTarget::Session(session)),
        ),
        ClientControlPlaneOperation::ResetSession { session, .. } => {
            executor.request(ControlPlaneRequest::ResetSession(session))
        }
        ClientControlPlaneOperation::DeleteSession(session) => {
            executor.request(ControlPlaneRequest::DeleteSession(session))
        }
        ClientControlPlaneOperation::StartSession(session) => {
            executor.request(ControlPlaneRequest::StartSession(session))
        }
    };
    if let Some(reconnect) = reconnect_after_reset {
        result.catalog = None;
        if result.error == Some(None) {
            result.reconnect = Some(reconnect);
        }
    }
    (result.catalog, result.reconnect, result.error.flatten())
}

struct RunningControlPlaneJob {
    generation: u64,
    kind: ControlPlaneResultKind,
    label: &'static str,
    started: Instant,
    result: mpsc::Receiver<ControlPlaneJobResult>,
    worker: JoinHandle<()>,
}

pub(crate) struct ControlPlaneDiscoveryJob {
    pub(crate) result: mpsc::Receiver<Vec<crate::api::schema::WorkspaceCandidate>>,
    pub(crate) worker: JoinHandle<()>,
}

pub(crate) struct ControlPlaneJobs {
    factory: ExecutorFactory,
    worker_timeout: Duration,
    running: Option<RunningControlPlaneJob>,
    // At most one timed-out worker may overlap its replacement. If that replacement also stalls,
    // keep owning its handle and stop accepting work rather than detaching another worker.
    retired: Option<JoinHandle<()>>,
    circuit_worker: Option<JoinHandle<()>>,
    circuit_error: Option<String>,
    generation: u64,
    open: bool,
    busy: bool,
    pending: VecDeque<ControlPlaneJob>,
    ready: VecDeque<ControlPlaneJobResult>,
}

impl ControlPlaneJobs {
    pub(crate) fn new(service: crate::connection::ConnectionService) -> Self {
        Self::with_factory(CONTROL_PLANE_WORKER_TIMEOUT, executor_factory(service))
    }

    pub(crate) fn reload_service(&mut self, service: crate::connection::ConnectionService) {
        self.factory = Arc::new(executor_factory(service));
    }

    #[cfg(test)]
    fn with_executor(executor: impl ControlPlaneJobExecutor) -> Self {
        struct SharedExecutor(Arc<Mutex<Box<dyn ControlPlaneJobExecutor>>>);
        impl ControlPlaneJobExecutor for SharedExecutor {
            fn execute(&mut self, operation: ControlPlaneOperation) -> ControlPlaneJobResult {
                self.0
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .execute(operation)
            }
        }

        let executor: Arc<Mutex<Box<dyn ControlPlaneJobExecutor>>> =
            Arc::new(Mutex::new(Box::new(executor)));
        Self::with_factory(CONTROL_PLANE_WORKER_TIMEOUT, move || {
            Box::new(SharedExecutor(Arc::clone(&executor)))
        })
    }

    fn with_factory(
        worker_timeout: Duration,
        factory: impl Fn() -> Box<dyn ControlPlaneJobExecutor> + Send + Sync + 'static,
    ) -> Self {
        Self {
            factory: Arc::new(factory),
            worker_timeout,
            running: None,
            retired: None,
            circuit_worker: None,
            circuit_error: None,
            generation: 0,
            open: false,
            busy: false,
            pending: VecDeque::new(),
            ready: VecDeque::new(),
        }
    }

    fn submit(&mut self, operation: ControlPlaneOperation) -> Result<(), String> {
        match operation {
            ControlPlaneOperation::Open => self.open = true,
            ControlPlaneOperation::Close => self.open = false,
            _ => {}
        }
        if let Some(error) = &self.circuit_error {
            return Err(error.clone());
        }
        if operation_kind(&operation) == ControlPlaneResultKind::Mutation
            && self.outstanding_mutations() > CONTROL_PLANE_QUEUE_CAPACITY
        {
            return Err("control-plane request queue is full; try again shortly".into());
        }
        if invalidates_scope(&operation) {
            self.generation = self.generation.wrapping_add(1);
        }
        if matches!(operation, ControlPlaneOperation::Close) {
            self.cancel_queued_mutations();
        }
        let job = ControlPlaneJob {
            generation: self.generation,
            operation,
        };
        if self.busy || !self.pending.is_empty() {
            self.queue_pending(job)?;
        } else {
            self.start(job);
        }
        Ok(())
    }

    fn outstanding_mutations(&self) -> usize {
        usize::from(
            self.running
                .as_ref()
                .is_some_and(|job| job.kind == ControlPlaneResultKind::Mutation),
        ) + self
            .pending
            .iter()
            .filter(|job| operation_kind(&job.operation) == ControlPlaneResultKind::Mutation)
            .count()
            + self
                .ready
                .iter()
                .filter(|result| result.kind == ControlPlaneResultKind::Mutation)
                .count()
    }

    fn cancel_queued_mutations(&mut self) {
        let mut kept = VecDeque::with_capacity(self.pending.len());
        while let Some(job) = self.pending.pop_front() {
            if operation_kind(&job.operation) == ControlPlaneResultKind::Mutation {
                self.ready.push_back(ControlPlaneJobResult::failed(
                    self.generation,
                    ControlPlaneResultKind::Mutation,
                    format!(
                        "{} was cancelled because Sessions closed before it started",
                        operation_label(&job.operation)
                    ),
                ));
            } else {
                kept.push_back(job);
            }
        }
        self.pending = kept;
    }

    fn queue_pending(&mut self, job: ControlPlaneJob) -> Result<(), String> {
        if refresh_like(&job.operation) {
            self.pending
                .retain(|queued| !refresh_like(&queued.operation));
        } else if self.pending.len() >= CONTROL_PLANE_QUEUE_CAPACITY {
            if let Some(index) = self
                .pending
                .iter()
                .position(|queued| refresh_like(&queued.operation))
            {
                self.pending.remove(index);
            }
        }
        if self.pending.len() >= CONTROL_PLANE_QUEUE_CAPACITY {
            return Err("control-plane request queue is full; try again shortly".into());
        }
        self.pending.push_back(job);
        Ok(())
    }

    fn poll(&mut self) {
        if self.circuit_error.is_none() && !self.busy && self.pending.is_empty() {
            self.start(ControlPlaneJob {
                generation: self.generation,
                operation: ControlPlaneOperation::Poll,
            });
        }
    }

    fn start(&mut self, job: ControlPlaneJob) {
        let generation = job.generation;
        let kind = operation_kind(&job.operation);
        let label = operation_label(&job.operation);
        let factory = Arc::clone(&self.factory);
        let (result_tx, result) = mpsc::sync_channel(1);
        let worker = std::thread::spawn(move || {
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                let mut executor = factory();
                executor.execute(job.operation)
            }));
            let mut result = match outcome {
                Ok(result) => result,
                Err(_) => ControlPlaneJobResult::failed(
                    generation,
                    kind,
                    format!(
                        "{label} worker panicked; the outcome is unknown, refresh before retrying"
                    ),
                ),
            };
            result.generation = generation;
            result.kind = kind;
            let _ = result_tx.send(result);
        });
        self.running = Some(RunningControlPlaneJob {
            generation,
            kind,
            label,
            started: Instant::now(),
            result,
            worker,
        });
        self.busy = true;
    }

    fn finish(&mut self, result: ControlPlaneJobResult) {
        self.busy = false;
        self.accept_result(result);
        if self.circuit_error.is_none() {
            if let Some(job) = self.pending.pop_front() {
                self.start(job);
            }
        }
    }

    fn trip_circuit(&mut self, worker: JoinHandle<()>) {
        let error = "control-plane worker circuit breaker tripped after a second timeout; reopen Axis before retrying".to_string();
        self.circuit_worker = Some(worker);
        self.circuit_error = Some(error.clone());
        while let Some(job) = self.pending.pop_front() {
            self.ready.push_back(ControlPlaneJobResult::failed(
                job.generation,
                operation_kind(&job.operation),
                format!("{} was cancelled: {error}", operation_label(&job.operation)),
            ));
        }
    }

    fn accept_result(&mut self, mut result: ControlPlaneJobResult) {
        if result.generation == self.generation {
            self.ready.push_back(result);
        } else if result.kind == ControlPlaneResultKind::Mutation {
            result.catalog = None;
            if result.error == Some(None) {
                result.error = Some(Some(
                    "a Sessions mutation completed after the view closed; refresh to confirm"
                        .into(),
                ));
            }
            self.ready.push_back(result);
        }
    }

    fn reap_retired(&mut self) {
        for worker in [&mut self.retired, &mut self.circuit_worker] {
            if worker.as_ref().is_some_and(|worker| worker.is_finished()) {
                if let Some(worker) = worker.take() {
                    let _ = worker.join();
                }
            }
        }
    }

    fn advance(&mut self) {
        self.reap_retired();
        let Some(running) = self.running.as_ref() else {
            return;
        };
        let timed_out = running.started.elapsed() >= self.worker_timeout;
        let outcome = match running.result.try_recv() {
            Ok(result) => Some(Ok(result)),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(format!(
                "{} worker stopped without returning a result",
                running.label
            ))),
            Err(mpsc::TryRecvError::Empty) if timed_out => Some(Err(format!(
                "{} timed out; the outcome is unknown, refresh before retrying",
                running.label
            ))),
            Err(mpsc::TryRecvError::Empty) => None,
        };
        let Some(outcome) = outcome else {
            return;
        };
        let running = self.running.take().expect("running job exists");
        let result = match outcome {
            Ok(result) => {
                let _ = running.worker.join();
                result
            }
            Err(error) if timed_out => {
                if self.retired.is_none() {
                    self.retired = Some(running.worker);
                } else {
                    self.trip_circuit(running.worker);
                }
                ControlPlaneJobResult::failed(running.generation, running.kind, error)
            }
            Err(error) => {
                let _ = running.worker.join();
                ControlPlaneJobResult::failed(running.generation, running.kind, error)
            }
        };
        self.finish(result);
    }

    fn drain(&mut self, deliver: bool) -> Vec<ControlPlaneJobResult> {
        self.advance();
        if deliver {
            self.ready.drain(..).collect()
        } else {
            Vec::new()
        }
    }
}

impl Drop for ControlPlaneJobs {
    fn drop(&mut self) {
        // Never join untrusted or OS work on the event-loop thread.
        let _ = self.running.take();
        let _ = self.retired.take();
        let _ = self.circuit_worker.take();
    }
}

fn invalidates_scope(operation: &ControlPlaneOperation) -> bool {
    matches!(
        operation,
        ControlPlaneOperation::Open | ControlPlaneOperation::Close
    )
}

fn operation_kind(operation: &ControlPlaneOperation) -> ControlPlaneResultKind {
    match operation {
        ControlPlaneOperation::Request(
            ControlPlaneRequest::Refresh | ControlPlaneRequest::Retry,
        )
        | ControlPlaneOperation::Open
        | ControlPlaneOperation::Poll
        | ControlPlaneOperation::Close => ControlPlaneResultKind::Snapshot,
        ControlPlaneOperation::Request(_) | ControlPlaneOperation::ActivateConnection { .. } => {
            ControlPlaneResultKind::Mutation
        }
    }
}

fn operation_label(operation: &ControlPlaneOperation) -> &'static str {
    match operation {
        ControlPlaneOperation::Request(ControlPlaneRequest::CreateSession { .. }) => {
            "session create"
        }
        ControlPlaneOperation::ActivateConnection { .. } => "connection activation",
        ControlPlaneOperation::Request(ControlPlaneRequest::Stop(_)) => "session stop",
        ControlPlaneOperation::Request(ControlPlaneRequest::ResetSession(_)) => "session reset",
        ControlPlaneOperation::Request(ControlPlaneRequest::DeleteSession(_)) => "session delete",
        ControlPlaneOperation::Request(_) => "Sessions request",
        ControlPlaneOperation::Open => "Sessions open",
        ControlPlaneOperation::Poll => "Sessions refresh",
        ControlPlaneOperation::Close => "Sessions close",
    }
}

fn refresh_like(operation: &ControlPlaneOperation) -> bool {
    matches!(
        operation,
        ControlPlaneOperation::Open
            | ControlPlaneOperation::Close
            | ControlPlaneOperation::Poll
            | ControlPlaneOperation::Request(ControlPlaneRequest::Refresh)
    )
}

/// Contextual control-plane request with no runtime target: always runs against the
/// currently attached session's local runtime.
fn is_contextual_control_plane_request(request: &ControlPlaneRequest) -> bool {
    matches!(request, ControlPlaneRequest::CreateWorkspace { .. })
}

/// Target-bearing control-plane request: runs against the local runtime only when its
/// target session matches the currently attached session. Returns the target's
/// `SessionRef` so callers can gate execution.
fn control_plane_request_target_session(request: &ControlPlaneRequest) -> Option<SessionRef> {
    match request {
        ControlPlaneRequest::Focus(ControlPlaneTarget::Workspace(workspace)) => Some(SessionRef {
            connection: workspace.connection.clone(),
            session: workspace.session.clone(),
        }),
        ControlPlaneRequest::Focus(ControlPlaneTarget::Agent(agent)) => Some(SessionRef {
            connection: agent.connection.clone(),
            session: agent.session.clone(),
        }),
        ControlPlaneRequest::Focus(ControlPlaneTarget::Candidate { session, .. }) => {
            Some(session.clone())
        }
        ControlPlaneRequest::Stop(ControlPlaneTarget::Workspace(workspace)) => Some(SessionRef {
            connection: workspace.connection.clone(),
            session: workspace.session.clone(),
        }),
        ControlPlaneRequest::Stop(ControlPlaneTarget::Agent(agent)) => Some(SessionRef {
            connection: agent.connection.clone(),
            session: agent.session.clone(),
        }),
        ControlPlaneRequest::DeleteWorkspace(workspace)
        | ControlPlaneRequest::Pin(workspace, _)
        | ControlPlaneRequest::Extend(workspace)
        | ControlPlaneRequest::Collect(workspace) => Some(SessionRef {
            connection: workspace.connection.clone(),
            session: workspace.session.clone(),
        }),
        _ => None,
    }
}

fn color_text(color: ratatui::style::Color) -> String {
    match color {
        ratatui::style::Color::Rgb(r, g, b) => format!("#{r:02x}{g:02x}{b:02x}"),
        color => format!("{color:?}").to_lowercase(),
    }
}

fn executor_factory(
    service: crate::connection::ConnectionService,
) -> impl Fn() -> Box<dyn ControlPlaneJobExecutor> + Send + Sync + 'static {
    move || {
        Box::new(RealControlPlaneJobExecutor::new(ControlPlaneClient::new(
            service.clone(),
        )))
    }
}

impl App {
    fn sync_control_plane_settings(&mut self) {
        use crate::config::{
            ConfigSettingId, ConfigSettingValue, ThemeColorId, UiSectionField, UiSectionId,
            CONFIG_SETTING_SPECS,
        };

        let config = crate::config::Config::load().config;
        let effective_sound = self.state.sound_enabled();
        let control_plane = &mut self.state.control_plane;
        control_plane.session_root = control_plane
            .current_session
            .as_ref()
            .and_then(|session| config.sessions.get(&session.session))
            .map(|session| session.root.clone())
            .unwrap_or_else(|| self.state.session_root.display().to_string());
        control_plane.current_session_roots = config.discovery.sessions.roots.clone();
        control_plane.current_session_max_depth = config.discovery.sessions.max_depth;
        control_plane.current_workspace_roots = config.discovery.workspaces.roots.clone();
        control_plane.current_workspace_max_depth = config.discovery.workspaces.max_depth;
        control_plane.effective_workspace_roots = Some(
            self.state
                .workspace_discovery_roots
                .iter()
                .map(|root| root.display().to_string())
                .collect(),
        );
        control_plane.effective_workspace_max_depth = Some(self.state.control_plane_max_depth);
        control_plane.configured_connections = config
            .connections
            .iter()
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        if !control_plane
            .configured_connections
            .iter()
            .any(|(name, _)| name == "local")
        {
            control_plane.configured_connections.insert(
                0,
                (
                    "local".into(),
                    crate::control_plane::ConnectionConfig::Local {
                        keybindings: Default::default(),
                        default_session: None,
                    },
                ),
            );
        }
        control_plane.search_order = config.ui.command_palette.resolved_search_order();
        control_plane.command_palette_bindings = config
            .keys
            .command_palette
            .iter()
            .map(|(query, current)| {
                let effective = self
                    .state
                    .keybinds
                    .command_palette
                    .iter()
                    .find(|binding| binding.query == *query)
                    .map_or_else(crate::config::BindingConfig::empty, |binding| {
                        crate::config::action_binding_value(&binding.bindings)
                    });
                crate::app::control_plane::CommandPaletteBinding {
                    query: query.clone(),
                    user_configured: config.keys.command_palette_query_is_user_configured(query),
                    current: current.clone(),
                    effective,
                }
            })
            .collect();
        control_plane.current_settings = CONFIG_SETTING_SPECS
            .iter()
            .map(|spec| (spec.id, spec.id.value(&config)))
            .collect();
        control_plane.effective_settings = control_plane.current_settings.clone();

        let mut set_effective = |id, value| {
            if let Some((_, current)) = control_plane
                .effective_settings
                .iter_mut()
                .find(|(current_id, _)| *current_id == id)
            {
                *current = value;
            }
        };
        set_effective(
            ConfigSettingId::ThemeName,
            ConfigSettingValue::OptionalText(Some(self.state.theme_name.clone())),
        );
        set_effective(
            ConfigSettingId::UiAccent,
            ConfigSettingValue::Text(color_text(self.state.palette.accent)),
        );
        for (id, color) in [
            (ThemeColorId::Accent, self.state.palette.accent),
            (ThemeColorId::PanelBg, self.state.palette.panel_bg),
            (ThemeColorId::Surface0, self.state.palette.surface0),
            (ThemeColorId::Surface1, self.state.palette.surface1),
            (ThemeColorId::SurfaceDim, self.state.palette.surface_dim),
            (ThemeColorId::Overlay0, self.state.palette.overlay0),
            (ThemeColorId::Overlay1, self.state.palette.overlay1),
            (ThemeColorId::Text, self.state.palette.text),
            (ThemeColorId::Subtext0, self.state.palette.subtext0),
            (ThemeColorId::Mauve, self.state.palette.mauve),
            (ThemeColorId::Green, self.state.palette.green),
            (ThemeColorId::Yellow, self.state.palette.yellow),
            (ThemeColorId::Red, self.state.palette.red),
            (ThemeColorId::Blue, self.state.palette.blue),
            (ThemeColorId::Teal, self.state.palette.teal),
            (ThemeColorId::Peach, self.state.palette.peach),
        ] {
            set_effective(
                ConfigSettingId::ThemeColor(id),
                ConfigSettingValue::OptionalText(Some(color_text(color))),
            );
        }
        for (id, section) in [
            (UiSectionId::Top, &self.state.top_bar),
            (UiSectionId::Bottom, &self.state.bottom_bar),
            (UiSectionId::Left, &self.state.left_sidebar),
            (UiSectionId::Right, &self.state.right_sidebar),
        ] {
            set_effective(
                ConfigSettingId::UiSection(id, UiSectionField::Enabled),
                ConfigSettingValue::Bool(section.enabled),
            );
            set_effective(
                ConfigSettingId::UiSection(id, UiSectionField::Components),
                ConfigSettingValue::Components(section.components.clone()),
            );
        }
        set_effective(
            ConfigSettingId::SoundEnabled,
            ConfigSettingValue::Bool(effective_sound),
        );

        self.state.control_plane.effective_keybinds =
            crate::app::keybind_help::keybind_help_rows(&self.state);
        self.state.control_plane.integration_recommendations =
            self.state.integration_recommendations.clone();
        self.state.control_plane.update_ready =
            self.state.latest_release_notes_available || self.state.update_available.is_some();
        self.state.control_plane.current_pane_history =
            self.state.pane_history_persistence_enabled();
        self.state.control_plane.current_ascii_input_source =
            self.state.switch_ascii_input_source_in_prefix_enabled();
        self.state.control_plane.current_palette = Some(self.state.palette.clone());
        self.state.control_plane.current_theme = Some(self.state.theme_name.clone());
        self.state.control_plane.current_sound = self.state.sound_enabled();
        self.state.control_plane.current_toast =
            Some(format!("{:?}", self.state.toast_delivery()).to_lowercase());
        self.state.control_plane.current_pane_labels = self.state.agent_border_labels_enabled();
        self.state.control_plane.current_restore_session =
            self.state.restore_session_on_start_enabled();
    }

    pub(crate) fn open_control_plane(&mut self, query: impl Into<String>) {
        if self.state.control_plane.current_session.is_none() {
            self.state.control_plane.current_session = Some(SessionRef {
                connection: "local".into(),
                session: crate::session::active_name()
                    .unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.into()),
            });
        }
        self.state.control_plane.open(query);
        self.sync_control_plane_settings();
        self.state.mode = Mode::ControlPlane;
        self.state.control_plane.request = None;
        self.seed_local_control_plane();
        self.start_control_plane_discovery();
        if self.client_owned_control_plane {
            self.pending_client_control_plane = Some(ClientControlPlaneOperation::Refresh);
        } else if let Some(jobs) = self.control_plane_jobs.as_mut() {
            if let Err(error) = jobs.submit(ControlPlaneOperation::Open) {
                self.state.control_plane.error = Some(error);
            }
        } else {
            self.state.control_plane.error = Some("control plane is unavailable".into());
        }
    }

    /// Assign an estate catalog, then re-seed local runtime rows so workspaces/agents survive.
    pub(crate) fn apply_control_plane_catalog(&mut self, catalog: ControlPlaneCatalog) {
        self.state.control_plane.catalog = catalog;
        self.seed_local_control_plane();
        self.state.control_plane.clamp();
    }

    fn seed_local_control_plane(&mut self) {
        let Some(target) = self.state.control_plane.current_session.clone() else {
            return;
        };
        let mut agent_labels = std::collections::HashMap::new();
        for (workspace_index, workspace) in self.state.workspaces.iter().enumerate() {
            let workspace_label =
                workspace.display_name_from(&self.state.terminals, &self.terminal_runtimes);
            for detail in workspace.pane_details(&self.state.terminals) {
                if let Some(pane_id) = self.public_pane_id(workspace_index, detail.pane_id) {
                    agent_labels.insert(
                        pane_id,
                        (
                            format!("{workspace_label} · {}", detail.agent_label),
                            format!("tab {}", detail.tab_label),
                        ),
                    );
                }
            }
        }
        let workspaces = self.workspace_list_info();
        self.state
            .control_plane
            .pinned_workspaces
            .retain(|workspace| {
                workspace.connection != target.connection || workspace.session != target.session
            });
        self.state.control_plane.pinned_workspaces.extend(
            workspaces
                .iter()
                .filter(|workspace| {
                    crate::workspace_lifecycle::state(
                        &workspace.workspace_id,
                        crate::workspace_lifecycle::unix_now(),
                    )
                    .pinned
                })
                .map(|workspace| crate::control_plane::WorkspaceRef {
                    connection: target.connection.clone(),
                    session: target.session.clone(),
                    workspace_id: workspace.workspace_id.clone(),
                }),
        );
        self.state.control_plane.catalog.replace_runtime(
            &target.connection,
            &target.session,
            workspaces,
            self.collect_agent_infos(),
            crate::control_plane_read::ControlPlaneCapabilities {
                connection: crate::control_plane_read::Actions {
                    inspect: false,
                    focus: false,
                    stop: false,
                },
                session: crate::control_plane_read::Actions {
                    inspect: false,
                    focus: false,
                    stop: false,
                },
                session_start: false,
                runtime: crate::control_plane_read::Actions {
                    inspect: true,
                    focus: true,
                    stop: true,
                },
            },
        );
        for agent in &mut self.state.control_plane.catalog.agents {
            if let Some((label, context)) = agent_labels.get(&agent.id.pane_id) {
                agent.label.clone_from(label);
                agent.context.clone_from(context);
            }
        }
        self.state.control_plane.clamp();
    }

    pub(crate) fn start_control_plane_discovery(&mut self) {
        if self.control_plane_discovery_job.is_some() {
            self.control_plane_discovery_pending = true;
            self.state.control_plane.loading = true;
            return;
        }
        let roots = self.state.workspace_discovery_roots.clone();
        let mut open_paths = self
            .state
            .workspaces
            .iter()
            .filter_map(|workspace| std::fs::canonicalize(&workspace.identity_cwd).ok())
            .collect::<std::collections::HashSet<_>>();
        for root in &roots {
            if let Ok(root) = std::fs::canonicalize(root) {
                open_paths.insert(root);
            }
        }
        let params = WorkspaceCandidatesParams {
            roots: roots
                .iter()
                .map(|root| root.to_string_lossy().into_owned())
                .collect(),
            max_depth: Some(self.state.control_plane_max_depth),
            limit: Some(crate::workspace_discovery::MAX_CANDIDATES),
        };
        let (sender, result) = mpsc::sync_channel(1);
        let worker = std::thread::spawn(move || {
            let mut candidates = crate::workspace_discovery::discover(params).unwrap_or_default();
            candidates.retain(|candidate| {
                !open_paths.contains(&std::path::PathBuf::from(&candidate.path))
            });
            let _ = sender.send(candidates);
        });
        self.state.control_plane.loading = true;
        self.control_plane_discovery_job = Some(ControlPlaneDiscoveryJob { result, worker });
    }

    fn poll_control_plane_discovery(&mut self) -> bool {
        let Some(job) = self.control_plane_discovery_job.as_ref() else {
            return false;
        };
        let candidates = match job.result.try_recv() {
            Ok(candidates) => candidates,
            Err(mpsc::TryRecvError::Empty) => return false,
            Err(mpsc::TryRecvError::Disconnected) => Vec::new(),
        };
        if let Some(job) = self.control_plane_discovery_job.take() {
            let _ = job.worker.join();
        }
        self.state.control_plane.candidates = candidates;
        if self.state.mode == Mode::ControlPlane {
            self.state.control_plane.loading = false;
            self.state.control_plane.clamp();
        }
        if std::mem::take(&mut self.control_plane_discovery_pending)
            && self.state.mode == Mode::ControlPlane
        {
            self.start_control_plane_discovery();
        }
        true
    }

    pub(crate) fn close_control_plane(&mut self) {
        if !self.client_owned_control_plane {
            if let Some(jobs) = self.control_plane_jobs.as_mut() {
                if let Err(error) = jobs.submit(ControlPlaneOperation::Close) {
                    self.state.control_plane.error = Some(error);
                }
            }
        }
        self.state.control_plane.queued_client_operation = None;
        self.state.mode = Mode::Terminal;
    }

    pub(crate) fn poll_control_plane_jobs(&mut self) -> bool {
        let control_plane_changed = self.poll_control_plane_discovery();
        if self.client_owned_control_plane {
            return control_plane_changed;
        }
        let mut pending_catalog = None;
        let mut completed_activation = None;
        let changed = {
            let Some(jobs) = self.control_plane_jobs.as_mut() else {
                return control_plane_changed;
            };
            let sessions_open = jobs.open;
            let results = jobs.drain(sessions_open);
            let mut changed = false;
            if sessions_open {
                for result in results {
                    self.state.control_plane.loading = false;
                    changed |= result.changed;
                    if let Some(catalog) = result.catalog {
                        pending_catalog = Some(catalog);
                    }
                    if result.error == Some(None) {
                        completed_activation = result.reconnect;
                    }
                    if let Some(error) = result.error {
                        self.state.control_plane.error = error;
                    }
                    self.state.control_plane.clamp();
                }
                jobs.poll();
            }
            changed
        };
        if let Some(catalog) = pending_catalog {
            self.apply_control_plane_catalog(catalog);
        }
        if let Some(target) = completed_activation {
            self.pending_client_reconnect =
                Some(crate::control_plane::ReconnectTarget::session_only(target));
            self.close_control_plane();
        }
        changed || control_plane_changed
    }

    fn run_local_control_plane_request(&mut self, request: ControlPlaneRequest) {
        match request {
            ControlPlaneRequest::Refresh => self.start_control_plane_discovery(),
            ControlPlaneRequest::Focus(ControlPlaneTarget::Workspace(workspace)) => {
                self.runtime_workspace_focus(
                    "tui.control_plane.workspace.focus",
                    workspace.workspace_id,
                );
                self.close_control_plane();
            }
            ControlPlaneRequest::Focus(ControlPlaneTarget::Agent(agent)) => {
                self.dispatch_runtime_mutation(
                    "tui.control_plane.agent.focus",
                    Method::AgentFocus(AgentTarget {
                        target: agent.pane_id,
                    }),
                );
                self.close_control_plane();
            }
            ControlPlaneRequest::Focus(ControlPlaneTarget::Candidate { candidate, .. }) => {
                self.runtime_workspace_create(
                    "tui.control_plane.workspace.create",
                    WorkspaceCreateParams {
                        cwd: Some(candidate.path),
                        focus: true,
                        label: Some(candidate.suggested_name),
                        env: Default::default(),
                    },
                );
                self.close_control_plane();
            }
            ControlPlaneRequest::CreateWorkspace { root } => {
                self.runtime_workspace_create(
                    "tui.control_plane.workspace.create",
                    WorkspaceCreateParams {
                        cwd: Some(root),
                        focus: true,
                        label: None,
                        env: Default::default(),
                    },
                );
                self.start_control_plane_discovery();
            }
            ControlPlaneRequest::Stop(ControlPlaneTarget::Workspace(workspace)) => {
                self.dispatch_runtime_mutation(
                    "tui.control_plane.workspace.stop",
                    Method::WorkspaceStop(WorkspaceTarget {
                        workspace_id: workspace.workspace_id,
                    }),
                );
            }
            ControlPlaneRequest::Stop(ControlPlaneTarget::Agent(agent)) => {
                self.dispatch_runtime_mutation(
                    "tui.control_plane.agent.stop",
                    Method::PaneClose(PaneTarget {
                        pane_id: agent.pane_id,
                    }),
                );
            }
            ControlPlaneRequest::DeleteWorkspace(workspace) => {
                self.runtime_workspace_close(
                    "tui.control_plane.workspace.close",
                    workspace.workspace_id,
                );
                self.start_control_plane_discovery();
            }
            ControlPlaneRequest::Pin(workspace, pinned) => {
                self.dispatch_runtime_mutation(
                    "tui.control_plane.workspace.pin",
                    if pinned {
                        Method::WorkspacePin(WorkspaceTarget {
                            workspace_id: workspace.workspace_id,
                        })
                    } else {
                        Method::WorkspaceUnpin(WorkspaceTarget {
                            workspace_id: workspace.workspace_id,
                        })
                    },
                );
            }
            ControlPlaneRequest::Extend(workspace) => {
                self.dispatch_runtime_mutation(
                    "tui.control_plane.workspace.extend",
                    Method::WorkspaceExtend(WorkspaceExtendParams {
                        workspace_id: workspace.workspace_id,
                        seconds: 3600,
                    }),
                );
            }
            ControlPlaneRequest::Collect(workspace) => {
                if let Err(error) = self.start_workspace_collection(
                    None,
                    None,
                    WorkspaceTarget {
                        workspace_id: workspace.workspace_id,
                    },
                    "manual_collect",
                ) {
                    self.state.control_plane.error = Some(error);
                }
            }
            _ => {
                self.state.control_plane.error = Some("action is unavailable in Find".into());
            }
        }
    }

    pub(crate) fn run_control_plane_request(&mut self) {
        let Some(request) = self.state.control_plane.request.take() else {
            return;
        };
        match request {
            ControlPlaneRequest::PreviewColor(id, value) => {
                if !crate::config::valid_color(&value) {
                    let error = format!("{} is not a valid color", id.spec().path);
                    self.state.control_plane.settings_input_error = Some(error.clone());
                    self.state.control_plane.error = Some(error);
                    return;
                }
                let color = crate::config::parse_color(&value);
                use crate::config::{ConfigSettingId, ThemeColorId};
                match id {
                    ConfigSettingId::UiAccent
                    | ConfigSettingId::ThemeColor(ThemeColorId::Accent) => {
                        self.state.palette.accent = color
                    }
                    ConfigSettingId::ThemeColor(ThemeColorId::PanelBg) => {
                        self.state.palette.panel_bg = color
                    }
                    ConfigSettingId::ThemeColor(ThemeColorId::Surface0) => {
                        self.state.palette.surface0 = color
                    }
                    ConfigSettingId::ThemeColor(ThemeColorId::Surface1) => {
                        self.state.palette.surface1 = color
                    }
                    ConfigSettingId::ThemeColor(ThemeColorId::SurfaceDim) => {
                        self.state.palette.surface_dim = color
                    }
                    ConfigSettingId::ThemeColor(ThemeColorId::Overlay0) => {
                        self.state.palette.overlay0 = color
                    }
                    ConfigSettingId::ThemeColor(ThemeColorId::Overlay1) => {
                        self.state.palette.overlay1 = color
                    }
                    ConfigSettingId::ThemeColor(ThemeColorId::Text) => {
                        self.state.palette.text = color
                    }
                    ConfigSettingId::ThemeColor(ThemeColorId::Subtext0) => {
                        self.state.palette.subtext0 = color
                    }
                    ConfigSettingId::ThemeColor(ThemeColorId::Mauve) => {
                        self.state.palette.mauve = color
                    }
                    ConfigSettingId::ThemeColor(ThemeColorId::Green) => {
                        self.state.palette.green = color
                    }
                    ConfigSettingId::ThemeColor(ThemeColorId::Yellow) => {
                        self.state.palette.yellow = color
                    }
                    ConfigSettingId::ThemeColor(ThemeColorId::Red) => {
                        self.state.palette.red = color
                    }
                    ConfigSettingId::ThemeColor(ThemeColorId::Blue) => {
                        self.state.palette.blue = color
                    }
                    ConfigSettingId::ThemeColor(ThemeColorId::Teal) => {
                        self.state.palette.teal = color
                    }
                    ConfigSettingId::ThemeColor(ThemeColorId::Peach) => {
                        self.state.palette.peach = color
                    }
                    _ => return,
                }
                self.state.control_plane.settings_input_error = None;
                self.state.control_plane.error = None;
                return;
            }
            ControlPlaneRequest::SaveConfigChange(change) => {
                if let Err(error) = crate::config::save_config_change(change) {
                    let error = error.to_string();
                    self.state.control_plane.error = Some(error.clone());
                    if self.state.control_plane.settings_input.is_some() {
                        self.state.control_plane.settings_input_error = Some(error);
                    }
                    return;
                }
                let report = self.apply_config_from_disk(false);
                if report.status != crate::config::ConfigReloadStatus::Applied {
                    let error = report.diagnostics.join("; ");
                    self.state.control_plane.error = Some(error.clone());
                    if self.state.control_plane.settings_input.is_some() {
                        self.state.control_plane.settings_input_error = Some(error);
                    }
                    return;
                }
                self.sync_control_plane_settings();
                self.state.control_plane.error = None;
                self.state.control_plane.restore_settings_parent();
                self.state.control_plane.axis_original_theme = None;
                self.state.control_plane.axis_original_palette = None;
                self.start_control_plane_discovery();
                if self.client_owned_control_plane {
                    self.pending_client_control_plane = Some(ClientControlPlaneOperation::Refresh);
                } else if let Some(jobs) = self.control_plane_jobs.as_mut() {
                    if let Err(error) =
                        jobs.submit(ControlPlaneOperation::Request(ControlPlaneRequest::Refresh))
                    {
                        self.state.control_plane.error = Some(error);
                    }
                } else {
                    self.state.control_plane.error = Some("control plane is unavailable".into());
                }
                return;
            }
            ControlPlaneRequest::ToggleSound => {
                let _ = self.save_sound(!self.state.sound_enabled());
                return;
            }
            ControlPlaneRequest::PreviewTheme(name) => {
                if let Some(mut palette) = crate::app::state::Palette::from_name(&name) {
                    if let Some(custom) = &self.state.theme_runtime.custom {
                        palette = palette.with_overrides(custom);
                    }
                    if let Some(accent) = &self.state.theme_runtime.legacy_accent {
                        palette.accent = crate::config::parse_color(accent);
                    }
                    self.state.palette = palette;
                    self.state.theme_name = name;
                }
                return;
            }
            ControlPlaneRequest::RestoreThemePreview { theme, palette } => {
                self.state.theme_name = theme;
                self.state.palette = palette;
                self.sync_control_plane_settings();
                return;
            }
            ControlPlaneRequest::SaveTheme(name) => {
                if self.save_theme(&name).is_ok() {
                    self.sync_control_plane_settings();
                    self.state.control_plane.restore_axis_parent();
                } else if let (Some(theme), Some(palette)) = (
                    self.state.control_plane.axis_original_theme.clone(),
                    self.state.control_plane.axis_original_palette.clone(),
                ) {
                    self.state.theme_name = theme.clone();
                    self.state.palette = palette;
                    self.state.control_plane.current_theme = Some(theme);
                    self.state.control_plane.current_palette = Some(self.state.palette.clone());
                    self.state.control_plane.error = Some("failed to save theme".into());
                }
                return;
            }
            ControlPlaneRequest::SaveSound(enabled) => {
                let _ = self.save_sound(enabled);
                self.sync_control_plane_settings();
                self.state.control_plane.restore_axis_parent();
                return;
            }
            ControlPlaneRequest::SaveToastDelivery(delivery) => {
                let _ = self.save_toast_delivery(delivery);
                self.sync_control_plane_settings();
                self.state.control_plane.restore_axis_parent();
                return;
            }
            ControlPlaneRequest::SavePaneLabels(enabled) => {
                let _ = self.save_agent_border_labels(enabled);
                self.sync_control_plane_settings();
                self.state.control_plane.restore_axis_parent();
                return;
            }
            ControlPlaneRequest::SaveRestoreSession(enabled) => {
                let _ = self.save_restore_session_on_start(enabled);
                self.sync_control_plane_settings();
                self.state.control_plane.restore_axis_parent();
                return;
            }
            ControlPlaneRequest::SaveExperiment(setting, enabled) => {
                let _ = match setting {
                    crate::app::state::ExperimentSetting::PaneHistory => {
                        self.save_pane_history_persistence(enabled)
                    }
                    crate::app::state::ExperimentSetting::SwitchAsciiInputSourceInPrefix => {
                        self.save_switch_ascii_input_source_in_prefix(enabled)
                    }
                };
                self.sync_control_plane_settings();
                self.state.control_plane.restore_axis_parent();
                return;
            }
            ControlPlaneRequest::InstallIntegration(target) => {
                match crate::integration::install_target(target) {
                    Ok(messages) => self.state.integration_install_messages.extend(messages),
                    Err(error) => self.state.control_plane.error = Some(error.to_string()),
                }
                self.refresh_integration_recommendations();
                self.sync_control_plane_settings();
                self.state.control_plane.restore_axis_parent();
                return;
            }
            ControlPlaneRequest::ReloadConfig => {
                let report = self.reload_config();
                if !report.diagnostics.is_empty() {
                    self.state.control_plane.error = Some(report.diagnostics.join("; "));
                }
                self.sync_control_plane_settings();
                self.state.control_plane.restore_axis_parent();
                return;
            }
            ControlPlaneRequest::WhatsNew => {
                if let Some(notes) = crate::release_notes::load_latest() {
                    self.state.release_notes = Some(crate::app::state::ReleaseNotesState {
                        version: notes.version,
                        body: notes.body,
                        scroll: 0,
                        preview: notes.preview,
                    });
                    self.state.mode = crate::app::state::Mode::ReleaseNotes;
                }
                return;
            }
            ControlPlaneRequest::Detach => {
                if self.state.detach_exits {
                    self.state.should_quit = true;
                } else {
                    self.state.detach_requested = true;
                }
                self.state.mode = crate::app::state::Mode::Terminal;
                return;
            }
            _ => {}
        }
        if let ControlPlaneRequest::DeleteConnection(connection) = &request {
            match crate::config::delete_remote_connection(connection) {
                Ok(()) => {
                    self.apply_config_from_disk(false);
                    self.state.control_plane.error = None;
                    self.state.control_plane.request = Some(ControlPlaneRequest::Refresh);
                }
                Err(error) => self.state.control_plane.error = Some(error),
            }
            return;
        }
        // Contextual control-plane request (no runtime target): always runs against
        // the currently attached session's local runtime, then re-seeds rows.
        if is_contextual_control_plane_request(&request) {
            self.run_local_control_plane_request(request);
            self.seed_local_control_plane();
            return;
        }
        // A fresh foreign workspace can reconnect this client directly to its exact
        // runtime workspace. Re-find the complete identity and authority before acting.
        if let ControlPlaneRequest::Focus(ControlPlaneTarget::Workspace(workspace)) = &request {
            let target_session = SessionRef {
                connection: workspace.connection.clone(),
                session: workspace.session.clone(),
            };
            if self.state.control_plane.current_session.is_some()
                && self.state.control_plane.current_session.as_ref() != Some(&target_session)
            {
                let reconnectable = workspace.validate().is_ok()
                    && self
                        .state
                        .control_plane
                        .catalog
                        .workspaces
                        .iter()
                        .any(|candidate| {
                            candidate.id == *workspace
                                && candidate.actions.focus
                                && candidate.freshness
                                    == crate::control_plane_read::Freshness::Fresh
                        });
                if !reconnectable {
                    self.state.control_plane.error =
                        Some("workspace is unavailable; refresh and try again".into());
                    return;
                }
                let target = ReconnectTarget {
                    session: target_session,
                    workspace_id: Some(workspace.workspace_id.clone()),
                };
                if target.validate().is_err() {
                    self.state.control_plane.error = Some("workspace target is invalid".into());
                    return;
                }
                self.pending_client_reconnect = Some(target);
                self.state.control_plane.error = None;
                self.close_control_plane();
                return;
            }
        }
        // Target-bearing control-plane request: only execute against the local runtime
        // when the target session matches the currently attached session. A
        // non-current target must not mutate the wrong runtime and must not fall
        // through to the Sessions executor or client-owned path.
        if let Some(target_session) = control_plane_request_target_session(&request) {
            if self.state.control_plane.current_session.as_ref() == Some(&target_session) {
                self.run_local_control_plane_request(request);
                return;
            }
            self.state.control_plane.error = Some(format!(
                "action targets {}:{}; switch to that session first",
                target_session.connection, target_session.session
            ));
            return;
        }
        if matches!(&request, ControlPlaneRequest::Refresh) {
            self.start_control_plane_discovery();
        }
        let request = match request {
            ControlPlaneRequest::Focus(ControlPlaneTarget::Session(session)) => {
                match self
                    .state
                    .control_plane
                    .catalog
                    .sessions
                    .iter()
                    .find(|candidate| candidate.id == session && !candidate.running)
                {
                    Some(candidate)
                        if candidate.actions.focus
                            && !candidate.root_conflict
                            && candidate.freshness
                                == crate::control_plane_read::Freshness::Fresh =>
                    {
                        ControlPlaneRequest::StartSession(session)
                    }
                    Some(_) => {
                        self.state.control_plane.error = Some(
                            "session cannot be started; refresh and resolve its root conflict"
                                .into(),
                        );
                        return;
                    }
                    None => ControlPlaneRequest::Focus(ControlPlaneTarget::Session(session)),
                }
            }
            request => request,
        };
        if self.client_owned_control_plane {
            self.run_client_owned_control_plane_request(request);
            return;
        }
        match request {
            ControlPlaneRequest::Focus(ControlPlaneTarget::Connection(connection)) => {
                if let Some(target) = crate::control_plane_read::select_catalog_session(
                    &connection,
                    &self.state.control_plane.catalog.sessions,
                ) {
                    self.pending_client_reconnect =
                        Some(crate::control_plane::ReconnectTarget::session_only(target));
                    self.state.control_plane.error = None;
                    self.close_control_plane();
                } else {
                    self.submit_control_plane_operation(
                        ControlPlaneOperation::ActivateConnection { connection },
                    );
                }
            }
            ControlPlaneRequest::Focus(ControlPlaneTarget::Session(session)) => {
                self.pending_client_reconnect =
                    Some(crate::control_plane::ReconnectTarget::session_only(session));
                self.state.control_plane.error = None;
                self.close_control_plane();
            }
            ControlPlaneRequest::Focus(ControlPlaneTarget::SessionDirectory {
                connection,
                suggested_name,
                root,
            }) => self.submit_control_plane_request(ControlPlaneRequest::CreateSession {
                connection,
                session: suggested_name,
                root: Some(root),
            }),
            ControlPlaneRequest::CreateConnection {
                name,
                transport,
                target,
                propagate_keybindings,
            } => self.create_connection(name, transport, target, propagate_keybindings),
            ControlPlaneRequest::Retry => {
                if let Some(target) = self.state.control_plane.reconnect_retry_target.clone() {
                    self.pending_client_reconnect = Some(target);
                    self.state.control_plane.error = None;
                    self.close_control_plane();
                } else {
                    self.submit_control_plane_request(ControlPlaneRequest::Retry);
                }
            }
            request => self.submit_control_plane_request(request),
        }
    }

    fn run_client_owned_control_plane_request(&mut self, request: ControlPlaneRequest) {
        let operation = match request {
            ControlPlaneRequest::Focus(ControlPlaneTarget::Connection(connection)) => {
                ClientControlPlaneOperation::DefaultSession { connection }
            }
            ControlPlaneRequest::Focus(ControlPlaneTarget::Session(session)) => {
                self.pending_client_reconnect =
                    Some(crate::control_plane::ReconnectTarget::session_only(session));
                self.close_control_plane();
                return;
            }
            ControlPlaneRequest::StartSession(session) => {
                ClientControlPlaneOperation::StartSession(session)
            }
            ControlPlaneRequest::Focus(ControlPlaneTarget::SessionDirectory {
                connection,
                suggested_name,
                root,
            }) => ClientControlPlaneOperation::CreateSession {
                connection,
                session: suggested_name,
                root: Some(root),
            },
            ControlPlaneRequest::CreateConnection {
                name,
                transport,
                target,
                propagate_keybindings,
            } => {
                self.state.control_plane.pending_connection_input =
                    Some(crate::app::control_plane::ConnectionInput {
                        name: name.clone(),
                        transport,
                        target: target.clone(),
                        propagate_keybindings,
                        field: crate::app::control_plane::ConnectionInputField::Target,
                    });
                ClientControlPlaneOperation::AddConnection {
                    name,
                    transport,
                    target,
                    propagate_keybindings,
                }
            }
            ControlPlaneRequest::CreateSession {
                connection,
                session,
                root,
            } => ClientControlPlaneOperation::CreateSession {
                connection,
                session,
                root,
            },
            ControlPlaneRequest::Stop(ControlPlaneTarget::Session(session)) => {
                ClientControlPlaneOperation::StopSession(session)
            }
            ControlPlaneRequest::ResetSession(session) => {
                let reconnect = self.state.control_plane.current_session.as_ref() == Some(&session);
                ClientControlPlaneOperation::ResetSession { session, reconnect }
            }
            ControlPlaneRequest::DeleteSession(session) => {
                ClientControlPlaneOperation::DeleteSession(session)
            }
            ControlPlaneRequest::Refresh => ClientControlPlaneOperation::Refresh,
            ControlPlaneRequest::Retry => {
                if let Some(target) = self.state.control_plane.reconnect_retry_target.clone() {
                    self.pending_client_reconnect = Some(target);
                    self.close_control_plane();
                    return;
                }
                ClientControlPlaneOperation::Refresh
            }
            _ => {
                self.state.control_plane.error = Some("action is unavailable in Sessions".into());
                return;
            }
        };
        self.state.control_plane.loading = true;
        self.pending_client_control_plane = Some(operation);
    }

    fn create_connection(
        &mut self,
        name: String,
        transport: crate::control_plane::RemoteTransport,
        target: String,
        propagate_keybindings: bool,
    ) {
        match crate::config::create_remote_connection(
            &name,
            transport,
            &target,
            propagate_keybindings,
            false,
        ) {
            Ok(()) => {
                self.apply_config_from_disk(false);
                self.state.control_plane.current_connection = Some(name);
                self.state.control_plane.error = None;
                self.state.control_plane.loading = true;
                self.submit_control_plane_request(ControlPlaneRequest::Refresh);
            }
            Err(error) => {
                self.state.control_plane.connection_input =
                    Some(crate::app::control_plane::ConnectionInput {
                        name,
                        target,
                        transport,
                        propagate_keybindings,
                        field: crate::app::control_plane::ConnectionInputField::Target,
                    });
                self.state.control_plane.error = Some(error);
            }
        }
    }

    fn submit_control_plane_operation(&mut self, operation: ControlPlaneOperation) {
        if let Some(jobs) = self.control_plane_jobs.as_mut() {
            if let Err(error) = jobs.submit(operation) {
                self.state.control_plane.error = Some(error);
            }
        } else {
            self.state.control_plane.error = Some("control plane is unavailable".into());
        }
    }

    fn submit_control_plane_request(&mut self, request: ControlPlaneRequest) {
        self.submit_control_plane_operation(ControlPlaneOperation::Request(request));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;

    use super::*;
    use crate::config::Config;

    struct BlockingExecutor {
        started: mpsc::SyncSender<()>,
        gate: Arc<(Mutex<bool>, Condvar)>,
        output: Option<ControlPlaneJobResult>,
    }

    impl ControlPlaneJobExecutor for BlockingExecutor {
        fn execute(&mut self, _operation: ControlPlaneOperation) -> ControlPlaneJobResult {
            let _ = self.started.send(());
            let (lock, wake) = &*self.gate;
            let mut released = lock.lock().expect("gate lock");
            while !*released {
                released = wake.wait(released).expect("gate wait");
            }
            self.output.take().unwrap_or_else(|| ControlPlaneJobResult {
                generation: 0,
                kind: ControlPlaneResultKind::Snapshot,
                changed: true,
                catalog: Some(ControlPlaneCatalog::default()),
                reconnect: None,
                error: Some(None),
            })
        }
    }

    fn test_app() -> App {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        App::new(
            &Config::default(),
            true,
            None,
            api_rx,
            crate::api::EventHub::default(),
        )
    }

    #[tokio::test]
    // The process-global config environment must remain locked while async key dispatch reloads it.
    #[allow(clippy::await_holding_lock)]
    async fn saved_palette_binding_reloads_dispatch_and_opens_exact_query() {
        let _env_guard = crate::config::test_config_env_lock().lock().unwrap();
        let dir = std::env::temp_dir().join(format!(
            "axis-command-palette-binding-save-{}",
            std::process::id()
        ));
        let path = dir.join("config.toml");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &path,
            "[keys.command_palette]\n\"\" = \"\"\n\"list\" = [\"prefix+alt+l\", \"ctrl+alt+l\"]\n\"@\" = \"prefix+u\"\n",
        )
        .unwrap();
        unsafe { std::env::set_var(crate::config::CONFIG_PATH_ENV_VAR, &path) };

        let mut app = test_app();
        app.state.control_plane.request = Some(ControlPlaneRequest::SaveConfigChange(
            crate::config::ConfigChange::CommandPaletteBinding {
                original_query: Some("@".into()),
                query: "@".into(),
                value: Some(crate::config::BindingConfig::one("prefix+y")),
            },
        ));
        app.run_control_plane_request();

        let row = app
            .state
            .control_plane
            .command_palette_bindings
            .iter()
            .find(|binding| binding.query == "@")
            .unwrap();
        assert!(row.user_configured);
        assert_eq!(row.current, crate::config::BindingConfig::one("prefix+y"));
        assert_eq!(row.effective, crate::config::BindingConfig::one("prefix+y"));
        let disabled = app
            .state
            .control_plane
            .command_palette_bindings
            .iter()
            .find(|binding| binding.query.is_empty())
            .unwrap();
        assert!(disabled.user_configured);
        assert_eq!(disabled.current, crate::config::BindingConfig::empty());
        assert_eq!(disabled.effective, crate::config::BindingConfig::empty());
        let list = app
            .state
            .control_plane
            .command_palette_bindings
            .iter()
            .find(|binding| binding.query == "list")
            .unwrap();
        assert_eq!(
            list.current,
            crate::config::BindingConfig::Many(vec!["prefix+alt+l".into(), "ctrl+alt+l".into()])
        );
        let builtin = app
            .state
            .control_plane
            .command_palette_bindings
            .iter()
            .find(|binding| binding.query == ":")
            .unwrap();
        assert!(!builtin.user_configured);
        assert_eq!(
            builtin.current,
            crate::config::BindingConfig::one("prefix+s")
        );

        app.state.mode = Mode::Terminal;
        app.handle_key(crate::input::TerminalKey::new(
            app.state.prefix_code,
            app.state.prefix_mods,
        ))
        .await;
        app.handle_key(crate::input::TerminalKey::new(
            crossterm::event::KeyCode::Char('y'),
            crossterm::event::KeyModifiers::empty(),
        ))
        .await;
        assert_eq!(app.state.mode, Mode::ControlPlane);
        assert_eq!(app.state.control_plane.query, "@");

        unsafe { std::env::remove_var(crate::config::CONFIG_PATH_ENV_VAR) };
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn production_settings_sync_loads_config_and_reports_runtime_effective_values() {
        let _env_guard = crate::config::test_config_env_lock().lock().unwrap();
        let path = std::env::temp_dir().join(format!(
            "axis-control-plane-settings-sync-{}.toml",
            std::process::id()
        ));
        let root = std::env::temp_dir().join(format!(
            "axis-control-plane-settings-root-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            &path,
            format!(
                r#"
[theme]
name = "configured-theme"

[discovery.sessions]
roots = ["{}"]
max_depth = 2

[discovery.workspaces]
roots = ["{}"]
max_depth = 3

[ui.command_palette]
search_order = ["axis", "commands", "connections", "sessions", "live_activity", "workspaces"]

[ui.right_sidebar]
enabled = true
components = ["explorer"]
"#,
                root.display(),
                root.display()
            ),
        )
        .unwrap();
        unsafe { std::env::set_var(crate::config::CONFIG_PATH_ENV_VAR, &path) };

        let mut app = test_app();
        app.state.theme_name = "runtime-theme".into();
        app.state.right_sidebar = crate::config::UiSectionConfig::new(false, Vec::new());
        app.sync_control_plane_settings();

        assert_eq!(
            app.state.control_plane.current_session_roots,
            [root.display().to_string()]
        );
        assert_eq!(app.state.control_plane.current_workspace_max_depth, 3);
        assert_eq!(
            app.state.control_plane.search_order[0],
            crate::config::CommandPaletteSearchGroup::Axis
        );
        let rows = app
            .state
            .control_plane
            .settings_rows(crate::app::control_plane::SettingsPage::Root, "configured");
        let theme = rows
            .iter()
            .find(|row| row.label == "Theme")
            .expect("configured theme is searchable");
        assert!(theme.status.contains("current configured-theme"));
        assert!(theme.status.contains("effective runtime-theme"));
        let rows = app.state.control_plane.settings_rows(
            crate::app::control_plane::SettingsPage::Root,
            "right sidebar components",
        );
        let right = rows
            .iter()
            .find(|row| row.label == "Right sidebar components")
            .expect("configured right sidebar row is rendered");
        let status = right.status.to_lowercase();
        assert!(status.contains("current explorer"));
        assert!(status.contains("effective empty"), "{status}");

        unsafe { std::env::remove_var(crate::config::CONFIG_PATH_ENV_VAR) };
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_dir(root);
    }

    #[test]
    fn theme_save_failure_restores_preview_and_keeps_child_open() {
        let _env_guard = crate::config::test_config_env_lock().lock().unwrap();
        let config_dir =
            std::env::temp_dir().join(format!("axis-theme-save-failure-{}", std::process::id()));
        std::fs::create_dir_all(&config_dir).unwrap();
        unsafe {
            std::env::set_var(crate::config::CONFIG_PATH_ENV_VAR, &config_dir);
        }

        let mut app = test_app();
        let original_theme = app.state.theme_name.clone();
        let original_palette = app.state.palette.clone();
        app.state.control_plane.axis_child =
            Some(crate::app::control_plane::AxisChildState::Theme(0));
        app.state.control_plane.axis_original_theme = Some(original_theme.clone());
        app.state.control_plane.axis_original_palette = Some(original_palette.clone());
        app.state.theme_name = "dracula".into();
        app.state.palette = crate::app::state::Palette::from_name("dracula").unwrap();
        app.state.control_plane.request = Some(ControlPlaneRequest::SaveTheme("dracula".into()));

        app.run_control_plane_request();

        assert_eq!(app.state.theme_name, original_theme);
        assert_eq!(app.state.palette, original_palette);
        assert!(app.state.control_plane.axis_child.is_some());
        assert_eq!(
            app.state.control_plane.error.as_deref(),
            Some("failed to save theme")
        );
        unsafe {
            std::env::remove_var(crate::config::CONFIG_PATH_ENV_VAR);
        }
        let _ = std::fs::remove_dir_all(config_dir);
    }

    #[test]
    fn failed_typed_config_save_retains_editor_draft_and_error() {
        use crate::app::control_plane::{AxisChildState, SettingsDraft, SettingsPage};
        use crate::config::{ConfigChange, ConfigSettingId, ConfigSettingValue};

        let _env_guard = crate::config::test_config_env_lock().lock().unwrap();
        let path =
            std::env::temp_dir().join(format!("axis-typed-save-failure-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        unsafe { std::env::set_var(crate::config::CONFIG_PATH_ENV_VAR, &path) };

        let mut app = test_app();
        app.state.control_plane.axis_child = Some(AxisChildState::Settings(SettingsPage::Setting(
            ConfigSettingId::ThemeName,
        )));
        app.state.control_plane.settings_draft = Some(SettingsDraft::SearchOrder(
            crate::config::CommandPaletteSearchGroup::ALL.to_vec(),
        ));
        app.state.control_plane.request = Some(ControlPlaneRequest::SaveConfigChange(
            ConfigChange::Setting {
                id: ConfigSettingId::ThemeName,
                value: ConfigSettingValue::OptionalText(Some("dracula".into())),
            },
        ));

        app.run_control_plane_request();

        assert!(matches!(
            app.state.control_plane.axis_child,
            Some(AxisChildState::Settings(SettingsPage::Setting(_)))
        ));
        assert!(app.state.control_plane.settings_draft.is_some());
        assert!(app.state.control_plane.error.is_some());
        unsafe { std::env::remove_var(crate::config::CONFIG_PATH_ENV_VAR) };
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn failed_scalar_config_save_retains_input() {
        use crate::app::control_plane::{SettingsInput, SettingsInputKind, SettingsKey};
        use crate::config::ConfigChange;

        let _env_guard = crate::config::test_config_env_lock().lock().unwrap();
        let path =
            std::env::temp_dir().join(format!("axis-scalar-save-failure-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        unsafe { std::env::set_var(crate::config::CONFIG_PATH_ENV_VAR, &path) };

        let mut app = test_app();
        app.state.control_plane.settings_input = Some(SettingsInput {
            kind: SettingsInputKind::MaxDepth(SettingsKey::WorkspaceMaxDepth),
            value: "4".into(),
        });
        app.state.control_plane.request = Some(ControlPlaneRequest::SaveConfigChange(
            ConfigChange::DiscoveryWorkspaceMaxDepth(4),
        ));

        app.run_control_plane_request();

        assert!(app.state.control_plane.settings_input.is_some());
        assert!(app.state.control_plane.settings_input_error.is_some());
        assert!(app.state.control_plane.error.is_some());
        unsafe { std::env::remove_var(crate::config::CONFIG_PATH_ENV_VAR) };
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn successful_discovery_save_reloads_restores_and_refreshes() {
        use crate::app::control_plane::{AxisChildState, SettingsDraft, SettingsKey, SettingsPage};
        use crate::config::ConfigChange;

        let _env_guard = crate::config::test_config_env_lock().lock().unwrap();
        let path = std::env::temp_dir().join(format!(
            "axis-discovery-save-success-{}.toml",
            std::process::id()
        ));
        std::fs::write(&path, "").unwrap();
        unsafe { std::env::set_var(crate::config::CONFIG_PATH_ENV_VAR, &path) };

        let mut app = test_app();
        app.client_owned_control_plane = true;
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.axis_child = Some(AxisChildState::Settings(SettingsPage::Roots(
            SettingsKey::WorkspaceRoots,
        )));
        app.state.control_plane.settings_draft = Some(SettingsDraft::Roots {
            key: SettingsKey::WorkspaceRoots,
            values: vec!["~/src".into()],
        });
        app.state.control_plane.request = Some(ControlPlaneRequest::SaveConfigChange(
            ConfigChange::DiscoveryWorkspaceMaxDepth(4),
        ));

        app.run_control_plane_request();

        assert_eq!(app.state.control_plane_max_depth, 4);
        assert!(app.state.control_plane.axis_child.is_none());
        assert!(app.state.control_plane.settings_draft.is_none());
        assert!(app.state.control_plane.loading);
        assert_eq!(
            app.pending_client_control_plane,
            Some(ClientControlPlaneOperation::Refresh)
        );
        unsafe { std::env::remove_var(crate::config::CONFIG_PATH_ENV_VAR) };
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn color_preview_changes_only_live_palette_without_writing_config() {
        use crate::config::{ConfigSettingId, ThemeColorId};

        let _env_guard = crate::config::test_config_env_lock().lock().unwrap();
        let path =
            std::env::temp_dir().join(format!("axis-color-preview-{}.toml", std::process::id()));
        std::fs::write(&path, "[theme]\nname = \"default\"\n").unwrap();
        unsafe { std::env::set_var(crate::config::CONFIG_PATH_ENV_VAR, &path) };

        let mut app = test_app();
        let before = std::fs::read_to_string(&path).unwrap();
        app.state.control_plane.request = Some(ControlPlaneRequest::PreviewColor(
            ConfigSettingId::ThemeColor(ThemeColorId::Red),
            "#123456".into(),
        ));

        app.run_control_plane_request();

        assert_eq!(
            app.state.palette.red,
            ratatui::style::Color::Rgb(0x12, 0x34, 0x56)
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        unsafe { std::env::remove_var(crate::config::CONFIG_PATH_ENV_VAR) };
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn session_reset_reconnects_only_when_resetting_current_session() {
        let mut app = test_app();
        let current = SessionRef {
            connection: "local".into(),
            session: "default".into(),
        };
        app.state.control_plane.current_session = Some(current.clone());

        app.run_client_owned_control_plane_request(ControlPlaneRequest::ResetSession(
            current.clone(),
        ));
        assert_eq!(
            app.pending_client_control_plane,
            Some(ClientControlPlaneOperation::ResetSession {
                session: current,
                reconnect: true,
            })
        );

        let other = SessionRef {
            connection: "local".into(),
            session: "other".into(),
        };
        app.run_client_owned_control_plane_request(ControlPlaneRequest::ResetSession(
            other.clone(),
        ));
        assert_eq!(
            app.pending_client_control_plane,
            Some(ClientControlPlaneOperation::ResetSession {
                session: other,
                reconnect: false,
            })
        );
    }

    #[test]
    fn control_plane_discovers_from_session_root_and_excludes_open_paths() {
        let root = std::env::temp_dir().join(format!(
            "axis-control-plane-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let open = root.join("open");
        let available = root.join("available/deep");
        std::fs::create_dir_all(&open).unwrap();
        std::fs::create_dir_all(&available).unwrap();

        let mut app = test_app();
        app.state.workspaces = vec![
            crate::workspace::Workspace::test_new("root"),
            crate::workspace::Workspace::test_new("open"),
        ];
        app.state.workspaces[0].identity_cwd = root.join("workspace");
        std::fs::create_dir_all(&app.state.workspaces[0].identity_cwd).unwrap();
        app.state.workspaces[1].identity_cwd = open.clone();
        app.state.session_root = root.clone();
        app.state.workspace_discovery_roots = vec![root.clone()];
        app.state.active = Some(0);
        app.state.mode = Mode::ControlPlane;
        app.start_control_plane_discovery();
        assert!(app.state.control_plane.loading);
        while !app.poll_control_plane_discovery() {
            std::thread::sleep(Duration::from_millis(10));
        }

        assert!(!app.state.control_plane.loading);
        let paths = app
            .state
            .control_plane
            .candidates
            .iter()
            .map(|candidate| candidate.path.as_str())
            .collect::<Vec<_>>();
        assert!(!paths.contains(&root.to_string_lossy().as_ref()));
        assert!(!paths.contains(&open.to_string_lossy().as_ref()));
        assert!(paths.contains(&available.to_string_lossy().as_ref()));
        std::fs::remove_dir_all(root).unwrap();
    }

    fn release(gate: &Arc<(Mutex<bool>, Condvar)>) {
        let (lock, wake) = &**gate;
        *lock.lock().expect("gate lock") = true;
        wake.notify_all();
    }

    struct RecordingExecutor {
        operations: mpsc::SyncSender<String>,
        gate: Arc<(Mutex<bool>, Condvar)>,
        first: bool,
    }

    impl ControlPlaneJobExecutor for RecordingExecutor {
        fn execute(&mut self, operation: ControlPlaneOperation) -> ControlPlaneJobResult {
            let label = match operation {
                ControlPlaneOperation::Open => "open".into(),
                ControlPlaneOperation::Close => "close".into(),
                ControlPlaneOperation::ActivateConnection { .. } => "activation".into(),
                ControlPlaneOperation::Poll => "poll".into(),
                ControlPlaneOperation::Request(ControlPlaneRequest::Refresh) => "refresh".into(),
                ControlPlaneOperation::Request(ControlPlaneRequest::CreateWorkspace { root }) => {
                    root
                }
                ControlPlaneOperation::Request(_) => "mutation".into(),
            };
            let _ = self.operations.try_send(label.clone());
            if self.first {
                self.first = false;
                let (lock, wake) = &*self.gate;
                let mut released = lock.lock().expect("gate lock");
                while !*released {
                    released = wake.wait(released).expect("gate wait");
                }
            }
            let mut result = ControlPlaneJobResult::unchanged(0);
            if label == "first" {
                result.error = Some(Some("first failed".into()));
            } else if label == "second" {
                result.error = Some(None);
            }
            result
        }
    }

    fn create_workspace(root: &str) -> ControlPlaneOperation {
        ControlPlaneOperation::Request(ControlPlaneRequest::CreateWorkspace { root: root.into() })
    }

    struct BlockingMutationExecutor {
        started: mpsc::SyncSender<()>,
        gate: Arc<(Mutex<bool>, Condvar)>,
    }

    impl ControlPlaneJobExecutor for BlockingMutationExecutor {
        fn execute(&mut self, operation: ControlPlaneOperation) -> ControlPlaneJobResult {
            if operation_kind(&operation) == ControlPlaneResultKind::Mutation {
                let _ = self.started.send(());
                let (lock, wake) = &*self.gate;
                let mut released = lock.lock().expect("gate lock");
                while !*released {
                    released = wake.wait(released).expect("gate wait");
                }
            }
            let mut result = ControlPlaneJobResult::unchanged(0);
            result.error = Some(None);
            result
        }
    }

    struct PanicOnceExecutor {
        attempts: Arc<std::sync::atomic::AtomicUsize>,
        completed: mpsc::SyncSender<()>,
    }

    impl ControlPlaneJobExecutor for PanicOnceExecutor {
        fn execute(&mut self, _operation: ControlPlaneOperation) -> ControlPlaneJobResult {
            if self
                .attempts
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                == 0
            {
                panic!("injected control-plane panic");
            }
            let _ = self.completed.send(());
            ControlPlaneJobResult::unchanged(0)
        }
    }

    struct StallOnceExecutor {
        attempt: usize,
        gate: Arc<(Mutex<bool>, Condvar)>,
        started: mpsc::SyncSender<usize>,
        completed: mpsc::SyncSender<usize>,
    }

    impl ControlPlaneJobExecutor for StallOnceExecutor {
        fn execute(&mut self, _operation: ControlPlaneOperation) -> ControlPlaneJobResult {
            let _ = self.started.send(self.attempt);
            if self.attempt == 0 {
                let (lock, wake) = &*self.gate;
                let mut released = lock.lock().expect("gate lock");
                while !*released {
                    released = wake.wait(released).expect("gate wait");
                }
            }
            let _ = self.completed.send(self.attempt);
            ControlPlaneJobResult::unchanged(0)
        }
    }

    #[test]
    fn sessions_jobs_ignore_an_unresponsive_runtime_socket() {
        let _env_guard = crate::config::test_config_env_lock().lock().unwrap();
        let previous_config_home = std::env::var_os("XDG_CONFIG_HOME");
        let previous_socket = std::env::var_os(crate::api::SOCKET_PATH_ENV_VAR);
        let temp = std::env::temp_dir().join(format!(
            "axis-sessions-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        unsafe {
            std::env::set_var("XDG_CONFIG_HOME", &temp);
        }
        let socket = crate::session::api_socket_path_for(None);
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        let unresponsive_runtime = crate::ipc::bind_local_listener(&socket).unwrap();
        unsafe {
            std::env::set_var(crate::api::SOCKET_PATH_ENV_VAR, &socket);
        }

        let client = ControlPlaneClient::new(
            crate::connection::ConnectionService::from_config(&Config::default()).unwrap(),
        );
        let (done_tx, done_rx) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut executor = RealControlPlaneJobExecutor::new(client);
            let results = [
                executor.execute(ControlPlaneOperation::Open),
                executor.execute(ControlPlaneOperation::Poll),
                executor.execute(ControlPlaneOperation::Request(ControlPlaneRequest::Refresh)),
                executor.execute(create_workspace("must-stay-in-control-plane")),
            ];
            let _ = done_tx.send(results);
        });
        let results = done_rx.recv_timeout(Duration::from_secs(2));
        drop(unresponsive_runtime);

        match previous_config_home {
            Some(value) => unsafe { std::env::set_var("XDG_CONFIG_HOME", value) },
            None => unsafe { std::env::remove_var("XDG_CONFIG_HOME") },
        }
        match previous_socket {
            Some(value) => unsafe { std::env::set_var(crate::api::SOCKET_PATH_ENV_VAR, value) },
            None => unsafe { std::env::remove_var(crate::api::SOCKET_PATH_ENV_VAR) },
        }
        let _ = std::fs::remove_dir_all(temp);

        let results = results.expect("Sessions jobs must not query or subscribe to runtime APIs");
        assert!(results.iter().all(|result| {
            result
                .catalog
                .as_ref()
                .is_some_and(|catalog| catalog.workspaces.is_empty() && catalog.agents.is_empty())
        }));
        assert_eq!(
            results[3].error.as_ref().and_then(|error| error.as_deref()),
            Some("action is unavailable in Sessions")
        );
    }

    #[test]
    fn sessions_open_and_timer_poll_do_not_wait_for_slow_job() {
        let mut app = test_app();
        let (started_tx, started_rx) = mpsc::sync_channel(1);
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        app.control_plane_jobs = Some(ControlPlaneJobs::with_executor(BlockingExecutor {
            started: started_tx,
            gate: Arc::clone(&gate),
            output: None,
        }));

        app.open_control_plane("");
        assert_eq!(app.state.mode, Mode::ControlPlane);
        started_rx.recv().expect("job started");
        let started = Instant::now();
        let _ = app.poll_control_plane_jobs();
        assert!(started.elapsed() < Duration::from_millis(100));
        assert!(app
            .control_plane_jobs
            .as_ref()
            .is_some_and(|jobs| jobs.busy));

        release(&gate);
    }

    #[test]
    fn headless_escape_closes_control_plane_without_waiting_for_worker() {
        let mut app = test_app();
        let (started_tx, started_rx) = mpsc::sync_channel(1);
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        app.control_plane_jobs = Some(ControlPlaneJobs::with_executor(BlockingExecutor {
            started: started_tx,
            gate: Arc::clone(&gate),
            output: None,
        }));
        app.open_control_plane("");
        started_rx.recv().expect("open started");

        let started = std::time::Instant::now();
        // Esc closes the palette directly while search remains the typing target.
        app.handle_non_terminal_key_headless(crate::input::TerminalKey::new(
            crossterm::event::KeyCode::Esc,
            crossterm::event::KeyModifiers::NONE,
        ));

        assert!(started.elapsed() < Duration::from_millis(100));
        assert_eq!(app.state.mode, Mode::Terminal);
        let jobs = app.control_plane_jobs.as_ref().unwrap();
        assert_eq!(jobs.generation, 2);
        assert!(jobs
            .pending
            .iter()
            .any(|job| matches!(job.operation, ControlPlaneOperation::Close)));
        release(&gate);
    }

    #[test]
    fn queued_mutation_is_cancelled_on_close_and_reported_after_reopen() {
        let (operations_tx, operations_rx) = mpsc::sync_channel(8);
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let mut app = test_app();
        app.control_plane_jobs = Some(ControlPlaneJobs::with_executor(RecordingExecutor {
            operations: operations_tx,
            gate: Arc::clone(&gate),
            first: true,
        }));

        app.open_control_plane("");
        assert_eq!(operations_rx.recv().unwrap(), "open");
        app.submit_control_plane_request(ControlPlaneRequest::CreateWorkspace {
            root: "must-not-run".into(),
        });
        app.close_control_plane();
        app.open_control_plane("");

        assert!(app.poll_control_plane_jobs());
        assert!(app
            .state
            .control_plane
            .error
            .as_deref()
            .is_some_and(|error| error.contains("cancelled")));
        assert!(operations_rx
            .try_iter()
            .all(|operation| operation != "must-not-run"));
        release(&gate);
    }

    #[test]
    fn in_flight_mutation_result_is_reported_after_reopen() {
        let (started_tx, started_rx) = mpsc::sync_channel(1);
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let mut app = test_app();
        app.control_plane_jobs = Some(ControlPlaneJobs::with_executor(BlockingMutationExecutor {
            started: started_tx,
            gate: Arc::clone(&gate),
        }));
        app.open_control_plane("");
        while app.control_plane_jobs.as_ref().unwrap().busy {
            app.control_plane_jobs.as_mut().unwrap().drain(true);
            std::thread::yield_now();
        }

        app.submit_control_plane_request(ControlPlaneRequest::CreateWorkspace {
            root: "second".into(),
        });
        started_rx.recv().unwrap();
        app.close_control_plane();
        app.open_control_plane("");
        release(&gate);
        let deadline = Instant::now() + Duration::from_secs(1);
        while app.state.control_plane.error.is_none() && Instant::now() < deadline {
            app.poll_control_plane_jobs();
            std::thread::yield_now();
        }

        assert!(app
            .state
            .control_plane
            .error
            .as_deref()
            .is_some_and(|error| error.contains("completed after the view closed")));
    }

    #[test]
    fn panic_result_is_visible_and_next_crud_runs() {
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (completed_tx, completed_rx) = mpsc::sync_channel(1);
        let mut jobs = ControlPlaneJobs::with_factory(CONTROL_PLANE_WORKER_TIMEOUT, {
            let attempts = Arc::clone(&attempts);
            move || {
                Box::new(PanicOnceExecutor {
                    attempts: Arc::clone(&attempts),
                    completed: completed_tx.clone(),
                })
            }
        });
        jobs.submit(create_workspace("panic")).unwrap();
        jobs.submit(create_workspace("next")).unwrap();

        let deadline = Instant::now() + Duration::from_secs(1);
        let mut errors = Vec::new();
        while completed_rx.try_recv().is_err() && Instant::now() < deadline {
            errors.extend(
                jobs.drain(true)
                    .into_iter()
                    .filter_map(|result| result.error),
            );
            std::thread::yield_now();
        }

        assert!(errors.iter().any(|error| error
            .as_deref()
            .is_some_and(|error| error.contains("panicked"))));
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    fn stalled_worker_is_bounded_and_replaced_for_future_crud() {
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let (started_tx, started_rx) = mpsc::sync_channel(4);
        let (completed_tx, completed_rx) = mpsc::sync_channel(4);
        let mut jobs = ControlPlaneJobs::with_factory(Duration::from_millis(20), {
            let attempts = Arc::clone(&attempts);
            let gate = Arc::clone(&gate);
            move || {
                Box::new(StallOnceExecutor {
                    attempt: attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst),
                    gate: Arc::clone(&gate),
                    started: started_tx.clone(),
                    completed: completed_tx.clone(),
                })
            }
        });
        jobs.submit(create_workspace("stalled")).unwrap();
        assert_eq!(started_rx.recv().unwrap(), 0);
        jobs.submit(create_workspace("next")).unwrap();
        jobs.submit(create_workspace("last")).unwrap();

        let deadline = Instant::now() + Duration::from_secs(1);
        let mut completed = Vec::new();
        let mut errors = Vec::new();
        while (completed.len() < 2 || jobs.running.is_some()) && Instant::now() < deadline {
            errors.extend(
                jobs.drain(true)
                    .into_iter()
                    .filter_map(|result| result.error),
            );
            completed.extend(completed_rx.try_iter());
            std::thread::yield_now();
        }

        assert_eq!(completed, [1, 2]);
        assert!(errors.iter().any(|error| error
            .as_deref()
            .is_some_and(|error| error.contains("timed out"))));
        assert!(jobs.retired.is_some());
        assert!(jobs.running.is_none());
        release(&gate);
    }

    #[test]
    fn second_stalled_worker_trips_circuit_and_drains_queue() {
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let (started_tx, _started_rx) = mpsc::sync_channel(4);
        let (completed_tx, _completed_rx) = mpsc::sync_channel(4);
        let mut jobs = ControlPlaneJobs::with_factory(Duration::from_millis(20), {
            let gate = Arc::clone(&gate);
            move || {
                Box::new(StallOnceExecutor {
                    attempt: 0,
                    gate: Arc::clone(&gate),
                    started: started_tx.clone(),
                    completed: completed_tx.clone(),
                })
            }
        });
        jobs.submit(create_workspace("first")).unwrap();
        jobs.submit(create_workspace("second")).unwrap();
        jobs.submit(create_workspace("queued")).unwrap();

        let deadline = Instant::now() + Duration::from_secs(1);
        let mut errors = Vec::new();
        while jobs.circuit_error.is_none() && Instant::now() < deadline {
            errors.extend(
                jobs.drain(true)
                    .into_iter()
                    .filter_map(|result| result.error.flatten()),
            );
            std::thread::yield_now();
        }
        errors.extend(
            jobs.drain(true)
                .into_iter()
                .filter_map(|result| result.error.flatten()),
        );

        assert!(jobs.circuit_error.is_some());
        assert!(!jobs.busy);
        assert!(jobs.running.is_none());
        assert!(jobs.pending.is_empty());
        assert!(jobs.submit(create_workspace("refused")).is_err());
        assert_eq!(
            errors
                .iter()
                .filter(|error| error.contains("timed out"))
                .count(),
            2
        );
        assert!(errors
            .iter()
            .any(|error| error.contains("cancelled") && error.contains("circuit breaker")));
        release(&gate);
    }

    #[test]
    fn job_result_is_applied_when_headless_client_owns_the_open_surface() {
        let mut catalog = ControlPlaneCatalog::default();
        catalog.disconnect("slow-host");
        let output = ControlPlaneJobResult {
            generation: 0,
            kind: ControlPlaneResultKind::Snapshot,
            changed: true,
            catalog: Some(catalog),
            reconnect: None,
            error: Some(Some("probe failed".into())),
        };
        let mut app = test_app();
        let (started_tx, started_rx) = mpsc::sync_channel(1);
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        app.control_plane_jobs = Some(ControlPlaneJobs::with_executor(BlockingExecutor {
            started: started_tx,
            gate: Arc::clone(&gate),
            output: Some(output),
        }));

        app.open_control_plane("");
        // Headless client surfaces swap their modal mode back out before the
        // server timer advances background work.
        app.state.mode = Mode::Terminal;
        started_rx.recv().expect("job started");
        release(&gate);
        let deadline = Instant::now() + Duration::from_secs(1);
        while app.state.control_plane.error.as_deref() != Some("probe failed")
            && Instant::now() < deadline
        {
            app.poll_control_plane_jobs();
            std::thread::yield_now();
        }

        assert_eq!(
            app.state.control_plane.error.as_deref(),
            Some("probe failed"),
            "control-plane job did not report its result before the deadline"
        );
        assert_eq!(
            app.state.control_plane.catalog.connections[0].id,
            "slow-host"
        );
    }

    #[test]
    fn fifo_preserves_mutations_and_worker_continues_after_error() {
        let (operations_tx, operations_rx) = mpsc::sync_channel(8);
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let mut jobs = ControlPlaneJobs::with_executor(RecordingExecutor {
            operations: operations_tx,
            gate: Arc::clone(&gate),
            first: true,
        });
        jobs.submit(ControlPlaneOperation::Open).unwrap();
        assert_eq!(operations_rx.recv().unwrap(), "open");
        jobs.submit(create_workspace("first")).unwrap();
        jobs.submit(ControlPlaneOperation::Request(ControlPlaneRequest::Refresh))
            .unwrap();
        jobs.submit(create_workspace("second")).unwrap();
        jobs.submit(ControlPlaneOperation::Request(ControlPlaneRequest::Refresh))
            .unwrap();

        release(&gate);
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        let mut executed = Vec::new();
        let mut applied_errors = Vec::new();
        while (executed.len() < 3 || applied_errors.len() < 2)
            && std::time::Instant::now() < deadline
        {
            applied_errors.extend(
                jobs.drain(true)
                    .into_iter()
                    .filter_map(|result| result.error),
            );
            while let Ok(operation) = operations_rx.try_recv() {
                executed.push(operation);
            }
            std::thread::yield_now();
        }

        assert_eq!(executed, ["first", "second", "refresh"]);
        assert_eq!(applied_errors, [Some("first failed".into()), None]);
    }

    #[test]
    fn queue_full_returns_user_visible_error() {
        let (operations_tx, operations_rx) = mpsc::sync_channel(1);
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let mut jobs = ControlPlaneJobs::with_executor(RecordingExecutor {
            operations: operations_tx,
            gate: Arc::clone(&gate),
            first: true,
        });
        jobs.submit(ControlPlaneOperation::Open).unwrap();
        operations_rx.recv().unwrap();
        let mut app = test_app();
        app.control_plane_jobs = Some(jobs);
        for index in 0..CONTROL_PLANE_QUEUE_CAPACITY {
            app.submit_control_plane_request(ControlPlaneRequest::CreateWorkspace {
                root: format!("workspace-{index}"),
            });
        }
        app.submit_control_plane_request(ControlPlaneRequest::CreateWorkspace {
            root: "overflow".into(),
        });

        assert!(app
            .state
            .control_plane
            .error
            .as_deref()
            .is_some_and(|error| error.contains("queue is full")));
        release(&gate);
    }

    #[test]
    fn dropping_jobs_does_not_join_untrusted_executor() {
        let (started_tx, started_rx) = mpsc::sync_channel(1);
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let mut jobs = ControlPlaneJobs::with_executor(BlockingExecutor {
            started: started_tx,
            gate: Arc::clone(&gate),
            output: None,
        });
        jobs.submit(ControlPlaneOperation::Open).unwrap();
        started_rx.recv().unwrap();
        let (dropped_tx, dropped_rx) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            drop(jobs);
            let _ = dropped_tx.send(started.elapsed());
        });

        let elapsed = dropped_rx.recv_timeout(Duration::from_millis(500));
        release(&gate);
        assert!(elapsed.is_ok_and(|elapsed| elapsed < Duration::from_millis(500)));
    }

    #[test]
    fn stale_generation_result_is_discarded() {
        let mut stale_catalog = ControlPlaneCatalog::default();
        stale_catalog.disconnect("stale-host");
        let output = ControlPlaneJobResult {
            generation: 0,
            kind: ControlPlaneResultKind::Snapshot,
            changed: true,
            catalog: Some(stale_catalog),
            reconnect: None,
            error: Some(Some("stale error".into())),
        };
        let (started_tx, started_rx) = mpsc::sync_channel(2);
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let mut jobs = ControlPlaneJobs::with_executor(BlockingExecutor {
            started: started_tx,
            gate: Arc::clone(&gate),
            output: Some(output),
        });

        jobs.submit(ControlPlaneOperation::Open).unwrap();
        started_rx.recv().expect("first job started");
        jobs.submit(ControlPlaneOperation::Open).unwrap();
        release(&gate);
        let mut applied = Vec::new();
        for _ in 0..10_000 {
            applied.extend(jobs.drain(true));
            if started_rx.try_recv().is_ok() {
                break;
            }
            std::thread::yield_now();
        }

        assert!(applied.iter().all(|result| {
            result.error != Some(Some("stale error".into()))
                && result.catalog.as_ref().is_none_or(|catalog| {
                    catalog
                        .connections
                        .iter()
                        .all(|connection| connection.id != "stale-host")
                })
        }));
    }

    #[test]
    fn control_plane_projects_the_current_remote_server_runtime() {
        let mut app = test_app();
        app.state.workspaces = vec![crate::workspace::Workspace::test_new("remote-project")];
        app.state.active = Some(0);
        app.state.selected = 0;
        app.state.control_plane.current_session = Some(SessionRef {
            connection: "dev-prometheus".into(),
            session: "default".into(),
        });

        app.seed_local_control_plane();

        assert!(!app.state.control_plane.catalog.workspaces.is_empty());
        assert!(app
            .state
            .control_plane
            .catalog
            .workspaces
            .iter()
            .all(|workspace| workspace.id.connection == "dev-prometheus"));
    }

    #[test]
    fn open_control_plane_seeds_local_runtime_and_starts_discovery() {
        let mut app = test_app();
        app.state.workspaces = vec![crate::workspace::Workspace::test_new("seeded")];
        app.state.active = Some(0);
        app.control_plane_jobs = Some(ControlPlaneJobs::with_executor(RecordingExecutor {
            operations: mpsc::sync_channel(8).0,
            gate: Arc::new((Mutex::new(true), Condvar::new())),
            first: false,
        }));

        app.open_control_plane("");

        assert_eq!(app.state.mode, Mode::ControlPlane);
        assert!(app.state.control_plane.current_session.is_some());
        assert!(
            !app.state.control_plane.catalog.workspaces.is_empty(),
            "open must seed local workspaces before estate catalog arrives"
        );
        assert!(
            app.control_plane_discovery_job.is_some() || app.control_plane_discovery_pending,
            "open must start quickstart discovery"
        );
        assert!(app.state.control_plane.loading);
    }

    #[test]
    fn estate_catalog_assignment_reseeds_local_runtime_rows() {
        let mut app = test_app();
        app.state.workspaces = vec![crate::workspace::Workspace::test_new("local-ws")];
        app.state.active = Some(0);
        app.state.control_plane.current_session = Some(SessionRef {
            connection: "local".into(),
            session: "default".into(),
        });
        app.seed_local_control_plane();
        let local_count = app.state.control_plane.catalog.workspaces.len();
        assert!(local_count > 0);

        let mut estate = ControlPlaneCatalog::default();
        estate.disconnect("remote-host");
        app.apply_control_plane_catalog(estate);

        assert!(
            app.state
                .control_plane
                .catalog
                .connections
                .iter()
                .any(|connection| connection.id == "remote-host"),
            "estate connections must survive"
        );
        assert_eq!(
            app.state.control_plane.catalog.workspaces.len(),
            local_count,
            "local runtime workspaces must be re-seeded after estate catalog replace"
        );
    }

    #[test]
    fn refresh_preserves_estate_path_and_restarts_discovery() {
        let (operations_tx, operations_rx) = mpsc::sync_channel(8);
        let mut app = test_app();
        app.client_owned_control_plane = false;
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.current_session = Some(SessionRef {
            connection: "local".into(),
            session: "default".into(),
        });
        app.control_plane_jobs = Some(ControlPlaneJobs::with_executor(RecordingExecutor {
            operations: operations_tx,
            gate: Arc::new((Mutex::new(true), Condvar::new())),
            first: false,
        }));
        app.state.control_plane.request = Some(ControlPlaneRequest::Refresh);
        app.run_control_plane_request();

        assert_eq!(
            operations_rx.recv_timeout(Duration::from_secs(1)).unwrap(),
            "refresh",
            "refresh must keep estate Sessions path"
        );
        assert!(
            app.control_plane_discovery_job.is_some() || app.control_plane_discovery_pending,
            "refresh must also restart discovery"
        );
    }

    #[test]
    fn client_owned_refresh_also_restarts_discovery() {
        let mut app = test_app();
        app.client_owned_control_plane = true;
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.current_session = Some(SessionRef {
            connection: "local".into(),
            session: "default".into(),
        });
        app.state.control_plane.request = Some(ControlPlaneRequest::Refresh);
        app.run_control_plane_request();

        assert_eq!(
            app.pending_client_control_plane,
            Some(ClientControlPlaneOperation::Refresh)
        );
        assert!(
            app.control_plane_discovery_job.is_some() || app.control_plane_discovery_pending,
            "client-owned refresh must restart discovery alongside estate refresh"
        );
    }

    #[tokio::test]
    async fn commands_have_runtime_paths() {
        for command in 0..6 {
            let mut app = test_app();
            app.client_owned_control_plane = true;
            let session = SessionRef {
                connection: "local".into(),
                session: "default".into(),
            };
            app.state.control_plane.current_session = Some(session.clone());
            app.state.control_plane.request = Some(match command {
                0 => ControlPlaneRequest::CreateWorkspace {
                    root: "/tmp/project".into(),
                },
                1 => ControlPlaneRequest::CreateSession {
                    connection: "local".into(),
                    session: "new".into(),
                    root: None,
                },
                2 => ControlPlaneRequest::CreateConnection {
                    name: "remote".into(),
                    transport: crate::control_plane::RemoteTransport::Openssh,
                    target: "example.com".into(),
                    propagate_keybindings: false,
                },
                3 => ControlPlaneRequest::Refresh,
                4 => ControlPlaneRequest::ResetSession(session.clone()),
                5 => ControlPlaneRequest::ToggleSound,
                _ => unreachable!(),
            });

            app.run_control_plane_request();

            assert!(
                app.state
                    .control_plane
                    .error
                    .as_deref()
                    .is_none_or(|error| !error.contains("unavailable")),
                "command {command} unavailable: {:?}",
                app.state.control_plane.error
            );
            match command {
                1 => assert!(matches!(
                    app.pending_client_control_plane,
                    Some(ClientControlPlaneOperation::CreateSession { .. })
                )),
                2 => assert!(matches!(
                    app.pending_client_control_plane,
                    Some(ClientControlPlaneOperation::AddConnection { .. })
                )),
                3 => assert_eq!(
                    app.pending_client_control_plane,
                    Some(ClientControlPlaneOperation::Refresh)
                ),
                4 => assert_eq!(
                    app.pending_client_control_plane,
                    Some(ClientControlPlaneOperation::ResetSession {
                        session: session.clone(),
                        reconnect: true,
                    })
                ),
                _ => {}
            }
        }
    }

    #[test]
    fn control_plane_focus_returns_immediately_to_terminal() {
        let mut app = test_app();
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.request = Some(ControlPlaneRequest::Focus(
            ControlPlaneTarget::Agent(crate::control_plane::AgentRef {
                connection: "local".into(),
                session: "default".into(),
                workspace_id: "missing".into(),
                tab_id: "missing".into(),
                pane_id: "missing".into(),
                agent_id: "missing".into(),
            }),
        ));

        let request = app.state.control_plane.request.take().unwrap();
        app.run_local_control_plane_request(request);

        assert_eq!(app.state.mode, Mode::Terminal);
    }

    fn sample_workspace() -> crate::control_plane::WorkspaceRef {
        crate::control_plane::WorkspaceRef {
            connection: "local".into(),
            session: "default".into(),
            workspace_id: "ws".into(),
        }
    }

    fn sample_agent() -> crate::control_plane::AgentRef {
        crate::control_plane::AgentRef {
            connection: "local".into(),
            session: "default".into(),
            workspace_id: "ws".into(),
            tab_id: "tab".into(),
            pane_id: "pane".into(),
            agent_id: "agent".into(),
        }
    }

    fn local_runtime_requests() -> Vec<ControlPlaneRequest> {
        let workspace = sample_workspace();
        let agent = sample_agent();
        vec![
            ControlPlaneRequest::Focus(ControlPlaneTarget::Workspace(workspace.clone())),
            ControlPlaneRequest::Focus(ControlPlaneTarget::Agent(agent.clone())),
            ControlPlaneRequest::Focus(ControlPlaneTarget::Candidate {
                session: SessionRef {
                    connection: "local".into(),
                    session: "default".into(),
                },
                candidate: crate::api::schema::WorkspaceCandidate {
                    path: "/tmp/candidate".into(),
                    suggested_name: "candidate".into(),
                },
            }),
            ControlPlaneRequest::CreateWorkspace {
                root: "/tmp/project".into(),
            },
            ControlPlaneRequest::Stop(ControlPlaneTarget::Workspace(workspace.clone())),
            ControlPlaneRequest::Stop(ControlPlaneTarget::Agent(agent)),
            ControlPlaneRequest::DeleteWorkspace(workspace.clone()),
            ControlPlaneRequest::Pin(workspace.clone(), true),
            ControlPlaneRequest::Extend(workspace.clone()),
            ControlPlaneRequest::Collect(workspace),
        ]
    }

    #[tokio::test]
    async fn local_runtime_actions_bypass_sessions_when_client_owned() {
        for request in local_runtime_requests() {
            let mut app = test_app();
            app.client_owned_control_plane = true;
            app.state.mode = Mode::ControlPlane;
            app.state.control_plane.current_session = Some(SessionRef {
                connection: "local".into(),
                session: "default".into(),
            });
            app.state.control_plane.request = Some(request.clone());
            app.run_control_plane_request();
            assert!(
                app.state
                    .control_plane
                    .error
                    .as_deref()
                    .is_none_or(|error| !error.contains("unavailable in Sessions")),
                "local request fell into Sessions: {request:?} -> {:?}",
                app.state.control_plane.error
            );
            assert!(
                app.pending_client_control_plane.is_none(),
                "local request used client-owned path: {request:?}"
            );
        }
    }

    #[tokio::test]
    async fn local_runtime_actions_bypass_sessions_executor() {
        for request in local_runtime_requests() {
            let (operations_tx, operations_rx) = mpsc::sync_channel(8);
            let mut app = test_app();
            app.client_owned_control_plane = false;
            app.state.mode = Mode::ControlPlane;
            app.state.control_plane.current_session = Some(SessionRef {
                connection: "local".into(),
                session: "default".into(),
            });
            app.control_plane_jobs = Some(ControlPlaneJobs::with_executor(RecordingExecutor {
                operations: operations_tx,
                gate: Arc::new((Mutex::new(true), Condvar::new())),
                first: false,
            }));
            app.state.control_plane.request = Some(request.clone());
            app.run_control_plane_request();
            assert!(
                app.state
                    .control_plane
                    .error
                    .as_deref()
                    .is_none_or(|error| !error.contains("unavailable in Sessions")),
                "local request fell into Sessions executor: {request:?} -> {:?}",
                app.state.control_plane.error
            );
            let ops: Vec<String> = operations_rx.try_iter().collect();
            assert!(
                ops.iter()
                    .all(|op| matches!(op.as_str(), "close" | "open" | "poll" | "refresh")),
                "local request reached Sessions executor: {request:?} ops={ops:?}"
            );
        }
    }

    #[test]
    fn stopped_session_focus_starts_before_reconnecting() {
        let session = SessionRef {
            connection: "remote".into(),
            session: "stopped".into(),
        };
        let mut app = test_app();
        app.client_owned_control_plane = true;
        app.state.mode = Mode::ControlPlane;
        app.state
            .control_plane
            .catalog
            .sessions
            .push(crate::control_plane_read::SessionView {
                id: session.clone(),
                running: false,
                configured: true,
                root: None,
                root_conflict: false,
                freshness: crate::control_plane_read::Freshness::Fresh,
                actions: crate::control_plane_read::Actions {
                    inspect: true,
                    focus: true,
                    stop: false,
                },
            });
        app.state.control_plane.request = Some(ControlPlaneRequest::Focus(
            ControlPlaneTarget::Session(session.clone()),
        ));

        app.run_control_plane_request();

        assert_eq!(
            app.pending_client_control_plane,
            Some(ClientControlPlaneOperation::StartSession(session))
        );
        assert!(app.pending_client_reconnect.is_none());
    }

    #[test]
    fn running_session_focus_reconnects_directly_without_start() {
        let session = SessionRef {
            connection: "remote".into(),
            session: "running".into(),
        };
        let mut app = test_app();
        app.client_owned_control_plane = true;
        app.state.mode = Mode::ControlPlane;
        app.state
            .control_plane
            .catalog
            .sessions
            .push(crate::control_plane_read::SessionView {
                id: session.clone(),
                running: true,
                configured: false,
                root: None,
                root_conflict: false,
                freshness: crate::control_plane_read::Freshness::Fresh,
                actions: crate::control_plane_read::Actions {
                    inspect: true,
                    focus: true,
                    stop: true,
                },
            });
        app.state.control_plane.request = Some(ControlPlaneRequest::Focus(
            ControlPlaneTarget::Session(session.clone()),
        ));

        app.run_control_plane_request();

        assert!(app.pending_client_control_plane.is_none());
        assert_eq!(
            app.pending_client_reconnect,
            Some(crate::control_plane::ReconnectTarget::session_only(session))
        );
    }

    #[test]
    fn stopped_session_root_conflict_stays_in_control_plane() {
        let session = SessionRef {
            connection: "remote".into(),
            session: "stopped".into(),
        };
        let mut app = test_app();
        app.client_owned_control_plane = true;
        app.state.mode = Mode::ControlPlane;
        app.state
            .control_plane
            .catalog
            .sessions
            .push(crate::control_plane_read::SessionView {
                id: session.clone(),
                running: false,
                configured: true,
                root: Some("/other/root".into()),
                root_conflict: true,
                freshness: crate::control_plane_read::Freshness::Fresh,
                actions: crate::control_plane_read::Actions {
                    inspect: true,
                    focus: false,
                    stop: false,
                },
            });
        app.state.control_plane.request = Some(ControlPlaneRequest::Focus(
            ControlPlaneTarget::Session(session),
        ));

        app.run_control_plane_request();

        assert!(app.pending_client_control_plane.is_none());
        assert!(app.pending_client_reconnect.is_none());
        assert_eq!(app.state.mode, Mode::ControlPlane);
        assert!(app.state.control_plane.error.is_some());
    }

    #[test]
    fn exact_session_started_result_reconnects_and_failure_stays_visible() {
        let target = SessionRef {
            connection: "remote".into(),
            session: "stopped".into(),
        };
        let mut app = test_app();
        app.state.mode = Mode::ControlPlane;
        app.control_plane_jobs = Some(ControlPlaneJobs::with_executor(BlockingExecutor {
            started: mpsc::sync_channel(1).0,
            gate: Arc::new((Mutex::new(true), Condvar::new())),
            output: None,
        }));
        let jobs = app.control_plane_jobs.as_mut().unwrap();
        jobs.open = true;
        jobs.ready.push_back(ControlPlaneJobResult {
            generation: 0,
            kind: ControlPlaneResultKind::Mutation,
            changed: true,
            catalog: None,
            reconnect: Some(target.clone()),
            error: Some(None),
        });
        app.poll_control_plane_jobs();
        assert_eq!(
            app.pending_client_reconnect,
            Some(crate::control_plane::ReconnectTarget::session_only(target))
        );

        app.pending_client_reconnect = None;
        app.state.mode = Mode::ControlPlane;
        let jobs = app.control_plane_jobs.as_mut().unwrap();
        jobs.open = true;
        jobs.ready.push_back(ControlPlaneJobResult {
            generation: 0,
            kind: ControlPlaneResultKind::Mutation,
            changed: false,
            catalog: None,
            reconnect: None,
            error: Some(Some("session start returned an unexpected result".into())),
        });
        app.poll_control_plane_jobs();
        assert!(app.pending_client_reconnect.is_none());
        assert_eq!(
            app.state.control_plane.error.as_deref(),
            Some("session start returned an unexpected result")
        );
        assert_eq!(app.state.mode, Mode::ControlPlane);
    }

    #[test]
    fn activation_result_is_correlated_without_colliding_with_session_create() {
        let target = SessionRef {
            connection: "remote".into(),
            session: "default".into(),
        };
        let mut app = test_app();
        app.state.mode = Mode::ControlPlane;
        app.control_plane_jobs = Some(ControlPlaneJobs::with_executor(BlockingExecutor {
            started: mpsc::sync_channel(1).0,
            gate: Arc::new((Mutex::new(true), Condvar::new())),
            output: None,
        }));
        let jobs = app.control_plane_jobs.as_mut().unwrap();
        jobs.open = true;
        jobs.ready.push_back(ControlPlaneJobResult {
            generation: 0,
            kind: ControlPlaneResultKind::Mutation,
            changed: true,
            catalog: None,
            reconnect: None,
            error: Some(None),
        });
        jobs.ready.push_back(ControlPlaneJobResult {
            generation: 0,
            kind: ControlPlaneResultKind::Mutation,
            changed: true,
            catalog: None,
            reconnect: Some(target.clone()),
            error: Some(None),
        });

        app.poll_control_plane_jobs();

        assert_eq!(
            app.pending_client_reconnect,
            Some(crate::control_plane::ReconnectTarget::session_only(target))
        );
    }

    #[test]
    fn activation_submission_error_has_no_reconnect_state() {
        let mut app = test_app();
        app.state.mode = Mode::ControlPlane;
        let mut jobs = ControlPlaneJobs::with_executor(BlockingExecutor {
            started: mpsc::sync_channel(1).0,
            gate: Arc::new((Mutex::new(true), Condvar::new())),
            output: None,
        });
        jobs.circuit_error = Some("submission failed".into());
        app.control_plane_jobs = Some(jobs);
        app.state.control_plane.request = Some(ControlPlaneRequest::Focus(
            ControlPlaneTarget::Connection("remote".into()),
        ));

        app.run_control_plane_request();

        assert!(app.pending_client_reconnect.is_none());
        assert_eq!(
            app.state.control_plane.error.as_deref(),
            Some("submission failed")
        );
    }

    #[test]
    fn close_cancels_queued_activation_without_reconnect() {
        let mut jobs = ControlPlaneJobs::with_executor(BlockingExecutor {
            started: mpsc::sync_channel(1).0,
            gate: Arc::new((Mutex::new(true), Condvar::new())),
            output: None,
        });
        jobs.pending.push_back(ControlPlaneJob {
            generation: 0,
            operation: ControlPlaneOperation::ActivateConnection {
                connection: "remote".into(),
            },
        });

        jobs.submit(ControlPlaneOperation::Close).unwrap();

        let result = jobs.ready.pop_front().unwrap();
        assert!(result.error.is_some_and(|error| error.is_some()));
        assert!(result.reconnect.is_none());
    }

    #[test]
    fn connection_and_session_actions_stay_on_client_owned_path() {
        let session = SessionRef {
            connection: "local".into(),
            session: "default".into(),
        };
        let cases = [
            (
                ControlPlaneRequest::Focus(ControlPlaneTarget::Connection("local".into())),
                Some(ClientControlPlaneOperation::DefaultSession {
                    connection: "local".into(),
                }),
            ),
            (
                ControlPlaneRequest::CreateSession {
                    connection: "local".into(),
                    session: "new".into(),
                    root: None,
                },
                Some(ClientControlPlaneOperation::CreateSession {
                    connection: "local".into(),
                    session: "new".into(),
                    root: None,
                }),
            ),
            (
                ControlPlaneRequest::Stop(ControlPlaneTarget::Session(session.clone())),
                Some(ClientControlPlaneOperation::StopSession(session.clone())),
            ),
            (
                ControlPlaneRequest::ResetSession(session.clone()),
                Some(ClientControlPlaneOperation::ResetSession {
                    session: session.clone(),
                    reconnect: true,
                }),
            ),
            (
                ControlPlaneRequest::DeleteSession(session.clone()),
                Some(ClientControlPlaneOperation::DeleteSession(session.clone())),
            ),
            (
                ControlPlaneRequest::Refresh,
                Some(ClientControlPlaneOperation::Refresh),
            ),
        ];
        for (request, expected) in cases {
            let mut app = test_app();
            app.client_owned_control_plane = true;
            app.state.mode = Mode::ControlPlane;
            app.state.control_plane.current_session = Some(session.clone());
            app.state.control_plane.request = Some(request.clone());
            app.run_control_plane_request();
            assert_eq!(
                app.pending_client_control_plane, expected,
                "session/connection request left client-owned path: {request:?}"
            );
        }
    }

    #[test]
    fn reopen_control_plane_drops_stale_catalog_result() {
        let mut stale_catalog = ControlPlaneCatalog::default();
        stale_catalog.disconnect("stale-host");
        let output = ControlPlaneJobResult {
            generation: 0,
            kind: ControlPlaneResultKind::Snapshot,
            changed: true,
            catalog: Some(stale_catalog),
            reconnect: None,
            error: Some(Some("stale error".into())),
        };
        let mut app = test_app();
        let (started_tx, started_rx) = mpsc::sync_channel(2);
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        app.control_plane_jobs = Some(ControlPlaneJobs::with_executor(BlockingExecutor {
            started: started_tx,
            gate: Arc::clone(&gate),
            output: Some(output),
        }));

        app.open_control_plane("");
        started_rx.recv().expect("job started");
        app.close_control_plane();
        app.open_control_plane("");
        release(&gate);
        for _ in 0..100 {
            app.poll_control_plane_jobs();
            if app
                .control_plane_jobs
                .as_ref()
                .is_some_and(|jobs| !jobs.busy && jobs.pending.is_empty())
            {
                break;
            }
            std::thread::yield_now();
        }

        assert_eq!(app.state.mode, Mode::ControlPlane);
        assert!(app.state.control_plane.error.is_none());
        assert!(app
            .state
            .control_plane
            .catalog
            .connections
            .iter()
            .all(|connection| connection.id != "stale-host"));
    }

    // Target-bearing control-plane requests whose target session does not match the
    // currently attached session must not mutate the local runtime and must
    // not fall through to the Sessions executor or client-owned path.
    fn non_current_target_requests() -> Vec<ControlPlaneRequest> {
        // Targets reference local:default while the current session will be set
        // to a different session, so every request below is non-current.
        let workspace = sample_workspace();
        let agent = sample_agent();
        vec![
            ControlPlaneRequest::Focus(ControlPlaneTarget::Agent(agent.clone())),
            ControlPlaneRequest::Focus(ControlPlaneTarget::Candidate {
                session: SessionRef {
                    connection: "local".into(),
                    session: "default".into(),
                },
                candidate: crate::api::schema::WorkspaceCandidate {
                    path: "/tmp/candidate".into(),
                    suggested_name: "candidate".into(),
                },
            }),
            ControlPlaneRequest::Stop(ControlPlaneTarget::Workspace(workspace.clone())),
            ControlPlaneRequest::Stop(ControlPlaneTarget::Agent(agent)),
            ControlPlaneRequest::DeleteWorkspace(workspace.clone()),
            ControlPlaneRequest::Pin(workspace.clone(), true),
            ControlPlaneRequest::Extend(workspace.clone()),
            ControlPlaneRequest::Collect(workspace),
        ]
    }

    fn foreign_workspace_view(
        workspace: crate::control_plane::WorkspaceRef,
        freshness: crate::control_plane_read::Freshness,
        focus: bool,
    ) -> crate::control_plane_read::WorkspaceView {
        crate::control_plane_read::WorkspaceView {
            id: workspace,
            label: "foreign".into(),
            agent_status: crate::api::schema::AgentStatus::Idle,
            freshness,
            actions: crate::control_plane_read::Actions {
                inspect: true,
                focus,
                stop: true,
            },
        }
    }

    #[test]
    fn foreign_workspace_focus_schedules_exact_existing_reconnect() {
        let workspace = sample_workspace();
        let mut app = test_app();
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.current_session = Some(SessionRef {
            connection: "remote".into(),
            session: "other".into(),
        });
        app.state
            .control_plane
            .catalog
            .workspaces
            .push(foreign_workspace_view(
                workspace.clone(),
                crate::control_plane_read::Freshness::Fresh,
                true,
            ));
        app.state.control_plane.request = Some(ControlPlaneRequest::Focus(
            ControlPlaneTarget::Workspace(workspace.clone()),
        ));
        app.run_control_plane_request();
        assert_eq!(
            app.pending_client_reconnect,
            Some(ReconnectTarget {
                session: SessionRef {
                    connection: workspace.connection,
                    session: workspace.session,
                },
                workspace_id: Some(workspace.workspace_id),
            })
        );
        assert_eq!(app.state.mode, Mode::Terminal);
    }

    #[test]
    fn stale_or_nonfocusable_foreign_workspace_does_not_reconnect() {
        for (freshness, focus) in [
            (crate::control_plane_read::Freshness::Stale, true),
            (crate::control_plane_read::Freshness::Fresh, false),
        ] {
            let workspace = sample_workspace();
            let mut app = test_app();
            app.state.mode = Mode::ControlPlane;
            app.state.control_plane.current_session = Some(SessionRef {
                connection: "remote".into(),
                session: "other".into(),
            });
            app.state
                .control_plane
                .catalog
                .workspaces
                .push(foreign_workspace_view(workspace.clone(), freshness, focus));
            app.state.control_plane.request = Some(ControlPlaneRequest::Focus(
                ControlPlaneTarget::Workspace(workspace),
            ));
            app.run_control_plane_request();
            assert!(app.pending_client_reconnect.is_none());
            assert!(app.state.control_plane.error.is_some());
            assert_eq!(app.state.mode, Mode::ControlPlane);
        }
    }

    #[test]
    fn non_current_control_plane_target_is_rejected_in_executor_mode() {
        for request in non_current_target_requests() {
            let (operations_tx, operations_rx) = mpsc::sync_channel(8);
            let mut app = test_app();
            app.client_owned_control_plane = false;
            app.state.mode = Mode::ControlPlane;
            // Current session differs from every target (local:default).
            app.state.control_plane.current_session = Some(SessionRef {
                connection: "dev-prometheus".into(),
                session: "default".into(),
            });
            app.control_plane_jobs = Some(ControlPlaneJobs::with_executor(RecordingExecutor {
                operations: operations_tx,
                gate: Arc::new((Mutex::new(true), Condvar::new())),
                first: false,
            }));
            app.state.control_plane.request = Some(request.clone());
            app.run_control_plane_request();

            assert!(
                app.state
                    .control_plane
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("switch to that session")),
                "non-current target must set a clear unavailable error: {request:?} -> {:?}",
                app.state.control_plane.error
            );
            let ops: Vec<String> = operations_rx.try_iter().collect();
            assert!(
                ops.iter()
                    .all(|op| matches!(op.as_str(), "close" | "open" | "poll" | "refresh")),
                "non-current target reached Sessions executor: {request:?} ops={ops:?}"
            );
            assert_eq!(
                app.state.mode,
                Mode::ControlPlane,
                "non-current target must not close the palette: {request:?}"
            );
        }
    }

    #[test]
    fn non_current_control_plane_target_is_rejected_in_client_owned_mode() {
        for request in non_current_target_requests() {
            let mut app = test_app();
            app.client_owned_control_plane = true;
            app.state.mode = Mode::ControlPlane;
            app.state.control_plane.current_session = Some(SessionRef {
                connection: "dev-prometheus".into(),
                session: "default".into(),
            });
            app.state.control_plane.request = Some(request.clone());
            app.run_control_plane_request();

            assert!(
                app.state
                    .control_plane
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("switch to that session")),
                "non-current target must set a clear unavailable error: {request:?} -> {:?}",
                app.state.control_plane.error
            );
            assert!(
                app.pending_client_control_plane.is_none(),
                "non-current target used client-owned path: {request:?}"
            );
            assert_eq!(
                app.state.mode,
                Mode::ControlPlane,
                "non-current target must not close the palette: {request:?}"
            );
        }
    }

    #[tokio::test]
    async fn current_remote_session_control_plane_target_runs_locally() {
        // The currently attached session is remote; a target bearing the same
        // remote session must still run against the local runtime projection.
        let remote_session = SessionRef {
            connection: "dev-prometheus".into(),
            session: "default".into(),
        };
        let workspace = crate::control_plane::WorkspaceRef {
            connection: remote_session.connection.clone(),
            session: remote_session.session.clone(),
            workspace_id: "ws".into(),
        };
        let agent = crate::control_plane::AgentRef {
            connection: remote_session.connection.clone(),
            session: remote_session.session.clone(),
            workspace_id: "ws".into(),
            tab_id: "tab".into(),
            pane_id: "pane".into(),
            agent_id: "agent".into(),
        };
        for request in [
            ControlPlaneRequest::Focus(ControlPlaneTarget::Workspace(workspace.clone())),
            ControlPlaneRequest::Stop(ControlPlaneTarget::Workspace(workspace.clone())),
            ControlPlaneRequest::DeleteWorkspace(workspace.clone()),
            ControlPlaneRequest::Pin(workspace.clone(), true),
            ControlPlaneRequest::Extend(workspace.clone()),
            ControlPlaneRequest::Collect(workspace),
            ControlPlaneRequest::Focus(ControlPlaneTarget::Agent(agent.clone())),
            ControlPlaneRequest::Stop(ControlPlaneTarget::Agent(agent)),
        ] {
            // Executor mode: must not reach the Sessions executor.
            let (operations_tx, operations_rx) = mpsc::sync_channel(8);
            let mut app = test_app();
            app.client_owned_control_plane = false;
            app.state.mode = Mode::ControlPlane;
            app.state.control_plane.current_session = Some(remote_session.clone());
            app.control_plane_jobs = Some(ControlPlaneJobs::with_executor(RecordingExecutor {
                operations: operations_tx,
                gate: Arc::new((Mutex::new(true), Condvar::new())),
                first: false,
            }));
            app.state.control_plane.request = Some(request.clone());
            app.run_control_plane_request();
            assert!(
                app.state
                    .control_plane
                    .error
                    .as_deref()
                    .is_none_or(|error| !error.contains("switch to that session")),
                "current remote target rejected as non-current: {request:?} -> {:?}",
                app.state.control_plane.error
            );
            let ops: Vec<String> = operations_rx.try_iter().collect();
            assert!(
                ops.iter()
                    .all(|op| matches!(op.as_str(), "close" | "open" | "poll" | "refresh")),
                "current remote target reached Sessions executor: {request:?} ops={ops:?}"
            );

            // Client-owned mode: must not use the client-owned path.
            let mut app = test_app();
            app.client_owned_control_plane = true;
            app.state.mode = Mode::ControlPlane;
            app.state.control_plane.current_session = Some(remote_session.clone());
            app.state.control_plane.request = Some(request.clone());
            app.run_control_plane_request();
            assert!(
                app.state
                    .control_plane
                    .error
                    .as_deref()
                    .is_none_or(|error| !error.contains("switch to that session")),
                "current remote target rejected as non-current (client-owned): {request:?} -> {:?}",
                app.state.control_plane.error
            );
            assert!(
                app.pending_client_control_plane.is_none(),
                "current remote target used client-owned path: {request:?}"
            );
        }
    }

    #[test]
    fn repeated_catalog_apply_does_not_duplicate_runtime_rows() {
        let mut app = test_app();
        app.state.workspaces = vec![crate::workspace::Workspace::test_new("local-ws")];
        app.state.active = Some(0);
        app.state.control_plane.current_session = Some(SessionRef {
            connection: "local".into(),
            session: "default".into(),
        });
        app.seed_local_control_plane();
        let local_workspace_ids: Vec<String> = app
            .state
            .control_plane
            .catalog
            .workspaces
            .iter()
            .map(|workspace| workspace.id.workspace_id.clone())
            .collect();
        let local_count = app.state.control_plane.catalog.workspaces.len();
        let agent_count = app.state.control_plane.catalog.agents.len();
        assert!(local_count > 0);

        let mut estate = ControlPlaneCatalog::default();
        estate.disconnect("remote-host");
        for _ in 0..3 {
            app.apply_control_plane_catalog(estate.clone());
        }

        assert_eq!(
            app.state.control_plane.catalog.workspaces.len(),
            local_count,
            "repeated apply must not duplicate runtime workspaces"
        );
        assert_eq!(
            app.state.control_plane.catalog.agents.len(),
            agent_count,
            "repeated apply must not duplicate runtime agents"
        );
        let after_ids: Vec<String> = app
            .state
            .control_plane
            .catalog
            .workspaces
            .iter()
            .map(|workspace| workspace.id.workspace_id.clone())
            .collect();
        assert_eq!(
            after_ids, local_workspace_ids,
            "repeated apply must not duplicate runtime workspace identities"
        );
        assert!(
            app.state
                .control_plane
                .catalog
                .connections
                .iter()
                .any(|connection| connection.id == "remote-host"),
            "estate connections must survive repeated apply"
        );
    }
}
