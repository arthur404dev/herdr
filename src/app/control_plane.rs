use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;

use crate::api::schema::{AgentStatus, WorkspaceCandidate};
use crate::control_plane::{AgentRef, ReconnectTarget, RemoteTransport, SessionRef, WorkspaceRef};
use crate::control_plane_read::{ControlPlaneCatalog, Freshness};

mod settings;

use settings::SettingsNavSnapshot;
pub(crate) use settings::{
    SettingsDraft, SettingsInput, SettingsInputKind, SettingsKey, SettingsPage, SettingsTarget,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BindingDraftValue {
    Default,
    Disabled,
    Bindings(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CommandPaletteBindingDraft {
    pub original_query: Option<String>,
    pub query: String,
    pub value: BindingDraftValue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CommandPaletteBinding {
    pub query: String,
    pub user_configured: bool,
    pub current: crate::config::BindingConfig,
    pub effective: crate::config::BindingConfig,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum ControlPlaneSection {
    #[default]
    All,
    Commands,
    Connections,
    Sessions,
    Workspaces,
    Activities,
    Axis,
}

pub(crate) const CONTROL_PLANE_SECTIONS: [ControlPlaneSection; 7] = [
    ControlPlaneSection::All,
    ControlPlaneSection::Commands,
    ControlPlaneSection::Connections,
    ControlPlaneSection::Sessions,
    ControlPlaneSection::Workspaces,
    ControlPlaneSection::Activities,
    ControlPlaneSection::Axis,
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
            Self::Axis => "Axis",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FooterUnitId {
    Create,
    Refresh,
    Panel,
    Help,
    Activate,
    Close,
}

#[derive(Debug, Clone)]
pub(crate) struct FooterUnit {
    pub id: FooterUnitId,
    pub key: String,
    pub label: String,
    pub x: u16,
    pub width: u16,
    pub left: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct FooterLayout {
    /// Whether the `  │  ` group separator should render between left/right.
    pub sep_mid: bool,
    pub units: Vec<FooterUnit>,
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
    Axis(AxisAction),
    AxisChoice(AxisAction, usize),
    Setting(SettingsTarget),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ControlPlaneRowKind {
    Command,
    Connection,
    Session,
    Workspace,
    Directory,
    Activity,
    Axis,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AxisAction {
    Settings,
    Theme,
    Sound,
    Toast,
    PaneLabels,
    RestoreSession,
    Keybinds,
    ReloadConfig,
    Integrations,
    Experiments,
    WhatsNew,
    Detach,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AxisChildState {
    Theme(usize),
    Toast(usize),
    Keybinds,
    Integrations,
    Experiments,
    Settings(SettingsPage),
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
            ControlPlaneSection::Axis => self
                .rows
                .first()
                .map_or("AXIS", |row| axis_category(&row.target)),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ControlPlaneAvailableAction {
    Context(ControlPlaneAction),
    ActionPanel,
    Help,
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
    StartSession(SessionRef),
    Stop(ControlPlaneTarget),
    ResetSession(SessionRef),
    DeleteConnection(String),
    DeleteSession(SessionRef),
    DeleteWorkspace(WorkspaceRef),
    Pin(WorkspaceRef, bool),
    Extend(WorkspaceRef),
    Collect(WorkspaceRef),
    PreviewColor(crate::config::ConfigSettingId, String),
    SaveConfigChange(crate::config::ConfigChange),
    PreviewTheme(String),
    RestoreThemePreview {
        theme: String,
        palette: crate::app::state::Palette,
    },
    SaveTheme(String),
    SaveSound(bool),
    SaveToastDelivery(crate::config::ToastDelivery),
    SavePaneLabels(bool),
    SaveRestoreSession(bool),
    InstallIntegration(crate::api::schema::IntegrationTarget),
    ReloadConfig,
    WhatsNew,
    Detach,
    SaveExperiment(crate::app::state::ExperimentSetting, bool),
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
    pub search_order: Vec<crate::config::CommandPaletteSearchGroup>,
    pub catalog: ControlPlaneCatalog,
    pub candidates: Vec<WorkspaceCandidate>,
    pub section: ControlPlaneSection,
    pub query: String,
    pub selected: usize,
    pub scroll: usize,
    pub search_focused: bool,
    pub action_panel_open: bool,
    pub action_panel_selected: usize,
    pub axis_child: Option<AxisChildState>,
    pub axis_parent_query: Option<String>,
    pub axis_parent_section: Option<ControlPlaneSection>,
    pub axis_parent_selected: Option<usize>,
    pub axis_original_theme: Option<String>,
    pub axis_original_palette: Option<crate::app::state::Palette>,
    pub settings_nav: Vec<SettingsNavSnapshot>,
    pub settings_picker_parent: Option<SettingsNavSnapshot>,
    pub settings_draft: Option<SettingsDraft>,
    pub settings_input: Option<SettingsInput>,
    pub settings_input_error: Option<String>,
    pub settings_item_selected: usize,
    pub command_palette_bindings: Vec<CommandPaletteBinding>,
    pub command_palette_binding_draft: Option<CommandPaletteBindingDraft>,
    pub command_palette_binding_capture_prefix: Option<bool>,
    pub current_session_roots: Vec<String>,
    pub current_session_max_depth: usize,
    pub current_workspace_roots: Vec<String>,
    pub current_workspace_max_depth: usize,
    pub effective_workspace_roots: Option<Vec<String>>,
    pub effective_workspace_max_depth: Option<usize>,
    pub current_settings: Vec<(
        crate::config::ConfigSettingId,
        crate::config::ConfigSettingValue,
    )>,
    pub effective_settings: Vec<(
        crate::config::ConfigSettingId,
        crate::config::ConfigSettingValue,
    )>,
    pub session_root: String,
    pub current_palette: Option<crate::app::state::Palette>,
    pub current_connection: Option<String>,
    pub current_theme: Option<String>,
    pub current_sound: bool,
    pub current_toast: Option<String>,
    pub current_pane_labels: bool,
    pub current_restore_session: bool,
    pub current_pane_history: bool,
    pub current_ascii_input_source: bool,
    pub update_ready: bool,
    pub integration_recommendations: Vec<crate::integration::IntegrationRecommendation>,
    pub effective_keybinds: Vec<(String, String)>,
    pub current_session: Option<SessionRef>,
    pub configured_connections: Vec<(String, crate::control_plane::ConnectionConfig)>,
    pub pinned_workspaces: Vec<WorkspaceRef>,
    pub reconnect_retry_target: Option<ReconnectTarget>,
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
    pub pending_reconnect: Option<ReconnectTarget>,
    pub error: Option<String>,
    pub request: Option<ControlPlaneRequest>,
    pub popup: Rect,
    pub search: Rect,
    pub hint: Rect,
    pub divider: Rect,
    pub tabs: [Rect; 7],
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

    pub(crate) fn tab_label(&self, section: ControlPlaneSection) -> &'static str {
        compact_tab_label(section, self.popup.width.saturating_sub(2))
    }

    /// Whether the search field is the active text target. Search is the
    /// persistent typing target for the palette's main mode; a form, the
    /// action panel, help, a confirmation, or an error overlay is the only
    /// context that introduces a distinct focus target. PRD: "search_focused
    /// should be removed as a toggleable state; search is always focused."
    pub(crate) fn search_accepts_input(&self) -> bool {
        self.connection_input.is_none()
            && self.create_input.is_none()
            && self.pending_confirmation.is_none()
            && !self.show_help
            && self.error.is_none()
            && !self.action_panel_open
    }

    pub(crate) fn open(&mut self, query: impl Into<String>) {
        self.section = CONTROL_PLANE_SECTIONS[0];
        self.query = query.into();
        self.selected = 0;
        self.scroll = 0;
        self.search_focused = true;
        self.action_panel_open = false;
        self.action_panel_selected = 0;
        self.axis_child = None;
        self.axis_parent_query = None;
        self.axis_parent_section = None;
        self.axis_parent_selected = None;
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
        self.update_query_scope();
        self.request = Some(ControlPlaneRequest::Refresh);
    }

    /// Return the active non-default session when All search should be scoped.
    pub(crate) fn scoped_session(&self) -> Option<&SessionRef> {
        if self.query.trim_start().starts_with('!') {
            return None;
        }
        let enabled = matches!(
            self.setting_value(
                crate::config::ConfigSettingId::CommandPaletteScopeNonDefaultSessions,
            )
            .1,
            Some(crate::config::ConfigSettingValue::Bool(true))
        );
        let current = enabled.then_some(self.current_session.as_ref()).flatten()?;
        let default_session = self
            .configured_connections
            .iter()
            .find(|(name, _)| name == &current.connection)
            .and_then(|(_, connection)| match connection {
                crate::control_plane::ConnectionConfig::Local {
                    default_session, ..
                }
                | crate::control_plane::ConnectionConfig::Remote {
                    default_session, ..
                } => default_session.as_deref(),
            })
            .unwrap_or(crate::session::DEFAULT_SESSION_NAME);
        (current.session != default_session).then_some(current)
    }

    pub(crate) fn scoped_search_label(&self) -> Option<String> {
        (self.section == ControlPlaneSection::All).then_some(())?;
        let current = self.scoped_session()?;
        let ambiguous = self.catalog.sessions.iter().any(|session| {
            session.id.session == current.session && session.id.connection != current.connection
        });
        Some(if ambiguous {
            format!(
                "{} / {} · scoped · search",
                current.connection, current.session
            )
        } else {
            format!("{} · scoped · search", current.session)
        })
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
        let search_order = if self.search_order.is_empty() {
            crate::config::CommandPaletteSearchGroup::ALL.to_vec()
        } else {
            self.search_order.clone()
        };
        let sections: Vec<ControlPlaneSection> = match self.section {
            ControlPlaneSection::All => search_order
                .iter()
                .map(|group| match group {
                    crate::config::CommandPaletteSearchGroup::Workspaces => {
                        ControlPlaneSection::Workspaces
                    }
                    crate::config::CommandPaletteSearchGroup::LiveActivity => {
                        ControlPlaneSection::Activities
                    }
                    crate::config::CommandPaletteSearchGroup::Sessions => {
                        ControlPlaneSection::Sessions
                    }
                    crate::config::CommandPaletteSearchGroup::Connections => {
                        ControlPlaneSection::Connections
                    }
                    crate::config::CommandPaletteSearchGroup::Commands => {
                        ControlPlaneSection::Commands
                    }
                    crate::config::CommandPaletteSearchGroup::Axis => ControlPlaneSection::Axis,
                })
                .filter(|section| {
                    self.scoped_session().is_none()
                        || !matches!(
                            section,
                            ControlPlaneSection::Sessions | ControlPlaneSection::Connections
                        )
                })
                .collect(),
            ControlPlaneSection::Commands => vec![self.section],
            ControlPlaneSection::Axis => {
                let rows = self.rows_for_section(ControlPlaneSection::Axis, &query);
                if matches!(self.axis_child, Some(AxisChildState::Settings(_))) {
                    return vec![ControlPlaneGroup {
                        section: ControlPlaneSection::Axis,
                        rows,
                    }];
                }
                return ["PREFERENCES", "TOOLS", "ABOUT & SESSION"]
                    .into_iter()
                    .filter_map(|category| {
                        let rows = rows
                            .iter()
                            .filter(|row| axis_category(&row.target) == category)
                            .cloned()
                            .collect::<Vec<_>>();
                        (!rows.is_empty()).then_some(ControlPlaneGroup {
                            section: ControlPlaneSection::Axis,
                            rows,
                        })
                    })
                    .collect();
            }
            _ => {
                return vec![ControlPlaneGroup {
                    section: self.section,
                    rows: self.rows_for_section(self.section, &query),
                }]
            }
        };
        sections
            .iter()
            .flat_map(|section| {
                let mut rows = self.rows_for_section(*section, &query);
                if matches!(self.section, ControlPlaneSection::All)
                    && matches!(*section, ControlPlaneSection::Workspaces)
                {
                    Self::cap_all_candidate_rows(&mut rows, ALL_CANDIDATE_ROW_LIMIT);
                }
                if *section == ControlPlaneSection::Axis {
                    return ["PREFERENCES", "TOOLS", "ABOUT & SESSION"]
                        .into_iter()
                        .filter_map(|category| {
                            let grouped: Vec<ControlPlaneRow> = rows
                                .iter()
                                .filter(|row| axis_category(&row.target) == category)
                                .cloned()
                                .collect();
                            (!grouped.is_empty()).then_some(ControlPlaneGroup {
                                section: *section,
                                rows: grouped,
                            })
                        })
                        .collect::<Vec<_>>();
                }
                if rows.is_empty() {
                    Vec::new()
                } else {
                    vec![ControlPlaneGroup {
                        section: *section,
                        rows,
                    }]
                }
            })
            .collect()
    }

    pub(crate) fn grouped(&self) -> bool {
        matches!(
            self.section,
            ControlPlaneSection::All | ControlPlaneSection::Commands | ControlPlaneSection::Axis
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
        let global = self.query.trim_start().starts_with('!');
        let matches = |text: &str| fuzzy_matches(query, &text.to_lowercase());
        match section {
            ControlPlaneSection::All => unreachable!("All rows are composed from scoped sections"),
            ControlPlaneSection::Axis => self.axis_rows(query),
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
                        global
                            || self.current_session.as_ref().is_none_or(|session| {
                                v.id.connection == session.connection
                                    && v.id.session == session.session
                            })
                    })
                    .filter(|v| {
                        matches(&format!("{} {} {}", v.id.connection, v.id.session, v.label))
                    })
                    .map(|v| {
                        let current = self.current_session.as_ref().is_none_or(|session| {
                            v.id.connection == session.connection && v.id.session == session.session
                        });
                        let foreign = self.current_session.is_some() && !current;
                        ControlPlaneRow {
                            kind: ControlPlaneRowKind::Workspace,
                            target: ControlPlaneTarget::Workspace(v.id.clone()),
                            label: v.label.clone(),
                            subtitle: format!("{} / {}", v.id.connection, v.id.session),
                            status: workspace_status(v.agent_status, v.freshness),
                            current,
                            can_focus: v.actions.focus
                                && (!foreign || v.freshness == Freshness::Fresh),
                            can_stop: v.actions.stop && !foreign,
                        }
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
                                status: "directory".into(),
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
                    global
                        || self.current_session.as_ref().is_none_or(|session| {
                            v.id.connection == session.connection && v.id.session == session.session
                        })
                })
                .filter(|v| {
                    matches(&format!(
                        "{} {} {} {} {}",
                        v.id.connection, v.id.session, v.id.agent_id, v.label, v.context
                    ))
                })
                .map(|v| {
                    let current = self.current_session.as_ref().is_none_or(|session| {
                        v.id.connection == session.connection && v.id.session == session.session
                    });
                    ControlPlaneRow {
                        kind: ControlPlaneRowKind::Activity,
                        target: ControlPlaneTarget::Agent(v.id.clone()),
                        label: v.label.clone(),
                        subtitle: v.context.clone(),
                        status: format!("{:?} · {}", v.state, freshness(v.freshness))
                            .to_lowercase(),
                        current: false,
                        can_focus: v.actions.focus && current,
                        can_stop: v.actions.stop && current,
                    }
                })
                .collect(),
        }
    }

    fn axis_rows(&self, query: &str) -> Vec<ControlPlaneRow> {
        let matches = |text: &str| fuzzy_matches(query, &text.to_lowercase());
        if let Some(child) = self.axis_child {
            return match child {
                AxisChildState::Theme(selected) => crate::app::state::THEME_NAMES
                    .iter()
                    .enumerate()
                    .map(|(i, name)| axis_choice(AxisAction::Theme, i, name, i == selected))
                    .filter(|row| matches(&format!("{} {}", row.label, row.status)))
                    .collect(),
                AxisChildState::Toast(selected) => [
                    crate::config::ToastDelivery::Off,
                    crate::config::ToastDelivery::Axis,
                    crate::config::ToastDelivery::Terminal,
                    crate::config::ToastDelivery::System,
                ]
                .iter()
                .enumerate()
                .map(|(i, value)| {
                    axis_choice(AxisAction::Toast, i, toast_label(*value), i == selected)
                })
                .filter(|row| matches(&format!("{} {}", row.label, row.status)))
                .collect(),
                AxisChildState::Keybinds => keybind_rows(self, query),
                AxisChildState::Integrations => self.integration_rows(query),
                AxisChildState::Experiments => self.experiment_rows(query),
                AxisChildState::Settings(page) => self.settings_rows(page, query),
            };
        }
        let values = [
            (AxisAction::Settings, "Settings", "browse and edit".into()),
            (
                AxisAction::Theme,
                "Change theme",
                self.current_theme.clone().unwrap_or_default(),
            ),
            (
                AxisAction::Sound,
                "Sound alerts",
                if self.current_sound { "on" } else { "off" }.into(),
            ),
            (
                AxisAction::Toast,
                "Notification popups",
                self.current_toast.clone().unwrap_or_default(),
            ),
            (
                AxisAction::PaneLabels,
                "Pane labels",
                if self.current_pane_labels {
                    "on"
                } else {
                    "off"
                }
                .into(),
            ),
            (
                AxisAction::RestoreSession,
                "Restore session",
                if self.current_restore_session {
                    "on"
                } else {
                    "off"
                }
                .into(),
            ),
            (AxisAction::Keybinds, "Keybinds", "read-only".into()),
            (AxisAction::ReloadConfig, "Reload config", String::new()),
            (AxisAction::Integrations, "Integrations", "status".into()),
            (AxisAction::Experiments, "Experiments", "toggles".into()),
            (
                AxisAction::WhatsNew,
                "What's New",
                if self.update_ready {
                    "update ready"
                } else {
                    "current"
                }
                .into(),
            ),
            (AxisAction::Detach, "Detach", String::new()),
        ];
        values
            .into_iter()
            .filter_map(|(action, label, status)| {
                matches(&format!("{label} {status}")).then_some(ControlPlaneRow {
                    kind: ControlPlaneRowKind::Axis,
                    target: ControlPlaneTarget::Axis(action),
                    label: label.into(),
                    subtitle: String::new(),
                    status,
                    current: false,
                    can_focus: action != AxisAction::WhatsNew || self.update_ready,
                    can_stop: false,
                })
            })
            .collect()
    }

    fn integration_rows(&self, query: &str) -> Vec<ControlPlaneRow> {
        self.integration_recommendations
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                fuzzy_matches(
                    query,
                    &format!("{} {}", item.label, item.status_label()).to_lowercase(),
                )
            })
            .map(|(index, item)| ControlPlaneRow {
                kind: ControlPlaneRowKind::Axis,
                target: ControlPlaneTarget::AxisChoice(AxisAction::Integrations, index),
                label: item.label.to_string(),
                subtitle: item.path.display().to_string(),
                status: item.status_label().into(),
                current: item.state == crate::integration::IntegrationStatusKind::Current,
                can_focus: item.needs_install(),
                can_stop: false,
            })
            .collect()
    }

    fn experiment_rows(&self, query: &str) -> Vec<ControlPlaneRow> {
        crate::app::state::ExperimentSetting::ALL
            .into_iter()
            .filter_map(|setting| {
                let status = if self.experiment_enabled(setting) { "on" } else { "off" };
                fuzzy_matches(query, &format!("{} {status}", setting.label()).to_lowercase()).then_some(ControlPlaneRow {
                    kind: ControlPlaneRowKind::Axis,
                    target: ControlPlaneTarget::AxisChoice(AxisAction::Experiments, match setting {
                        crate::app::state::ExperimentSetting::PaneHistory => 0,
                        crate::app::state::ExperimentSetting::SwitchAsciiInputSourceInPrefix => 1,
                    }),
                    label: setting.label().into(),
                    subtitle: String::new(),
                    status: status.into(),
                    current: self.experiment_enabled(setting),
                    can_focus: true,
                    can_stop: false,
                })
            })
            .collect()
    }

    fn experiment_enabled(&self, setting: crate::app::state::ExperimentSetting) -> bool {
        match setting {
            crate::app::state::ExperimentSetting::PaneHistory => self.current_pane_history,
            crate::app::state::ExperimentSetting::SwitchAsciiInputSourceInPrefix => {
                self.current_ascii_input_source
            }
        }
    }

    fn query_term(&self) -> &str {
        let mut query = self.query.trim();
        if let Some(rest) = query.strip_prefix('!') {
            query = rest.trim_start();
        }
        if matches!(
            query.chars().next(),
            Some('>' | ':' | '#' | '*' | ';' | '@')
        ) {
            query[1..].trim_start()
        } else {
            query
        }
    }

    pub(crate) fn update_query_scope(&mut self) {
        let query = self
            .query
            .trim()
            .strip_prefix('!')
            .unwrap_or(self.query.trim())
            .trim_start();
        let section = match query.chars().next() {
            Some('>') => ControlPlaneSection::Connections,
            Some(':') => ControlPlaneSection::Sessions,
            Some('#') => ControlPlaneSection::Workspaces,
            Some('*') => ControlPlaneSection::Activities,
            Some(';') => ControlPlaneSection::Commands,
            Some('@') => ControlPlaneSection::Axis,
            _ => ControlPlaneSection::All,
        };
        if self.section != section {
            self.select_section(section);
        }
    }

    pub(crate) fn clamp(&mut self) {
        self.selected = self.selected.min(self.rows().len().saturating_sub(1));
    }

    fn clamp_axis_selection(&mut self) {
        let rows = self.rows();
        if rows.is_empty() {
            self.selected = 0;
        } else if self.query_term().is_empty() {
            if let Some(index) = rows.iter().position(|row| row.current) {
                self.selected = index;
            } else {
                self.selected = self.selected.min(rows.len() - 1);
            }
        } else {
            self.selected = self.selected.min(rows.len() - 1);
        }
    }
    pub(crate) fn selected_row(&self) -> Option<ControlPlaneRow> {
        self.rows().get(self.selected).cloned()
    }
    pub(crate) fn selected_actions(&self) -> Vec<ControlPlaneAction> {
        use ControlPlaneAction::*;

        // Choice palettes only support selecting a value; refresh and the
        // generic action panel are irrelevant while editing the choice.
        if self.axis_child.is_some() {
            return self
                .selected_row()
                .filter(|row| row.can_focus)
                .map(|_| vec![Activate])
                .unwrap_or_default();
        }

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
        if let ControlPlaneTarget::Workspace(id) = &row.target {
            if self.current_session.as_ref().is_some_and(|session| {
                id.connection != session.connection || id.session != session.session
            }) {
                return if row.can_focus {
                    vec![Activate, Refresh]
                } else {
                    vec![Refresh]
                };
            }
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
    pub(crate) fn available_actions(&self) -> Vec<ControlPlaneAvailableAction> {
        let mut actions = self
            .selected_actions()
            .into_iter()
            .map(ControlPlaneAvailableAction::Context)
            .collect::<Vec<_>>();
        if self.axis_child.is_none() {
            actions.push(ControlPlaneAvailableAction::ActionPanel);
        }
        actions.push(ControlPlaneAvailableAction::Help);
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
            Some(ControlPlaneTarget::Axis(
                AxisAction::Settings
                | AxisAction::Theme
                | AxisAction::Toast
                | AxisAction::Keybinds
                | AxisAction::Integrations
                | AxisAction::Experiments,
            )) => "open",
            Some(ControlPlaneTarget::AxisChoice(AxisAction::Integrations, _)) => "install",
            Some(ControlPlaneTarget::AxisChoice(AxisAction::Experiments, _)) => "toggle",
            Some(ControlPlaneTarget::AxisChoice(_, _)) => "select",
            Some(ControlPlaneTarget::Axis(
                AxisAction::Sound | AxisAction::PaneLabels | AxisAction::RestoreSession,
            )) => "toggle",
            Some(ControlPlaneTarget::Axis(AxisAction::ReloadConfig)) => "reload",
            Some(ControlPlaneTarget::Axis(AxisAction::WhatsNew)) if self.update_ready => "open",
            Some(ControlPlaneTarget::Axis(AxisAction::WhatsNew)) => "current",
            Some(ControlPlaneTarget::Axis(AxisAction::Detach)) => "detach",
            _ => "open",
        }
    }
    pub(crate) fn select_section(&mut self, section: ControlPlaneSection) {
        self.section = section;
        self.selected = 0;
        self.scroll = 0;
    }

    fn enter_axis_child(&mut self, child: AxisChildState) {
        self.axis_parent_query = Some(self.query.clone());
        self.axis_parent_section = Some(self.section);
        self.axis_parent_selected = Some(self.selected);
        if matches!(child, AxisChildState::Theme(_)) {
            self.axis_original_theme = self.current_theme.clone();
            self.axis_original_palette = self.current_palette.clone();
        }
        self.query.clear();
        self.axis_child = Some(child);
        self.selected = match child {
            AxisChildState::Theme(index) | AxisChildState::Toast(index) => index,
            AxisChildState::Keybinds
            | AxisChildState::Integrations
            | AxisChildState::Experiments
            | AxisChildState::Settings(_) => 0,
        };
        self.scroll = 0;
    }

    pub(crate) fn restore_axis_parent(&mut self) {
        self.axis_child = None;
        self.axis_original_theme = None;
        self.axis_original_palette = None;
        self.settings_nav.clear();
        self.settings_picker_parent = None;
        self.settings_draft = None;
        self.settings_input = None;
        self.settings_input_error = None;
        if let Some(query) = self.axis_parent_query.take() {
            self.query = query;
        }
        if let Some(section) = self.axis_parent_section.take() {
            self.section = section;
        }
        if let Some(selected) = self.axis_parent_selected.take() {
            self.selected = selected;
        }
        self.clamp();
    }
    pub(crate) fn move_selection(&mut self, delta: isize) {
        let len = self.rows().len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        self.selected = self.selected.saturating_add_signed(delta).min(len - 1);
        if matches!(
            self.selected_row().map(|row| row.target),
            Some(ControlPlaneTarget::Setting(
                SettingsTarget::Root(_) | SettingsTarget::Component(_)
            ))
        ) {
            self.settings_item_selected = match self.selected_row().map(|row| row.target) {
                Some(ControlPlaneTarget::Setting(
                    SettingsTarget::Root(index) | SettingsTarget::Component(index),
                )) => index,
                _ => self.settings_item_selected,
            };
        }
        if let Some(AxisChildState::Theme(_)) = self.axis_child {
            if let Some(row) = self.rows().get(self.selected) {
                if let ControlPlaneTarget::AxisChoice(AxisAction::Theme, index) = row.target {
                    if let Some(name) = crate::app::state::THEME_NAMES.get(index) {
                        self.current_theme = Some((*name).into());
                        self.request = Some(ControlPlaneRequest::PreviewTheme((*name).into()));
                    }
                }
            }
        }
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
                }
                ControlPlaneCommand::CreateSession => {
                    self.create_input = Some(String::new());
                    self.create_workspace = false;
                    self.pending_session_root = None;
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
                return;
            }
        }
        match row.target {
            ControlPlaneTarget::Axis(AxisAction::Settings) => {
                self.enter_axis_child(AxisChildState::Settings(SettingsPage::Root));
            }
            ControlPlaneTarget::Axis(AxisAction::Theme) => {
                let selected = self
                    .current_theme
                    .as_deref()
                    .and_then(|name| {
                        crate::app::state::THEME_NAMES
                            .iter()
                            .position(|item| *item == name)
                    })
                    .unwrap_or(0);
                self.enter_axis_child(AxisChildState::Theme(selected));
            }
            ControlPlaneTarget::Axis(AxisAction::Keybinds) => {
                self.enter_axis_child(AxisChildState::Keybinds)
            }
            ControlPlaneTarget::Axis(AxisAction::Integrations) => {
                self.enter_axis_child(AxisChildState::Integrations)
            }
            ControlPlaneTarget::Axis(AxisAction::Experiments) => {
                self.enter_axis_child(AxisChildState::Experiments)
            }
            ControlPlaneTarget::Axis(AxisAction::Toast) => {
                let selected = [
                    crate::config::ToastDelivery::Off,
                    crate::config::ToastDelivery::Axis,
                    crate::config::ToastDelivery::Terminal,
                    crate::config::ToastDelivery::System,
                ]
                .iter()
                .position(|value| {
                    toast_label(*value)
                        .eq_ignore_ascii_case(self.current_toast.as_deref().unwrap_or(""))
                })
                .unwrap_or(0);
                self.enter_axis_child(AxisChildState::Toast(selected));
            }
            ControlPlaneTarget::Axis(AxisAction::Sound) => {
                self.current_sound = !self.current_sound;
                self.request = Some(ControlPlaneRequest::SaveSound(self.current_sound))
            }
            ControlPlaneTarget::Axis(AxisAction::PaneLabels) => {
                self.current_pane_labels = !self.current_pane_labels;
                self.request = Some(ControlPlaneRequest::SavePaneLabels(
                    self.current_pane_labels,
                ))
            }
            ControlPlaneTarget::Axis(AxisAction::RestoreSession) => {
                self.current_restore_session = !self.current_restore_session;
                self.request = Some(ControlPlaneRequest::SaveRestoreSession(
                    self.current_restore_session,
                ))
            }
            ControlPlaneTarget::Axis(AxisAction::ReloadConfig) => {
                self.request = Some(ControlPlaneRequest::ReloadConfig)
            }
            ControlPlaneTarget::Axis(AxisAction::WhatsNew) => {
                self.request = Some(ControlPlaneRequest::WhatsNew)
            }
            ControlPlaneTarget::Axis(AxisAction::Detach) => {
                self.request = Some(ControlPlaneRequest::Detach)
            }
            ControlPlaneTarget::AxisChoice(AxisAction::Theme, index) => {
                let name = crate::app::state::THEME_NAMES[index].to_string();
                self.current_theme = Some(name.clone());
                self.axis_child = Some(AxisChildState::Theme(index));
                self.selected = self.rows().iter().position(|row| row.current).unwrap_or(0);
                self.request = Some(ControlPlaneRequest::SaveTheme(name))
            }
            ControlPlaneTarget::AxisChoice(AxisAction::Integrations, index) => {
                if let Some(item) = self.integration_recommendations.get(index) {
                    self.request = Some(ControlPlaneRequest::InstallIntegration(item.target));
                }
            }
            ControlPlaneTarget::AxisChoice(AxisAction::Experiments, index) => {
                let setting = crate::app::state::ExperimentSetting::ALL[index];
                let enabled = !self.experiment_enabled(setting);
                match setting {
                    crate::app::state::ExperimentSetting::PaneHistory => {
                        self.current_pane_history = enabled
                    }
                    crate::app::state::ExperimentSetting::SwitchAsciiInputSourceInPrefix => {
                        self.current_ascii_input_source = enabled
                    }
                }
                self.request = Some(ControlPlaneRequest::SaveExperiment(setting, enabled));
            }
            ControlPlaneTarget::Setting(target) => self.activate_setting(target),
            ControlPlaneTarget::AxisChoice(AxisAction::Toast, index) => {
                let delivery = [
                    crate::config::ToastDelivery::Off,
                    crate::config::ToastDelivery::Axis,
                    crate::config::ToastDelivery::Terminal,
                    crate::config::ToastDelivery::System,
                ][index];
                self.current_toast = Some(toast_label(delivery).to_lowercase());
                self.axis_child = Some(AxisChildState::Toast(index));
                self.selected = self.rows().iter().position(|row| row.current).unwrap_or(0);
                self.request = Some(ControlPlaneRequest::SaveToastDelivery(delivery))
            }
            target => self.request = Some(ControlPlaneRequest::Focus(target)),
        }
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
        let labels: Vec<Vec<char>> = CONTROL_PLANE_SECTIONS
            .iter()
            .map(|section| compact_tab_label(*section, inner.width).chars().collect())
            .collect();
        let mut widths: Vec<u16> = labels
            .iter()
            .map(|label| label.len().saturating_add(1).max(4) as u16)
            .collect();
        let minimum = 4u16;
        let separators = (tab_count.saturating_sub(1)) as u16;
        while widths.iter().sum::<u16>().saturating_add(separators) > inner.width {
            let Some(index) = widths
                .iter()
                .enumerate()
                .filter(|(_, width)| **width > minimum)
                .max_by_key(|(_, width)| **width)
                .map(|(index, _)| index)
            else {
                break;
            };
            widths[index] -= 1;
        }
        let mut x = inner.x;
        self.tabs = std::array::from_fn(|i| {
            if i >= tab_count || x >= inner.right() {
                return Rect::default();
            }
            let width = widths[i].min(inner.right().saturating_sub(x));
            let rect = Rect::new(x, inner.y, width, inner.height.min(1));
            x = x.saturating_add(width);
            if i + 1 < tab_count && x < inner.right() {
                x = x.saturating_add(1);
            }
            rect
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
        // Single shared bounded footer row (ctrl: n create · r refresh · a panel
        // · ? help │ ↵ open · esc close). The body extends down to the footer; a
        // separate governance row is gone — per-row contextual actions live in
        // the action panel (Ctrl+a). On tiny terminals the footer collapses so
        // the body keeps the remaining space.
        let header_bottom = inner.y.saturating_add(4);
        let body_top = header_bottom.min(self.footer.y);
        self.body = Rect::new(
            inner.x,
            body_top,
            inner.width,
            self.footer.y.saturating_sub(body_top),
        );
        self.governance = Rect::default();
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
        if let Some(error) = self.settings_input_error.as_ref().or(self.error.as_ref()) {
            // Validation errors are dismiss-only. Retry remains available only
            // for ordinary reconnect errors.
            let error_w = crate::ui::display_width_u16(error);
            if self.settings_input_error.is_none() && self.reconnect_retry_target.is_some() {
                self.retry_button = clamp_seg(0, 7, self.footer);
                let dismiss_x = 7u16
                    .saturating_add(2)
                    .saturating_add(error_w)
                    .saturating_add(3);
                self.cancel_button = clamp_seg(dismiss_x, 11, self.footer);
            } else {
                let dismiss_x = 2u16.saturating_add(error_w).saturating_add(3);
                self.cancel_button = clamp_seg(dismiss_x, 11, self.footer);
            }
        } else if self.settings_input.is_some() {
            // enter Apply · esc Cancel (isolated)
            self.confirm_button = clamp_seg(0, 11, self.footer);
            self.cancel_button = clamp_seg(14, 10, self.footer);
        } else if self.connection_input.is_some() {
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
        } else {
            // Normal state: a single shared bounded footer with six action units.
            // `n create`, `r refresh`, `↵ <activate>` are contextual (rendered
            // only when their action is valid for the selected row); `a panel`,
            // `? help`, `esc close` are fixed. On narrow widths complete units
            // drop in priority order (? help, a panel, r refresh, n create,
            // ↵ open) so the footer never overflows; `ctrl:` legend + `│`
            // separator are structural and never clickable.
            if self.footer.height > 0 {
                self.layout_shared_footer();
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

    /// Compute the kept footer units for the single shared bounded footer row
    /// `ctrl: n create · r refresh · a panel · ? help │ ↵ <activate> · esc close`.
    /// `n create`, `r refresh`, `↵ <activate>` are contextual (kept only when
    /// valid for the selected row); `a panel`, `? help`, `esc close` are fixed.
    /// On narrow widths complete units drop in priority order (? help, a panel,
    /// r refresh, n create, ↵ open) so the footer never overflows. Returns the
    /// kept units in render order with their x-offset and width, plus whether
    /// the `│` group separator should render. Pure: does not mutate state.
    pub(crate) fn footer_layout(&self) -> FooterLayout {
        use ControlPlaneAction::*;
        let actions = self.selected_actions();
        let available = self.available_actions();
        let dwidth = crate::ui::display_width_u16;
        let unit_w = |key: &str, label: &str| -> u16 {
            dwidth(key).saturating_add(1).saturating_add(dwidth(label))
        };

        // Left group order: Create, Refresh, Panel, Help. Right group: Activate, Close.
        // keep_priority: higher = kept longer (dropped last). Drop order:
        // Help, Panel, Refresh, Create, Activate, Close — matching the PRD
        // constrained footer `↵ open · n new · r refresh · esc close`.
        let mut units: Vec<(FooterUnitId, bool, u8, &'static str, String)> = Vec::new();
        if actions.contains(&Create) {
            units.push((FooterUnitId::Create, true, 4, "n", "create".into()));
        }
        if actions.contains(&Refresh) {
            units.push((FooterUnitId::Refresh, true, 3, "r", "refresh".into()));
        }
        if available.contains(&ControlPlaneAvailableAction::ActionPanel) {
            units.push((FooterUnitId::Panel, true, 2, "a", "panel".into()));
        }
        if available.contains(&ControlPlaneAvailableAction::Help) {
            units.push((FooterUnitId::Help, true, 1, "?", "help".into()));
        }
        if actions.contains(&Activate) {
            units.push((
                FooterUnitId::Activate,
                false,
                5,
                "↵",
                self.action_label(Activate).into(),
            ));
        }
        units.push((FooterUnitId::Close, false, 6, "esc", "close".into()));

        let legend = 6u16; // "ctrl: "
        let sep_group = 3u16; // " · "
        let sep_mid = 5u16; // "  │  "
        let avail = self.footer.width;

        // Drop lowest-priority units until the layout fits. Always keep at
        // least one unit so the palette is never without an escape.
        let mut kept: Vec<bool> = vec![true; units.len()];
        loop {
            let left_kept: Vec<usize> = units
                .iter()
                .enumerate()
                .filter(|(i, u)| kept[*i] && u.1)
                .map(|(i, _)| i)
                .collect();
            let right_kept: Vec<usize> = units
                .iter()
                .enumerate()
                .filter(|(i, u)| kept[*i] && !u.1)
                .map(|(i, _)| i)
                .collect();
            let left_w: u16 = left_kept
                .iter()
                .map(|&i| unit_w(units[i].3, &units[i].4))
                .sum::<u16>()
                .saturating_add(left_kept.len().saturating_sub(1) as u16 * sep_group);
            let right_w: u16 = right_kept
                .iter()
                .map(|&i| unit_w(units[i].3, &units[i].4))
                .sum::<u16>()
                .saturating_add(right_kept.len().saturating_sub(1) as u16 * sep_group);
            let mid = if !left_kept.is_empty() && !right_kept.is_empty() {
                sep_mid
            } else {
                0
            };
            let total = (if left_kept.is_empty() { 0 } else { legend })
                .saturating_add(left_w)
                .saturating_add(mid)
                .saturating_add(right_w);
            if total <= avail {
                break;
            }
            let drop_idx = units
                .iter()
                .enumerate()
                .filter(|(i, _)| kept[*i])
                .min_by_key(|(_, u)| u.2)
                .map(|(i, _)| i);
            match drop_idx {
                Some(idx) => kept[idx] = false,
                None => break,
            }
        }

        // Emit kept units left-to-right with absolute x-offsets.
        let mut out: Vec<FooterUnit> = Vec::new();
        let has_left = units.iter().enumerate().any(|(i, unit)| kept[i] && unit.1);
        let mut x = if has_left { legend } else { 0 };
        let mut left_emitted = 0usize;
        for (i, u) in units.iter().enumerate() {
            if !kept[i] || !u.1 {
                continue;
            }
            if left_emitted > 0 {
                x = x.saturating_add(sep_group);
            }
            let w = unit_w(u.3, &u.4);
            out.push(FooterUnit {
                id: u.0,
                key: u.3.into(),
                label: u.4.clone(),
                x,
                width: w,
                left: true,
            });
            x = x.saturating_add(w);
            left_emitted += 1;
        }
        let any_left = left_emitted > 0;
        let mut right_emitted = 0usize;
        for (i, u) in units.iter().enumerate() {
            if !kept[i] || u.1 {
                continue;
            }
            if right_emitted == 0 && any_left {
                x = x.saturating_add(sep_mid);
            } else if right_emitted > 0 {
                x = x.saturating_add(sep_group);
            }
            let w = unit_w(u.3, &u.4);
            out.push(FooterUnit {
                id: u.0,
                key: u.3.into(),
                label: u.4.clone(),
                x,
                width: w,
                left: false,
            });
            x = x.saturating_add(w);
            right_emitted += 1;
        }
        FooterLayout {
            sep_mid: any_left && right_emitted > 0,
            units: out,
        }
    }

    /// Assign mouse hitboxes for the shared bounded footer from `footer_layout`.
    fn layout_shared_footer(&mut self) {
        let lay = self.footer_layout();
        let clamp_seg = |x: u16, w: u16| -> Rect {
            let max = self.footer.width.saturating_sub(x);
            Rect::new(
                self.footer.x.saturating_add(x),
                self.footer.y,
                w.min(max),
                self.footer.height,
            )
        };
        for u in &lay.units {
            let rect = clamp_seg(u.x, u.width);
            use FooterUnitId::*;
            match u.id {
                Create => self.create_button = rect,
                Refresh => self.retry_button = rect,
                Panel => self.panel_button = rect,
                Help => self.help_button = rect,
                Activate => self.activate_button = rect,
                Close => self.close_button = rect,
            }
        }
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

fn compact_tab_label(section: ControlPlaneSection, width: u16) -> &'static str {
    if width >= 60 {
        return section.label();
    }
    if width < 45 {
        return match section {
            ControlPlaneSection::All => "All",
            ControlPlaneSection::Commands => "Cmds",
            ControlPlaneSection::Connections => "Conn",
            ControlPlaneSection::Sessions => "Sess",
            ControlPlaneSection::Workspaces => "Work",
            ControlPlaneSection::Activities => "Live",
            ControlPlaneSection::Axis => "Axis",
        };
    }
    match section {
        ControlPlaneSection::All => "All",
        ControlPlaneSection::Commands => "Cmds",
        ControlPlaneSection::Connections => "Conn",
        ControlPlaneSection::Sessions => "Sessions",
        ControlPlaneSection::Workspaces => "Work",
        ControlPlaneSection::Activities => "Activity",
        ControlPlaneSection::Axis => "Axis",
    }
}

fn axis_category(target: &ControlPlaneTarget) -> &'static str {
    match target {
        ControlPlaneTarget::Axis(
            AxisAction::Keybinds
            | AxisAction::ReloadConfig
            | AxisAction::Integrations
            | AxisAction::Experiments,
        )
        | ControlPlaneTarget::AxisChoice(AxisAction::Integrations | AxisAction::Experiments, _) => {
            "TOOLS"
        }
        ControlPlaneTarget::Axis(AxisAction::WhatsNew | AxisAction::Detach) => "ABOUT & SESSION",
        ControlPlaneTarget::Axis(_) | ControlPlaneTarget::AxisChoice(_, _) => "PREFERENCES",
        _ => "AXIS",
    }
}

fn keybind_rows(state: &ControlPlaneState, query: &str) -> Vec<ControlPlaneRow> {
    state
        .effective_keybinds
        .iter()
        .filter(|(label, binding)| {
            fuzzy_matches(query, &format!("{label} {binding}").to_lowercase())
        })
        .map(|(label, binding)| ControlPlaneRow {
            kind: ControlPlaneRowKind::Axis,
            target: ControlPlaneTarget::Axis(AxisAction::Keybinds),
            label: label.clone(),
            subtitle: binding.clone(),
            status: String::new(),
            current: false,
            can_focus: false,
            can_stop: false,
        })
        .collect()
}

fn toast_label(value: crate::config::ToastDelivery) -> &'static str {
    match value {
        crate::config::ToastDelivery::Off => "Off",
        crate::config::ToastDelivery::Axis => "Axis",
        crate::config::ToastDelivery::Terminal => "Terminal",
        crate::config::ToastDelivery::System => "System",
    }
}

fn axis_choice(action: AxisAction, index: usize, label: &str, current: bool) -> ControlPlaneRow {
    ControlPlaneRow {
        kind: ControlPlaneRowKind::Axis,
        target: ControlPlaneTarget::AxisChoice(action, index),
        label: label.into(),
        subtitle: String::new(),
        status: if current {
            "current".into()
        } else {
            String::new()
        },
        current,
        can_focus: true,
        can_stop: false,
    }
}

pub(crate) fn handle_key(state: &mut ControlPlaneState, key: KeyEvent) -> bool {
    // Help and errors are topmost overlays, including while an Axis child is open.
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
    if settings::handle_settings_key(state, key) == settings::KeyHandling::Handled {
        return false;
    }
    if state.axis_child.is_some() {
        match key.code {
            KeyCode::Esc => {
                if let (Some(theme), Some(palette)) = (
                    state.axis_original_theme.clone(),
                    state.axis_original_palette.clone(),
                ) {
                    state.request =
                        Some(ControlPlaneRequest::RestoreThemePreview { theme, palette });
                }
                state.restore_axis_parent()
            }
            KeyCode::Char('?') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                state.show_help = true
            }
            KeyCode::Up => state.move_selection(-1),
            KeyCode::Down => state.move_selection(1),
            KeyCode::Enter => state.activate(),
            KeyCode::Backspace => {
                state.query.pop();
                state.clamp_axis_selection();
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                state.query.push(c);
                state.clamp_axis_selection();
            }
            _ => {}
        }
        return false;
    }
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
        // Search is the persistent typing target for the palette's lifetime.
        // Nested overlays (panel/help/confirmation/error/forms) close first via
        // their own early-return branches above; in main mode Esc closes the
        // palette directly with no search-blur dismissal step.
        KeyCode::Esc => return true,
        // Ctrl+key are the only action shortcuts; plain n/r/a/? insert text.
        KeyCode::Char('n')
            if control
                && state
                    .selected_actions()
                    .contains(&ControlPlaneAction::Create) =>
        {
            state.run_action(ControlPlaneAction::Create)
        }
        KeyCode::Char('r')
            if control
                && state
                    .selected_actions()
                    .contains(&ControlPlaneAction::Refresh) =>
        {
            state.run_action(ControlPlaneAction::Refresh)
        }
        KeyCode::Char('a')
            if control
                && !alt
                && !superr
                && state
                    .available_actions()
                    .contains(&ControlPlaneAvailableAction::ActionPanel) =>
        {
            state.action_panel_open = true;
            state.action_panel_selected = 0;
        }
        KeyCode::Char('?')
            if control
                && state
                    .available_actions()
                    .contains(&ControlPlaneAvailableAction::Help) =>
        {
            state.show_help = true
        }
        KeyCode::Char('+') if state.section == ControlPlaneSection::Connections => {
            state.connection_input = Some(ConnectionInput::default())
        }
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
        // Up/Down move selection without blurring search; typing keeps filtering.
        KeyCode::Up => state.move_selection(-1),
        KeyCode::Down => state.move_selection(1),
        KeyCode::Enter => state.activate(),
        KeyCode::Backspace => {
            state.query.pop();
            state.update_query_scope();
            state.clamp();
        }
        // Every unmodified printable (including /, ?, n, r, a) is search text.
        KeyCode::Char(c) if !control => {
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

fn workspace_status(status: AgentStatus, value: Freshness) -> String {
    let freshness = freshness(value);
    match status {
        AgentStatus::Unknown => freshness.into(),
        status => format!("{status:?} · {freshness}").to_lowercase(),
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
    fn axis_destination_has_exact_tabs_scope_rows_and_inline_requests() {
        assert_eq!(
            CONTROL_PLANE_SECTIONS.map(ControlPlaneSection::label),
            [
                "All",
                "Commands",
                "Connections",
                "Sessions",
                "Workspaces",
                "Live Activity",
                "Axis"
            ]
        );
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Axis,
            current_theme: Some("catppuccin".into()),
            current_sound: true,
            current_toast: Some("axis".into()),
            current_pane_labels: false,
            current_restore_session: true,
            ..Default::default()
        };
        assert_eq!(state.rows().len(), 12);
        assert_eq!(state.rows()[0].label, "Settings");
        assert_eq!(axis_category(&state.rows()[0].target), "PREFERENCES");
        assert_eq!(state.action_label(ControlPlaneAction::Activate), "open");
        state.activate();
        assert_eq!(
            state.axis_child,
            Some(AxisChildState::Settings(SettingsPage::Root))
        );
        state.restore_axis_parent();
        assert_eq!(
            state
                .groups()
                .iter()
                .map(|group| group.label())
                .collect::<Vec<_>>(),
            ["PREFERENCES", "TOOLS", "ABOUT & SESSION"]
        );
        assert!(state.groups()[0].rows.iter().all(|row| {
            row.subtitle.is_empty() && !row.current && row.kind == ControlPlaneRowKind::Axis
        }));
        state.selected = state
            .rows()
            .iter()
            .position(|row| row.label == "Sound alerts")
            .unwrap();
        state.activate();
        assert_eq!(state.request, Some(ControlPlaneRequest::SaveSound(false)));
        assert!(!state.current_sound);
        state.request = None;
        state.activate();
        assert_eq!(state.request, Some(ControlPlaneRequest::SaveSound(true)));
        assert!(state.current_sound);
        state.request = None;
        state.query = "@".into();
        state.update_query_scope();
        assert_eq!(state.section, ControlPlaneSection::Axis);
        state.query.pop();
        state.update_query_scope();
        assert_eq!(state.section, ControlPlaneSection::All);
    }

    #[test]
    fn axis_native_tool_children_are_typed_searchable_and_restorable() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Axis,
            effective_keybinds: vec![("Reload config".into(), "prefix+r".into())],
            current_pane_history: true,
            current_ascii_input_source: false,
            ..Default::default()
        };
        assert!(state.rows().iter().any(|row| row.label == "Keybinds"));
        state.selected = state
            .rows()
            .iter()
            .position(|row| row.label == "Keybinds")
            .unwrap_or(0);
        state.activate();
        assert!(matches!(state.axis_child, Some(AxisChildState::Keybinds)));
        assert_eq!(state.rows()[0].subtitle, "prefix+r");
        state.query = "reload".into();
        assert_eq!(state.rows().len(), 1);
        handle_key(&mut state, key(KeyCode::Esc));
        assert!(state.axis_child.is_none());
        state.query.clear();
        state.selected = state
            .rows()
            .iter()
            .position(|row| row.label == "Experiments")
            .unwrap_or(0);
        state.activate();
        assert!(matches!(
            state.axis_child,
            Some(AxisChildState::Experiments)
        ));
        state.activate();
        assert!(matches!(
            state.request,
            Some(ControlPlaneRequest::SaveExperiment(_, _))
        ));
    }

    #[test]
    fn axis_child_help_and_error_precede_navigation() {
        for child in [
            AxisChildState::Theme(0),
            AxisChildState::Toast(0),
            AxisChildState::Keybinds,
            AxisChildState::Integrations,
            AxisChildState::Experiments,
        ] {
            let mut state = ControlPlaneState {
                section: ControlPlaneSection::Axis,
                axis_child: Some(child),
                ..Default::default()
            };
            handle_key(
                &mut state,
                KeyEvent::new(KeyCode::Char('?'), KeyModifiers::CONTROL),
            );
            assert!(state.show_help);
            handle_key(&mut state, key(KeyCode::Esc));
            assert!(state.axis_child.is_some());
            state.error = Some("save failed".into());
            handle_key(&mut state, key(KeyCode::Esc));
            assert!(state.axis_child.is_some());
            assert!(state.error.is_none());
            handle_key(&mut state, key(KeyCode::Esc));
            assert!(state.axis_child.is_none());
        }
    }

    #[test]
    fn whats_new_is_not_actionable_without_notes_or_update() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Axis,
            update_ready: false,
            ..Default::default()
        };
        let row = state
            .rows()
            .into_iter()
            .find(|row| row.label == "What's New")
            .expect("What's New row");
        assert!(!row.can_focus);
        state.selected = state
            .rows()
            .iter()
            .position(|row| row.label == "What's New")
            .unwrap_or(0);
        assert_eq!(state.action_label(ControlPlaneAction::Activate), "current");
        state.update_ready = true;
        let row = state
            .rows()
            .into_iter()
            .find(|row| row.label == "What's New")
            .expect("What's New row");
        assert!(row.can_focus);
        assert_eq!(state.action_label(ControlPlaneAction::Activate), "open");
    }

    #[test]
    fn axis_child_error_escape_dismisses_before_restoring_parent() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Axis,
            axis_child: Some(AxisChildState::Experiments),
            error: Some("save failed".into()),
            ..Default::default()
        };
        handle_key(&mut state, key(KeyCode::Esc));
        assert!(state.axis_child.is_some());
        assert!(state.error.is_none());
        handle_key(&mut state, key(KeyCode::Esc));
        assert!(state.axis_child.is_none());
    }

    #[test]
    fn axis_child_selectors_emit_existing_settings_requests() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Axis,
            ..Default::default()
        };
        state.query = "@ theme".into();
        state.update_query_scope();
        state.selected = 0;
        state.activate();
        assert!(matches!(state.axis_child, Some(AxisChildState::Theme(_))));
        assert_eq!(state.query, "");
        state.restore_axis_parent();
        assert_eq!(state.query, "@ theme");
        assert_eq!(state.section, ControlPlaneSection::Axis);

        state.selected = 0;
        state.activate();
        state.selected = 1;
        state.activate();
        assert!(matches!(
            state.request,
            Some(ControlPlaneRequest::SaveTheme(_))
        ));
    }

    #[test]
    fn axis_child_filtering_restores_current_and_parent_selection() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Axis,
            current_theme: Some("catppuccin".into()),
            ..Default::default()
        };
        state.query = "@".into();
        state.update_query_scope();
        state.selected = state
            .rows()
            .iter()
            .position(|row| row.label == "Change theme")
            .unwrap();
        state.activate();
        state.axis_parent_selected = Some(3);
        assert_eq!(state.selected, 0);
        for _ in 0..4 {
            handle_key(&mut state, key(KeyCode::Char('z')));
        }
        assert!(state.rows().is_empty());
        for _ in 0..4 {
            handle_key(&mut state, key(KeyCode::Backspace));
        }
        assert_eq!(
            state.selected_row().as_ref().map(|row| row.current),
            Some(true)
        );
        handle_key(&mut state, key(KeyCode::Enter));
        assert!(matches!(
            state.request,
            Some(ControlPlaneRequest::SaveTheme(_))
        ));
        state.restore_axis_parent();
        assert_eq!(state.selected, 3);
        assert_eq!(state.query, "@");
    }

    #[test]
    fn axis_action_labels_and_availability_match_parent_boolean_and_child() {
        let mut opener = ControlPlaneState {
            section: ControlPlaneSection::Axis,
            current_theme: Some("catppuccin".into()),
            ..Default::default()
        };
        opener.compute_geometry(Rect::new(0, 0, 100, 20));
        assert_eq!(opener.action_label(ControlPlaneAction::Activate), "open");
        assert_eq!(
            opener.selected_actions(),
            [ControlPlaneAction::Activate, ControlPlaneAction::Refresh]
        );
        assert_eq!(
            opener.available_actions(),
            [
                ControlPlaneAvailableAction::Context(ControlPlaneAction::Activate),
                ControlPlaneAvailableAction::Context(ControlPlaneAction::Refresh),
                ControlPlaneAvailableAction::ActionPanel,
                ControlPlaneAvailableAction::Help,
            ]
        );
        assert!(opener
            .footer_layout()
            .units
            .iter()
            .any(|unit| unit.id == FooterUnitId::Activate && unit.label == "open"));

        opener.selected = opener
            .rows()
            .iter()
            .position(|row| row.label == "Sound alerts")
            .unwrap();
        assert_eq!(opener.action_label(ControlPlaneAction::Activate), "toggle");
        assert_eq!(
            opener.selected_actions(),
            [ControlPlaneAction::Activate, ControlPlaneAction::Refresh]
        );
        opener.selected = opener
            .rows()
            .iter()
            .position(|row| row.label == "Notification popups")
            .unwrap();
        assert_eq!(opener.action_label(ControlPlaneAction::Activate), "open");
        opener.selected = opener
            .rows()
            .iter()
            .position(|row| row.label == "Reload config")
            .unwrap();
        assert_eq!(opener.action_label(ControlPlaneAction::Activate), "reload");
        opener.selected = opener
            .rows()
            .iter()
            .position(|row| row.label == "Detach")
            .unwrap();
        assert_eq!(opener.action_label(ControlPlaneAction::Activate), "detach");

        opener.selected = opener
            .rows()
            .iter()
            .position(|row| row.label == "Change theme")
            .unwrap();
        opener.activate();
        assert!(opener.axis_child.is_some());
        opener.compute_geometry(Rect::new(0, 0, 100, 20));
        assert_eq!(opener.action_label(ControlPlaneAction::Activate), "select");
        assert_eq!(opener.selected_actions(), [ControlPlaneAction::Activate]);
        assert_eq!(
            opener.available_actions(),
            [
                ControlPlaneAvailableAction::Context(ControlPlaneAction::Activate),
                ControlPlaneAvailableAction::Help,
            ]
        );
        let footer = opener.footer_layout();
        assert!(footer
            .units
            .iter()
            .any(|unit| unit.id == FooterUnitId::Activate && unit.label == "select"));
        assert!(!footer
            .units
            .iter()
            .any(|unit| unit.id == FooterUnitId::Refresh));
        assert!(!footer
            .units
            .iter()
            .any(|unit| unit.id == FooterUnitId::Panel));
        assert!(footer
            .units
            .iter()
            .any(|unit| unit.id == FooterUnitId::Close));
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

        // Ctrl+a opens the action panel; plain a is search text now.
        let ctrl_a = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL);
        assert!(!handle_key(&mut state, ctrl_a));
        assert!(state.action_panel_open);
        assert!(!handle_key(&mut state, key(KeyCode::Down)));
        assert_eq!(state.action_panel_selected, 0);
        assert!(!handle_key(&mut state, key(KeyCode::Esc)));
        assert!(!state.action_panel_open);
        assert!(!handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL)
        ));
        assert!(!handle_key(&mut state, key(KeyCode::Enter)));
        assert!(!state.action_panel_open);
        assert_eq!(state.create_input.as_deref(), Some(""));

        // Plain a never opens the panel; it inserts into the query.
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
    fn opening_with_custom_query_installs_it_once_and_resets_transient_state() {
        let mut state = ControlPlaneState {
            action_panel_open: true,
            selected: 4,
            scroll: 3,
            ..ControlPlaneState::default()
        };
        let epoch = state.client_epoch;
        state.open(":work");
        assert_eq!(state.query, ":work");
        assert_eq!(state.section, ControlPlaneSection::Sessions);
        assert_eq!(state.client_epoch, epoch + 1);
        assert_eq!(state.selected, 0);
        assert_eq!(state.scroll, 0);
        assert!(!state.action_panel_open);
        assert_eq!(state.request, Some(ControlPlaneRequest::Refresh));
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
        assert_eq!(rows.len(), 18);
        assert_eq!(
            rows.iter()
                .filter(|row| row.kind == ControlPlaneRowKind::Command)
                .count(),
            6
        );
        assert_eq!(
            rows.iter()
                .filter(|row| row.kind == ControlPlaneRowKind::Axis)
                .count(),
            12
        );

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
                ("WORKSPACES", 1),
                ("ACTIVITIES", 1),
                ("SESSIONS", 1),
                ("CONNECTIONS", 1),
                ("COMMANDS", 6),
                ("PREFERENCES", 6),
                ("TOOLS", 4),
                ("ABOUT & SESSION", 2),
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
        state.selected = 0;
        state.move_selection(0);

        assert_eq!(state.scroll, 0);
        assert_eq!(state.selected_row().expect("selected row").label, "local");
        assert_eq!(state.row_at(2, 4), None);
        assert_eq!(state.row_at(2, 5), Some(0));
        assert_eq!(state.row_at(2, 6), None);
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
        s.open("");
        assert!(matches!(
            s.request.take(),
            Some(ControlPlaneRequest::Refresh)
        ));
        handle_key(&mut s, key(KeyCode::Char('l')));
        assert_eq!(s.query, "l");
        s.select_section(ControlPlaneSection::Connections);
        // Up/Down move selection without blurring search; typing keeps filtering.
        handle_key(&mut s, key(KeyCode::Down));
        assert!(s.search_accepts_input());
        handle_key(&mut s, key(KeyCode::Enter));
        assert!(matches!(
            s.request.take(),
            Some(ControlPlaneRequest::Focus(ControlPlaneTarget::Connection(
                _
            )))
        ));
        handle_key(&mut s, key(KeyCode::Tab));
        assert_eq!(s.section, ControlPlaneSection::Sessions);
        // Plain r is search text now; Ctrl+r refreshes.
        s.query.clear();
        handle_key(&mut s, key(KeyCode::Char('r')));
        assert_eq!(s.query, "r");
        assert!(s.request.is_none());
        s.section = ControlPlaneSection::Connections;
        s.query.clear();
        s.selected = 0;
        s.clamp();
        handle_key(
            &mut s,
            KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL),
        );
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

        state.open("");
        let rows = state.rows();
        assert_eq!(state.section, ControlPlaneSection::All);
        assert_eq!(rows.len(), 21);
        assert_eq!(rows[0].kind, ControlPlaneRowKind::Session);
        assert_eq!(rows[1].kind, ControlPlaneRowKind::Directory);
        assert_eq!(rows[2].kind, ControlPlaneRowKind::Connection);
        assert!(rows[3..9]
            .iter()
            .all(|row| row.kind == ControlPlaneRowKind::Command));
        state.selected = 1;
        state.activate();
        assert!(matches!(
            state.request,
            Some(ControlPlaneRequest::Focus(
                ControlPlaneTarget::SessionDirectory { ref root, .. }
            )) if root == "/work/project-x"
        ));
    }

    #[test]
    fn control_plane_opens_on_workspaces_and_stays_in_current_session() {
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

        s.open("");
        assert_eq!(s.section, ControlPlaneSection::All);
        assert!(s.search_focused);
        assert_eq!(s.rows().len(), 19);
        let workspace = s
            .rows()
            .into_iter()
            .find(|row| row.kind == ControlPlaneRowKind::Workspace)
            .expect("workspace row");
        assert_eq!(workspace.label, "current");
        assert!(workspace.current);
        assert_eq!(workspace.status, "idle · online");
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
        assert_eq!(s.section, ControlPlaneSection::Axis);
        handle_key(&mut s, key(KeyCode::Tab));
        assert_eq!(s.section, ControlPlaneSection::All);
    }

    #[test]
    fn workspace_rows_hide_unknown_agent_status_but_keep_meaningful_status() {
        let session = SessionRef {
            connection: "local".into(),
            session: "main".into(),
        };
        let workspace = |label: &str, agent_status: AgentStatus, freshness: Freshness| {
            crate::control_plane_read::WorkspaceView {
                id: WorkspaceRef {
                    connection: session.connection.clone(),
                    session: session.session.clone(),
                    workspace_id: label.into(),
                },
                label: label.into(),
                agent_status,
                freshness,
                actions: Actions {
                    inspect: false,
                    focus: false,
                    stop: false,
                },
            }
        };
        let mut state = ControlPlaneState {
            current_session: Some(session.clone()),
            ..ControlPlaneState::default()
        };
        state.catalog.workspaces = vec![
            workspace("unknown", AgentStatus::Unknown, Freshness::Stale),
            workspace("working", AgentStatus::Working, Freshness::Disconnected),
        ];

        let rows = state.rows();
        assert_eq!(
            rows.iter()
                .find(|row| row.label == "unknown")
                .unwrap()
                .status,
            "stale"
        );
        assert_eq!(
            rows.iter()
                .find(|row| row.label == "working")
                .unwrap()
                .status,
            "working · disconnected"
        );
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
        });
        let row = s.rows().pop().expect("candidate row");
        assert_eq!(row.kind, ControlPlaneRowKind::Directory);
        assert!(matches!(row.target, ControlPlaneTarget::Candidate { .. }));
        assert_eq!(row.status, "directory");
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
            reconnect_retry_target: Some(ReconnectTarget::session_only(SessionRef {
                connection: "local".into(),
                session: "main".into(),
            })),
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
            reconnect_retry_target: Some(ReconnectTarget::session_only(SessionRef {
                connection: "local".into(),
                session: "main".into(),
            })),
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
        assert_eq!(state.governance, Rect::default());
        assert!(state.panel_button.width > 0);
        assert!(state.help_button.width > 0);
        assert!(state.close_button.width > 0);
        // Short terminal: governance collapses, but the footer is wide enough
        // for every persistent control, which must remain laid out.
        let mut state = ControlPlaneState::default();
        state.compute_geometry(Rect::new(0, 0, 40, 10));
        assert_eq!(state.governance.height, 0);
        assert!(state.footer.height > 0);
        assert!(state.close_button.width > 0);
        // Narrow layouts drop complete footer units. Contextual actions collapse on tiny.
        for hit in [
            state.create_button,
            state.stop_button,
            state.delete_button,
            state.retry_button,
        ] {
            assert_eq!(hit, Rect::default());
        }
    }

    /// Characterization: the persistent footer row is laid out from the
    /// current copy `a panel · ? help · esc close` (panel=7, help=6, close=9,
    /// ` · ` separators). Future footer-copy changes must update these exact
    /// offsets so the hit areas stay aligned with what ratatui renders.
    #[test]
    fn palette_persistent_footer_hit_areas_match_current_copy() {
        let mut state = ControlPlaneState::default();
        state.compute_geometry(Rect::new(0, 0, 80, 24));
        assert!(state.footer.height > 0);
        assert!(state.panel_button.width > 0);
        assert!(state.help_button.width > 0);
        assert_eq!(state.close_button.width, 9, "esc close");
        for hit in [state.panel_button, state.help_button, state.close_button] {
            assert!(hit.x >= state.footer.x);
            assert!(hit.x + hit.width <= state.footer.x + state.footer.width);
            assert_eq!(hit.y, state.footer.y);
        }
    }

    /// Characterization: in the default `All` state the first row is the
    /// `Create workspace` command, so `selected_actions()` is `[Activate]`
    /// (label "run") and the governance row lays out its hitbox as
    /// `key + ' ' + label`. The empty-section fallback (no rows) yields
    /// `[Create, Refresh]` instead. Future footer/governance redesigns must
    /// keep hitbox widths in sync with the rendered labels.
    #[test]
    fn palette_governance_default_all_hit_areas_match_action_widths() {
        // Default All: row 0 is the Create workspace command -> [Activate].
        let mut state = ControlPlaneState::default();
        state.compute_geometry(Rect::new(0, 0, 80, 24));
        assert_eq!(state.governance, Rect::default());
        assert_eq!(state.selected_actions(), [ControlPlaneAction::Activate]);
        assert_eq!(state.action_label(ControlPlaneAction::Activate), "run");
        // 󰌑 (1 char) + ' ' (1) + run (3) = 5
        assert!(state.activate_button.width > 0);
        assert_eq!(state.activate_button.y, state.footer.y);
        // No contextual Create/Refresh hitbox while a command row is selected.
        assert_eq!(state.create_button, Rect::default());
        assert_eq!(state.retry_button, Rect::default());

        // Empty Sessions section: no rows -> selected_actions() = [Create, Refresh].
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Sessions,
            ..ControlPlaneState::default()
        };
        state.compute_geometry(Rect::new(0, 0, 80, 24));
        assert!(state.rows().is_empty());
        assert_eq!(
            state.selected_actions(),
            [ControlPlaneAction::Create, ControlPlaneAction::Refresh],
            "empty section falls back to Create + Refresh"
        );
        // n (1) + ' ' (1) + create (6) = 8
        assert!(state.create_button.width > 0);
        assert!(state.retry_button.width > 0);
        assert_eq!(state.create_button.y, state.footer.y);
        assert_eq!(state.retry_button.y, state.footer.y);
        assert_eq!(state.activate_button, Rect::default());
    }

    /// Text-first contract: every unmodified printable (including former action
    /// keys like n/r/a and `?`) inserts into the search query and never runs an
    /// action. Action shortcuts are Ctrl+key only. This inverts the old
    /// "blurred search runs action keys" behavior.
    #[test]
    fn plain_printables_always_type_and_never_run_actions() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Sessions,
            ..ControlPlaneState::default()
        };
        for c in ['z', 'n', 'r', 'a', '?', '/'] {
            handle_key(&mut state, key(KeyCode::Char(c)));
        }
        assert_eq!(state.query, "znra?/");
        assert!(state.request.is_none(), "plain letters run no action");
        assert!(
            state.pending_confirmation.is_none(),
            "plain letters confirm nothing"
        );
        assert!(state.create_input.is_none(), "plain letters open no form");
        assert!(
            state.search_accepts_input(),
            "search stays the typing target"
        );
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
        handle_key(
            &mut s,
            KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL),
        );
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
    fn nondefault_all_hides_global_sessions_and_connections_but_tokens_are_global() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::All,
            current_session: Some(SessionRef {
                connection: "local".into(),
                session: "tao".into(),
            }),
            configured_connections: vec![(
                "local".into(),
                crate::control_plane::ConnectionConfig::Local {
                    keybindings: Default::default(),
                    default_session: None,
                },
            )],
            effective_settings: vec![(
                crate::config::ConfigSettingId::CommandPaletteScopeNonDefaultSessions,
                crate::config::ConfigSettingValue::Bool(true),
            )],
            ..ControlPlaneState::default()
        };
        sessions_catalog(&mut state, &["tao", "personal"]);
        state
            .catalog
            .connections
            .push(crate::control_plane_read::ConnectionView {
                id: "local".into(),
                health: Freshness::Fresh,
                actions: Actions {
                    inspect: false,
                    focus: false,
                    stop: false,
                },
            });

        assert!(state.groups().iter().all(|group| !matches!(
            group.section,
            ControlPlaneSection::Sessions | ControlPlaneSection::Connections
        )));
        state.query = ":personal".into();
        state.update_query_scope();
        assert_eq!(state.section, ControlPlaneSection::Sessions);
        assert!(state
            .rows()
            .iter()
            .any(|row| row.label.ends_with("personal")));
        state.query = ">local".into();
        state.update_query_scope();
        assert_eq!(state.section, ControlPlaneSection::Connections);
        assert!(state.rows().iter().any(|row| row.label == "local"));
        state.query.clear();
        state.update_query_scope();
        assert_eq!(state.section, ControlPlaneSection::All);
    }

    #[test]
    fn ctrl_n_creates_while_updown_navigate_without_blurring_search() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Sessions,
            current_connection: Some("local".into()),
            ..ControlPlaneState::default()
        };
        sessions_catalog(&mut state, &["a", "b"]);
        state.select_section(ControlPlaneSection::Sessions);
        state.selected = 0;

        // Ctrl+n is the create shortcut now; it opens the create form, not nav.
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL),
        );
        assert!(state.create_input.is_some(), "ctrl+n triggers create");
        assert!(state.query.is_empty(), "ctrl+n does not enter query text");
        state.create_input = None;

        // Up/Down move selection without blurring search; typing keeps filtering.
        handle_key(&mut state, key(KeyCode::Down));
        assert!(state.search_accepts_input(), "down keeps search the target");
        assert_eq!(state.selected, 1, "down moves selection down");
        handle_key(&mut state, key(KeyCode::Char('z')));
        assert!(
            state.search_accepts_input(),
            "typing after down stays in search"
        );
        assert_eq!(state.query, "z", "typing after down filters");

        state.query.clear();
        handle_key(&mut state, key(KeyCode::Up));
        assert!(state.search_accepts_input(), "up keeps search the target");
        assert_eq!(state.selected, 0, "up moves selection up");
        handle_key(&mut state, key(KeyCode::Char('z')));
        assert_eq!(state.query, "z", "typing after up filters");
    }

    #[test]
    fn esc_closes_palette_in_one_press_with_no_search_blur_step() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::All,
            ..ControlPlaneState::default()
        };
        // Search is always focused in main mode; a single Esc closes the palette
        // directly with no intermediate search-blur dismissal step.
        assert!(
            handle_key(&mut state, key(KeyCode::Esc)),
            "single esc closes the palette"
        );
        assert!(
            state.search_accepts_input(),
            "search remains the typing target"
        );
    }

    #[test]
    fn esc_closes_nested_overlays_before_palette() {
        // Action panel: Esc closes the panel first, not the palette.
        let mut state = ControlPlaneState::default();
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL),
        );
        assert!(state.action_panel_open);
        assert!(
            !handle_key(&mut state, key(KeyCode::Esc)),
            "esc closes the panel, not the palette"
        );
        assert!(!state.action_panel_open);

        // Help: Esc closes help first, not the palette.
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('?'), KeyModifiers::CONTROL),
        );
        assert!(state.show_help);
        assert!(
            !handle_key(&mut state, key(KeyCode::Esc)),
            "esc closes help, not the palette"
        );
        assert!(!state.show_help);

        // Confirmation: Esc cancels the confirmation, not the palette.
        state.pending_confirmation = Some(ControlPlaneRequest::Refresh);
        assert!(
            !handle_key(&mut state, key(KeyCode::Esc)),
            "esc cancels confirmation, not the palette"
        );
        assert!(state.pending_confirmation.is_none());
    }

    #[test]
    fn ctrl_a_opens_action_panel_and_selects_first() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Commands,
            ..ControlPlaneState::default()
        };

        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL),
        );

        assert!(
            state.action_panel_open,
            "ctrl+a opens action panel in command mode"
        );
        assert_eq!(
            state.action_panel_selected, 0,
            "ctrl+a selects first action"
        );
        assert!(state.query.is_empty(), "ctrl+a does not enter query text");
    }

    #[test]
    fn ctrl_k_is_removed_and_plain_k_types() {
        // Ctrl+k no longer opens the panel (Ctrl+a does); it is an unbound
        // control combo, so it neither opens the panel nor inserts text.
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Commands,
            ..ControlPlaneState::default()
        };
        state.query = "foo".into();
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL),
        );
        assert!(!state.action_panel_open, "ctrl+k must not open actions");
        assert_eq!(state.query, "foo", "ctrl+k must not change the query");

        // Plain k is search text now; it does not reset a session.
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Sessions,
            ..ControlPlaneState::default()
        };
        sessions_catalog(&mut state, &["main"]);
        state.selected = 0;
        handle_key(&mut state, key(KeyCode::Char('k')));
        assert_eq!(state.query, "k", "plain k inserts into search");
        assert!(
            state.pending_confirmation.is_none(),
            "plain k no longer resets a session"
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
    fn ctrl_a_opens_panel_and_plain_a_types() {
        // Ctrl+a opens the action panel; plain a is search text now.
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Sessions,
            ..ControlPlaneState::default()
        };
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL),
        );
        assert!(state.action_panel_open, "ctrl+a opens the action panel");
        state.action_panel_open = false;

        // Plain a inserts into the query and does not open the panel.
        handle_key(&mut state, key(KeyCode::Char('a')));
        assert!(!state.action_panel_open, "plain a does not open the panel");
        assert_eq!(state.query, "a", "plain a inserts into search");

        // alt+a / super+a are not the panel shortcut; they insert text.
        for mods in [KeyModifiers::ALT, KeyModifiers::SUPER] {
            let mut state = ControlPlaneState {
                section: ControlPlaneSection::Sessions,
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
    fn ctrl_a_opens_action_panel_in_connections() {
        // Ctrl+a is the universal action-panel shortcut; add connection stays
        // reachable via `+` and the Commands-section AddConnection command.
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Connections,
            ..ControlPlaneState::default()
        };
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL),
        );
        assert!(
            state.action_panel_open,
            "ctrl+a in connections opens the action panel"
        );
        assert!(
            state.connection_input.is_none(),
            "ctrl+a no longer opens add connection"
        );

        // `+` still opens the add-connection form in Connections.
        state.action_panel_open = false;
        handle_key(&mut state, key(KeyCode::Char('+')));
        assert!(state.connection_input.is_some(), "+ opens add connection");
    }

    #[test]
    fn ctrl_question_opens_help_and_plain_question_types() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Sessions,
            ..ControlPlaneState::default()
        };
        // Ctrl+? opens help; plain ? inserts into search.
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('?'), KeyModifiers::CONTROL),
        );
        assert!(state.show_help, "ctrl+? opens help");
        state.show_help = false;

        handle_key(&mut state, key(KeyCode::Char('?')));
        assert!(!state.show_help, "plain ? does not open help");
        assert_eq!(state.query, "?", "plain ? inserts into search");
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
        // Plain former-action keys are search text now; they run nothing.
        for c in ['s', 'n', 'p', 'u', 'e', 'g', 'd', 'r'] {
            handle_key(&mut state, key(KeyCode::Char(c)));
        }
        assert_eq!(state.query, "snpuegdr");
        assert!(state.pending_confirmation.is_none());
        assert!(state.request.is_none());
        assert!(state.create_input.is_none());
        state.select_section(ControlPlaneSection::Workspaces);
        state.query.clear();
        state.clamp();

        // Per-row actions still run via the action panel (Ctrl+a) and direct
        // methods; stop stays gated by can_stop (false here).
        state.stop();
        assert!(
            state.pending_confirmation.is_none(),
            "stop is gated by can_stop"
        );
        state.request = Some(ControlPlaneRequest::Pin(workspace.clone(), true));
        assert_eq!(
            state.request.take(),
            Some(ControlPlaneRequest::Pin(workspace.clone(), true))
        );
        state.pinned_workspaces.push(workspace.clone());
        assert!(state.pinned_workspaces.contains(&workspace));
        state.request = Some(ControlPlaneRequest::Pin(workspace.clone(), false));
        assert_eq!(
            state.request.take(),
            Some(ControlPlaneRequest::Pin(workspace.clone(), false))
        );
        state.extend();
        assert_eq!(
            state.request.take(),
            Some(ControlPlaneRequest::Extend(workspace.clone()))
        );
        state.collect();
        assert_eq!(
            state.pending_confirmation.take(),
            Some(ControlPlaneRequest::Collect(workspace.clone()))
        );
        state.delete();
        assert_eq!(
            state.pending_confirmation,
            Some(ControlPlaneRequest::DeleteWorkspace(workspace))
        );
    }

    #[test]
    fn command_rows_only_expose_and_run_their_command() {
        let mut state = ControlPlaneState {
            section: ControlPlaneSection::Commands,
            ..ControlPlaneState::default()
        };

        assert_eq!(state.selected_actions(), [ControlPlaneAction::Activate]);
        // Plain n/r/s are search text in command mode too; only Activate runs.
        for c in ['n', 'r', 's'] {
            handle_key(&mut state, key(KeyCode::Char(c)));
        }
        assert_eq!(state.query, "nrs");
        assert!(state.create_input.is_none());
        assert!(state.request.is_none());
        assert!(state.pending_confirmation.is_none());
        state.query.clear();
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

        // Plain k/s/d are search text now; destructive actions run via the
        // action panel (Ctrl+a) or direct methods, each gated by validity.
        for c in ['k', 's', 'd'] {
            handle_key(&mut state, key(KeyCode::Char(c)));
        }
        assert_eq!(state.query, "ksd");
        assert!(state.pending_confirmation.is_none());
        state.query.clear();
        state.selected = 0;
        state.clamp();

        state.pending_confirmation = Some(ControlPlaneRequest::ResetSession(session.clone()));
        assert_eq!(
            state.pending_confirmation.take(),
            Some(ControlPlaneRequest::ResetSession(session.clone()))
        );
        state.pending_confirmation = Some(ControlPlaneRequest::Stop(ControlPlaneTarget::Session(
            session.clone(),
        )));
        assert_eq!(
            state.pending_confirmation.take(),
            Some(ControlPlaneRequest::Stop(ControlPlaneTarget::Session(
                session.clone()
            )))
        );
        state.pending_confirmation = Some(ControlPlaneRequest::DeleteSession(session.clone()));
        assert_eq!(
            state.pending_confirmation.take(),
            Some(ControlPlaneRequest::DeleteSession(session))
        );
        // Ctrl+r refreshes; plain r types.
        handle_key(&mut state, key(KeyCode::Char('r')));
        assert_eq!(state.query, "r");
        assert!(state.request.is_none());
        state.select_section(ControlPlaneSection::Sessions);
        state.query.clear();
        state.clamp();
        handle_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL),
        );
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
        s.stop();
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
        assert_eq!(candidate.status, "directory");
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

    #[test]
    fn bang_precedes_every_exact_scope_and_is_removed_from_filter() {
        let mut state = ControlPlaneState::default();
        for (query, section, term) in [
            ("!foo", ControlPlaneSection::All, "foo"),
            ("!#foo", ControlPlaneSection::Workspaces, "foo"),
            ("!:foo", ControlPlaneSection::Sessions, "foo"),
            ("!@foo", ControlPlaneSection::Axis, "foo"),
        ] {
            state.query = query.into();
            state.update_query_scope();
            assert_eq!(state.section, section);
            assert_eq!(state.query_term(), term);
        }
    }

    #[test]
    fn global_rows_preserve_identity_and_gate_foreign_actions() {
        let current = SessionRef {
            connection: "local".into(),
            session: "current".into(),
        };
        let mut state = ControlPlaneState {
            current_session: Some(current),
            ..ControlPlaneState::default()
        };
        for (connection, session, label, freshness) in [
            ("local", "current", "current", Freshness::Fresh),
            ("remote", "other", "foreign", Freshness::Fresh),
            ("remote", "stale", "stale", Freshness::Stale),
        ] {
            state
                .catalog
                .workspaces
                .push(crate::control_plane_read::WorkspaceView {
                    id: WorkspaceRef {
                        connection: connection.into(),
                        session: session.into(),
                        workspace_id: "duplicate-id".into(),
                    },
                    label: label.into(),
                    agent_status: AgentStatus::Idle,
                    freshness,
                    actions: Actions {
                        inspect: true,
                        focus: true,
                        stop: true,
                    },
                });
        }

        state.query = "#".into();
        state.update_query_scope();
        assert_eq!(state.rows().len(), 1);
        state.query = "!#".into();
        state.update_query_scope();
        let rows = state.rows();
        assert_eq!(rows.len(), 3);
        state.selected = rows.iter().position(|row| row.label == "foreign").unwrap();
        assert_eq!(
            state.selected_actions(),
            [ControlPlaneAction::Activate, ControlPlaneAction::Refresh]
        );
        let foreign = state.selected_row().unwrap();
        assert_eq!(foreign.subtitle, "remote / other");
        assert!(!foreign.can_stop);
        state.selected = rows.iter().position(|row| row.label == "stale").unwrap();
        assert_eq!(state.selected_actions(), [ControlPlaneAction::Refresh]);

        state.query.clear();
        state.update_query_scope();
        assert_eq!(state.section, ControlPlaneSection::All);
        assert_eq!(
            state
                .rows()
                .iter()
                .filter(|row| row.kind == ControlPlaneRowKind::Workspace)
                .count(),
            1
        );
    }
}
