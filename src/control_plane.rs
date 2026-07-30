//! Versioned contracts for controlling Axis runtimes across configured hosts.
//! No transport or UI behavior belongs here.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Latest released Axis client wire protocol (v0.7.4) is 16. Workspace candidate discovery
/// and client-owned Sessions control-plane messages advanced source to 17; browser bridging then
/// advanced it to 18, and typed live-handoff shutdown disposition advances it to 19.
///
/// Migration/rejection map: v16 omits both capability entries (though `workspace.create` exists),
/// rejects `workspace.candidates`, and has no client-owned Sessions messages; v17 adds them,
/// including session reset; v18 adds browser-open request/result messages; v19 makes live-handoff
/// client continuity machine-readable.
/// Invalid roots are rejected. Clients should gate discovery on `capabilities.methods` and fall
/// back to an explicitly supplied path.
#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
pub const WIRE_PROTOCOL_ASSESSMENT: &str =
    "v0.7.4=16; source=19; v17 added Sessions/reset; v18 added browser bridging; v19 added typed live-handoff shutdown; bumped";
pub const MAX_CONNECTIONS: usize = 128;
pub const MAX_NAME_LEN: usize = 64;
pub const MAX_TARGET_LEN: usize = 512;
pub const MAX_KEYBINDINGS: usize = 128;
pub const MAX_EXTEND_SECONDS: u64 = 30 * 24 * 60 * 60;
pub const MAX_REQUEST_ID_LEN: usize = 128;
#[allow(dead_code)] // Bound for the capability-gated catalog routing added in the next slice.
pub(crate) const MAX_CATALOG_SESSIONS: usize = 256;
#[allow(dead_code)] // Bound for the capability-gated catalog routing added in the next slice.
pub(crate) const MAX_CATALOG_ENTITIES: usize = 4096;

/// Existing session JSON API remains authoritative below Session. This plan adds no tab/pane
/// CRUD methods; typed tab/pane IDs remain in refs and events where existing authority needs them.
#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
pub const SESSION_API_AUTHORITY: &str =
    "existing session API owns workspace/tab/pane/agent operations; no new tab/pane CRUD";

macro_rules! reference {
    ($name:ident { $($field:ident: $validator:ident),+ }) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
        #[serde(deny_unknown_fields)]
        #[allow(dead_code)] // Some protocol refs are reserved for existing downstream authority.
        pub struct $name { $(pub $field: String),+ }

        #[allow(dead_code)] // Validation is part of the typed ref contract.
        impl $name {
            pub fn validate(&self) -> Result<(), ControlErrorCode> {
                $($validator(&self.$field)?;)+
                Ok(())
            }
        }
    };
}
reference!(ConnectionRef {
    connection: validate_name
});
reference!(SessionRef {
    connection: validate_name,
    session: validate_name
});
reference!(WorkspaceRef {
    connection: validate_name,
    session: validate_name,
    workspace_id: validate_runtime_id
});
reference!(TabRef {
    connection: validate_name,
    session: validate_name,
    workspace_id: validate_runtime_id,
    tab_id: validate_runtime_id
});
reference!(PaneRef {
    connection: validate_name,
    session: validate_name,
    workspace_id: validate_runtime_id,
    tab_id: validate_runtime_id,
    pane_id: validate_runtime_id
});
reference!(AgentRef {
    connection: validate_name,
    session: validate_name,
    workspace_id: validate_runtime_id,
    tab_id: validate_runtime_id,
    pane_id: validate_runtime_id,
    agent_id: validate_runtime_id
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReconnectTarget {
    pub session: SessionRef,
    pub workspace_id: Option<String>,
}

impl ReconnectTarget {
    pub fn session_only(session: SessionRef) -> Self {
        Self {
            session,
            workspace_id: None,
        }
    }

    pub fn validate(&self) -> Result<(), ControlErrorCode> {
        self.session.validate()?;
        if let Some(workspace_id) = &self.workspace_id {
            validate_runtime_id(workspace_id)?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ConnectionConfig {
    Local {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default_session: Option<String>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        keybindings: BTreeMap<String, String>,
    },
    Remote {
        transport: RemoteTransport,
        target: String,
        #[serde(default = "default_propagate_keybindings")]
        propagate_keybindings: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default_session: Option<String>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        keybindings: BTreeMap<String, String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum RemoteTransport {
    Openssh,
    Netbird,
}

const fn default_propagate_keybindings() -> bool {
    true
}

pub type ConnectionConfigs = BTreeMap<String, ConnectionConfig>;

#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
pub fn validate_connections(configs: &ConnectionConfigs) -> Result<(), ControlErrorCode> {
    validate_connections_detailed(configs).map_err(|_| ControlErrorCode::Validation)
}

pub fn validate_connections_detailed(configs: &ConnectionConfigs) -> Result<(), String> {
    if configs.len() > MAX_CONNECTIONS {
        return Err(format!("connections: exceeds maximum of {MAX_CONNECTIONS}"));
    }
    for (name, config) in configs {
        validate_name(name).map_err(|_| format!("connection {name:?} field name is invalid"))?;
        let (target, default_session, keybindings) = match config {
            ConnectionConfig::Local {
                default_session,
                keybindings,
            } => (None, default_session, keybindings),
            ConnectionConfig::Remote {
                target,
                default_session,
                keybindings,
                ..
            } => (Some(target), default_session, keybindings),
        };
        if target.is_some_and(|v| {
            v.is_empty()
                || v.len() > MAX_TARGET_LEN
                || v.starts_with('-')
                || v.chars().any(char::is_whitespace)
                || v.chars().any(char::is_control)
        }) {
            return Err(format!("connection {name:?} field target is invalid"));
        }
        if let Some(session) = default_session {
            validate_name(session)
                .map_err(|_| format!("connection {name:?} field default_session is invalid"))?;
        }
        if keybindings.len() > MAX_KEYBINDINGS
            || keybindings.iter().any(|(k, v)| {
                k.is_empty() || k.len() > MAX_NAME_LEN || v.is_empty() || v.len() > MAX_NAME_LEN
            })
        {
            return Err(format!("connection {name:?} field keybindings is invalid"));
        }
    }
    Ok(())
}

fn validate_name(value: &str) -> Result<(), ControlErrorCode> {
    validate_identifier(value, false)
}

fn validate_runtime_id(value: &str) -> Result<(), ControlErrorCode> {
    validate_identifier(value, true)
}

fn validate_identifier(value: &str, allow_colon: bool) -> Result<(), ControlErrorCode> {
    if value.is_empty()
        || value.len() > MAX_NAME_LEN
        || !value.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') || (allow_colon && c == ':')
        })
    {
        Err(ControlErrorCode::Validation)
    } else {
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostRequest {
    HostStatus {},
    SessionList {},
    SessionCatalog {},
    SessionCreate {
        session: String,
        root: Option<String>,
    },
    SessionStart {
        session: String,
    },
    SessionInspect {
        session: String,
    },
    SessionStop {
        session: String,
    },
    SessionReset {
        session: String,
    },
    SessionDelete {
        session: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum HostResult {
    HostStatus {
        axis_version: String,
        protocol_version: u32,
        executable: String,
        #[serde(default)]
        capabilities: HostCapabilities,
    },
    SessionList {
        sessions: Vec<SessionRecord>,
        #[serde(default)]
        candidates: Vec<SessionCandidate>,
    },
    SessionCatalog {
        sessions: Vec<SessionRuntimeProjection>,
    },
    SessionCreated {
        session: SessionRecord,
    },
    SessionStarted {
        session: SessionRecord,
    },
    SessionInspected {
        session: SessionRecord,
    },
    SessionStopped {
        session: SessionRef,
        already_stopped: bool,
    },
    SessionReset {
        session: SessionRef,
        already_stopped: bool,
    },
    SessionDeleted {
        session: SessionRef,
        already_absent: bool,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HostCapabilities {
    pub host: Vec<String>,
    pub session: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionCandidate {
    pub suggested_name: String,
    pub root: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionRecord {
    pub reference: SessionRef,
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    #[serde(default)]
    pub configured: bool,
    #[serde(default)]
    pub root_conflict: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionWorkspaceProjection {
    pub workspace_id: String,
    pub label: String,
    pub focused: bool,
    pub agent_status: crate::api::schema::AgentStatus,
}

impl From<crate::api::schema::WorkspaceInfo> for SessionWorkspaceProjection {
    fn from(workspace: crate::api::schema::WorkspaceInfo) -> Self {
        Self {
            workspace_id: workspace.workspace_id,
            label: workspace.label,
            focused: workspace.focused,
            agent_status: workspace.agent_status,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionActivityProjection {
    pub agent_id: String,
    pub workspace_id: String,
    pub tab_id: String,
    pub pane_id: String,
    pub label: String,
    pub agent_status: crate::api::schema::AgentStatus,
}

impl From<crate::api::schema::AgentInfo> for SessionActivityProjection {
    fn from(agent: crate::api::schema::AgentInfo) -> Self {
        let label = agent
            .display_agent
            .or(agent.name)
            .or(agent.agent)
            .unwrap_or_else(|| agent.terminal_id.clone());
        Self {
            agent_id: agent.terminal_id,
            workspace_id: agent.workspace_id,
            tab_id: agent.tab_id,
            pane_id: agent.pane_id,
            label,
            agent_status: agent.agent_status,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SessionRuntimeProjection {
    pub session: SessionRef,
    pub workspaces: Vec<SessionWorkspaceProjection>,
    pub activities: Vec<SessionActivityProjection>,
}

#[allow(dead_code)] // Validation is used when catalog routing is integrated in the next slice.
impl SessionRuntimeProjection {
    pub(crate) fn validate(&self) -> Result<usize, ControlErrorCode> {
        self.session.validate()?;
        let entities = self
            .workspaces
            .len()
            .checked_add(self.activities.len())
            .filter(|count| *count <= MAX_CATALOG_ENTITIES)
            .ok_or(ControlErrorCode::Validation)?;
        if self.workspaces.iter().any(|workspace| {
            !valid_projection_id(&workspace.workspace_id)
                || !valid_projection_text(&workspace.label)
        }) || self.activities.iter().any(|activity| {
            !valid_projection_id(&activity.agent_id)
                || !valid_projection_id(&activity.workspace_id)
                || !valid_projection_id(&activity.tab_id)
                || !valid_projection_id(&activity.pane_id)
                || !valid_projection_text(&activity.label)
        }) {
            return Err(ControlErrorCode::Validation);
        }
        Ok(entities)
    }
}

#[allow(dead_code)] // Validation is used when catalog routing is integrated in the next slice.
pub(crate) fn validate_session_catalog(
    sessions: &[SessionRuntimeProjection],
) -> Result<(), ControlErrorCode> {
    if sessions.len() > MAX_CATALOG_SESSIONS {
        return Err(ControlErrorCode::Validation);
    }
    sessions.iter().try_fold(0usize, |total, session| {
        total
            .checked_add(session.validate()?)
            .filter(|count| *count <= MAX_CATALOG_ENTITIES)
            .ok_or(ControlErrorCode::Validation)
    })?;
    Ok(())
}

#[allow(dead_code)] // Used by the staged projection validator.
fn valid_projection_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_REQUEST_ID_LEN && !value.chars().any(char::is_control)
}

#[allow(dead_code)] // Used by the staged projection validator.
fn valid_projection_text(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_TARGET_LEN && !value.chars().any(char::is_control)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
// Local JSON/SDK error representation; runtime control uses typed Axis Link errors.
#[allow(dead_code)]
pub struct ControlError {
    pub code: ControlErrorCode,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<ControlErrorData>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
// Local JSON/SDK error representation; runtime control uses typed Axis Link errors.
#[allow(dead_code)]
pub struct ControlErrorData {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ControlErrorCode {
    InvalidRequest,
    MalformedRequest,
    UnknownMethod,
    UnsupportedVersion,
    Validation,
    NotFound,
    InUse,
    Unavailable,
    AuthenticationFailed,
    Unsupported,
    Conflict,
    Timeout,
    InternalError,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
pub struct ErrorContract {
    pub code: ControlErrorCode,
    pub meaning: &'static str,
    pub retryable: bool,
    pub data: &'static str,
}
#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
pub const ERROR_CONTRACTS: &[ErrorContract] = &[
    ErrorContract {
        code: ControlErrorCode::InvalidRequest,
        meaning: "envelope or CLI shape is invalid",
        retryable: false,
        data: "field optional",
    },
    ErrorContract {
        code: ControlErrorCode::MalformedRequest,
        meaning: "input cannot be decoded",
        retryable: false,
        data: "field optional",
    },
    ErrorContract {
        code: ControlErrorCode::UnknownMethod,
        meaning: "method is not defined",
        retryable: false,
        data: "none",
    },
    ErrorContract {
        code: ControlErrorCode::UnsupportedVersion,
        meaning: "protocol version is unsupported",
        retryable: false,
        data: "limit may carry supported version",
    },
    ErrorContract {
        code: ControlErrorCode::Validation,
        meaning: "method params fail validation",
        retryable: false,
        data: "field and limit optional",
    },
    ErrorContract {
        code: ControlErrorCode::NotFound,
        meaning: "referenced entity is absent",
        retryable: false,
        data: "field optional",
    },
    ErrorContract {
        code: ControlErrorCode::InUse,
        meaning: "entity cannot be deleted while in use",
        retryable: false,
        data: "field optional",
    },
    ErrorContract {
        code: ControlErrorCode::Unavailable,
        meaning: "host or runtime is temporarily unavailable",
        retryable: true,
        data: "none",
    },
    ErrorContract {
        code: ControlErrorCode::AuthenticationFailed,
        meaning: "transport authentication failed",
        retryable: false,
        data: "none; never secret material",
    },
    ErrorContract {
        code: ControlErrorCode::Unsupported,
        meaning: "capability is unavailable on this host",
        retryable: false,
        data: "field optional",
    },
    ErrorContract {
        code: ControlErrorCode::Conflict,
        meaning: "current state conflicts with the operation",
        retryable: false,
        data: "field optional",
    },
    ErrorContract {
        code: ControlErrorCode::Timeout,
        meaning: "bounded operation timed out",
        retryable: true,
        data: "limit may carry timeout",
    },
    ErrorContract {
        code: ControlErrorCode::InternalError,
        meaning: "unexpected implementation failure",
        retryable: false,
        data: "none",
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
pub enum Idempotency {
    Safe,
    Idempotent,
    NonIdempotent,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
pub struct MethodContract {
    pub method: &'static str,
    pub params: &'static str,
    pub validation: &'static str,
    pub result: &'static str,
    pub errors: &'static [ControlErrorCode],
    pub idempotency: Idempotency,
    pub side_effect: &'static str,
    pub compatibility: &'static str,
}
#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
const STATUS_ERRORS: &[ControlErrorCode] =
    &[ControlErrorCode::Unavailable, ControlErrorCode::Timeout];
#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
const LIST_ERRORS: &[ControlErrorCode] = &[ControlErrorCode::InternalError];
#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
const CREATE_ERRORS: &[ControlErrorCode] = &[
    ControlErrorCode::Validation,
    ControlErrorCode::Conflict,
    ControlErrorCode::Unavailable,
    ControlErrorCode::Timeout,
    ControlErrorCode::InternalError,
];
#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
const START_ERRORS: &[ControlErrorCode] = &[
    ControlErrorCode::Validation,
    ControlErrorCode::NotFound,
    ControlErrorCode::Conflict,
    ControlErrorCode::Unavailable,
    ControlErrorCode::Timeout,
    ControlErrorCode::InternalError,
];
#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
const INSPECT_ERRORS: &[ControlErrorCode] = &[
    ControlErrorCode::Validation,
    ControlErrorCode::NotFound,
    ControlErrorCode::Unavailable,
];
#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
const STOP_ERRORS: &[ControlErrorCode] = &[
    ControlErrorCode::Validation,
    ControlErrorCode::NotFound,
    ControlErrorCode::Unavailable,
    ControlErrorCode::Timeout,
    ControlErrorCode::InternalError,
];
#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
const DELETE_ERRORS: &[ControlErrorCode] = &[
    ControlErrorCode::Validation,
    ControlErrorCode::InUse,
    ControlErrorCode::InternalError,
];
#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
const RESOURCE_ERRORS: &[ControlErrorCode] = &[
    ControlErrorCode::Validation,
    ControlErrorCode::NotFound,
    ControlErrorCode::Unsupported,
    ControlErrorCode::Unavailable,
];
#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
const POLICY_ERRORS: &[ControlErrorCode] = &[
    ControlErrorCode::Validation,
    ControlErrorCode::NotFound,
    ControlErrorCode::Conflict,
    ControlErrorCode::Unsupported,
];
#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
const COLLECT_ERRORS: &[ControlErrorCode] = &[
    ControlErrorCode::Validation,
    ControlErrorCode::NotFound,
    ControlErrorCode::InUse,
    ControlErrorCode::Conflict,
    ControlErrorCode::Unsupported,
];
macro_rules! contract {
    ($method:literal,$params:literal,$validation:literal,$result:literal,$errors:expr,$idem:ident,$effect:literal) => {
        MethodContract {
            method: $method,
            params: $params,
            validation: $validation,
            result: $result,
            errors: $errors,
            idempotency: Idempotency::$idem,
            side_effect: $effect,
            compatibility:
                "additive; unknown fields/methods and unsupported versions fail explicitly",
        }
    };
}
#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
pub const RUNTIME_METHOD_CONTRACTS: &[MethodContract] = &[
    contract!(
        "session.list",
        "{}",
        "no params",
        "session records and directory candidates",
        LIST_ERRORS,
        Safe,
        "none"
    ),
    contract!(
        "session.create",
        "session: name, root?: host-local directory",
        "valid unique session name and optional canonical directory root",
        "session record",
        CREATE_ERRORS,
        NonIdempotent,
        "starts one named runtime"
    ),
    contract!(
        "session.inspect",
        "session: SessionRef",
        "valid existing SessionRef",
        "session record",
        INSPECT_ERRORS,
        Safe,
        "none"
    ),
    contract!(
        "session.stop",
        "session: SessionRef",
        "valid existing SessionRef",
        "stop state",
        STOP_ERRORS,
        Idempotent,
        "stops runtime; preserves data"
    ),
    contract!(
        "session.reset",
        "session: SessionRef",
        "valid existing SessionRef",
        "reset state",
        STOP_ERRORS,
        Idempotent,
        "stops runtime; clears saved runtime shape only"
    ),
    contract!(
        "session.delete",
        "session: SessionRef",
        "valid stopped SessionRef",
        "delete state",
        DELETE_ERRORS,
        Idempotent,
        "deletes session metadata only"
    ),
    contract!(
        "workspace.list",
        "session: SessionRef",
        "session ref",
        "workspace refs",
        LIST_ERRORS,
        Safe,
        "none"
    ),
    contract!(
        "workspace.candidates",
        "roots: paths, max_depth/limit bounded",
        "canonical directory roots",
        "typed non-live workspace candidates",
        LIST_ERRORS,
        Safe,
        "bounded discovery only"
    ),
    contract!(
        "workspace.create",
        "session: SessionRef, label: string",
        "session ref and label",
        "workspace ref",
        CREATE_ERRORS,
        NonIdempotent,
        "creates runtime workspace; not files"
    ),
    contract!(
        "workspace.inspect",
        "workspace: WorkspaceRef",
        "workspace ref",
        "workspace ref",
        INSPECT_ERRORS,
        Safe,
        "none"
    ),
    contract!(
        "workspace.resources",
        "workspace: WorkspaceRef",
        "workspace ref",
        "aggregate usage/capabilities",
        RESOURCE_ERRORS,
        Safe,
        "none"
    ),
    contract!(
        "workspace.stop",
        "workspace: WorkspaceRef",
        "workspace ref",
        "stop state",
        STOP_ERRORS,
        Idempotent,
        "stops owned group only"
    ),
    contract!(
        "workspace.pin",
        "workspace: WorkspaceRef",
        "workspace ref",
        "policy",
        POLICY_ERRORS,
        Idempotent,
        "prevents collection"
    ),
    contract!(
        "workspace.unpin",
        "workspace: WorkspaceRef",
        "workspace ref",
        "policy",
        POLICY_ERRORS,
        Idempotent,
        "restores eligibility"
    ),
    contract!(
        "workspace.extend",
        "workspace: WorkspaceRef, seconds: u64",
        "workspace ref; seconds 1..=2592000",
        "policy",
        POLICY_ERRORS,
        NonIdempotent,
        "extends grace"
    ),
    contract!(
        "workspace.collect",
        "workspace: WorkspaceRef",
        "eligible workspace ref",
        "collection state",
        COLLECT_ERRORS,
        Idempotent,
        "stops owned group; never deletes files"
    ),
    contract!(
        "agent.list",
        "workspace: WorkspaceRef",
        "workspace ref",
        "agent refs",
        LIST_ERRORS,
        Safe,
        "none"
    ),
    contract!(
        "agent.inspect",
        "agent: AgentRef",
        "agent ref",
        "agent ref",
        INSPECT_ERRORS,
        Safe,
        "none"
    ),
    contract!(
        "agent.stop",
        "agent: AgentRef",
        "agent ref",
        "stop state",
        STOP_ERRORS,
        Idempotent,
        "stops target agent only"
    ),
];

#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
pub const CLI_GRAMMAR: &[&str] = &[
    "axis connection list [--json]",
    "axis connection show <name> [--json]",
    "axis connection check <name> [--json]",
    "axis connection attach <name> [--session <name>]",
    "axis session list [--connection <name>] [--json]",
    "axis session create <name> [--root <path>] [--connection <name>] [--json]",
    "axis session inspect <name> [--connection <name>] [--json]",
    "axis session stop <name> [--connection <name>] [--json]",
    "axis session reset <name> [--connection <name>] [--json]",
    "axis session delete <name> [--connection <name>] [--json]",
    "axis workspace list --session <session-ref> [--json]",
    "axis workspace candidates [--root <path>] [--max-depth <n>] [--limit <n>] [--json]",
    "axis workspace create --session <session-ref> --label <label> [--json]",
    "axis workspace inspect <workspace-ref> [--json]",
    "axis workspace resources <workspace-ref> [--json]",
    "axis workspace stop <workspace-ref> [--json]",
    "axis workspace pin <workspace-ref> [--json]",
    "axis workspace unpin <workspace-ref> [--json]",
    "axis workspace extend <workspace-ref> --for <seconds> [--json]",
    "axis workspace collect <workspace-ref> [--json]",
    "axis agent list --workspace <workspace-ref> [--json]",
    "axis agent inspect <agent-ref> [--json]",
    "axis agent stop <agent-ref> [--json]",
];

/// Executable contract parser used until implementation wires these commands into the public CLI.
#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
pub fn parse_contract_cli(args: &[&str]) -> Result<(), ControlErrorCode> {
    let valid = match args {
        ["connection", "list"] | ["connection", "list", "--json"] => true,
        ["connection", "show" | "check", name, rest @ ..] => name_arg(name) && optional_json(rest),
        ["connection", "attach", name] => name_arg(name),
        ["connection", "attach", name, "--session", session] => name_arg(name) && name_arg(session),
        ["session", "list", rest @ ..] => optional_connection_json(rest),
        ["session", "create" | "inspect" | "stop" | "reset" | "delete", name, rest @ ..] => {
            name_arg(name) && optional_connection_json(rest)
        }
        ["workspace", "list", "--session", reference, rest @ ..] => {
            ref_arg(reference) && optional_json(rest)
        }
        ["workspace", "candidates", rest @ ..] => candidate_options(rest),
        ["workspace", "create", "--session", reference, "--label", label, rest @ ..] => {
            ref_arg(reference) && name_arg(label) && optional_json(rest)
        }
        ["workspace", "inspect" | "resources" | "stop" | "pin" | "unpin" | "collect", reference, rest @ ..] => {
            ref_arg(reference) && optional_json(rest)
        }
        ["workspace", "extend", reference, "--for", seconds, rest @ ..] => {
            ref_arg(reference)
                && seconds
                    .parse::<u64>()
                    .is_ok_and(|v| (1..=MAX_EXTEND_SECONDS).contains(&v))
                && optional_json(rest)
        }
        ["agent", "list", "--workspace", reference, rest @ ..] => {
            ref_arg(reference) && optional_json(rest)
        }
        ["agent", "inspect" | "stop", reference, rest @ ..] => {
            ref_arg(reference) && optional_json(rest)
        }
        _ => false,
    };
    valid.then_some(()).ok_or(ControlErrorCode::InvalidRequest)
}
#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
fn name_arg(value: &str) -> bool {
    !value.starts_with('-') && validate_name(value).is_ok()
}
#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
fn ref_arg(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_TARGET_LEN && !value.starts_with('-')
}
#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
fn optional_json(rest: &[&str]) -> bool {
    matches!(rest, [] | ["--json"])
}
#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
fn candidate_options(mut rest: &[&str]) -> bool {
    let mut json = false;
    while !rest.is_empty() {
        match rest {
            ["--root", path, tail @ ..] if ref_arg(path) => rest = tail,
            ["--max-depth", value, tail @ ..]
                if value
                    .parse::<usize>()
                    .is_ok_and(|value| value <= crate::workspace_discovery::MAX_DEPTH) =>
            {
                rest = tail
            }
            ["--limit", value, tail @ ..]
                if value
                    .parse::<usize>()
                    .is_ok_and(|value| value <= crate::workspace_discovery::MAX_CANDIDATES) =>
            {
                rest = tail
            }
            ["--json", tail @ ..] if !json => {
                json = true;
                rest = tail;
            }
            _ => return false,
        }
    }
    true
}

#[allow(dead_code)] // Executable control-plane contract consumed by tests and downstream clients.
fn optional_connection_json(rest: &[&str]) -> bool {
    matches!(rest, [] | ["--json"])
        || matches!(rest, ["--connection", name] if name_arg(name))
        || matches!(rest, ["--connection", name, "--json"] if name_arg(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runtime(session: &str, entities: usize) -> SessionRuntimeProjection {
        SessionRuntimeProjection {
            session: SessionRef {
                connection: "local".into(),
                session: session.into(),
            },
            workspaces: (0..entities)
                .map(|index| SessionWorkspaceProjection {
                    workspace_id: format!("w:{index}"),
                    label: format!("workspace {index}"),
                    focused: false,
                    agent_status: crate::api::schema::AgentStatus::Unknown,
                })
                .collect(),
            activities: Vec::new(),
        }
    }

    #[test]
    fn references_distinguish_names_from_public_runtime_ids() {
        assert_eq!(
            PaneRef {
                connection: "local".into(),
                session: "main".into(),
                workspace_id: "w:1".into(),
                tab_id: "w:1:t:2".into(),
                pane_id: "w:1:p:3".into(),
            }
            .validate(),
            Ok(())
        );
        assert_eq!(
            SessionRef {
                connection: "local:bad".into(),
                session: "main".into(),
            }
            .validate(),
            Err(ControlErrorCode::Validation)
        );
    }

    #[test]
    fn reconnect_target_validates_exact_and_session_only_destinations() {
        let session = SessionRef {
            connection: "local".into(),
            session: "main".into(),
        };
        assert_eq!(
            ReconnectTarget::session_only(session.clone()).validate(),
            Ok(())
        );
        assert_eq!(
            ReconnectTarget {
                session: session.clone(),
                workspace_id: Some("w:1".into()),
            }
            .validate(),
            Ok(())
        );
        assert_eq!(
            ReconnectTarget {
                session,
                workspace_id: Some("bad/workspace".into()),
            }
            .validate(),
            Err(ControlErrorCode::Validation)
        );
    }

    #[test]
    fn runtime_projection_validates_identity_and_catalog_bounds() {
        assert_eq!(validate_session_catalog(&[runtime("main", 1)]), Ok(()));

        let mut invalid_identity = runtime("main", 1);
        invalid_identity.session.session = "bad:name".into();
        assert_eq!(
            validate_session_catalog(&[invalid_identity]),
            Err(ControlErrorCode::Validation)
        );
        assert_eq!(
            validate_session_catalog(&vec![runtime("main", 0); MAX_CATALOG_SESSIONS + 1]),
            Err(ControlErrorCode::Validation)
        );
        assert_eq!(
            validate_session_catalog(&[runtime("main", MAX_CATALOG_ENTITIES + 1)]),
            Err(ControlErrorCode::Validation)
        );
    }

    #[test]
    fn configured_remote_targets_reject_option_and_whitespace_injection() {
        for transport in [RemoteTransport::Openssh, RemoteTransport::Netbird] {
            for target in [
                "-oProxyCommand=bad",
                "peer name",
                "peer\tname",
                "peer\nname",
                "peer\rname",
                "peer\0name",
            ] {
                let configs = ConnectionConfigs::from([(
                    "bad".into(),
                    ConnectionConfig::Remote {
                        transport,
                        target: target.into(),
                        propagate_keybindings: true,
                        default_session: None,
                        keybindings: BTreeMap::new(),
                    },
                )]);
                assert!(
                    validate_connections_detailed(&configs).is_err(),
                    "accepted {transport:?} target {target:?}"
                );
            }
        }
    }

    #[test]
    fn config_shape_validation_and_schema_are_consistent() {
        assert!(crate::config::Config::default().connections.is_empty());
        let configs: ConnectionConfigs = toml::from_str(
            r#"
[here]
type = "local"
default_session = "main"
keybindings = { detach = "ctrl-q" }
[office]
type = "remote"
transport = "openssh"
target = "dev@example"
[mesh]
type = "remote"
transport = "netbird"
target = "dev.mesh"
"#,
        )
        .unwrap();
        assert_eq!(validate_connections(&configs), Ok(()));
        let office = configs.get("office").unwrap();
        assert!(!toml::to_string(office)
            .unwrap()
            .contains("auto_forward_ports"));
        assert!(toml::from_str::<ConnectionConfig>(
            "type='remote'\ntransport='openssh'\ntarget='dev'\nauto_forward_ports=true\n",
        )
        .is_err());
        fn schema_has_property(value: &serde_json::Value, name: &str) -> bool {
            value.as_object().is_some_and(|object| {
                object
                    .get("properties")
                    .and_then(serde_json::Value::as_object)
                    .is_some_and(|properties| properties.contains_key(name))
                    || object
                        .values()
                        .any(|child| schema_has_property(child, name))
            }) || value
                .as_array()
                .is_some_and(|items| items.iter().any(|child| schema_has_property(child, name)))
        }
        let schema = serde_json::to_value(schemars::schema_for!(ConnectionConfigs)).unwrap();
        for field in [
            "type",
            "transport",
            "target",
            "default_session",
            "keybindings",
        ] {
            assert!(
                schema_has_property(&schema, field),
                "missing schema property {field}"
            );
        }
        for forbidden in [
            "command",
            "password",
            "token",
            "identity_file",
            "private_key",
        ] {
            assert!(!schema_has_property(&schema, forbidden));
            let invalid = format!("[bad]\ntype=\"local\"\n{forbidden}=\"x\"\n");
            assert!(toml::from_str::<ConnectionConfigs>(&invalid).is_err());
        }
        let mut too_many = ConnectionConfigs::new();
        for n in 0..=MAX_CONNECTIONS {
            too_many.insert(
                format!("c{n}"),
                ConnectionConfig::Local {
                    default_session: None,
                    keybindings: BTreeMap::new(),
                },
            );
        }
        assert_eq!(
            validate_connections(&too_many),
            Err(ControlErrorCode::Validation)
        );
    }

    #[test]
    fn cli_grammar_is_exact_and_executable() {
        assert_eq!(CLI_GRAMMAR.len(), 23);
        let valid = [
            vec!["connection", "list"],
            vec!["connection", "show", "local", "--json"],
            vec!["connection", "check", "local"],
            vec!["connection", "attach", "local", "--session", "main"],
            vec!["session", "list", "--connection", "local", "--json"],
            vec!["session", "create", "work"],
            vec!["session", "inspect", "work", "--json"],
            vec!["session", "stop", "work", "--connection", "local"],
            vec!["session", "reset", "work"],
            vec!["session", "delete", "work"],
            vec!["workspace", "list", "--session", "local/main"],
            vec!["workspace", "candidates", "--root", "/projects", "--json"],
            vec![
                "workspace",
                "create",
                "--session",
                "local/main",
                "--label",
                "work",
            ],
            vec!["workspace", "inspect", "local/main/ws_1"],
            vec!["workspace", "resources", "local/main/ws_1", "--json"],
            vec!["workspace", "stop", "local/main/ws_1"],
            vec!["workspace", "pin", "local/main/ws_1"],
            vec!["workspace", "unpin", "local/main/ws_1"],
            vec!["workspace", "extend", "local/main/ws_1", "--for", "60"],
            vec!["workspace", "collect", "local/main/ws_1"],
            vec!["agent", "list", "--workspace", "local/main/ws_1"],
            vec!["agent", "inspect", "local/main/ws_1/tab_1/pane_1/agent_1"],
            vec![
                "agent",
                "stop",
                "local/main/ws_1/tab_1/pane_1/agent_1",
                "--json",
            ],
        ];
        for args in valid {
            assert_eq!(parse_contract_cli(&args), Ok(()), "{args:?}");
        }

        let invalid = [
            vec![],
            vec!["connection"],
            vec!["connection", "show"],
            vec!["connection", "show", ""],
            vec!["connection", "attach", "local", "--session"],
            vec!["connection", "attach", "local", "--session", "--json"],
            vec!["session", "check", "work"],
            vec!["session", "create", "work", "--connection"],
            vec![
                "session",
                "list",
                "--connection",
                "local",
                "--connection",
                "other",
            ],
            vec!["session", "list", "--json", "--connection", "local"],
            vec!["session", "list", "--unknown"],
            vec!["workspace", "list", "--session", ""],
            vec![
                "workspace",
                "create",
                "--label",
                "work",
                "--session",
                "local/main",
            ],
            vec!["workspace", "extend", "local/main/ws", "--for"],
            vec!["workspace", "extend", "local/main/ws", "--for", "0"],
            vec!["workspace", "extend", "local/main/ws", "--for", "2592001"],
            vec![
                "workspace",
                "extend",
                "local/main/ws",
                "--for",
                "60",
                "--for",
                "70",
            ],
            vec!["workspace", "inspect", "--json"],
            vec!["agent", "list", "--workspace", "--json"],
            vec!["agent", "delete", "a"],
        ];
        for args in invalid {
            assert_eq!(
                parse_contract_cli(&args),
                Err(ControlErrorCode::InvalidRequest),
                "{args:?}"
            );
        }
    }
}
