use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;

use crate::api::schema::WorkspaceCandidate;
use crate::control_plane::{AgentRef, RemoteTransport, SessionRef, WorkspaceRef};
use crate::control_plane_read::{ControlPlaneCatalog, Freshness};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ControlPlaneSection {
    #[default]
    All,
    Commands,
    Connections,
    Sessions,
    Workspaces,
    Activities,
}

pub(crate) const CONTROL_PLANE_SECTIONS: [ControlPlaneSection; 6] = [
    ControlPlaneSection::All,
    ControlPlaneSection::Commands,
    ControlPlaneSection::Connections,
    ControlPlaneSection::Sessions,
    ControlPlaneSection::Workspaces,
    ControlPlaneSection::Activities,
];

/// Maximum quickstart discovery-candidate (Directory) rows rendered in the
/// grouped `All` section's Workspaces group. Real workspace rows are never
/// capped, and the dedicated `Workspaces` scope (`#`) shows every matching
/// candidate with normal scrolling. The cap is applied after fuzzy filtering
/// so any matching candidate in the catalog can still surface in `All`.
const ALL_CANDIDATE_ROW_LIMIT: usize = 3;

impl ControlPlaneSection {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Commands => "Commands",
            Self::Connections => "Connections",
            Self::Sessions => "Sessions",
            Self::Workspaces => "Workspaces",
            Self::Activities => "Live Activity",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ControlPlaneTarget {
    Command(ControlPlaneCommand),
    Connection(String),
    Session(SessionRef),
    SessionDirectory {
        connection: String,
        suggested_name: String,
        root: String,
    },
    Workspace(WorkspaceRef),
    Candidate {
        session: SessionRef,
        candidate: WorkspaceCandidate,
    },
    Agent(AgentRef),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ControlPlaneRowKind {
    Command,
    Connection,
    Session,
    Workspace,
    Directory,
    Activity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ControlPlaneCommand {
    CreateWorkspace,
    CreateSession,
    AddConnection,
    RefreshCatalog,
    ResetSession,
    ToggleSound,
}

impl ControlPlaneCommand {
    const ALL: [Self; 6] = [
        Self::CreateWorkspace,
        Self::CreateSession,
        Self::AddConnection,
        Self::RefreshCatalog,
        Self::ResetSession,
        Self::ToggleSound,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::CreateWorkspace => "Create workspace",
            Self::CreateSession => "Create session",
            Self::AddConnection => "Add connection",
            Self::RefreshCatalog => "Refresh catalog",
            Self::ResetSession => "Reset session…",
            Self::ToggleSound => "Toggle sound",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Self::CreateWorkspace => "from indexed dir or name",
            Self::CreateSession => "in the focused connection",
            Self::AddConnection => "remote ssh or netbird target",
            Self::RefreshCatalog => "reload connections · sessions · workspaces",
            Self::ResetSession => "stop and clear the focused session",
            Self::ToggleSound => "mute or unmute alerts",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ControlPlaneRow {
    pub kind: ControlPlaneRowKind,
    pub target: ControlPlaneTarget,
    pub label: String,
    pub subtitle: String,
    pub status: String,
    pub current: bool,
    pub can_focus: bool,
    pub can_stop: bool,
}

pub(crate) struct ControlPlaneGroup {
    pub section: ControlPlaneSection,
    pub rows: Vec<ControlPlaneRow>,
}

impl ControlPlaneGroup {
    pub(crate) fn label(&self) -> &'static str {
        match self.section {
            ControlPlaneSection::All => "ALL",
            ControlPlaneSection::Commands => "COMMANDS",
            ControlPlaneSection::Connections => "CONNECTIONS",
            ControlPlaneSection::Sessions => "SESSIONS",
            ControlPlaneSection::Workspaces => "WORKSPACES",
            ControlPlaneSection::Activities => "ACTIVITIES",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ControlPlaneAction {
    Activate,
    Create,
    Stop,
    Delete,
    Reset,
    Pin,
    Unpin,
    Extend,
    Collect,
    Refresh,
}

impl ControlPlaneAction {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Activate => "󰌑",
            Self::Create => "n",
            Self::Stop => "s",
            Self::Delete => "d",
            Self::Reset => "k",
            Self::Pin => "p",
            Self::Unpin => "u",
            Self::Extend => "e",
            Self::Collect => "g",
            Self::Refresh => "r",
        }
    }

    fn from_key(key: char) -> Option<Self> {
        match key {
            'n' => Some(Self::Create),
            's' => Some(Self::Stop),
            'd' => Some(Self::Delete),
            'k' => Some(Self::Reset),
            'p' => Some(Self::Pin),
            'u' => Some(Self::Unpin),
            'e' => Some(Self::Extend),
            'g' => Some(Self::Collect),
            'r' => Some(Self::Refresh),
            _ => None,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Activate => "focus",
            Self::Create => "create",
            Self::Stop => "stop",
            Self::Delete => "delete",
            Self::Reset => "reset",
            Self::Pin => "pin",
            Self::Unpin => "unpin",
            Self::Extend => "extend",
            Self::Collect => "collect",
            Self::Refresh => "refresh",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ControlPlaneRequest {
    Refresh,
    Retry,
    ToggleSound,
    Focus(ControlPlaneTarget),
    CreateConnection {
        name: String,
        transport: RemoteTransport,
        target: String,
        propagate_keybindings: bool,
        auto_forward_ports: bool,
    },
    CreateSession {
        connection: String,
        session: String,
        root: Option<String>,
    },
    CreateWorkspace {
        root: String,
    },
    Stop(ControlPlaneTarget),
    ResetSession(SessionRef),
    DeleteConnection(String),
    DeleteSession(SessionRef),
    DeleteWorkspace(WorkspaceRef),
    Pin(WorkspaceRef, bool),
    Extend(WorkspaceRef),
    Collect(WorkspaceRef),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ConnectionInputField {
    #[default]
    Name,
    Target,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ConnectionInput {
    pub name: String,
    pub target: String,
    pub transport: RemoteTransport,
    pub propagate_keybindings: bool,
    pub auto_forward_ports: bool,
    pub field: ConnectionInputField,
}

impl Default for ConnectionInput {
    fn default() -> Self {
        Self {
            name: String::new(),
            target: String::new(),
            transport: RemoteTransport::Netbird,
            propagate_keybindings: true,
            auto_forward_ports: false,
            field: ConnectionInputField::Name,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ControlPlaneState {
    pub catalog: ControlPlaneCatalog,
    pub candidates: Vec<WorkspaceCandidate>,
    pub section: ControlPlaneSection,
    pub query: String,
    pub selected: usize,
    pub scroll: usize,
    pub search_focused: bool,
    pub action_panel_open: bool,
    pub action_panel_selected: usize,
    pub current_connection: Option<String>,
    pub current_session: Option<SessionRef>,
    pub pinned_workspaces: Vec<WorkspaceRef>,
    pub reconnect_retry_target: Option<SessionRef>,
    pub pending_confirmation: Option<ControlPlaneRequest>,
    pub create_input: Option<String>,
    pub create_workspace: bool,
    pub pending_session_root: Option<String>,
    pub connection_input: Option<ConnectionInput>,
    pub pending_connection_input: Option<ConnectionInput>,
    pub show_help: bool,
    pub loading: bool,
    pub client_epoch: u64,
    pub next_client_request_id: u64,
    pub pending_client_request_id: Option<u64>,
    pub queued_client_operation: Option<crate::protocol::ClientControlPlaneOperation>,
    pub next_client_poll: Option<std::time::Instant>,
    pub reconnect_epoch: u64,
    pub pending_reconnect: Option<SessionRef>,
    pub error: Option<String>,
    pub request: Option<ControlPlaneRequest>,
    pub popup: Rect,
    pub search: Rect,
    pub hint: Rect,
    pub divider: Rect,
    pub tabs: [Rect; 6],
    pub body: Rect,
    pub footer: Rect,
    pub action_panel: Rect,
    pub activate_button: Rect,
    pub create_button: Rect,
    pub session_button: Rect,
    pub stop_button: Rect,
    pub reset_button: Rect,
    pub delete_button: Rect,
    pub retry_button: Rect,
    pub help_button: Rect,
    pub panel_button: Rect,
    pub close_button: Rect,
    pub connection_name_input: Rect,
    pub connection_target_input: Rect,
    pub connection_transport_button: Rect,
    pub connection_keybindings_button: Rect,
    pub connection_port_forward_button: Rect,
    pub governance: Rect,
    pub pin_button: Rect,
    pub unpin_button: Rect,
    pub extend_button: Rect,
    pub collect_button: Rect,
    pub confirm_button: Rect,
    pub cancel_button: Rect,
}

impl ControlPlaneState {
    pub(crate) fn sections(&self) -> &'static [ControlPlaneSection] {
        &CONTROL_PLANE_SECTIONS
    }

    pub(crate) fn open(&mut self) {
        self.section = CONTROL_PLANE_SECTIONS[0];
        self.query.clear();
        self.selected = 0;
        self.scroll = 0;
        self.search_focused = true;
        self.action_panel_open = false;
        self.action_panel_selected = 0;
        self.pending_confirmation = None;
        self.create_input = None;
        self.create_workspace = false;
        self.pending_session_root = None;
        self.connection_input = None;
        self.pending_connection_input = None;
        self.show_help = false;
        self.loading = true;
        self.client_epoch = self.client_epoch.wrapping_add(1);
        self.pending_client_request_id = None;
        self.queued_client_operation = None;
        self.next_client_poll = None;
        if self.reconnect_retry_target.is_none() {
            self.error = None;
        }
        self.request = Some(ControlPlaneRequest::Refresh);
    }

    pub(crate) fn rows(&self) -> Vec<ControlPlaneRow> {
        self.groups()
            .into_iter()
            .flat_map(|group| group.rows)
            .collect()
    }

    /// Keep at most `limit` Directory (discovery-candidate) rows, preserving
    /// order and every non-candidate row. Real workspace rows pass through.
    fn cap_all_candidate_rows(rows: &mut Vec<ControlPlaneRow>, limit: usize) {
        let mut kept = 0;
        rows.retain(|row| {
            if !matches!(row.kind, ControlPlaneRowKind::Directory) {
                return true;
            }
            if kept < limit {
                kept += 1;
                true
            } else {
                false
            }
        });
    }

    pub(crate) fn groups(&self) -> Vec<ControlPlaneGroup> {
        let query = self.query_term().to_lowercase();
        let sections: &[ControlPlaneSection] = match self.section {
            ControlPlaneSection::All => &CONTROL_PLANE_SECTIONS[1..],
            ControlPlaneSection::Commands => std::slice::from_ref(&self.section),
            _ => {
                return vec![ControlPlaneGroup {
                    section: self.section,
                    rows: self.rows_for_section(self.section, &query),
                }]
            }
        };
        sections
            .iter()
            .filter_map(|section| {
                let mut rows = self.rows_for_section(*section, &query);
                // Cap quickstart discovery candidates in grouped `All` so they
                // don't flood the Workspaces group; the dedicated `#` scope is
                // uncapped and renders every matching candidate.
                if matches!(self.section, ControlPlaneSection::All)
                    && matches!(*section, ControlPlaneSection::Workspaces)
                {
                    Self::cap_all_candidate_rows(&mut rows, ALL_CANDIDATE_ROW_LIMIT);
                }
                (!rows.is_empty()).then_some(ControlPlaneGroup {
                    section: *section,
                    rows,
                })
            })
            .collect()
    }

    pub(crate) fn grouped(&self) -> bool {
        matches!(
            self.section,
            ControlPlaneSection::All | ControlPlaneSection::Commands
        )
    }

    fn selected_display_line(&self) -> usize {
        if !self.grouped() {
            return self.selected;
        }
        let mut row_index = 0;
        let mut line = 0;
        for group in self.groups() {
            line += 1;
            for _ in group.rows {
                if row_index == self.selected {
                    return line;
                }
                row_index += 1;
                line += 1;
            }
        }
        0
    }

    fn rows_for_section(&self, section: ControlPlaneSection, query: &str) -> Vec<ControlPlaneRow> {
        let matches = |text: &str| fuzzy_matches(query, &text.to_lowercase());
        match section {
            ControlPlaneSection::All => unreachable!("All rows are composed from scoped sections"),
            ControlPlaneSection::Commands => ControlPlaneCommand::ALL
                .into_iter()
                // Commands match against the label plus the subtitle/description so a
                // description-only query (e.g. "mute") still finds the right command.
                .filter(|command| matches(command.label()) || matches(command.subtitle()))
                .map(|command| ControlPlaneRow {
                    kind: ControlPlaneRowKind::Command,
                    target: ControlPlaneTarget::Command(command),
                    label: command.label().into(),
                    subtitle: command.subtitle().into(),
                    status: String::new(),
                    current: false,
                    can_focus: true,
                    can_stop: false,
                })
                .collect(),
            ControlPlaneSection::Connections => self
                .catalog
                .connections
                .iter()
                .filter(|v| matches(&v.id))
                .map(|v| ControlPlaneRow {
                    kind: ControlPlaneRowKind::Connection,
                    target: ControlPlaneTarget::Connection(v.id.clone()),
                    label: v.id.clone(),
                    subtitle: String::new(),
                    status: freshness(v.health).into(),
                    current: self.current_connection.as_deref() == Some(&v.id),
                    // A failed status refresh must not disable attachment: preparing an
                    // attachment is what bootstraps or updates a configured remote host.
                    can_focus: true,
                    can_stop: false,
                })
                .collect(),
            ControlPlaneSection::Sessions => {
                let mut rows = self
                    .catalog
                    .sessions
                    .iter()
                    .filter(|v| {
                        matches(&format!(
                            "{} {} {}",
                            v.id.connection,
                            v.id.session,
                            v.root.as_deref().unwrap_or("")
                        ))
                    })
                    .map(|v| ControlPlaneRow {
                        kind: ControlPlaneRowKind::Session,
                        target: ControlPlaneTarget::Session(v.id.clone()),
                        label: format!("{} / {}", v.id.connection, v.id.session),
                        subtitle: v.root.clone().unwrap_or_default(),
                        status: if v.root_conflict {
                            "root conflict".into()
                        } else if v.running {
                            freshness(v.freshness).into()
                        } else if v.configured {
                            "configured".into()
                        } else {
                            "stopped".into()
                        },
                        current: self.current_session.as_ref() == Some(&v.id),
                        can_focus: v.actions.focus,
                        can_stop: v.actions.stop,
                    })
                    .collect::<Vec<_>>();
                rows.extend(
                    self.catalog
                        .session_candidates
                        .iter()
                        .filter(|candidate| {
                            matches(&format!(
                                "{} {} {}",
                                candidate.connection, candidate.suggested_name, candidate.root
                            ))
                        })
                        .map(|candidate| ControlPlaneRow {
                            kind: ControlPlaneRowKind::Directory,
                            target: ControlPlaneTarget::SessionDirectory {
                                connection: candidate.connection.clone(),
                                suggested_name: candidate.suggested_name.clone(),
                                root: candidate.root.clone(),
                            },
                            label: candidate.suggested_name.clone(),
                            subtitle: candidate.root.clone(),
                            status: "candidate".into(),
                            current: false,
                            can_focus: true,
                            can_stop: false,
                        }),
                );
                rows
            }
            ControlPlaneSection::Workspaces => {
                let mut rows: Vec<_> = self
                    .catalog
                    .workspaces
                    .iter()
                    .filter(|v| {
                        self.current_session.as_ref().is_none_or(|session| {
                            v.id.connection == session.connection && v.id.session == session.session
                        })
                    })
                    .filter(|v| {
                        matches(&format!("{} {} {}", v.id.connection, v.id.session, v.label))
                    })
                    .map(|v| ControlPlaneRow {
                        kind: ControlPlaneRowKind::Workspace,
                        target: ControlPlaneTarget::Workspace(v.id.clone()),
                        label: v.label.clone(),
                        subtitle: format!("{} / {}", v.id.connection, v.id.session),
                        status: format!("{:?} · {}", v.agent_status, freshness(v.freshness))
                            .to_lowercase(),
                        current: true,
                        can_focus: v.actions.focus,
                        can_stop: v.actions.stop,
                    })
                    .collect();
                if let Some(session) = &self.current_session {
                    rows.extend(
                        self.candidates
                            .iter()
                            .filter(|candidate| {
                                matches(&format!("{} {}", candidate.suggested_name, candidate.path))
                            })
                            .map(|candidate| ControlPlaneRow {
                                kind: ControlPlaneRowKind::Directory,
                                target: ControlPlaneTarget::Candidate {
                                    session: session.clone(),
                                    candidate: candidate.clone(),
                                },
                                label: candidate.suggested_name.clone(),
                                subtitle: candidate.path.clone(),
                                status: candidate.rank.map_or_else(
                                    || format!("{:?}", candidate.source).to_lowercase(),
                                    |rank| format!("zoxide {rank:.1}"),
                                ),
                                current: false,
                                can_focus: true,
                                can_stop: false,
                            }),
                    );
                }
                rows
            }
            ControlPlaneSection::Activities => self
                .catalog
                .agents
                .iter()
                .filter(|v| {
                    self.current_session.as_ref().is_none_or(|session| {
                        v.id.connection == session.connection && v.id.session == session.session
                    })
                })
                .filter(|v| {
                    matches(&format!(
                        "{} {} {} {} {}",
                        v.id.connection, v.id.session, v.id.agent_id, v.label, v.context
                    ))
                })
                .map(|v| ControlPlaneRow {
                    kind: ControlPlaneRowKind::Activity,
                    target: ControlPlaneTarget::Agent(v.id.clone()),
                    label: v.label.clone(),
                    subtitle: v.context.clone(),
                    status: format!("{:?} · {}", v.state, freshness(v.freshness)).to_lowercase(),
                    current: false,
                    can_focus: v.actions.focus,
                    can_stop: v.actions.stop,
                })
                .collect(),
        }
    }

    fn query_term(&self) -> &str {
        let query = self.query.trim();
        if matches!(query.chars().next(), Some('>' | ':' | '#' | '*' | ';')) {
            query[1..].trim_start()
        } else {
            query
        }
    }

    pub(crate) fn update_query_scope(&mut self) {
        let section = match self.query.trim().chars().next() {
            Some('>') => ControlPlaneSection::Connections,
            Some(':') => ControlPlaneSection::Sessions,
            Some('#') => ControlPlaneSection::Workspaces,
            Some('*') => ControlPlaneSection::Activities,
            Some(';') => ControlPlaneSection::Commands,
            _ => ControlPlaneSection::All,
        };
        if self.section != section {
            self.select_section(section);
        }
    }

    pub(crate) fn clamp(&mut self) {
        self.selected = self.selected.min(self.rows().len().saturating_sub(1));
    }
    pub(crate) fn selected_row(&self) -> Option<ControlPlaneRow> {
        self.rows().get(self.selected).cloned()
    }
    pub(crate) fn selected_actions(&self) -> Vec<ControlPlaneAction> {
        use ControlPlaneAction::*;

        let Some(row) = self.selected_row() else {
            return if matches!(
                self.section,
                ControlPlaneSection::All
                    | ControlPlaneSection::Connections
                    | ControlPlaneSection::Sessions
                    | ControlPlaneSection::Workspaces
            ) {
                vec![Create, Refresh]
            } else {
                vec![Refresh]
            };
        };
        if matches!(row.target, ControlPlaneTarget::Command(_)) {
            return vec![Activate];
        }

        let mut actions = Vec::new();
        if row.can_focus {
            actions.push(Activate);
        }
        if matches!(
            self.section,
            ControlPlaneSection::All
                | ControlPlaneSection::Connections
                | ControlPlaneSection::Sessions
                | ControlPlaneSection::Workspaces
        ) {
            actions.push(Create);
        }
        if row.can_stop {
            actions.push(Stop);
        }
        match &row.target {
            ControlPlaneTarget::Connection(_) => actions.push(Delete),
            ControlPlaneTarget::Session(_) => actions.extend([Reset, Delete]),
            ControlPlaneTarget::Workspace(id) => {
                actions.push(Delete);
                actions.push(if self.pinned_workspaces.contains(id) {
                    Unpin
                } else {
                    Pin
                });
                actions.extend([Extend, Collect]);
            }
            _ => {}
        }
        actions.push(Refresh);
        actions
    }
    pub(crate) fn action_label(&self, action: ControlPlaneAction) -> &'static str {
        if action != ControlPlaneAction::Activate {
            return action.label();
        }
        match self.selected_row().map(|row| row.target) {
            Some(ControlPlaneTarget::Command(_)) => "run",
            Some(ControlPlaneTarget::Connection(_)) => "attach",
            Some(ControlPlaneTarget::Session(id)) => {
                if self.current_session.as_ref() == Some(&id) {
                    "switch"
                } else {
                    "attach"
                }
            }
            Some(ControlPlaneTarget::SessionDirectory { .. }) => "new session",
            Some(ControlPlaneTarget::Candidate { .. }) => "new workspace",
            _ => "focus",
        }
    }
    pub(crate) fn select_section(&mut self, section: ControlPlaneSection) {
        self.section = section;
        self.selected = 0;
        self.scroll = 0;
    }
    pub(crate) fn move_selection(&mut self, delta: isize) {
        let len = self.rows().len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        self.selected = self.selected.saturating_add_signed(delta).min(len - 1);
        let height = self.body.height as usize;
        let selected_line = self.selected_display_line();
        if selected_line < self.scroll {
            self.scroll = selected_line;
        } else if height > 0 && selected_line >= self.scroll + height {
            self.scroll = selected_line + 1 - height;
        }
    }
    pub(crate) fn activate(&mut self) {
        let Some(row) = self.selected_row().filter(|row| row.can_focus) else {
            return;
        };
        if let ControlPlaneTarget::Command(command) = row.target {
            match command {
                ControlPlaneCommand::CreateWorkspace => {
                    self.create_input = Some(String::new());
                    self.create_workspace = true;
                    self.pending_session_root = None;
                    self.search_focused = false;
                }
                ControlPlaneCommand::CreateSession => {
                    self.create_input = Some(String::new());
                    self.create_workspace = false;
                    self.pending_session_root = None;
                    self.search_focused = false;
                }
                ControlPlaneCommand::AddConnection => {
                    self.connection_input = Some(ConnectionInput::default())
                }
                ControlPlaneCommand::RefreshCatalog => {
                    self.request = Some(ControlPlaneRequest::Refresh)
                }
                ControlPlaneCommand::ResetSession => {
                    self.pending_confirmation = self
                        .current_session
                        .clone()
                        .map(ControlPlaneRequest::ResetSession)
                }
                ControlPlaneCommand::ToggleSound => {
                    self.request = Some(ControlPlaneRequest::ToggleSound)
                }
            }
            return;
        }
        if let ControlPlaneTarget::SessionDirectory {
            connection,
            suggested_name,
            root,
        } = &row.target
        {
            if self.catalog.sessions.iter().any(|session| {
                session.id.connection == *connection && session.id.session == *suggested_name
            }) {
                self.create_input = Some(suggested_name.clone());
                self.pending_session_root = Some(root.clone());
                self.search_focused = false;
                return;
            }
        }
        self.request = Some(ControlPlaneRequest::Focus(row.target));
    }
    pub(crate) fn stop(&mut self) {
        if let Some(row) = self.selected_row().filter(|r| r.can_stop) {
            self.pending_confirmation = Some(ControlPlaneRequest::Stop(row.target));
        }
    }
    pub(crate) fn pin(&mut self, pinned: bool) {
        let Some(ControlPlaneTarget::Workspace(id)) = self.selected_row().map(|row| row.target)
        else {
            return;
        };
        if pinned {
            if !self.pinned_workspaces.contains(&id) {
                self.pinned_workspaces.push(id.clone());
            }
        } else {
            self.pinned_workspaces.retain(|workspace| workspace != &id);
        }
        self.request = Some(ControlPlaneRequest::Pin(id, pinned));
    }
    pub(crate) fn extend(&mut self) {
        self.request = self.selected_workspace_request(ControlPlaneRequest::Extend);
    }
    pub(crate) fn collect(&mut self) {
        self.pending_confirmation = self.selected_workspace_request(ControlPlaneRequest::Collect);
    }
    pub(crate) fn reset(&mut self) {
        self.pending_confirmation = self.selected_row().and_then(|row| match row.target {
            ControlPlaneTarget::Session(id) => Some(ControlPlaneRequest::ResetSession(id)),
            _ => None,
        });
    }
    pub(crate) fn delete(&mut self) {
        self.pending_confirmation = self.selected_row().and_then(|row| match row.target {
            ControlPlaneTarget::Connection(id) => Some(ControlPlaneRequest::DeleteConnection(id)),
            ControlPlaneTarget::Session(id) => Some(ControlPlaneRequest::DeleteSession(id)),
            ControlPlaneTarget::Workspace(id) => Some(ControlPlaneRequest::DeleteWorkspace(id)),
            _ => None,
        });
    }

    pub(crate) fn run_action(&mut self, action: ControlPlaneAction) {
        match action {
            ControlPlaneAction::Activate => self.activate(),
            ControlPlaneAction::Create => {
                self.create_input = Some(String::new());
                self.create_workspace = self.section == ControlPlaneSection::Workspaces
                    || self.selected_row().is_some_and(|row| {
                        matches!(
                            row.target,
                            ControlPlaneTarget::Workspace(_) | ControlPlaneTarget::Candidate { .. }
                        )
                    });
                self.pending_session_root = None;
            }
            ControlPlaneAction::Stop => self.stop(),
            ControlPlaneAction::Delete => self.delete(),
            ControlPlaneAction::Reset => self.reset(),
            ControlPlaneAction::Pin => self.pin(true),
            ControlPlaneAction::Unpin => self.pin(false),
            ControlPlaneAction::Extend => self.extend(),
            ControlPlaneAction::Collect => self.collect(),
            ControlPlaneAction::Refresh => self.request = Some(ControlPlaneRequest::Refresh),
        }
    }

    /// Submit the active `create_input` form. Shared by keyboard Enter and the
    /// mouse confirm hitbox so validation and request emission stay at parity.
    pub(crate) fn submit_create(&mut self) {
        let Some(input) = self.create_input.clone() else {
            return;
        };
        let trimmed = input.trim();
        if trimmed.is_empty() {
            self.error = Some(if self.create_workspace {
                "workspace path cannot be empty".into()
            } else {
                "session name cannot be empty".into()
            });
            return;
        }
        if self.create_workspace {
            self.request = Some(ControlPlaneRequest::CreateWorkspace {
                root: trimmed.into(),
            });
            self.create_input = None;
            return;
        }
        let session_connection = self
            .selected_row()
            .and_then(|row| match row.target {
                ControlPlaneTarget::Connection(connection) => Some(connection),
                ControlPlaneTarget::Session(session) => Some(session.connection),
                ControlPlaneTarget::SessionDirectory { connection, .. } => Some(connection),
                _ => None,
            })
            .or_else(|| self.current_connection.clone())
            .or_else(|| self.catalog.connections.first().map(|item| item.id.clone()));
        if let Some(connection) = session_connection {
            self.request = Some(ControlPlaneRequest::CreateSession {
                connection,
                session: trimmed.into(),
                root: self.pending_session_root.take(),
            });
            self.create_input = None;
        } else {
            self.error = Some("no connection is available for this session".into());
            self.create_input = None;
        }
    }

    /// Cancel the active `create_input` form. Matches the keyboard Esc path.
    pub(crate) fn cancel_create(&mut self) {
        self.create_input = None;
        self.pending_session_root = None;
    }

    fn selected_workspace_request(
        &self,
        request: impl FnOnce(WorkspaceRef) -> ControlPlaneRequest,
    ) -> Option<ControlPlaneRequest> {
        match self.selected_row()?.target {
            ControlPlaneTarget::Workspace(id) => Some(request(id)),
            _ => None,
        }
    }
    pub(crate) fn compute_geometry(&mut self, area: Rect) {
        let width = area.width.saturating_sub(4).min(96);
        let height = area.height.saturating_sub(2).min(30);
        self.popup = Rect::new(
            area.x + area.width.saturating_sub(width) / 2,
            area.y + area.height.saturating_sub(height) / 2,
            width,
            height,
        );
        let inner = Rect::new(
            self.popup.x.saturating_add(1),
            self.popup.y.saturating_add(1),
            self.popup.width.saturating_sub(2),
            self.popup.height.saturating_sub(2),
        );
        let tab_count = CONTROL_PLANE_SECTIONS.len();
        let tab_width = inner.width / tab_count as u16;
        self.tabs = std::array::from_fn(|i| {
            if i >= tab_count {
                return Rect::default();
            }
            Rect::new(
                inner.x + tab_width * i as u16,
                inner.y,
                if i == tab_count - 1 {
                    inner.width - tab_width * (tab_count as u16 - 1)
                } else {
                    tab_width
                },
                inner.height.min(1),
            )
        });
        self.search = Rect::new(
            inner.x,
            inner.y.saturating_add(1),
            inner.width,
            inner.height.saturating_sub(1).min(1),
        );
        self.hint = Rect::new(
            inner.x,
            inner.y.saturating_add(2),
            inner.width,
            inner.height.saturating_sub(2).min(1),
        );
        self.divider = Rect::new(
            inner.x,
            inner.y.saturating_add(3),
            inner.width,
            inner.height.saturating_sub(3).min(1),
        );
        self.footer = Rect::new(
            inner.x,
            inner.y.saturating_add(inner.height.saturating_sub(1)),
            inner.width,
            inner.height.min(1),
        );
        if self.footer.y <= self.search.y {
            self.search.height = 0;
        }
        if self.footer.y <= self.hint.y {
            self.hint.height = 0;
        }
        if self.footer.y <= self.divider.y {
            self.divider.height = 0;
        }
        // Two-row footer: governance is the contextual action row (row 1) placed
        // directly above footer, the persistent controls row (row 2). On tiny
        // terminals where both rows cannot fit, governance collapses so the
        // persistent controls stay visible and the body keeps the remaining space.
        let header_bottom = inner.y.saturating_add(4);
        let governance_y = self.footer.y.saturating_sub(1);
        if governance_y > header_bottom && governance_y < self.footer.y {
            self.governance = Rect::new(inner.x, governance_y, inner.width, self.footer.height);
        } else {
            self.governance = Rect::default();
        }
        let body_top = header_bottom.min(self.footer.y);
        let body_bottom = if self.governance.height > 0 {
            self.governance.y
        } else {
            self.footer.y
        };
        self.body = Rect::new(
            inner.x,
            body_top,
            inner.width,
            body_bottom.saturating_sub(body_top),
        );
        // Reset every footer/governance hitbox; only the segments laid out below
        // are live, so a click can never land on a label that isn't rendered.
        let blank = Rect::default();
        self.activate_button = blank;
        self.create_button = blank;
        self.session_button = blank;
        self.stop_button = blank;
        self.reset_button = blank;
        self.delete_button = blank;
        self.retry_button = blank;
        self.help_button = blank;
        self.panel_button = blank;
        self.close_button = blank;
        self.pin_button = blank;
        self.unpin_button = blank;
        self.extend_button = blank;
        self.collect_button = blank;
        self.confirm_button = blank;
        self.cancel_button = blank;
        let clamp_seg = |x: u16, w: u16, row: Rect| {
            let max = row.width.saturating_sub(x);
            Rect::new(row.x.saturating_add(x), row.y, w.min(max), row.height)
        };
        if self.connection_input.is_some() {
            // enter Save · esc Cancel (isolated)
            self.confirm_button = clamp_seg(0, 10, self.footer);
            self.cancel_button = clamp_seg(13, 10, self.footer);
        } else if self.create_input.is_some() {
            // enter Create · esc Cancel (isolated; create kind already in state)
            let verb = if self.create_workspace {
                "Create workspace"
            } else {
                "Create session"
            };
            let confirm_w = 6u16.saturating_add(verb.chars().count() as u16);
            self.confirm_button = clamp_seg(0, confirm_w, self.footer);
            self.cancel_button = clamp_seg(confirm_w.saturating_add(3), 10, self.footer);
        } else if self.pending_confirmation.is_some() {
            // enter Confirm · esc Cancel
            self.confirm_button = clamp_seg(0, 13, self.footer);
            self.cancel_button = clamp_seg(16, 10, self.footer);
        } else if let Some(error) = &self.error {
            // Error footer is isolated. Retry errors keep retry + dismiss;
            // plain errors get a real dismiss hitbox that clears the error.
            let error_w = crate::ui::display_width_u16(error);
            if self.reconnect_retry_target.is_some() {
                // ↻ retry  {error}  ·  esc dismiss
                self.retry_button = clamp_seg(0, 7, self.footer);
                let dismiss_x = 7u16
                    .saturating_add(2)
                    .saturating_add(error_w)
                    .saturating_add(3);
                self.cancel_button = clamp_seg(dismiss_x, 11, self.footer);
            } else {
                // ! {error}  ·  esc dismiss
                let dismiss_x = 2u16.saturating_add(error_w).saturating_add(3);
                self.cancel_button = clamp_seg(dismiss_x, 11, self.footer);
            }
        } else {
            // Normal state. Contextual actions live on the governance row only
            // when it fits; on tiny terminals they collapse first. Persistent
            // controls always lay out on the footer when it has any height, so
            // `a panel · ? help · esc close` stays reachable even when the
            // contextual row is omitted.
            if self.governance.height > 0 {
                let mut x = 0u16;
                for (i, action) in self.selected_actions().iter().enumerate() {
                    if i > 0 {
                        x = x.saturating_add(3);
                    }
                    let w = (action.key().chars().count() as u16)
                        .saturating_add(1)
                        .saturating_add(self.action_label(*action).chars().count() as u16);
                    let rect = clamp_seg(x, w, self.governance);
                    match action {
                        ControlPlaneAction::Activate => self.activate_button = rect,
                        ControlPlaneAction::Create => self.create_button = rect,
                        ControlPlaneAction::Stop => self.stop_button = rect,
                        ControlPlaneAction::Delete => self.delete_button = rect,
                        ControlPlaneAction::Reset => self.reset_button = rect,
                        ControlPlaneAction::Pin => self.pin_button = rect,
                        ControlPlaneAction::Unpin => self.unpin_button = rect,
                        ControlPlaneAction::Extend => self.extend_button = rect,
                        ControlPlaneAction::Collect => self.collect_button = rect,
                        ControlPlaneAction::Refresh => self.retry_button = rect,
                    }
                    x = x.saturating_add(w);
                }
            }
            if self.footer.height > 0 {
                // a panel · ? help · esc close
                let mut cx = 0u16;
                self.panel_button = clamp_seg(cx, 7, self.footer);
                cx = cx.saturating_add(7).saturating_add(3);
                self.help_button = clamp_seg(cx, 6, self.footer);
                cx = cx.saturating_add(6).saturating_add(3);
                self.close_button = clamp_seg(cx, 9, self.footer);
            }
        }
        self.connection_name_input = Rect::new(
            self.body.x,
            self.body.y,
            self.body.width,
            self.body.height.min(1),
        );
        self.connection_target_input = Rect::new(
            self.body.x,
            self.body.y.saturating_add(1),
            self.body.width,
            self.body.height.saturating_sub(1).min(1),
        );
        self.connection_transport_button = Rect::new(
            self.body.x,
            self.body.y.saturating_add(3),
            20.min(self.body.width),
            self.body.height.saturating_sub(3).min(1),
        );
        self.connection_keybindings_button = Rect::new(
            self.body.x,
            self.body.y.saturating_add(4),
            28.min(self.body.width),
            self.body.height.saturating_sub(4).min(1),
        );
        self.connection_port_forward_button = Rect::new(
            self.body.x,
            self.body.y.saturating_add(5),
            28.min(self.body.width),
            self.body.height.saturating_sub(5).min(1),
        );
        let action_count = self.selected_actions().len() as u16;
        let panel_width = self.body.width.min(32);
        let panel_height = self.body.height.min(action_count.saturating_add(2));
        self.action_panel = Rect::new(
            self.body
                .x
                .saturating_add(self.body.width.saturating_sub(panel_width)),
            self.body
                .y
                .saturating_add(self.body.height.saturating_sub(panel_height)),
            panel_width,
            panel_height,
        );
        self.action_panel_selected = self
            .action_panel_selected
            .min(action_count.saturating_sub(1) as usize);
        self.move_selection(0);
    }
    pub(crate) fn action_at(&self, col: u16, row: u16) -> Option<usize> {
        let inner = Rect::new(
            self.action_panel.x.saturating_add(1),
            self.action_panel.y.saturating_add(1),
            self.action_panel.width.saturating_sub(2),
            self.action_panel.height.saturating_sub(2),
        );
        contains(inner, col, row)
            .then(|| usize::from(row - inner.y))
            .filter(|index| *index < self.selected_actions().len())
    }

    pub(crate) fn row_at(&self, col: u16, row: u16) -> Option<usize> {
        let line =
            contains(self.body, col, row).then(|| self.scroll + usize::from(row - self.body.y))?;
        if !self.grouped() {
            return (line < self.rows().len()).then_some(line);
        }
        let mut display_line = 0;
        let mut row_index = 0;
        for group in self.groups() {
            if line == display_line {
                return None;
            }
            display_line += 1;
            for _ in group.rows {
                if line == display_line {
                    return Some(row_index);
                }
                display_line += 1;
                row_index += 1;
            }
        }
        None
    }
}

pub(crate) fn handle_key(state: &mut ControlPlaneState, key: KeyEvent) -> bool {
    if state.pending_confirmation.is_some() {
        match key.code {
            KeyCode::Enter | KeyCode::Char('y') => {
                state.request = state.pending_confirmation.take()
            }
            KeyCode::Esc | KeyCode::Char('n') => state.pending_confirmation = None,
            _ => {}
        }
        return false;
    }
    if let Some(input) = &mut state.connection_input {
        state.error = None;
        match key.code {
            KeyCode::Esc => state.connection_input = None,
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Up | KeyCode::Down => {
                input.field = match input.field {
                    ConnectionInputField::Name => ConnectionInputField::Target,
                    ConnectionInputField::Target => ConnectionInputField::Name,
                };
            }
            KeyCode::Char('t') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                input.transport = match input.transport {
                    RemoteTransport::Openssh => RemoteTransport::Netbird,
                    RemoteTransport::Netbird => RemoteTransport::Openssh,
                };
            }
            KeyCode::Char('k') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                input.propagate_keybindings = !input.propagate_keybindings;
            }
            KeyCode::Char('f') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                input.auto_forward_ports = !input.auto_forward_ports;
            }
            KeyCode::Enter if input.field == ConnectionInputField::Name => {
                input.field = ConnectionInputField::Target;
            }
            KeyCode::Enter => {
                if input.name.trim().is_empty() || input.target.trim().is_empty() {
                    state.error = Some("connection name and target are required".into());
                } else {
                    state.request = Some(ControlPlaneRequest::CreateConnection {
                        name: input.name.trim().into(),
                        transport: input.transport,
                        target: input.target.trim().into(),
                        propagate_keybindings: input.propagate_keybindings,
                        auto_forward_ports: input.auto_forward_ports,
                    });
                    state.connection_input = None;
                }
            }
            KeyCode::Backspace => match input.field {
                ConnectionInputField::Name => {
                    input.name.pop();
                }
                ConnectionInputField::Target => {
                    input.target.pop();
                }
            },
            KeyCode::Char(c) => match input.field {
                ConnectionInputField::Name => input.name.push(c),
                ConnectionInputField::Target => input.target.push(c),
            },
            _ => {}
        }
        return false;
    }
    if state.create_input.is_some() {
        match key.code {
            KeyCode::Enter => state.submit_create(),
            KeyCode::Backspace => {
                if let Some(input) = &mut state.create_input {
                    input.pop();
                }
            }
            KeyCode::Char(c) => {
                if let Some(input) = &mut state.create_input {
                    input.push(c);
                }
            }
            KeyCode::Esc => state.cancel_create(),
            _ => {}
        }
        return false;
    }
    if state.show_help {
        if matches!(key.code, KeyCode::Esc | KeyCode::Char('?')) {
            state.show_help = false;
        }
        return false;
    }
    if state.error.is_some() {
        match key.code {
            KeyCode::Esc => state.error = None,
            KeyCode::Char('r') if state.reconnect_retry_target.is_some() => {
                state.request = Some(ControlPlaneRequest::Retry)
            }
            _ => {}
        }
        return false;
    }
    let control = key.modifiers.contains(KeyModifiers::CONTROL);
    let alt = key.modifiers.contains(KeyModifiers::ALT);
    let superr = key.modifiers.contains(KeyModifiers::SUPER);
    if state.action_panel_open {
        let action_count = state.selected_actions().len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('a') => state.action_panel_open = false,
            KeyCode::Up => {
                state.action_panel_selected = state.action_panel_selected.saturating_sub(1)
            }
            KeyCode::Down => {
                state.action_panel_selected =
                    (state.action_panel_selected + 1).min(action_count.saturating_sub(1))
            }
            KeyCode::Enter => {
                if let Some(action) = state
                    .selected_actions()
                    .get(state.action_panel_selected)
                    .copied()
                {
                    state.action_panel_open = false;
                    state.run_action(action);
                }
            }
            _ => {}
        }
        return false;
    }
    match key.code {
        KeyCode::Esc => {
            if state.search_focused {
                state.search_focused = false;
                return false;
            } else {
                return true;
            }
        }
        KeyCode::Char('a') if !state.search_focused && !control && !alt && !superr => {
            state.action_panel_open = true;
            state.action_panel_selected = 0;
        }
        KeyCode::Char('?') => state.show_help = true,
        KeyCode::Char('+') if state.section == ControlPlaneSection::Connections => {
            state.connection_input = Some(ConnectionInput::default())
        }
        KeyCode::Char('a') if control && state.section == ControlPlaneSection::Connections => {
            state.connection_input = Some(ConnectionInput::default())
        }
        // ponytail: ctrl+n/p keep search focus so typing continues filtering; arrows stay as designed.
        KeyCode::Char('n') if control => {
            state.move_selection(1);
        }
        KeyCode::Char('p') if control => {
            state.move_selection(-1);
        }
        KeyCode::Char('x') if control => state.stop(),
        // ctrl+k opens the action panel only in command mode; while search is focused it is a no-op.
        KeyCode::Char('k') if control && !state.search_focused => {
            state.action_panel_open = true;
            state.action_panel_selected = 0;
        }
        KeyCode::Char('d') if control => state.delete(),
        KeyCode::Char('r') if control => state.request = Some(ControlPlaneRequest::Refresh),
        KeyCode::Tab | KeyCode::Right => {
            let sections = state.sections();
            let index = sections
                .iter()
                .position(|section| *section == state.section)
                .unwrap_or(0);
            state.select_section(sections[(index + 1) % sections.len()]);
        }
        KeyCode::BackTab | KeyCode::Left => {
            let sections = state.sections();
            let index = sections
                .iter()
                .position(|section| *section == state.section)
                .unwrap_or(0);
            state.select_section(sections[(index + sections.len() - 1) % sections.len()]);
        }
        KeyCode::Up => {
            state.search_focused = false;
            state.move_selection(-1)
        }
        KeyCode::Down => {
            state.search_focused = false;
            state.move_selection(1)
        }
        KeyCode::Enter => state.activate(),
        KeyCode::Char(c) if !state.search_focused && ControlPlaneAction::from_key(c).is_some() => {
            if let Some(action) = ControlPlaneAction::from_key(c) {
                if state.selected_actions().contains(&action) {
                    state.run_action(action);
                }
            }
        }
        KeyCode::Char('/') => state.search_focused = true,
        KeyCode::Backspace if state.search_focused => {
            state.query.pop();
            state.update_query_scope();
            state.clamp();
        }
        // control combos are commands, never inserted text; keeps ctrl+k a no-op while searching.
        KeyCode::Char(c) if state.search_focused && !control => {
            state.query.push(c);
            state.update_query_scope();
            state.clamp();
        }
        _ => {}
    }
    false
}

fn freshness(value: Freshness) -> &'static str {
    match value {
        Freshness::Fresh => "online",
        Freshness::Stale => "stale",
        Freshness::Disconnected => "disconnected",
    }
}
fn fuzzy_matches(query: &str, text: &str) -> bool {
    query.is_empty()
        || query
            .chars()
            .try_fold(0, |at, c| text[at..].find(c).map(|n| at + n + c.len_utf8()))
            .is_some()
}
fn contains(rect: Rect, col: u16, row: u16) -> bool {
    col >= rect.x
        && col < rect.x.saturating_add(rect.width)
        && row >= rect.y
        && row < rect.y.saturating_add(rect.height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control_plane_read::{Actions, ConnectionView};
    use crossterm::event::KeyModifiers;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn fuzzy_search_is_ordered_and_geometry_handles_small_terminals() {
        assert!(fuzzy_matches("lcl", "local"));
        assert!(!fuzzy_matches("lcx", "local"));
        let mut s = ControlPlaneState::default();
        s.compute_geometry(Rect::new(0, 0, 3, 2));
        assert!(s.body.width <= 3);
    }

    #[test]
    fn palette_action_panel_handles_keyboard_and_small_geometry() {
        let mut state = ControlPlaneState {
            ..ControlPlaneState::default()
        };
        state.compute_geometry(Rect::new(0, 0, 12, 7));
        assert!(state.action_panel.x >= state.body.x);
        assert!(state.action_panel.y >= state.body.y);
        assert!(state.action_panel.right() <= state.body.right());
        assert_eq!(state.action_panel.bottom(), state.body.bottom());
        assert!(state.action_panel.bottom() <= state.footer.y);

        state.search_focused = false;
        assert!(!handle_key(&mut state, key(KeyCode::Char('a'))));
        assert!(state.action_panel_open);
        assert!(!handle_key(&mut state, key(KeyCode::Down)));
        assert_eq!(state.action_panel_selected, 0);
        assert!(!handle_key(&mut state, key(KeyCode::Esc)));
        assert!(!state.action_panel_open);
        assert!(!handle_key(&mut state, key(KeyCode::Char('a'))));
        assert!(!handle_key(&mut state, key(KeyCode::Enter)));
        assert!(!state.action_panel_open);
        assert_eq!(state.create_input.as_deref(), Some(""));

        let mut focused = ControlPlaneState {
            search_focused: true,
            ..ControlPlaneState::default()
        };
        handle_key(&mut focused, key(KeyCode::Char('a')));
        assert!(!focused.action_panel_open);
        assert_eq!(focused.query, "a");
    }

    #[test]
    fn action_panel_hit_area_maps_only_action_rows() {
        let mut state = ControlPlaneState {
            ..ControlPlaneState::default()
        };
        state.compute_geometry(Rect::new(0, 0, 80, 24));
        assert_eq!(
            state.action_at(state.action_panel.x + 1, state.action_panel.y + 1),
            Some(0)
        );
        assert_eq!(
            state.action_at(state.action_panel.x, state.action_panel.y),
            None
        );
    }

    #[test]
    fn palette_leading_tokens_scope_and_filter_without_breaking_tab() {
        let cases = [
            ('>', ControlPlaneSection::Connections),
            (':', ControlPlaneSection::Sessions),
            ('#', ControlPlaneSection::Workspaces),
            ('*', ControlPlaneSection::Activities),
            (';', ControlPlaneSection::Commands),
        ];
        for (token, section) in cases {
            let mut state = ControlPlaneState {
                search_focused: true,
                ..ControlPlaneState::default()
            };
            handle_key(&mut state, key(KeyCode::Char(token)));
            handle_key(&mut state, key(KeyCode::Char(' ')));
            handle_key(&mut state, key(KeyCode::Char('x')));
            assert_eq!(state.section, section);
            assert_eq!(state.query_term(), "x");
        }

        let mut state = ControlPlaneState {
            search_focused: true,
            ..ControlPlaneState::default()
        };
        handle_key(&mut state, key(KeyCode::Char(';')));
        for c in " rfrsh".chars() {
            handle_key(&mut state, key(KeyCode::Char(c)));
        }
        assert_eq!(state.rows().len(), 1);
        assert_eq!(state.rows()[0].label, "Refresh catalog");

        state.query = ">".into();
        state.update_query_scope();
        handle_key(&mut state, key(KeyCode::Tab));
        assert_eq!(state.section, ControlPlaneSection::Sessions);
        handle_key(&mut state, key(KeyCode::Backspace));
        assert_eq!(state.section, ControlPlaneSection::All);
    }

    #[test]
    fn command_catalog_composes_into_all_and_fuzzy_filters() {
        let mut state = ControlPlaneState::default();
        let rows = state.rows();
        assert_eq!(rows.len(), 6);
        assert!(rows
            .iter()
            .all(|row| row.kind == ControlPlaneRowKind::Command));

        state.section = ControlPlaneSection::Commands;
        state.query = "rfrsh".into();
        let rows = state.rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].label, "Refresh catalog");
    }

    #[test]
    fn commands_fuzzy_match_subtitle_so_description_only_queries_find_the_command() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Commands,
            ..Default::default()
        };

        // "mute" only appears in the ToggleSound subtitle/description, not the label.
        state.query = "mute".into();
        let rows = state.rows();
        assert_eq!(rows.len(), 1, "description-only query matches one command");
        assert_eq!(rows[0].label, "Toggle sound");

        // "remote" only appears in the AddConnection subtitle.
        state.query = "remote".into();
        let rows = state.rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].label, "Add connection");

        // Label matching still works unchanged.
        state.query = "create".into();
        let rows = state.rows();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().any(|r| r.label == "Create workspace"));
        assert!(rows.iter().any(|r| r.label == "Create session"));
    }

    #[test]
    fn palette_all_exposes_all_five_groups() {
        let mut state = ControlPlaneState {
            ..ControlPlaneState::default()
        };
        state.catalog.connections.push(ConnectionView {
            id: "local".into(),
            health: Freshness::Fresh,
            actions: Actions {
                inspect: false,
                focus: false,
                stop: false,
            },
        });
        state
            .catalog
            .sessions
            .push(crate::control_plane_read::SessionView {
                id: SessionRef {
                    connection: "local".into(),
                    session: "main".into(),
                },
                running: true,
                configured: true,
                root: None,
                root_conflict: false,
                freshness: Freshness::Fresh,
                actions: Actions {
                    inspect: false,
                    focus: false,
                    stop: false,
                },
            });
        state
            .catalog
            .workspaces
            .push(crate::control_plane_read::WorkspaceView {
                id: WorkspaceRef {
                    connection: "local".into(),
                    session: "main".into(),
                    workspace_id: "axis".into(),
                },
                label: "axis".into(),
                agent_status: crate::api::schema::AgentStatus::Idle,
                freshness: Freshness::Fresh,
                actions: Actions {
                    inspect: false,
                    focus: false,
                    stop: false,
                },
            });
        state
            .catalog
            .agents
            .push(crate::control_plane_read::AgentView {
                id: AgentRef {
                    connection: "local".into(),
                    session: "main".into(),
                    workspace_id: "axis".into(),
                    tab_id: "tab".into(),
                    pane_id: "pane".into(),
                    agent_id: "agent".into(),
                },
                label: "pi".into(),
                context: String::new(),
                state: crate::api::schema::AgentStatus::Working,
                freshness: Freshness::Fresh,
                actions: Actions {
                    inspect: false,
                    focus: false,
                    stop: false,
                },
            });

        let groups = state.groups();
        assert_eq!(
            groups
                .iter()
                .map(|group| (group.label(), group.rows.len()))
                .collect::<Vec<_>>(),
            [
                ("COMMANDS", 6),
                ("CONNECTIONS", 1),
                ("SESSIONS", 1),
                ("WORKSPACES", 1),
                ("ACTIVITIES", 1),
            ]
        );
    }

    #[test]
    fn grouped_tiny_geometry_keeps_search_body_and_footer_disjoint() {
        let mut state = ControlPlaneState {
            ..ControlPlaneState::default()
        };
        state.compute_geometry(Rect::new(0, 0, 12, 7));

        assert!(state.search.height == 0 || state.search.y + state.search.height <= state.body.y);
        assert!(state.body.height == 0 || state.body.y + state.body.height <= state.footer.y);
        assert!(state.search.height == 0 || state.search.y + state.search.height <= state.footer.y);
    }

    #[test]
    fn grouped_scroll_tracks_global_selection_and_headers() {
        let mut state = ControlPlaneState::default();
        state.catalog.connections.push(ConnectionView {
            id: "local".into(),
            health: Freshness::Fresh,
            actions: Actions {
                inspect: true,
                focus: true,
                stop: false,
            },
        });
        state.body = Rect::new(2, 4, 40, 3);
        state.selected = 6;
        state.move_selection(0);

        assert_eq!(state.scroll, 6);
        assert_eq!(state.selected_row().expect("selected row").label, "local");
        assert_eq!(state.row_at(2, 4), Some(5));
        assert_eq!(state.row_at(2, 5), None);
        assert_eq!(state.row_at(2, 6), Some(6));
    }

    #[test]
    fn command_activation_reuses_existing_flows() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Commands,
            ..ControlPlaneState::default()
        };

        state.selected = 0;
        state.activate();
        assert_eq!(state.create_input.as_deref(), Some(""));
        assert!(state.create_workspace);
        for c in "/tmp/project".chars() {
            handle_key(&mut state, key(KeyCode::Char(c)));
        }
        handle_key(&mut state, key(KeyCode::Enter));
        assert_eq!(
            state.request.take(),
            Some(ControlPlaneRequest::CreateWorkspace {
                root: "/tmp/project".into()
            })
        );

        state.create_input = None;
        state.selected = 2;
        state.activate();
        assert!(state.connection_input.is_some());
        state.connection_input = None;

        state.selected = 3;
        state.activate();
        assert_eq!(state.request.take(), Some(ControlPlaneRequest::Refresh));

        state.selected = 5;
        state.activate();
        assert_eq!(state.request, Some(ControlPlaneRequest::ToggleSound));
    }

    #[test]
    fn reset_command_uses_current_session_confirmation() {
        let session = SessionRef {
            connection: "local".into(),
            session: "main".into(),
        };
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Commands,
            current_session: Some(session.clone()),
            selected: 4,
            ..ControlPlaneState::default()
        };
        state.activate();
        assert_eq!(
            state.pending_confirmation,
            Some(ControlPlaneRequest::ResetSession(session))
        );
    }

    #[test]
    fn disconnected_configured_connection_remains_activatable() {
        let mut s = ControlPlaneState::default();
        s.catalog.connections.push(ConnectionView {
            id: "remote".into(),
            health: Freshness::Disconnected,
            actions: Actions {
                inspect: false,
                focus: false,
                stop: false,
            },
        });
        s.section = ControlPlaneSection::Connections;
        s.search_focused = false;
        handle_key(&mut s, key(KeyCode::Enter));
        assert_eq!(
            s.request,
            Some(ControlPlaneRequest::Focus(ControlPlaneTarget::Connection(
                "remote".into()
            )))
        );
        assert_eq!(s.rows()[0].status, "disconnected");
    }

    #[test]
    fn keyboard_matrix_search_sections_focus_retry_and_confirmation() {
        let mut s = ControlPlaneState::default();
        s.catalog.connections.push(ConnectionView {
            id: "local".into(),
            health: Freshness::Fresh,
            actions: Actions {
                inspect: true,
                focus: false,
                stop: false,
            },
        });
        s.open();
        assert!(matches!(
            s.request.take(),
            Some(ControlPlaneRequest::Refresh)
        ));
        handle_key(&mut s, key(KeyCode::Char('l')));
        assert_eq!(s.query, "l");
        s.select_section(ControlPlaneSection::Connections);
        handle_key(&mut s, key(KeyCode::Down));
        assert!(!s.search_focused);
        handle_key(&mut s, key(KeyCode::Enter));
        assert!(matches!(
            s.request.take(),
            Some(ControlPlaneRequest::Focus(ControlPlaneTarget::Connection(
                _
            )))
        ));
        handle_key(&mut s, key(KeyCode::Tab));
        assert_eq!(s.section, ControlPlaneSection::Sessions);
        handle_key(&mut s, key(KeyCode::Char('r')));
        assert_eq!(s.request.take(), Some(ControlPlaneRequest::Refresh));
    }

    #[test]
    fn sessions_open_on_all_and_combine_connection_and_session_rows() {
        let mut state = ControlPlaneState::default();
        state.catalog.connections.push(ConnectionView {
            id: "local".into(),
            health: Freshness::Fresh,
            actions: Actions {
                inspect: true,
                focus: true,
                stop: false,
            },
        });
        state
            .catalog
            .sessions
            .push(crate::control_plane_read::SessionView {
                id: SessionRef {
                    connection: "local".into(),
                    session: "default".into(),
                },
                running: true,
                configured: false,
                root: None,
                root_conflict: false,
                freshness: Freshness::Fresh,
                actions: Actions {
                    inspect: true,
                    focus: true,
                    stop: true,
                },
            });

        state
            .catalog
            .session_candidates
            .push(crate::control_plane_read::SessionCandidateView {
                connection: "local".into(),
                suggested_name: "project-x".into(),
                root: "/work/project-x".into(),
            });

        state.open();
        let rows = state.rows();
        assert_eq!(state.section, ControlPlaneSection::All);
        assert_eq!(rows.len(), 9);
        assert!(rows[..6]
            .iter()
            .all(|row| row.kind == ControlPlaneRowKind::Command));
        assert_eq!(rows[6].kind, ControlPlaneRowKind::Connection);
        assert_eq!(rows[7].kind, ControlPlaneRowKind::Session);
        assert_eq!(rows[8].kind, ControlPlaneRowKind::Directory);
        state.selected = 8;
        state.activate();
        assert!(matches!(
            state.request,
            Some(ControlPlaneRequest::Focus(
                ControlPlaneTarget::SessionDirectory { ref root, .. }
            )) if root == "/work/project-x"
        ));
    }

    #[test]
    fn finder_opens_on_workspaces_and_stays_in_current_session() {
        let mut s = ControlPlaneState {
            current_session: Some(SessionRef {
                connection: "local".into(),
                session: "current".into(),
            }),
            ..ControlPlaneState::default()
        };
        for session in ["current", "other"] {
            s.catalog
                .workspaces
                .push(crate::control_plane_read::WorkspaceView {
                    id: WorkspaceRef {
                        connection: "local".into(),
                        session: session.into(),
                        workspace_id: session.into(),
                    },
                    label: session.into(),
                    agent_status: crate::api::schema::AgentStatus::Idle,
                    freshness: Freshness::Fresh,
                    actions: Actions {
                        inspect: false,
                        focus: false,
                        stop: false,
                    },
                });
        }

        s.open();
        assert_eq!(s.section, ControlPlaneSection::All);
        assert!(s.search_focused);
        assert_eq!(s.rows().len(), 7);
        let workspace = s
            .rows()
            .into_iter()
            .find(|row| row.kind == ControlPlaneRowKind::Workspace)
            .expect("workspace row");
        assert_eq!(workspace.label, "current");
        assert!(workspace.current);
        assert!(workspace.status.starts_with("idle ·"));
        handle_key(&mut s, key(KeyCode::Tab));
        assert_eq!(s.section, ControlPlaneSection::Commands);
        handle_key(&mut s, key(KeyCode::Tab));
        assert_eq!(s.section, ControlPlaneSection::Connections);
        handle_key(&mut s, key(KeyCode::Tab));
        assert_eq!(s.section, ControlPlaneSection::Sessions);
        handle_key(&mut s, key(KeyCode::Tab));
        assert_eq!(s.section, ControlPlaneSection::Workspaces);
        handle_key(&mut s, key(KeyCode::Tab));
        assert_eq!(s.section, ControlPlaneSection::Activities);
        handle_key(&mut s, key(KeyCode::Tab));
        assert_eq!(s.section, ControlPlaneSection::All);
    }

    #[test]
    fn agent_rows_use_human_labels_and_workspace_tab_context() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Activities,
            current_session: Some(SessionRef {
                connection: "local".into(),
                session: "default".into(),
            }),
            ..ControlPlaneState::default()
        };
        state
            .catalog
            .agents
            .push(crate::control_plane_read::AgentView {
                id: AgentRef {
                    connection: "local".into(),
                    session: "default".into(),
                    workspace_id: "workspace-1".into(),
                    tab_id: "tab-1".into(),
                    pane_id: "pane-1".into(),
                    agent_id: "terminal-opaque-id".into(),
                },
                label: "homelab · pi".into(),
                context: "tab 1".into(),
                state: crate::api::schema::AgentStatus::Working,
                freshness: Freshness::Fresh,
                actions: Actions {
                    inspect: true,
                    focus: true,
                    stop: true,
                },
            });

        let row = state.rows().pop().expect("agent row");
        assert_eq!(row.label, "homelab · pi");
        assert!(row.subtitle.contains("tab 1"));
        assert!(!row.label.contains("terminal-opaque-id"));
    }

    #[test]
    fn workspace_candidates_are_searchable_typed_rows_with_rank() {
        let mut s = ControlPlaneState {
            section: ControlPlaneSection::All,
            current_session: Some(SessionRef {
                connection: "local".into(),
                session: "main".into(),
            }),
            query: "proj".into(),
            ..ControlPlaneState::default()
        };
        s.candidates.push(WorkspaceCandidate {
            path: "/tmp/project".into(),
            suggested_name: "project".into(),
            source: crate::api::schema::WorkspaceCandidateSource::Zoxide,
            rank: Some(42.0),
        });
        let row = s.rows().pop().expect("candidate row");
        assert_eq!(row.kind, ControlPlaneRowKind::Directory);
        assert!(matches!(row.target, ControlPlaneTarget::Candidate { .. }));
        assert!(row.status.contains("zoxide 42.0"));
        assert!(row.subtitle.contains("/tmp/project"));
        assert!(!row.status.contains("/tmp"));
    }

    #[test]
    fn footer_hit_areas_stay_bounded_on_tiny_terminals() {
        let mut s = ControlPlaneState::default();
        s.compute_geometry(Rect::new(4, 3, 12, 7));
        // Contextual action hitboxes live on the governance row when it can fit,
        // and collapse to blank rects when the terminal is too small for two rows.
        let contextual = [
            s.activate_button,
            s.create_button,
            s.stop_button,
            s.delete_button,
            s.reset_button,
            s.retry_button,
            s.pin_button,
            s.unpin_button,
            s.extend_button,
            s.collect_button,
        ];
        if s.governance.height > 0 {
            for hit in contextual {
                if hit.width == 0 {
                    continue;
                }
                assert!(hit.x >= s.governance.x);
                assert!(
                    hit.x.saturating_add(hit.width)
                        <= s.governance.x.saturating_add(s.governance.width)
                );
                assert_eq!(hit.y, s.governance.y);
            }
        } else {
            for hit in contextual {
                assert_eq!(
                    hit,
                    Rect::default(),
                    "contextual hitbox collapsed on tiny terminal"
                );
            }
        }
        // Persistent controls and form/confirm hitboxes always live on the footer row.
        for hit in [
            s.confirm_button,
            s.cancel_button,
            s.panel_button,
            s.help_button,
            s.close_button,
        ] {
            if hit.width == 0 {
                continue;
            }
            assert!(hit.x >= s.footer.x);
            assert!(hit.x.saturating_add(hit.width) <= s.footer.x.saturating_add(s.footer.width));
            assert_eq!(hit.y, s.footer.y);
        }
    }

    #[test]
    fn connection_form_save_and_cancel_hitboxes_match_footer_labels() {
        let mut state = ControlPlaneState {
            connection_input: Some(ConnectionInput::default()),
            ..ControlPlaneState::default()
        };
        state.compute_geometry(Rect::new(0, 0, 80, 24));
        assert_eq!(state.confirm_button.x, state.footer.x);
        assert_eq!(state.confirm_button.width, 10);
        assert_eq!(state.cancel_button.x, state.footer.x + 13);
        assert_eq!(state.cancel_button.width, 10);
    }

    #[test]
    fn create_form_confirm_and_cancel_hitboxes_match_kind_specific_labels() {
        // Workspace create: "enter Create workspace" = 22, then " · ", then "esc Cancel".
        let mut state = ControlPlaneState {
            create_input: Some(String::new()),
            create_workspace: true,
            ..ControlPlaneState::default()
        };
        state.compute_geometry(Rect::new(0, 0, 80, 24));
        assert_eq!(state.confirm_button.x, state.footer.x);
        assert_eq!(state.confirm_button.width, 22);
        assert_eq!(state.cancel_button.x, state.footer.x + 25);
        assert_eq!(state.cancel_button.width, 10);
        // Contextual and persistent hits are blank in the create state.
        assert_eq!(state.activate_button, Rect::default());
        assert_eq!(state.create_button, Rect::default());
        assert_eq!(state.panel_button, Rect::default());

        // Session create: "enter Create session" = 20, then " · ", then "esc Cancel".
        let mut state = ControlPlaneState {
            create_input: Some(String::new()),
            create_workspace: false,
            ..ControlPlaneState::default()
        };
        state.compute_geometry(Rect::new(0, 0, 80, 24));
        assert_eq!(state.confirm_button.width, 20);
        assert_eq!(state.cancel_button.x, state.footer.x + 23);
    }

    #[test]
    fn error_dismiss_hitbox_follows_error_text_and_retry_keeps_both() {
        // Plain error: "! boom" (6) + " · " (3) => dismiss at x=9, width 11.
        let mut state = ControlPlaneState {
            error: Some("boom".into()),
            ..ControlPlaneState::default()
        };
        state.compute_geometry(Rect::new(0, 0, 80, 24));
        assert_eq!(
            state.retry_button.width, 0,
            "no retry hitbox for plain error"
        );
        assert_eq!(state.cancel_button.x, state.footer.x + 9);
        assert_eq!(state.cancel_button.width, 11);

        // Retry error: "↻ retry" (7) + "  boom" (6) + " · " (3) => dismiss at x=16.
        let mut state = ControlPlaneState {
            error: Some("boom".into()),
            reconnect_retry_target: Some(SessionRef {
                connection: "local".into(),
                session: "main".into(),
            }),
            ..ControlPlaneState::default()
        };
        state.compute_geometry(Rect::new(0, 0, 80, 24));
        assert_eq!(state.retry_button.x, state.footer.x);
        assert_eq!(state.retry_button.width, 7);
        assert_eq!(state.cancel_button.x, state.footer.x + 16);
        assert_eq!(state.cancel_button.width, 11);
    }

    #[test]
    fn error_footer_hitboxes_use_display_width_for_wide_and_combining_text() {
        // Wide CJK and combining marks make chars().count() diverge from the
        // rendered terminal width. Hitboxes must follow the rendered width so
        // retry/dismiss stay aligned with the labels ratatui actually draws
        // and remain bounded within the footer row.
        let wide = "你好"; // 2 chars, display width 4
        assert_eq!(wide.chars().count(), 2);
        assert_eq!(crate::ui::display_width_u16(wide), 4);

        // Plain wide error: "! 你好" (2+4) + " · " (3) => dismiss at footer.x + 9.
        let mut state = ControlPlaneState {
            error: Some(wide.into()),
            ..ControlPlaneState::default()
        };
        state.compute_geometry(Rect::new(0, 0, 80, 24));
        assert_eq!(state.retry_button.width, 0);
        assert_eq!(state.cancel_button.x, state.footer.x + 9);
        assert_eq!(state.cancel_button.width, 11);
        let cb = state.cancel_button;
        assert!(cb.x >= state.footer.x);
        assert!(
            cb.x.saturating_add(cb.width) <= state.footer.x.saturating_add(state.footer.width),
            "plain wide dismiss must stay within footer: {cb:?} footer={:?}",
            state.footer
        );

        // Retry wide error: "↻ retry" (7) + "  你好" (2+4) + " · " (3) => footer.x + 16.
        let mut state = ControlPlaneState {
            error: Some(wide.into()),
            reconnect_retry_target: Some(SessionRef {
                connection: "local".into(),
                session: "main".into(),
            }),
            ..ControlPlaneState::default()
        };
        state.compute_geometry(Rect::new(0, 0, 80, 24));
        assert_eq!(state.retry_button.x, state.footer.x);
        assert_eq!(state.retry_button.width, 7);
        assert_eq!(state.cancel_button.x, state.footer.x + 16);
        assert_eq!(state.cancel_button.width, 11);
        let cb = state.cancel_button;
        assert!(cb.x >= state.footer.x);
        assert!(
            cb.x.saturating_add(cb.width) <= state.footer.x.saturating_add(state.footer.width),
            "retry wide dismiss must stay within footer: {cb:?} footer={:?}",
            state.footer
        );

        // Combining mark: "e\u{0301}" renders as one cell (é) but is two chars.
        // chars().count() == 2 would wrongly push dismiss to footer.x + 7;
        // display width 1 keeps it at footer.x + 6.
        let combining = "e\u{0301}";
        assert_eq!(combining.chars().count(), 2);
        assert_eq!(crate::ui::display_width_u16(combining), 1);
        let mut state = ControlPlaneState {
            error: Some(combining.into()),
            ..ControlPlaneState::default()
        };
        state.compute_geometry(Rect::new(0, 0, 80, 24));
        assert_eq!(state.cancel_button.x, state.footer.x + 6);
        assert_eq!(state.cancel_button.width, 11);
        let cb = state.cancel_button;
        assert!(cb.x >= state.footer.x);
        assert!(
            cb.x.saturating_add(cb.width) <= state.footer.x.saturating_add(state.footer.width),
            "combining dismiss must stay within footer: {cb:?} footer={:?}",
            state.footer
        );
    }

    #[test]
    fn persistent_controls_laid_out_independent_of_governance_fit() {
        // Normal state, generous terminal: governance fits, persistent on footer.
        let mut state = ControlPlaneState::default();
        state.compute_geometry(Rect::new(0, 0, 80, 24));
        assert!(state.governance.height > 0);
        assert!(state.panel_button.width > 0);
        assert!(state.help_button.width > 0);
        assert!(state.close_button.width > 0);
        // Short terminal: governance collapses, but the footer is wide enough
        // for every persistent control, which must remain laid out.
        let mut state = ControlPlaneState::default();
        state.compute_geometry(Rect::new(0, 0, 40, 10));
        assert_eq!(state.governance.height, 0);
        assert!(state.footer.height > 0);
        assert!(state.panel_button.width > 0);
        assert!(state.help_button.width > 0);
        assert!(state.close_button.width > 0);
        // Contextual actions collapse on tiny.
        for hit in [
            state.activate_button,
            state.create_button,
            state.stop_button,
            state.delete_button,
            state.retry_button,
        ] {
            assert_eq!(hit, Rect::default());
        }
    }

    #[test]
    fn workspace_governance_controls_are_context_valid() {
        let mut s = ControlPlaneState {
            section: ControlPlaneSection::Workspaces,
            search_focused: false,
            ..ControlPlaneState::default()
        };
        s.catalog
            .workspaces
            .push(crate::control_plane_read::WorkspaceView {
                id: WorkspaceRef {
                    connection: "local".into(),
                    session: "main".into(),
                    workspace_id: "w1".into(),
                },
                label: "project".into(),
                agent_status: crate::api::schema::AgentStatus::Idle,
                freshness: Freshness::Fresh,
                actions: Actions {
                    inspect: false,
                    focus: false,
                    stop: false,
                },
            });
        s.pin(false);
        assert!(matches!(
            s.request,
            Some(ControlPlaneRequest::Pin(_, false))
        ));
        s.request = None;
        s.collect();
        assert!(matches!(
            s.pending_confirmation,
            Some(ControlPlaneRequest::Collect(_))
        ));
    }

    #[test]
    fn create_and_cancel_have_full_keyboard_paths() {
        let mut s = ControlPlaneState {
            section: ControlPlaneSection::Sessions,
            current_connection: Some("local".into()),
            search_focused: false,
            ..ControlPlaneState::default()
        };
        handle_key(&mut s, key(KeyCode::Char('n')));
        handle_key(&mut s, key(KeyCode::Char('d')));
        handle_key(&mut s, key(KeyCode::Enter));
        assert_eq!(
            s.request,
            Some(ControlPlaneRequest::CreateSession {
                connection: "local".into(),
                session: "d".into(),
                root: None,
            })
        );
        s.pending_confirmation = Some(ControlPlaneRequest::Refresh);
        handle_key(&mut s, key(KeyCode::Esc));
        assert!(s.pending_confirmation.is_none());
    }

    #[test]
    fn session_create_uses_first_visible_connection_without_prior_focus() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Sessions,
            create_input: Some("review".into()),
            ..ControlPlaneState::default()
        };
        state.catalog.connections.push(ConnectionView {
            id: "local".into(),
            health: Freshness::Fresh,
            actions: Actions {
                inspect: true,
                focus: false,
                stop: false,
            },
        });

        handle_key(&mut state, key(KeyCode::Enter));

        assert_eq!(
            state.request,
            Some(ControlPlaneRequest::CreateSession {
                connection: "local".into(),
                session: "review".into(),
                root: None,
            })
        );
        assert!(state.create_input.is_none());
    }

    #[test]
    fn connection_form_is_one_key_away_and_emits_validated_request() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Connections,
            search_focused: true,
            ..ControlPlaneState::default()
        };
        handle_key(&mut state, key(KeyCode::Char('+')));
        assert!(state.connection_input.is_some());
        for character in "build".chars() {
            handle_key(&mut state, key(KeyCode::Char(character)));
        }
        handle_key(&mut state, key(KeyCode::Enter));
        for character in "dev@example.mesh".chars() {
            handle_key(&mut state, key(KeyCode::Char(character)));
        }
        handle_key(&mut state, key(KeyCode::Enter));

        assert_eq!(
            state.request,
            Some(ControlPlaneRequest::CreateConnection {
                name: "build".into(),
                transport: RemoteTransport::Netbird,
                target: "dev@example.mesh".into(),
                propagate_keybindings: true,
                auto_forward_ports: false,
            })
        );
    }

    fn sessions_catalog(state: &mut ControlPlaneState, names: &[&str]) {
        for name in names {
            state
                .catalog
                .sessions
                .push(crate::control_plane_read::SessionView {
                    id: SessionRef {
                        connection: "local".into(),
                        session: (*name).into(),
                    },
                    running: true,
                    configured: false,
                    root: None,
                    root_conflict: false,
                    freshness: Freshness::Fresh,
                    actions: Actions {
                        inspect: true,
                        focus: true,
                        stop: true,
                    },
                });
        }
    }

    #[test]
    fn ctrl_n_moves_selection_down_without_creating() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Sessions,
            search_focused: true,
            ..ControlPlaneState::default()
        };
        sessions_catalog(&mut state, &["a", "b"]);
        state.select_section(ControlPlaneSection::Sessions);
        state.selected = 0;

        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL),
        );

        assert!(state.search_focused, "ctrl+n keeps search focus");
        assert_eq!(state.selected, 1, "ctrl+n moves selection down");
        assert!(
            state.create_input.is_none(),
            "ctrl+n does not trigger create"
        );
        assert!(state.query.is_empty(), "ctrl+n does not enter query text");

        // subsequent typed characters continue filtering without leaving search mode.
        handle_key(&mut state, key(KeyCode::Char('z')));
        assert!(
            state.search_focused,
            "typing after ctrl+n stays in search mode"
        );
        assert_eq!(state.query, "z", "typing after ctrl+n filters");
    }

    #[test]
    fn ctrl_p_moves_selection_up_while_search_focused() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Sessions,
            search_focused: true,
            ..ControlPlaneState::default()
        };
        sessions_catalog(&mut state, &["a", "b"]);
        state.select_section(ControlPlaneSection::Sessions);
        state.selected = 1;

        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL),
        );

        assert!(state.search_focused, "ctrl+p keeps search focus");
        assert_eq!(state.selected, 0, "ctrl+p moves selection up");
        assert!(state.query.is_empty(), "ctrl+p does not enter query text");

        // subsequent typed characters continue filtering without leaving search mode.
        handle_key(&mut state, key(KeyCode::Char('z')));
        assert!(
            state.search_focused,
            "typing after ctrl+p stays in search mode"
        );
        assert_eq!(state.query, "z", "typing after ctrl+p filters");
    }

    #[test]
    fn esc_clears_search_focus_before_closing_palette() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::All,
            search_focused: true,
            ..ControlPlaneState::default()
        };

        assert!(
            !handle_key(&mut state, key(KeyCode::Esc)),
            "first esc keeps palette open"
        );
        assert!(!state.search_focused, "first esc clears search focus");
        assert!(
            handle_key(&mut state, key(KeyCode::Esc)),
            "second esc closes palette"
        );
    }

    #[test]
    fn esc_closes_palette_when_search_unfocused() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::All,
            search_focused: false,
            ..ControlPlaneState::default()
        };
        assert!(handle_key(&mut state, key(KeyCode::Esc)));
    }

    #[test]
    fn ctrl_k_opens_action_panel_and_selects_first() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Commands,
            search_focused: false,
            ..ControlPlaneState::default()
        };

        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL),
        );

        assert!(
            state.action_panel_open,
            "ctrl+k opens action panel in command mode"
        );
        assert_eq!(
            state.action_panel_selected, 0,
            "ctrl+k selects first action"
        );
        assert!(state.query.is_empty(), "ctrl+k does not enter query text");
    }

    #[test]
    fn ctrl_k_is_noop_while_search_focused() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Commands,
            search_focused: true,
            ..ControlPlaneState::default()
        };
        state.query = "foo".into();

        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL),
        );

        assert!(
            !state.action_panel_open,
            "ctrl+k must not open actions while search focused"
        );
        assert!(state.search_focused, "ctrl+k must not leave search mode");
        assert_eq!(state.query, "foo", "ctrl+k must not change the query");
    }

    #[test]
    fn ctrl_k_does_not_reset_session_but_plain_k_does() {
        let session = SessionRef {
            connection: "local".into(),
            session: "main".into(),
        };
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Sessions,
            search_focused: false,
            ..ControlPlaneState::default()
        };
        sessions_catalog(&mut state, &["main"]);
        state.selected = 0;

        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL),
        );
        assert!(
            state.pending_confirmation.is_none(),
            "ctrl+k no longer resets"
        );
        assert!(state.action_panel_open, "ctrl+k opens action panel instead");

        state.action_panel_open = false;
        handle_key(&mut state, key(KeyCode::Char('k')));
        assert_eq!(
            state.pending_confirmation,
            Some(ControlPlaneRequest::ResetSession(session)),
            "plain k remains the reset row action key"
        );
    }

    #[test]
    fn ctrl_k_toggles_keybindings_in_connection_form_not_actions() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Connections,
            connection_input: Some(ConnectionInput::default()),
            ..ControlPlaneState::default()
        };

        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL),
        );

        assert!(
            !state.action_panel_open,
            "ctrl+k must not open actions during a form"
        );
        assert!(state.connection_input.is_some());
        assert!(
            !state
                .connection_input
                .as_ref()
                .unwrap()
                .propagate_keybindings
        );
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL),
        );
        assert!(state.connection_input.as_ref().unwrap().auto_forward_ports);
    }

    #[test]
    fn plain_a_opens_action_panel_only_without_modifiers() {
        // plain `a` with no modifiers opens the action panel.
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Sessions,
            search_focused: false,
            ..ControlPlaneState::default()
        };
        handle_key(&mut state, key(KeyCode::Char('a')));
        assert!(state.action_panel_open, "plain a opens the action panel");

        // ctrl+a / alt+a / super+a must NOT open the action panel.
        for mods in [
            KeyModifiers::CONTROL,
            KeyModifiers::ALT,
            KeyModifiers::SUPER,
        ] {
            let mut state = ControlPlaneState {
                section: ControlPlaneSection::Sessions,
                search_focused: false,
                ..ControlPlaneState::default()
            };
            handle_key(&mut state, KeyEvent::new(KeyCode::Char('a'), mods));
            assert!(
                !state.action_panel_open,
                "a with {:?} must not open the action panel",
                mods
            );
        }
    }

    #[test]
    fn connections_ctrl_a_opens_add_connection_not_action_panel() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Connections,
            search_focused: false,
            ..ControlPlaneState::default()
        };

        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL),
        );

        assert!(
            state.connection_input.is_some(),
            "ctrl+a in connections opens the add connection form"
        );
        assert!(
            !state.action_panel_open,
            "ctrl+a must not open the action panel"
        );
    }

    #[test]
    fn question_opens_help() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Sessions,
            ..ControlPlaneState::default()
        };
        handle_key(&mut state, key(KeyCode::Char('?')));
        assert!(state.show_help);
    }

    #[test]
    fn command_mode_hotkeys_share_contextual_action_gating() {
        let workspace = WorkspaceRef {
            connection: "local".into(),
            session: "main".into(),
            workspace_id: "axis".into(),
        };
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Workspaces,
            search_focused: false,
            ..ControlPlaneState::default()
        };
        state
            .catalog
            .workspaces
            .push(crate::control_plane_read::WorkspaceView {
                id: workspace.clone(),
                label: "axis".into(),
                agent_status: crate::api::schema::AgentStatus::Idle,
                freshness: Freshness::Fresh,
                actions: Actions {
                    inspect: true,
                    focus: true,
                    stop: false,
                },
            });

        assert_eq!(
            state.selected_actions(),
            [
                ControlPlaneAction::Activate,
                ControlPlaneAction::Create,
                ControlPlaneAction::Delete,
                ControlPlaneAction::Pin,
                ControlPlaneAction::Extend,
                ControlPlaneAction::Collect,
                ControlPlaneAction::Refresh,
            ]
        );
        handle_key(&mut state, key(KeyCode::Char('s')));
        assert!(
            state.pending_confirmation.is_none(),
            "stop is gated by can_stop"
        );
        handle_key(&mut state, key(KeyCode::Char('n')));
        assert!(state.create_workspace);
        state.create_input = None;
        handle_key(&mut state, key(KeyCode::Char('p')));
        assert_eq!(
            state.request.take(),
            Some(ControlPlaneRequest::Pin(workspace.clone(), true))
        );
        assert!(state
            .selected_actions()
            .contains(&ControlPlaneAction::Unpin));
        assert!(!state.selected_actions().contains(&ControlPlaneAction::Pin));
        handle_key(&mut state, key(KeyCode::Char('u')));
        assert_eq!(
            state.request.take(),
            Some(ControlPlaneRequest::Pin(workspace.clone(), false))
        );
        assert!(state.selected_actions().contains(&ControlPlaneAction::Pin));
        handle_key(&mut state, key(KeyCode::Char('e')));
        assert_eq!(
            state.request.take(),
            Some(ControlPlaneRequest::Extend(workspace.clone()))
        );
        handle_key(&mut state, key(KeyCode::Char('g')));
        assert_eq!(
            state.pending_confirmation.take(),
            Some(ControlPlaneRequest::Collect(workspace.clone()))
        );
        handle_key(&mut state, key(KeyCode::Char('d')));
        assert_eq!(
            state.pending_confirmation,
            Some(ControlPlaneRequest::DeleteWorkspace(workspace))
        );
    }

    #[test]
    fn command_rows_only_expose_and_run_their_command() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Commands,
            search_focused: false,
            ..ControlPlaneState::default()
        };

        assert_eq!(state.selected_actions(), [ControlPlaneAction::Activate]);
        for c in ['n', 'r', 's'] {
            handle_key(&mut state, key(KeyCode::Char(c)));
        }
        assert!(state.create_input.is_none());
        assert!(state.request.is_none());
        assert!(state.pending_confirmation.is_none());
        handle_key(&mut state, key(KeyCode::Enter));
        assert!(state.create_workspace);
        assert_eq!(state.create_input.as_deref(), Some(""));
    }

    #[test]
    fn session_command_hotkeys_confirm_destructive_actions_and_refresh() {
        let session = SessionRef {
            connection: "local".into(),
            session: "main".into(),
        };
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Sessions,
            search_focused: false,
            ..ControlPlaneState::default()
        };
        state
            .catalog
            .sessions
            .push(crate::control_plane_read::SessionView {
                id: session.clone(),
                running: true,
                configured: true,
                root: None,
                root_conflict: false,
                freshness: Freshness::Fresh,
                actions: Actions {
                    inspect: true,
                    focus: true,
                    stop: true,
                },
            });

        for (key_code, expected) in [
            (
                KeyCode::Char('k'),
                ControlPlaneRequest::ResetSession(session.clone()),
            ),
            (
                KeyCode::Char('s'),
                ControlPlaneRequest::Stop(ControlPlaneTarget::Session(session.clone())),
            ),
            (
                KeyCode::Char('d'),
                ControlPlaneRequest::DeleteSession(session),
            ),
        ] {
            handle_key(&mut state, key(key_code));
            assert_eq!(state.pending_confirmation.take(), Some(expected));
        }
        handle_key(&mut state, key(KeyCode::Char('r')));
        assert_eq!(state.request, Some(ControlPlaneRequest::Refresh));
    }

    #[test]
    fn entity_actions_and_activate_labels_are_contextual() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Connections,
            search_focused: false,
            ..ControlPlaneState::default()
        };
        state.catalog.connections.push(ConnectionView {
            id: "remote".into(),
            health: Freshness::Fresh,
            actions: Actions {
                inspect: true,
                focus: true,
                stop: false,
            },
        });
        assert_eq!(state.action_label(ControlPlaneAction::Activate), "attach");
        assert_eq!(
            state.selected_actions(),
            [
                ControlPlaneAction::Activate,
                ControlPlaneAction::Create,
                ControlPlaneAction::Delete,
                ControlPlaneAction::Refresh
            ]
        );
        state.delete();
        assert_eq!(
            state.pending_confirmation,
            Some(ControlPlaneRequest::DeleteConnection("remote".into()))
        );

        state.section = ControlPlaneSection::Sessions;
        state
            .catalog
            .session_candidates
            .push(crate::control_plane_read::SessionCandidateView {
                connection: "remote".into(),
                suggested_name: "axis".into(),
                root: "/tmp/axis".into(),
            });
        assert_eq!(
            state.action_label(ControlPlaneAction::Activate),
            "new session"
        );

        state.section = ControlPlaneSection::Workspaces;
        state.current_session = Some(SessionRef {
            connection: "remote".into(),
            session: "axis".into(),
        });
        state.candidates.push(WorkspaceCandidate {
            path: "/tmp/new".into(),
            suggested_name: "new".into(),
            source: crate::api::schema::WorkspaceCandidateSource::Directory,
            rank: None,
        });
        assert_eq!(
            state.action_label(ControlPlaneAction::Activate),
            "new workspace"
        );
    }

    #[test]
    fn search_mode_letters_filter_instead_of_running_actions() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Sessions,
            search_focused: true,
            ..ControlPlaneState::default()
        };
        handle_key(&mut state, key(KeyCode::Char('s')));
        handle_key(&mut state, key(KeyCode::Char('k')));
        handle_key(&mut state, key(KeyCode::Char('r')));

        assert_eq!(state.query, "skr");
        assert!(state.request.is_none());
        assert!(state.pending_confirmation.is_none());
    }

    #[test]
    fn destructive_action_requires_confirmation() {
        let mut s = ControlPlaneState {
            section: ControlPlaneSection::Sessions,
            ..ControlPlaneState::default()
        };
        s.catalog
            .sessions
            .push(crate::control_plane_read::SessionView {
                id: SessionRef {
                    connection: "local".into(),
                    session: "main".into(),
                },
                running: true,
                configured: false,
                root: None,
                root_conflict: false,
                freshness: Freshness::Fresh,
                actions: Actions {
                    inspect: true,
                    focus: true,
                    stop: true,
                },
            });
        s.search_focused = false;
        handle_key(&mut s, key(KeyCode::Char('s')));
        assert!(s.pending_confirmation.is_some());
        assert!(s.request.is_none());
        handle_key(&mut s, key(KeyCode::Enter));
        assert!(matches!(s.request, Some(ControlPlaneRequest::Stop(_))));
    }

    fn connection_view(id: &str, health: Freshness, focus: bool) -> ConnectionView {
        ConnectionView {
            id: id.into(),
            health,
            actions: Actions {
                inspect: true,
                focus,
                stop: false,
            },
        }
    }

    #[test]
    fn subtitle_splits_metadata_from_semantic_status() {
        let mut s = ControlPlaneState::default();
        s.catalog
            .connections
            .push(connection_view("local", Freshness::Fresh, true));
        s.catalog
            .sessions
            .push(crate::control_plane_read::SessionView {
                id: SessionRef {
                    connection: "local".into(),
                    session: "main".into(),
                },
                running: true,
                configured: true,
                root: Some("/mnt/workspace/axis".into()),
                root_conflict: false,
                freshness: Freshness::Fresh,
                actions: Actions {
                    inspect: true,
                    focus: true,
                    stop: true,
                },
            });
        s.catalog
            .workspaces
            .push(crate::control_plane_read::WorkspaceView {
                id: WorkspaceRef {
                    connection: "local".into(),
                    session: "main".into(),
                    workspace_id: "axis".into(),
                },
                label: "axis".into(),
                agent_status: crate::api::schema::AgentStatus::Working,
                freshness: Freshness::Stale,
                actions: Actions {
                    inspect: true,
                    focus: true,
                    stop: true,
                },
            });
        s.catalog.agents.push(crate::control_plane_read::AgentView {
            id: AgentRef {
                connection: "local".into(),
                session: "main".into(),
                workspace_id: "axis".into(),
                tab_id: "tab".into(),
                pane_id: "pane".into(),
                agent_id: "agent".into(),
            },
            label: "pi".into(),
            context: "tab 1".into(),
            state: crate::api::schema::AgentStatus::Working,
            freshness: Freshness::Fresh,
            actions: Actions {
                inspect: true,
                focus: true,
                stop: true,
            },
        });
        s.catalog
            .session_candidates
            .push(crate::control_plane_read::SessionCandidateView {
                connection: "local".into(),
                suggested_name: "proj".into(),
                root: "/work/proj".into(),
            });
        s.current_session = Some(SessionRef {
            connection: "local".into(),
            session: "main".into(),
        });
        s.candidates.push(WorkspaceCandidate {
            path: "/tmp/project".into(),
            suggested_name: "project".into(),
            source: crate::api::schema::WorkspaceCandidateSource::Zoxide,
            rank: Some(42.0),
        });

        let rows = s.rows();
        let command = rows
            .iter()
            .find(|r| r.label == "Create workspace")
            .expect("command");
        assert!(
            !command.subtitle.is_empty(),
            "command carries a description"
        );
        assert!(command.status.is_empty(), "command status stays empty");

        let session = rows
            .iter()
            .find(|r| r.kind == ControlPlaneRowKind::Session)
            .expect("session");
        assert_eq!(session.subtitle, "/mnt/workspace/axis");
        assert_eq!(session.status, "online");
        assert!(!session.status.contains("/mnt"));

        let workspace = rows
            .iter()
            .find(|r| r.kind == ControlPlaneRowKind::Workspace)
            .expect("workspace");
        assert_eq!(workspace.subtitle, "local / main");
        assert_eq!(workspace.status, "working · stale");
        assert!(!workspace.status.contains("local"));

        let activity = rows
            .iter()
            .find(|r| r.kind == ControlPlaneRowKind::Activity)
            .expect("activity");
        assert_eq!(activity.subtitle, "tab 1");
        assert_eq!(activity.status, "working · online");
        assert!(!activity.status.contains("tab 1"));

        let directory = rows
            .iter()
            .find(|r| r.label == "proj")
            .expect("session candidate");
        assert_eq!(directory.subtitle, "/work/proj");
        assert_eq!(directory.status, "candidate");

        let candidate = rows
            .iter()
            .find(|r| r.label == "project")
            .expect("workspace candidate");
        assert_eq!(candidate.subtitle, "/tmp/project");
        assert!(candidate.status.contains("zoxide 42.0"));
        assert!(!candidate.status.contains("/tmp"));
    }

    #[test]
    fn fuzzy_search_finds_subtitle_root_and_candidate_path() {
        let mut s = ControlPlaneState::default();
        s.catalog
            .sessions
            .push(crate::control_plane_read::SessionView {
                id: SessionRef {
                    connection: "local".into(),
                    session: "main".into(),
                },
                running: true,
                configured: true,
                root: Some("/mnt/workspace/axis".into()),
                root_conflict: false,
                freshness: Freshness::Fresh,
                actions: Actions {
                    inspect: true,
                    focus: true,
                    stop: true,
                },
            });
        s.current_session = Some(SessionRef {
            connection: "local".into(),
            session: "main".into(),
        });
        s.candidates.push(WorkspaceCandidate {
            path: "/tmp/project".into(),
            suggested_name: "project".into(),
            source: crate::api::schema::WorkspaceCandidateSource::Directory,
            rank: None,
        });

        s.query = "axis".into();
        assert!(
            s.rows()
                .iter()
                .any(|r| r.kind == ControlPlaneRowKind::Session),
            "session root moved to subtitle stays searchable"
        );

        s.query = "project".into();
        assert!(
            s.rows().iter().any(|r| r.label == "project"),
            "candidate path moved to subtitle stays searchable"
        );
    }

    #[test]
    fn all_caps_quickstart_candidates_but_workspaces_scope_is_uncapped() {
        let session = SessionRef {
            connection: "local".into(),
            session: "main".into(),
        };
        let mut s = ControlPlaneState {
            section: ControlPlaneSection::All,
            current_session: Some(session.clone()),
            ..ControlPlaneState::default()
        };
        // One real workspace for the current session.
        s.catalog
            .workspaces
            .push(crate::control_plane_read::WorkspaceView {
                id: WorkspaceRef {
                    connection: "local".into(),
                    session: "main".into(),
                    workspace_id: "axis".into(),
                },
                label: "axis".into(),
                agent_status: crate::api::schema::AgentStatus::Idle,
                freshness: Freshness::Fresh,
                actions: Actions {
                    inspect: true,
                    focus: true,
                    stop: true,
                },
            });
        // Six matching discovery candidates (> ALL_CANDIDATE_ROW_LIMIT).
        for i in 1..=6 {
            s.candidates.push(WorkspaceCandidate {
                path: format!("/tmp/proj{i}"),
                suggested_name: format!("proj{i}"),
                source: crate::api::schema::WorkspaceCandidateSource::Directory,
                rank: None,
            });
        }
        // An activity so the Activities group is present in grouped All.
        s.catalog.agents.push(crate::control_plane_read::AgentView {
            id: AgentRef {
                connection: "local".into(),
                session: "main".into(),
                workspace_id: "axis".into(),
                tab_id: "tab".into(),
                pane_id: "pane".into(),
                agent_id: "pi".into(),
            },
            label: "pi".into(),
            context: String::new(),
            state: crate::api::schema::AgentStatus::Working,
            freshness: Freshness::Fresh,
            actions: Actions {
                inspect: false,
                focus: false,
                stop: false,
            },
        });

        // Empty query: every candidate matches. All caps candidates to 3.
        s.query = String::new();
        let rows = s.rows();
        let workspace_rows = rows
            .iter()
            .filter(|r| r.kind == ControlPlaneRowKind::Workspace)
            .count();
        let candidate_rows = rows
            .iter()
            .filter(|r| r.kind == ControlPlaneRowKind::Directory)
            .count();
        assert_eq!(workspace_rows, 1, "real workspace row is never capped");
        assert_eq!(
            candidate_rows, ALL_CANDIDATE_ROW_LIMIT,
            "candidates capped in grouped All"
        );
        assert!(
            rows.iter().any(|r| r.kind == ControlPlaneRowKind::Activity),
            "Activities group remains present after cap"
        );

        // Group header count reflects actually rendered rows, not the hidden total.
        let workspaces_group = s
            .groups()
            .into_iter()
            .find(|g| g.section == ControlPlaneSection::Workspaces)
            .expect("workspaces group");
        assert_eq!(
            workspaces_group
                .rows
                .iter()
                .filter(|r| r.kind == ControlPlaneRowKind::Directory)
                .count(),
            ALL_CANDIDATE_ROW_LIMIT,
        );

        // Dedicated `#` scope is uncapped: all six matching candidates appear.
        s.section = ControlPlaneSection::Workspaces;
        let scope_rows = s.rows();
        assert_eq!(
            scope_rows
                .iter()
                .filter(|r| r.kind == ControlPlaneRowKind::Directory)
                .count(),
            6,
            "Workspaces scope shows every matching candidate"
        );

        // A query targeting a late candidate surfaces it before the cap.
        s.section = ControlPlaneSection::All;
        s.query = "proj6".into();
        assert!(
            s.rows().iter().any(|r| r.label == "proj6"),
            "late matching candidate reachable via targeted query before cap"
        );

        // Selection/action target the correct row across group boundary.
        s.query = String::new();
        s.section = ControlPlaneSection::All;
        let ws_index = s
            .rows()
            .iter()
            .position(|r| r.kind == ControlPlaneRowKind::Workspace)
            .expect("workspace row");
        s.selected = ws_index;
        let row = s.selected_row().expect("selected");
        assert_eq!(row.kind, ControlPlaneRowKind::Workspace);
        assert!(
            s.selected_actions()
                .iter()
                .any(|a| matches!(a, ControlPlaneAction::Delete)),
            "workspace delete action present across group boundary"
        );
        // Clamping past the end lands on the last rendered row.
        s.selected = usize::MAX;
        s.clamp();
        assert!(s.selected < s.rows().len());
    }
}
