use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;

use crate::api::schema::WorkspaceCandidate;
use crate::control_plane::{AgentRef, RemoteTransport, SessionRef, WorkspaceRef};
use crate::control_plane_read::{ControlPlaneCatalog, Freshness};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ControlPlaneSection {
    #[default]
    All,
    Connections,
    Sessions,
    Workspaces,
    Activities,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ControlPlaneScope {
    Finder,
    #[default]
    Sessions,
}

impl ControlPlaneScope {
    const FINDER_SECTIONS: [ControlPlaneSection; 3] = [
        ControlPlaneSection::All,
        ControlPlaneSection::Workspaces,
        ControlPlaneSection::Activities,
    ];
    const SESSION_SECTIONS: [ControlPlaneSection; 3] = [
        ControlPlaneSection::All,
        ControlPlaneSection::Connections,
        ControlPlaneSection::Sessions,
    ];

    pub(crate) fn sections(self) -> &'static [ControlPlaneSection; 3] {
        match self {
            Self::Finder => &Self::FINDER_SECTIONS,
            Self::Sessions => &Self::SESSION_SECTIONS,
        }
    }

    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Finder => "Find",
            Self::Sessions => "Sessions",
        }
    }
}

impl ControlPlaneSection {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Connections => "Connections",
            Self::Sessions => "Sessions",
            Self::Workspaces => "Workspaces",
            Self::Activities => "Live Activity",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ControlPlaneTarget {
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
    Connection,
    Session,
    Workspace,
    Directory,
    Activity,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ControlPlaneRow {
    pub kind: ControlPlaneRowKind,
    pub target: ControlPlaneTarget,
    pub label: String,
    pub status: String,
    pub current: bool,
    pub can_focus: bool,
    pub can_stop: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ControlPlaneRequest {
    Refresh,
    Retry,
    Focus(ControlPlaneTarget),
    CreateConnection {
        name: String,
        transport: RemoteTransport,
        target: String,
        propagate_keybindings: bool,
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
    pub field: ConnectionInputField,
}

impl Default for ConnectionInput {
    fn default() -> Self {
        Self {
            name: String::new(),
            target: String::new(),
            transport: RemoteTransport::Netbird,
            propagate_keybindings: true,
            field: ConnectionInputField::Name,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct ControlPlaneState {
    pub catalog: ControlPlaneCatalog,
    pub candidates: Vec<WorkspaceCandidate>,
    pub scope: ControlPlaneScope,
    pub section: ControlPlaneSection,
    pub query: String,
    pub selected: usize,
    pub scroll: usize,
    pub search_focused: bool,
    pub current_connection: Option<String>,
    pub current_session: Option<SessionRef>,
    pub reconnect_retry_target: Option<SessionRef>,
    pub pending_confirmation: Option<ControlPlaneRequest>,
    pub create_input: Option<String>,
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
    pub tabs: [Rect; 3],
    pub body: Rect,
    pub footer: Rect,
    pub create_button: Rect,
    pub session_button: Rect,
    pub stop_button: Rect,
    pub reset_button: Rect,
    pub delete_button: Rect,
    pub retry_button: Rect,
    pub help_button: Rect,
    pub connection_name_input: Rect,
    pub connection_target_input: Rect,
    pub connection_transport_button: Rect,
    pub connection_keybindings_button: Rect,
    pub governance: Rect,
    pub pin_button: Rect,
    pub unpin_button: Rect,
    pub extend_button: Rect,
    pub collect_button: Rect,
    pub confirm_button: Rect,
    pub cancel_button: Rect,
}

impl ControlPlaneState {
    pub(crate) fn open(&mut self, scope: ControlPlaneScope) {
        self.scope = scope;
        self.section = scope.sections()[0];
        self.query.clear();
        self.selected = 0;
        self.scroll = 0;
        self.search_focused = true;
        self.pending_confirmation = None;
        self.create_input = None;
        self.pending_session_root = None;
        self.connection_input = None;
        self.pending_connection_input = None;
        self.show_help = false;
        self.loading = scope == ControlPlaneScope::Sessions;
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
        let query = self.query.trim().to_lowercase();
        if self.section == ControlPlaneSection::All {
            return self.scope.sections()[1..]
                .iter()
                .flat_map(|section| self.rows_for_section(*section, &query))
                .collect();
        }
        self.rows_for_section(self.section, &query)
    }

    fn rows_for_section(&self, section: ControlPlaneSection, query: &str) -> Vec<ControlPlaneRow> {
        let matches = |text: &str| fuzzy_matches(query, &text.to_lowercase());
        match section {
            ControlPlaneSection::All => unreachable!("All rows are composed from scoped sections"),
            ControlPlaneSection::Connections => self
                .catalog
                .connections
                .iter()
                .filter(|v| matches(&v.id))
                .map(|v| ControlPlaneRow {
                    kind: ControlPlaneRowKind::Connection,
                    target: ControlPlaneTarget::Connection(v.id.clone()),
                    label: v.id.clone(),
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
                    .filter(|v| matches(&format!("{} {}", v.id.connection, v.id.session)))
                    .map(|v| ControlPlaneRow {
                        kind: ControlPlaneRowKind::Session,
                        target: ControlPlaneTarget::Session(v.id.clone()),
                        label: format!("{} / {}", v.id.connection, v.id.session),
                        status: {
                            let state = if v.root_conflict {
                                "root conflict"
                            } else if v.running {
                                freshness(v.freshness)
                            } else if v.configured {
                                "configured"
                            } else {
                                "stopped"
                            };
                            v.root
                                .as_deref()
                                .map_or_else(|| state.into(), |root| format!("{state} · {root}"))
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
                            status: format!("candidate · {}", candidate.root),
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
                        status: format!("open · {:?} · {}", v.agent_status, freshness(v.freshness))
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
                                status: candidate.rank.map_or_else(
                                    || {
                                        format!("{:?} · {}", candidate.source, candidate.path)
                                            .to_lowercase()
                                    },
                                    |rank| format!("zoxide {rank:.1} · {}", candidate.path),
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
                    status: format!("{} · {:?} · {}", v.context, v.state, freshness(v.freshness))
                        .to_lowercase(),
                    current: false,
                    can_focus: v.actions.focus,
                    can_stop: v.actions.stop,
                })
                .collect(),
        }
    }

    pub(crate) fn clamp(&mut self) {
        self.selected = self.selected.min(self.rows().len().saturating_sub(1));
    }
    pub(crate) fn selected_row(&self) -> Option<ControlPlaneRow> {
        self.rows().get(self.selected).cloned()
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
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if height > 0 && self.selected >= self.scroll + height {
            self.scroll = self.selected + 1 - height;
        }
    }
    pub(crate) fn activate(&mut self) {
        let Some(row) = self.selected_row().filter(|row| row.can_focus) else {
            return;
        };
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
        self.request = self.selected_workspace_request(|id| ControlPlaneRequest::Pin(id, pinned));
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
            ControlPlaneTarget::Session(id) => Some(ControlPlaneRequest::DeleteSession(id)),
            ControlPlaneTarget::Workspace(id) => Some(ControlPlaneRequest::DeleteWorkspace(id)),
            _ => None,
        });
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
        let tab_width = inner.width / 3;
        self.tabs = std::array::from_fn(|i| {
            Rect::new(
                inner.x + tab_width * i as u16,
                inner.y,
                if i == 2 {
                    inner.width - tab_width * 2
                } else {
                    tab_width
                },
                inner.height.min(1),
            )
        });
        self.search = Rect::new(
            inner.x,
            inner.y.saturating_add(2),
            inner.width,
            inner.height.saturating_sub(2).min(1),
        );
        self.footer = Rect::new(
            inner.x,
            inner.y + inner.height.saturating_sub(1),
            inner.width,
            inner.height.min(1),
        );
        let button = |offset: u16, width: u16| {
            let offset = offset.min(inner.width);
            Rect::new(
                inner.x.saturating_add(offset),
                self.footer.y,
                width.min(inner.width.saturating_sub(offset)),
                self.footer.height,
            )
        };
        self.create_button = button(
            0,
            if self.section == ControlPlaneSection::Connections {
                5
            } else {
                8
            },
        );
        self.session_button = button(7, 10);
        self.stop_button = button(
            if self.section == ControlPlaneSection::Activities {
                0
            } else {
                10
            },
            6,
        );
        self.reset_button = button(17, 7);
        self.delete_button = button(25, 8);
        self.retry_button = button(
            match self.section {
                ControlPlaneSection::Connections => 19,
                ControlPlaneSection::Activities => 7,
                ControlPlaneSection::All => 7,
                _ => 26,
            },
            9,
        );
        self.help_button = button(
            match (self.scope, self.section) {
                (ControlPlaneScope::Sessions, ControlPlaneSection::All) => 28,
                (ControlPlaneScope::Sessions, ControlPlaneSection::Connections) => 48,
                (ControlPlaneScope::Sessions, _) => 55,
                (ControlPlaneScope::Finder, ControlPlaneSection::All) => 28,
                (ControlPlaneScope::Finder, ControlPlaneSection::Workspaces) => 47,
                (ControlPlaneScope::Finder, ControlPlaneSection::Activities) => 28,
                _ => inner.width,
            },
            9,
        );
        self.confirm_button = button(
            0,
            if self.connection_input.is_some() {
                8
            } else {
                11
            },
        );
        self.cancel_button = button(
            if self.connection_input.is_some() {
                9
            } else {
                12
            },
            10,
        );
        self.governance = Rect::new(
            inner.x,
            self.footer.y.saturating_sub(1).max(inner.y),
            inner.width,
            self.footer.height,
        );
        let governance_button = |offset: u16, width: u16| {
            let offset = offset.min(inner.width);
            Rect::new(
                inner.x.saturating_add(offset),
                self.governance.y,
                width.min(inner.width.saturating_sub(offset)),
                self.governance.height,
            )
        };
        self.pin_button = governance_button(0, 7);
        self.unpin_button = governance_button(8, 9);
        self.extend_button = governance_button(18, 10);
        self.collect_button = governance_button(29, 11);
        self.body = Rect::new(
            inner.x,
            inner.y.saturating_add(4),
            inner.width,
            inner.height.saturating_sub(6),
        );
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
    }
    pub(crate) fn row_at(&self, col: u16, row: u16) -> Option<usize> {
        contains(self.body, col, row)
            .then(|| self.scroll + usize::from(row - self.body.y))
            .filter(|i| *i < self.rows().len())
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
    let session_connection = state
        .selected_row()
        .and_then(|row| match row.target {
            ControlPlaneTarget::Connection(connection) => Some(connection),
            ControlPlaneTarget::Session(session) => Some(session.connection),
            ControlPlaneTarget::SessionDirectory { connection, .. } => Some(connection),
            _ => None,
        })
        .or_else(|| state.current_connection.clone())
        .or_else(|| {
            state
                .catalog
                .connections
                .first()
                .map(|item| item.id.clone())
        });
    if let Some(input) = &mut state.create_input {
        match key.code {
            KeyCode::Enter => {
                if input.trim().is_empty() {
                    state.error = Some(if state.scope == ControlPlaneScope::Finder {
                        "workspace path cannot be empty".into()
                    } else {
                        "session name cannot be empty".into()
                    });
                } else if state.scope == ControlPlaneScope::Finder {
                    state.request = Some(ControlPlaneRequest::CreateWorkspace {
                        root: input.trim().into(),
                    });
                    state.create_input = None;
                } else if let Some(connection) = session_connection {
                    state.request = Some(ControlPlaneRequest::CreateSession {
                        connection,
                        session: input.trim().into(),
                        root: state.pending_session_root.take(),
                    });
                    state.create_input = None;
                } else {
                    state.error = Some("no connection is available for this session".into());
                    state.create_input = None;
                }
            }
            KeyCode::Backspace => {
                input.pop();
            }
            KeyCode::Char(c) => input.push(c),
            KeyCode::Esc => {
                state.create_input = None;
                state.pending_session_root = None;
            }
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
    match key.code {
        KeyCode::Esc => return true,
        KeyCode::Char('?') => state.show_help = true,
        KeyCode::Char('+') if state.section == ControlPlaneSection::Connections => {
            state.connection_input = Some(ConnectionInput::default())
        }
        KeyCode::Char('a') if control && state.section == ControlPlaneSection::Connections => {
            state.connection_input = Some(ConnectionInput::default())
        }
        KeyCode::Char('n')
            if control
                && matches!(
                    state.section,
                    ControlPlaneSection::All
                        | ControlPlaneSection::Connections
                        | ControlPlaneSection::Sessions
                        | ControlPlaneSection::Workspaces
                ) =>
        {
            state.create_input = Some(String::new());
            state.pending_session_root = None;
        }
        KeyCode::Char('x') if control => state.stop(),
        KeyCode::Char('k') if control => state.reset(),
        KeyCode::Char('d') if control => state.delete(),
        KeyCode::Char('r') if control => state.request = Some(ControlPlaneRequest::Refresh),
        KeyCode::Tab | KeyCode::Right => {
            let sections = state.scope.sections();
            let index = sections
                .iter()
                .position(|section| *section == state.section)
                .unwrap_or(0);
            state.select_section(sections[(index + 1) % sections.len()]);
        }
        KeyCode::BackTab | KeyCode::Left => {
            let sections = state.scope.sections();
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
        KeyCode::Char('r') if !state.search_focused => {
            state.request = Some(if state.error.is_some() {
                ControlPlaneRequest::Retry
            } else {
                ControlPlaneRequest::Refresh
            })
        }
        KeyCode::Char('c')
            if !state.search_focused
                && matches!(
                    state.section,
                    ControlPlaneSection::All
                        | ControlPlaneSection::Connections
                        | ControlPlaneSection::Sessions
                        | ControlPlaneSection::Workspaces
                ) =>
        {
            state.create_input = Some(String::new());
            state.pending_session_root = None;
        }
        KeyCode::Char('s') if !state.search_focused => state.stop(),
        KeyCode::Char('d') if !state.search_focused => state.delete(),
        KeyCode::Char('p') if !state.search_focused => {
            state.request =
                state.selected_workspace_request(|id| ControlPlaneRequest::Pin(id, true))
        }
        KeyCode::Char('u') if !state.search_focused => {
            state.request =
                state.selected_workspace_request(|id| ControlPlaneRequest::Pin(id, false))
        }
        KeyCode::Char('e') if !state.search_focused => state.extend(),
        KeyCode::Char('g') if !state.search_focused => state.collect(),
        KeyCode::Char('/') => state.search_focused = true,
        KeyCode::Backspace if state.search_focused => {
            state.query.pop();
            state.clamp();
        }
        KeyCode::Char(c) if state.search_focused => {
            state.query.push(c);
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
        s.open(ControlPlaneScope::Sessions);
        assert!(matches!(
            s.request.take(),
            Some(ControlPlaneRequest::Refresh)
        ));
        handle_key(&mut s, key(KeyCode::Char('l')));
        assert_eq!(s.query, "l");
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
        assert_eq!(s.section, ControlPlaneSection::Connections);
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

        state.open(ControlPlaneScope::Sessions);
        let rows = state.rows();
        assert_eq!(state.section, ControlPlaneSection::All);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].kind, ControlPlaneRowKind::Connection);
        assert_eq!(rows[1].kind, ControlPlaneRowKind::Session);
        assert_eq!(rows[2].kind, ControlPlaneRowKind::Directory);
        state.selected = 2;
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

        s.open(ControlPlaneScope::Finder);
        assert_eq!(s.section, ControlPlaneSection::All);
        assert!(s.search_focused);
        assert_eq!(s.rows().len(), 1);
        assert_eq!(s.rows()[0].label, "current");
        assert!(s.rows()[0].current);
        assert!(s.rows()[0].status.starts_with("open ·"));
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
            scope: ControlPlaneScope::Finder,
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
        assert!(row.status.contains("tab 1"));
        assert!(!row.label.contains("terminal-opaque-id"));
    }

    #[test]
    fn workspace_candidates_are_searchable_typed_rows_with_rank() {
        let mut s = ControlPlaneState {
            scope: ControlPlaneScope::Finder,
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
    }

    #[test]
    fn footer_hit_areas_stay_bounded_on_tiny_terminals() {
        let mut s = ControlPlaneState::default();
        s.compute_geometry(Rect::new(4, 3, 12, 7));
        for hit in [
            s.create_button,
            s.stop_button,
            s.delete_button,
            s.retry_button,
            s.confirm_button,
            s.cancel_button,
        ] {
            assert!(hit.x >= s.footer.x);
            assert!(hit.x.saturating_add(hit.width) <= s.footer.x.saturating_add(s.footer.width));
            assert_eq!(hit.y, s.footer.y);
        }
        for hit in [
            s.pin_button,
            s.unpin_button,
            s.extend_button,
            s.collect_button,
        ] {
            assert!(hit.x >= s.governance.x);
            assert!(
                hit.x.saturating_add(hit.width)
                    <= s.governance.x.saturating_add(s.governance.width)
            );
            assert_eq!(hit.y, s.governance.y);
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
        assert_eq!(state.confirm_button.width, 8);
        assert_eq!(state.cancel_button.x, state.footer.x + 9);
        assert_eq!(state.cancel_button.width, 10);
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
        handle_key(&mut s, key(KeyCode::Char('c')));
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
            })
        );
    }

    #[test]
    fn action_shortcuts_work_without_leaving_search() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Sessions,
            search_focused: true,
            ..ControlPlaneState::default()
        };
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL),
        );
        assert_eq!(state.create_input.as_deref(), Some(""));
        state.create_input = None;
        handle_key(&mut state, key(KeyCode::Char('?')));
        assert!(state.show_help);
    }

    #[test]
    fn reset_session_requires_confirmation() {
        let session = SessionRef {
            connection: "local".into(),
            session: "main".into(),
        };
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Sessions,
            ..ControlPlaneState::default()
        };
        state
            .catalog
            .sessions
            .push(crate::control_plane_read::SessionView {
                id: session.clone(),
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

        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL),
        );

        assert_eq!(
            state.pending_confirmation,
            Some(ControlPlaneRequest::ResetSession(session.clone()))
        );
        handle_key(&mut state, key(KeyCode::Enter));
        assert_eq!(
            state.request,
            Some(ControlPlaneRequest::ResetSession(session))
        );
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
}
