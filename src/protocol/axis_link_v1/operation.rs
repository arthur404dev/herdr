//! Closed typed Axis Link operation registry. The exhaustive match intentionally fails to compile when the schema enum grows.

use prost::Message;

use super::core::MAX_FRAME_BYTES;
use super::generated::{
    self, operation_arguments, Capability, Domain, ErrorCode, OperationCode, ResultCode, Role,
};
use super::{MAX_LAYOUT_DEPTH, MAX_LAYOUT_NODES, MAX_LAYOUT_PANES, MAX_LAYOUT_SPLITS};

const MAX_ARGUMENT_STRING_BYTES: usize = 4_096;
const MAX_ARGUMENT_ITEMS: usize = 64;
const MAX_PANE_INPUT_BYTES: usize = 65_536;
const MAX_BROWSER_URL_BYTES: usize = 16_384;
const MAX_CLIPBOARD_TEXT_BYTES: usize = 4_096;
const MAX_CLIPBOARD_MEDIA_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HandoffPolicy {
    CompleteOrAbortBeforeTransfer,
    Transfer,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RequiredFields {
    pub all: &'static [&'static str],
    pub any: &'static [&'static str],
}
impl RequiredFields {
    const NONE: Self = Self { all: &[], any: &[] };
}

impl HandoffPolicy {
    pub const fn contract_text(self) -> &'static str {
        match self {
            Self::CompleteOrAbortBeforeTransfer => "complete_or_abort_before_transfer",
            Self::Transfer => "transfer",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ArgumentKind {
    Agent,
    AgentExplain,
    Api,
    Browser,
    Clipboard,
    Connection,
    Empty,
    EventSubscription,
    Integration,
    Layout,
    Mutation,
    PaneDirectionalResize,
    PaneFocusDirection,
    PaneInput,
    PaneMove,
    PaneNeighbor,
    PaneResize,
    PaneSplit,
    Plugin,
    Port,
    Ratio,
    Selector,
    Update,
    Wait,
    WorkspaceCandidates,
    Worktree,
    WorktreeList,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ResultKind {
    Agent,
    AgentExplain,
    Api,
    AgentManifestReload,
    AgentManifestStatus,
    ClipboardOffer,
    ConfigReload,
    Empty,
    LinkCapabilities,
    LinkDoctor,
    LinkDomains,
    LinkEvents,
    LinkInspection,
    LinkPeers,
    LinkStreams,
    Pane,
    PaneEdges,
    PaneFocusDirection,
    PaneLayout,
    PaneNeighbor,
    PaneResize,
    Plugin,
    PortCatalog,
    PortMappings,
    ReconnectNonce,
    Resources,
    Session,
    StagedObject,
    Tab,
    Text,
    UpdateTransaction,
    Workspace,
    WorkspaceCandidates,
    WorkspaceResources,
    Worktree,
    WorktreeList,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommitSemantics {
    StateOrSnapshotFence,
    ForegroundOwnerClientEffect,
    ImmutableObservabilitySnapshotFence,
}

impl CommitSemantics {
    pub const fn contract_text(self) -> &'static str {
        match self {
            Self::StateOrSnapshotFence => {
                "before authoritative state mutation; queries commit at snapshot fence"
            }
            Self::ForegroundOwnerClientEffect => "before authorized foreground-owner client effect",
            Self::ImmutableObservabilitySnapshotFence => {
                "at immutable observability snapshot fence"
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MutationPolicy {
    Required,
    Optional,
    Forbidden,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OperationMetadata {
    pub operation: OperationCode,
    pub argument: ArgumentKind,
    pub result_code: ResultCode,
    pub result: ResultKind,
    pub capability: Capability,
    pub domain: Domain,
    pub roles: &'static [Role],
    pub idempotent: bool,
    pub max_deadline_ms: u32,
    pub commit: CommitSemantics,
    pub mutation: MutationPolicy,
}

pub const OPERATION_COUNT: usize = 121;
pub static OPERATIONS: [OperationMetadata; OPERATION_COUNT] = [
    OperationMetadata {
        operation: OperationCode::OperationAgentExplain,
        argument: ArgumentKind::AgentExplain,
        result_code: ResultCode::ResultAgentExplain,
        result: ResultKind::AgentExplain,
        capability: Capability::RuntimeQuery,
        domain: Domain::Agents,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationAgentFocus,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultAgentInfo,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Agents,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationAgentGet,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultAgentInfo,
        result: ResultKind::Api,
        capability: Capability::RuntimeQuery,
        domain: Domain::Agents,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationAgentList,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultAgentList,
        result: ResultKind::Api,
        capability: Capability::RuntimeQuery,
        domain: Domain::Agents,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationAgentRead,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPaneRead,
        result: ResultKind::Api,
        capability: Capability::RuntimeQuery,
        domain: Domain::Agents,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationAgentRename,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultAgentInfo,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Agents,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationAgentSend,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Agents,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationAgentStart,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultAgentStarted,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Agents,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationAttentionClear,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultAttentionCleared,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Attention,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationAttentionList,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultAttentionList,
        result: ResultKind::Api,
        capability: Capability::RuntimeQuery,
        domain: Domain::Attention,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationAttentionRaise,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultAttentionRaised,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Attention,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationBrowserOpen,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Api,
        capability: Capability::BrowserOpen,
        domain: Domain::Session,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 5000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationClientWindowTitleClear,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultClientWindowTitle,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Session,
        roles: &[Role::FullApp],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationClientWindowTitleSet,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultClientWindowTitle,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Session,
        roles: &[Role::FullApp],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationEventsSubscribe,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultSubscriptionStarted,
        result: ResultKind::Api,
        capability: Capability::StateSubscribe,
        domain: Domain::Lifecycle,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationEventsWait,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultWaitMatched,
        result: ResultKind::Api,
        capability: Capability::StateSubscribe,
        domain: Domain::Lifecycle,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationIntegrationInstall,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultIntegrationInstall,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Integrations,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationIntegrationUninstall,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultIntegrationUninstall,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Integrations,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationLayoutApply,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultLayoutApply,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationLayoutExport,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultLayoutExport,
        result: ResultKind::Api,
        capability: Capability::RuntimeQuery,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationLayoutSetSplitRatio,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultLayoutSplitRatioSet,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationNotificationShow,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultNotificationShow,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Session,
        roles: &[Role::FullApp],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneClearAgentAuthority,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneClose,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneCurrent,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPaneCurrent,
        result: ResultKind::Api,
        capability: Capability::RuntimeQuery,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneEdges,
        argument: ArgumentKind::Selector,
        result_code: ResultCode::ResultPaneEdges,
        result: ResultKind::PaneEdges,
        capability: Capability::RuntimeQuery,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneFocus,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPaneInfo,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneFocusDirection,
        argument: ArgumentKind::PaneFocusDirection,
        result_code: ResultCode::ResultPaneFocusDirection,
        result: ResultKind::PaneFocusDirection,
        capability: Capability::RuntimeMutate,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneGet,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPaneInfo,
        result: ResultKind::Api,
        capability: Capability::RuntimeQuery,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneLayout,
        argument: ArgumentKind::Selector,
        result_code: ResultCode::ResultPaneLayout,
        result: ResultKind::PaneLayout,
        capability: Capability::RuntimeQuery,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneList,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPaneList,
        result: ResultKind::Api,
        capability: Capability::RuntimeQuery,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneMove,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPaneMove,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneNeighbor,
        argument: ArgumentKind::PaneNeighbor,
        result_code: ResultCode::ResultPaneNeighbor,
        result: ResultKind::PaneNeighbor,
        capability: Capability::RuntimeQuery,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneProcessInfo,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPaneProcessInfo,
        result: ResultKind::Api,
        capability: Capability::RuntimeQuery,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneRead,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPaneRead,
        result: ResultKind::Api,
        capability: Capability::TerminalRead,
        domain: Domain::Panes,
        roles: &[
            Role::FullApp,
            Role::TerminalControl,
            Role::TerminalObserve,
            Role::Automation,
        ],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneReleaseAgent,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneRename,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPaneInfo,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneReportAgent,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneReportAgentSession,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneReportMetadata,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneResize,
        argument: ArgumentKind::PaneDirectionalResize,
        result_code: ResultCode::ResultPaneResize,
        result: ResultKind::PaneResize,
        capability: Capability::RuntimeMutate,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneSendInput,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Api,
        capability: Capability::TerminalInput,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneSendKeys,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Api,
        capability: Capability::TerminalInput,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneSendText,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Api,
        capability: Capability::TerminalInput,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneSplit,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPaneInfo,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneSwap,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPaneSwap,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneTcpListenerResolve,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPaneTcpListenerResolved,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneTcpListeners,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPaneTcpListeners,
        result: ResultKind::Api,
        capability: Capability::RuntimeQuery,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneWaitForOutput,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultOutputMatched,
        result: ResultKind::Api,
        capability: Capability::TerminalRead,
        domain: Domain::Panes,
        roles: &[
            Role::FullApp,
            Role::TerminalControl,
            Role::TerminalObserve,
            Role::Automation,
        ],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPaneZoom,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPaneZoom,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Panes,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPing,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPong,
        result: ResultKind::Api,
        capability: Capability::RuntimeQuery,
        domain: Domain::Session,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: true,
        max_deadline_ms: 5000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPluginActionInvoke,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPluginActionInvoked,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Plugins,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPluginActionList,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPluginActionList,
        result: ResultKind::Api,
        capability: Capability::RuntimeQuery,
        domain: Domain::Plugins,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPluginDisable,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPluginDisabled,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Plugins,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPluginEnable,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPluginEnabled,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Plugins,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPluginLink,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPluginLinked,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Plugins,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPluginList,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPluginList,
        result: ResultKind::Api,
        capability: Capability::RuntimeQuery,
        domain: Domain::Plugins,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPluginLogList,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPluginLogList,
        result: ResultKind::Api,
        capability: Capability::RuntimeQuery,
        domain: Domain::Plugins,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPluginPaneClose,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPluginPaneClosed,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Plugins,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPluginPaneFocus,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPluginPaneFocused,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Plugins,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPluginPaneOpen,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPluginPaneOpened,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Plugins,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPluginUnlink,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultPluginUnlinked,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Plugins,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationServerAgentManifests,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultAgentManifestStatus,
        result: ResultKind::Api,
        capability: Capability::SessionManage,
        domain: Domain::Session,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationServerLiveHandoff,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Api,
        capability: Capability::SessionManage,
        domain: Domain::Session,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationServerReloadAgentManifests,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultAgentManifestReload,
        result: ResultKind::Api,
        capability: Capability::SessionManage,
        domain: Domain::Session,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationServerReloadConfig,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultConfigReload,
        result: ResultKind::Api,
        capability: Capability::SessionManage,
        domain: Domain::Session,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationServerStop,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Api,
        capability: Capability::SessionManage,
        domain: Domain::Session,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationSessionSnapshot,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultSessionSnapshot,
        result: ResultKind::Api,
        capability: Capability::SessionManage,
        domain: Domain::Session,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationTabClose,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Tabs,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationTabCreate,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultTabCreated,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Tabs,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationTabFocus,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultTabInfo,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Tabs,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationTabGet,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultTabInfo,
        result: ResultKind::Api,
        capability: Capability::RuntimeQuery,
        domain: Domain::Tabs,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationTabList,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultTabList,
        result: ResultKind::Api,
        capability: Capability::RuntimeQuery,
        domain: Domain::Tabs,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationTabMove,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultTabList,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Tabs,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationTabRename,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultTabInfo,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Tabs,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationWorkspaceCandidates,
        argument: ArgumentKind::WorkspaceCandidates,
        result_code: ResultCode::ResultWorkspaceCandidates,
        result: ResultKind::WorkspaceCandidates,
        capability: Capability::RuntimeQuery,
        domain: Domain::Workspaces,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationWorkspaceClose,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Workspaces,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationWorkspaceCollect,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Workspaces,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationWorkspaceCreate,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultWorkspaceCreated,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Workspaces,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationWorkspaceExtend,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultWorkspaceResources,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Workspaces,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationWorkspaceFocus,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultWorkspaceInfo,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Workspaces,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationWorkspaceGet,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultWorkspaceInfo,
        result: ResultKind::Api,
        capability: Capability::RuntimeQuery,
        domain: Domain::Workspaces,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationWorkspaceList,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultWorkspaceList,
        result: ResultKind::Api,
        capability: Capability::RuntimeQuery,
        domain: Domain::Workspaces,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationWorkspaceMove,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultWorkspaceList,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Workspaces,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationWorkspacePin,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultWorkspaceResources,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Workspaces,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationWorkspaceRename,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultWorkspaceInfo,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Workspaces,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationWorkspaceResources,
        argument: ArgumentKind::Selector,
        result_code: ResultCode::ResultWorkspaceResources,
        result: ResultKind::WorkspaceResources,
        capability: Capability::RuntimeQuery,
        domain: Domain::Workspaces,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationWorkspaceStop,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Workspaces,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationWorkspaceUnpin,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultWorkspaceResources,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Workspaces,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationWorktreeCreate,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultWorktreeCreated,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Workspaces,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationWorktreeList,
        argument: ArgumentKind::WorktreeList,
        result_code: ResultCode::ResultWorktreeList,
        result: ResultKind::WorktreeList,
        capability: Capability::RuntimeQuery,
        domain: Domain::Workspaces,
        roles: &[Role::FullApp, Role::TerminalControl, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationWorktreeOpen,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultWorktreeOpened,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Workspaces,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationWorktreeRemove,
        argument: ArgumentKind::Api,
        result_code: ResultCode::ResultWorktreeRemoved,
        result: ResultKind::Api,
        capability: Capability::RuntimeMutate,
        domain: Domain::Workspaces,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPortPublish,
        argument: ArgumentKind::Port,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Empty,
        capability: Capability::RuntimeMutate,
        domain: Domain::PortCatalog,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPortUnpublish,
        argument: ArgumentKind::Port,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Empty,
        capability: Capability::RuntimeMutate,
        domain: Domain::PortCatalog,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Required,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPortList,
        argument: ArgumentKind::Empty,
        result_code: ResultCode::ResultPortCatalog,
        result: ResultKind::PortCatalog,
        capability: Capability::RuntimeQuery,
        domain: Domain::PortCatalog,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationPortMappings,
        argument: ArgumentKind::Empty,
        result_code: ResultCode::ResultPortMappings,
        result: ResultKind::PortMappings,
        capability: Capability::RuntimeQuery,
        domain: Domain::PortCatalog,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationClipboardReadText,
        argument: ArgumentKind::Clipboard,
        result_code: ResultCode::ResultClipboardOffer,
        result: ResultKind::ClipboardOffer,
        capability: Capability::ClipboardReadText,
        domain: Domain::PresentationEffects,
        roles: &[Role::FullApp],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::ForegroundOwnerClientEffect,
    },
    OperationMetadata {
        operation: OperationCode::OperationClipboardReadMedia,
        argument: ArgumentKind::Clipboard,
        result_code: ResultCode::ResultClipboardOffer,
        result: ResultKind::ClipboardOffer,
        capability: Capability::ClipboardReadMedia,
        domain: Domain::PresentationEffects,
        roles: &[Role::FullApp],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::ForegroundOwnerClientEffect,
    },
    OperationMetadata {
        operation: OperationCode::OperationClipboardWriteText,
        argument: ArgumentKind::Clipboard,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Empty,
        capability: Capability::ClipboardWriteText,
        domain: Domain::PresentationEffects,
        roles: &[Role::FullApp],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::ForegroundOwnerClientEffect,
    },
    OperationMetadata {
        operation: OperationCode::OperationClipboardWriteMedia,
        argument: ArgumentKind::Clipboard,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Empty,
        capability: Capability::ClipboardWriteMedia,
        domain: Domain::PresentationEffects,
        roles: &[Role::FullApp],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::ForegroundOwnerClientEffect,
    },
    OperationMetadata {
        operation: OperationCode::OperationClipboardContentRequestText,
        argument: ArgumentKind::Clipboard,
        result_code: ResultCode::ResultClipboardOffer,
        result: ResultKind::ClipboardOffer,
        capability: Capability::ClipboardReadText,
        domain: Domain::PresentationEffects,
        roles: &[Role::FullApp],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::ForegroundOwnerClientEffect,
    },
    OperationMetadata {
        operation: OperationCode::OperationClipboardContentRequestMedia,
        argument: ArgumentKind::Clipboard,
        result_code: ResultCode::ResultClipboardOffer,
        result: ResultKind::ClipboardOffer,
        capability: Capability::ClipboardReadMedia,
        domain: Domain::PresentationEffects,
        roles: &[Role::FullApp],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::ForegroundOwnerClientEffect,
    },
    OperationMetadata {
        operation: OperationCode::OperationUpdateStage,
        argument: ArgumentKind::Update,
        result_code: ResultCode::ResultStagedObject,
        result: ResultKind::StagedObject,
        capability: Capability::UpdateStage,
        domain: Domain::UpdateStatus,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationUpdateActivateRequest,
        argument: ArgumentKind::Update,
        result_code: ResultCode::ResultUpdateTransaction,
        result: ResultKind::UpdateTransaction,
        capability: Capability::UpdateActivateRequest,
        domain: Domain::UpdateStatus,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationReconnectNonceRequest,
        argument: ArgumentKind::Empty,
        result_code: ResultCode::ResultReconnectNonce,
        result: ResultKind::ReconnectNonce,
        capability: Capability::SessionManage,
        domain: Domain::Session,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 5000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationSessionCreate,
        argument: ArgumentKind::Mutation,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Empty,
        capability: Capability::SessionManage,
        domain: Domain::Session,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationSessionDefault,
        argument: ArgumentKind::Selector,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Empty,
        capability: Capability::SessionManage,
        domain: Domain::Session,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationSessionDelete,
        argument: ArgumentKind::Mutation,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Empty,
        capability: Capability::SessionManage,
        domain: Domain::Session,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationSessionRefresh,
        argument: ArgumentKind::Mutation,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Empty,
        capability: Capability::SessionManage,
        domain: Domain::Session,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationSessionReset,
        argument: ArgumentKind::Mutation,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Empty,
        capability: Capability::SessionManage,
        domain: Domain::Session,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationSessionStart,
        argument: ArgumentKind::Mutation,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Empty,
        capability: Capability::SessionManage,
        domain: Domain::Session,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationSessionStop,
        argument: ArgumentKind::Mutation,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Empty,
        capability: Capability::SessionManage,
        domain: Domain::Session,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationConnectionAdd,
        argument: ArgumentKind::Connection,
        result_code: ResultCode::ResultOk,
        result: ResultKind::Empty,
        capability: Capability::SessionManage,
        domain: Domain::Session,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: false,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::StateOrSnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationLinkPeers,
        argument: ArgumentKind::Empty,
        result_code: ResultCode::ResultLinkPeers,
        result: ResultKind::LinkPeers,
        capability: Capability::RuntimeQuery,
        domain: Domain::PeerCatalog,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::ImmutableObservabilitySnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationLinkInspect,
        argument: ArgumentKind::Empty,
        result_code: ResultCode::ResultLinkInspect,
        result: ResultKind::LinkInspection,
        capability: Capability::RuntimeQuery,
        domain: Domain::PeerCatalog,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::ImmutableObservabilitySnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationLinkCapabilities,
        argument: ArgumentKind::Empty,
        result_code: ResultCode::ResultLinkCapabilities,
        result: ResultKind::LinkCapabilities,
        capability: Capability::RuntimeQuery,
        domain: Domain::PeerCatalog,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::ImmutableObservabilitySnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationLinkDomains,
        argument: ArgumentKind::Empty,
        result_code: ResultCode::ResultLinkDomains,
        result: ResultKind::LinkDomains,
        capability: Capability::RuntimeQuery,
        domain: Domain::PeerCatalog,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::ImmutableObservabilitySnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationLinkStreams,
        argument: ArgumentKind::Empty,
        result_code: ResultCode::ResultLinkStreams,
        result: ResultKind::LinkStreams,
        capability: Capability::RuntimeQuery,
        domain: Domain::PeerCatalog,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::ImmutableObservabilitySnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationLinkEvents,
        argument: ArgumentKind::Empty,
        result_code: ResultCode::ResultLinkEvents,
        result: ResultKind::LinkEvents,
        capability: Capability::RuntimeQuery,
        domain: Domain::PeerCatalog,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::ImmutableObservabilitySnapshotFence,
    },
    OperationMetadata {
        operation: OperationCode::OperationLinkDoctor,
        argument: ArgumentKind::Empty,
        result_code: ResultCode::ResultLinkDoctor,
        result: ResultKind::LinkDoctor,
        capability: Capability::RuntimeQuery,
        domain: Domain::PeerCatalog,
        roles: &[Role::FullApp, Role::Automation],
        idempotent: true,
        max_deadline_ms: 30000,
        mutation: MutationPolicy::Forbidden,
        commit: CommitSemantics::ImmutableObservabilitySnapshotFence,
    },
];

pub const fn metadata(operation: OperationCode) -> Option<&'static OperationMetadata> {
    let index = match operation {
        OperationCode::OperationUnspecified => return None,
        OperationCode::OperationAgentExplain => 0,
        OperationCode::OperationAgentFocus => 1,
        OperationCode::OperationAgentGet => 2,
        OperationCode::OperationAgentList => 3,
        OperationCode::OperationAgentRead => 4,
        OperationCode::OperationAgentRename => 5,
        OperationCode::OperationAgentSend => 6,
        OperationCode::OperationAgentStart => 7,
        OperationCode::OperationAttentionClear => 8,
        OperationCode::OperationAttentionList => 9,
        OperationCode::OperationAttentionRaise => 10,
        OperationCode::OperationBrowserOpen => 11,
        OperationCode::OperationClientWindowTitleClear => 12,
        OperationCode::OperationClientWindowTitleSet => 13,
        OperationCode::OperationEventsSubscribe => 14,
        OperationCode::OperationEventsWait => 15,
        OperationCode::OperationIntegrationInstall => 16,
        OperationCode::OperationIntegrationUninstall => 17,
        OperationCode::OperationLayoutApply => 18,
        OperationCode::OperationLayoutExport => 19,
        OperationCode::OperationLayoutSetSplitRatio => 20,
        OperationCode::OperationNotificationShow => 21,
        OperationCode::OperationPaneClearAgentAuthority => 22,
        OperationCode::OperationPaneClose => 23,
        OperationCode::OperationPaneCurrent => 24,
        OperationCode::OperationPaneEdges => 25,
        OperationCode::OperationPaneFocus => 26,
        OperationCode::OperationPaneFocusDirection => 27,
        OperationCode::OperationPaneGet => 28,
        OperationCode::OperationPaneLayout => 29,
        OperationCode::OperationPaneList => 30,
        OperationCode::OperationPaneMove => 31,
        OperationCode::OperationPaneNeighbor => 32,
        OperationCode::OperationPaneProcessInfo => 33,
        OperationCode::OperationPaneRead => 34,
        OperationCode::OperationPaneReleaseAgent => 35,
        OperationCode::OperationPaneRename => 36,
        OperationCode::OperationPaneReportAgent => 37,
        OperationCode::OperationPaneReportAgentSession => 38,
        OperationCode::OperationPaneReportMetadata => 39,
        OperationCode::OperationPaneResize => 40,
        OperationCode::OperationPaneSendInput => 41,
        OperationCode::OperationPaneSendKeys => 42,
        OperationCode::OperationPaneSendText => 43,
        OperationCode::OperationPaneSplit => 44,
        OperationCode::OperationPaneSwap => 45,
        OperationCode::OperationPaneTcpListenerResolve => 46,
        OperationCode::OperationPaneTcpListeners => 47,
        OperationCode::OperationPaneWaitForOutput => 48,
        OperationCode::OperationPaneZoom => 49,
        OperationCode::OperationPing => 50,
        OperationCode::OperationPluginActionInvoke => 51,
        OperationCode::OperationPluginActionList => 52,
        OperationCode::OperationPluginDisable => 53,
        OperationCode::OperationPluginEnable => 54,
        OperationCode::OperationPluginLink => 55,
        OperationCode::OperationPluginList => 56,
        OperationCode::OperationPluginLogList => 57,
        OperationCode::OperationPluginPaneClose => 58,
        OperationCode::OperationPluginPaneFocus => 59,
        OperationCode::OperationPluginPaneOpen => 60,
        OperationCode::OperationPluginUnlink => 61,
        OperationCode::OperationServerAgentManifests => 62,
        OperationCode::OperationServerLiveHandoff => 63,
        OperationCode::OperationServerReloadAgentManifests => 64,
        OperationCode::OperationServerReloadConfig => 65,
        OperationCode::OperationServerStop => 66,
        OperationCode::OperationSessionSnapshot => 67,
        OperationCode::OperationTabClose => 68,
        OperationCode::OperationTabCreate => 69,
        OperationCode::OperationTabFocus => 70,
        OperationCode::OperationTabGet => 71,
        OperationCode::OperationTabList => 72,
        OperationCode::OperationTabMove => 73,
        OperationCode::OperationTabRename => 74,
        OperationCode::OperationWorkspaceCandidates => 75,
        OperationCode::OperationWorkspaceClose => 76,
        OperationCode::OperationWorkspaceCollect => 77,
        OperationCode::OperationWorkspaceCreate => 78,
        OperationCode::OperationWorkspaceExtend => 79,
        OperationCode::OperationWorkspaceFocus => 80,
        OperationCode::OperationWorkspaceGet => 81,
        OperationCode::OperationWorkspaceList => 82,
        OperationCode::OperationWorkspaceMove => 83,
        OperationCode::OperationWorkspacePin => 84,
        OperationCode::OperationWorkspaceRename => 85,
        OperationCode::OperationWorkspaceResources => 86,
        OperationCode::OperationWorkspaceStop => 87,
        OperationCode::OperationWorkspaceUnpin => 88,
        OperationCode::OperationWorktreeCreate => 89,
        OperationCode::OperationWorktreeList => 90,
        OperationCode::OperationWorktreeOpen => 91,
        OperationCode::OperationWorktreeRemove => 92,
        OperationCode::OperationPortPublish => 93,
        OperationCode::OperationPortUnpublish => 94,
        OperationCode::OperationPortList => 95,
        OperationCode::OperationPortMappings => 96,
        OperationCode::OperationClipboardReadText => 97,
        OperationCode::OperationClipboardReadMedia => 98,
        OperationCode::OperationClipboardWriteText => 99,
        OperationCode::OperationClipboardWriteMedia => 100,
        OperationCode::OperationClipboardContentRequestText => 101,
        OperationCode::OperationClipboardContentRequestMedia => 102,
        OperationCode::OperationUpdateStage => 103,
        OperationCode::OperationUpdateActivateRequest => 104,
        OperationCode::OperationReconnectNonceRequest => 105,
        OperationCode::OperationSessionCreate => 106,
        OperationCode::OperationSessionDefault => 107,
        OperationCode::OperationSessionDelete => 108,
        OperationCode::OperationSessionRefresh => 109,
        OperationCode::OperationSessionReset => 110,
        OperationCode::OperationSessionStart => 111,
        OperationCode::OperationSessionStop => 112,
        OperationCode::OperationConnectionAdd => 113,
        OperationCode::OperationLinkPeers => 114,
        OperationCode::OperationLinkInspect => 115,
        OperationCode::OperationLinkCapabilities => 116,
        OperationCode::OperationLinkDomains => 117,
        OperationCode::OperationLinkStreams => 118,
        OperationCode::OperationLinkEvents => 119,
        OperationCode::OperationLinkDoctor => 120,
    };
    Some(&OPERATIONS[index])
}

impl ArgumentKind {
    pub const fn contract_text(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::AgentExplain => "agent_explain",
            Self::Api => "api",
            Self::Browser => "browser",
            Self::Clipboard => "clipboard",
            Self::Connection => "connection",
            Self::Empty => "empty",
            Self::EventSubscription => "event_subscription",
            Self::Integration => "integration",
            Self::Layout => "layout",
            Self::Mutation => "mutation",
            Self::PaneDirectionalResize => "pane_directional_resize",
            Self::PaneFocusDirection => "pane_focus_direction",
            Self::PaneInput => "pane_input",
            Self::PaneMove => "pane_move",
            Self::PaneNeighbor => "pane_neighbor",
            Self::PaneResize => "pane_resize",
            Self::PaneSplit => "pane_split",
            Self::Plugin => "plugin",
            Self::Port => "port",
            Self::Ratio => "ratio",
            Self::Selector => "selector",
            Self::Update => "update",
            Self::Wait => "wait",
            Self::WorkspaceCandidates => "workspace_candidates",
            Self::Worktree => "worktree",
            Self::WorktreeList => "worktree_list",
        }
    }

    pub fn matches(self, value: Option<&generated::operation_arguments::Value>) -> bool {
        use generated::operation_arguments::Value;
        matches!(
            (self, value),
            (Self::Agent, Some(Value::Agent(_)))
                | (Self::AgentExplain, Some(Value::AgentExplain(_)))
                | (Self::Api, Some(Value::Api(_)))
                | (Self::Browser, Some(Value::Browser(_)))
                | (Self::Clipboard, Some(Value::Clipboard(_)))
                | (Self::Connection, Some(Value::Connection(_)))
                | (Self::Empty, Some(Value::Empty(_)))
                | (Self::EventSubscription, Some(Value::EventSubscription(_)))
                | (Self::Integration, Some(Value::Integration(_)))
                | (Self::Layout, Some(Value::Layout(_)))
                | (Self::Mutation, Some(Value::Mutation(_)))
                | (
                    Self::PaneDirectionalResize,
                    Some(Value::PaneDirectionalResize(_))
                )
                | (Self::PaneFocusDirection, Some(Value::PaneFocusDirection(_)))
                | (Self::PaneInput, Some(Value::PaneInput(_)))
                | (Self::PaneMove, Some(Value::PaneMove(_)))
                | (Self::PaneNeighbor, Some(Value::PaneNeighbor(_)))
                | (Self::PaneResize, Some(Value::PaneResize(_)))
                | (Self::PaneSplit, Some(Value::PaneSplit(_)))
                | (Self::Plugin, Some(Value::Plugin(_)))
                | (Self::Port, Some(Value::Port(_)))
                | (Self::Ratio, Some(Value::Ratio(_)))
                | (Self::Selector, Some(Value::Selector(_)))
                | (Self::Update, Some(Value::Update(_)))
                | (Self::Wait, Some(Value::Wait(_)))
                | (
                    Self::WorkspaceCandidates,
                    Some(Value::WorkspaceCandidates(_))
                )
                | (Self::Worktree, Some(Value::Worktree(_)))
                | (Self::WorktreeList, Some(Value::WorktreeList(_)))
        )
    }
}

impl ResultKind {
    pub const fn contract_text(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::AgentExplain => "agent_explain",
            Self::Api => "api",
            Self::AgentManifestReload => "agent_manifest_reload",
            Self::AgentManifestStatus => "agent_manifest_status",
            Self::ClipboardOffer => "clipboard_offer",
            Self::ConfigReload => "config_reload",
            Self::Empty => "empty",
            Self::LinkCapabilities => "link_capabilities",
            Self::LinkDoctor => "link_doctor",
            Self::LinkDomains => "link_domains",
            Self::LinkEvents => "link_events",
            Self::LinkInspection => "link_inspection",
            Self::LinkPeers => "link_peers",
            Self::LinkStreams => "link_streams",
            Self::Pane => "pane",
            Self::PaneEdges => "pane_edges",
            Self::PaneFocusDirection => "pane_focus_direction",
            Self::PaneLayout => "pane_layout",
            Self::PaneNeighbor => "pane_neighbor",
            Self::PaneResize => "pane_resize",
            Self::Plugin => "plugin",
            Self::PortCatalog => "port_catalog",
            Self::PortMappings => "port_mappings",
            Self::ReconnectNonce => "reconnect_nonce",
            Self::Resources => "resources",
            Self::Session => "session",
            Self::StagedObject => "staged_object",
            Self::Tab => "tab",
            Self::Text => "text",
            Self::UpdateTransaction => "update_transaction",
            Self::Workspace => "workspace",
            Self::WorkspaceCandidates => "workspace_candidates",
            Self::WorkspaceResources => "workspace_resources",
            Self::Worktree => "worktree",
            Self::WorktreeList => "worktree_list",
        }
    }

    pub fn matches(self, value: Option<&generated::operation_result::Value>) -> bool {
        use generated::operation_result::Value;
        matches!(
            (self, value),
            (Self::Agent, Some(Value::Agent(_)))
                | (Self::AgentExplain, Some(Value::AgentExplain(_)))
                | (Self::Api, Some(Value::Api(_)))
                | (
                    Self::AgentManifestReload,
                    Some(Value::AgentManifestReload(_))
                )
                | (
                    Self::AgentManifestStatus,
                    Some(Value::AgentManifestStatus(_))
                )
                | (Self::ClipboardOffer, Some(Value::ClipboardOffer(_)))
                | (Self::ConfigReload, Some(Value::ConfigReload(_)))
                | (Self::Empty, Some(Value::Empty(_)))
                | (Self::LinkCapabilities, Some(Value::LinkCapabilities(_)))
                | (Self::LinkDoctor, Some(Value::LinkDoctor(_)))
                | (Self::LinkDomains, Some(Value::LinkDomains(_)))
                | (Self::LinkEvents, Some(Value::LinkEvents(_)))
                | (Self::LinkInspection, Some(Value::LinkInspection(_)))
                | (Self::LinkPeers, Some(Value::LinkPeers(_)))
                | (Self::LinkStreams, Some(Value::LinkStreams(_)))
                | (Self::Pane, Some(Value::Pane(_)))
                | (Self::PaneEdges, Some(Value::PaneEdges(_)))
                | (Self::PaneFocusDirection, Some(Value::PaneFocusDirection(_)))
                | (Self::PaneLayout, Some(Value::PaneLayout(_)))
                | (Self::PaneNeighbor, Some(Value::PaneNeighbor(_)))
                | (Self::PaneResize, Some(Value::PaneResize(_)))
                | (Self::Plugin, Some(Value::Plugin(_)))
                | (Self::PortCatalog, Some(Value::PortCatalog(_)))
                | (Self::PortMappings, Some(Value::PortMappings(_)))
                | (Self::ReconnectNonce, Some(Value::ReconnectNonce(_)))
                | (Self::Resources, Some(Value::Resources(_)))
                | (Self::Session, Some(Value::Session(_)))
                | (Self::StagedObject, Some(Value::StagedObject(_)))
                | (Self::Tab, Some(Value::Tab(_)))
                | (Self::Text, Some(Value::Text(_)))
                | (Self::UpdateTransaction, Some(Value::UpdateTransaction(_)))
                | (Self::Workspace, Some(Value::Workspace(_)))
                | (
                    Self::WorkspaceCandidates,
                    Some(Value::WorkspaceCandidates(_))
                )
                | (Self::WorkspaceResources, Some(Value::WorkspaceResources(_)))
                | (Self::Worktree, Some(Value::Worktree(_)))
                | (Self::WorktreeList, Some(Value::WorktreeList(_)))
        )
    }
}

pub fn validate_result(metadata: &OperationMetadata, result: &generated::OperationResult) -> bool {
    result.code == metadata.result_code as i32
        && result.encoded_len() <= MAX_FRAME_BYTES
        && metadata.result.matches(result.value.as_ref())
        && match result.value.as_ref() {
            Some(generated::operation_result::Value::Api(value)) => {
                api_result_matches_operation(metadata.operation, value)
            }
            Some(generated::operation_result::Value::AgentExplain(value)) => {
                agent_explain_result_valid(value)
            }
            Some(generated::operation_result::Value::PaneLayout(value)) => {
                value.layout.as_ref().is_some_and(pane_layout_valid)
            }
            Some(generated::operation_result::Value::PaneNeighbor(value)) => {
                pane_neighbor_result_valid(value)
            }
            Some(generated::operation_result::Value::PaneEdges(value)) => {
                pane_edges_result_valid(value)
            }
            Some(generated::operation_result::Value::PaneFocusDirection(value)) => {
                value.layout.as_ref().is_some_and(|layout| {
                    pane_layout_valid(layout)
                        && layout
                            .panes
                            .iter()
                            .any(|pane| pane.pane_id == value.source_pane_id)
                        && value.focused_pane_id.as_ref().is_none_or(|pane_id| {
                            pane_id == &layout.focused_pane_id
                                && layout.panes.iter().any(|pane| &pane.pane_id == pane_id)
                        })
                })
            }
            Some(generated::operation_result::Value::PaneResize(value)) => {
                value.layout.as_ref().is_some_and(|layout| {
                    pane_layout_valid(layout)
                        && layout
                            .panes
                            .iter()
                            .any(|pane| pane.pane_id == value.pane_id)
                        && value.focused_pane_id == layout.focused_pane_id
                })
            }
            Some(generated::operation_result::Value::WorktreeList(value)) => {
                worktree_list_result_valid(value)
            }
            Some(generated::operation_result::Value::WorkspaceCandidates(value)) => {
                workspace_candidates_result_valid(value)
            }
            Some(generated::operation_result::Value::WorkspaceResources(value)) => {
                workspace_resources_result_valid(value)
            }
            _ => true,
        }
}

fn agent_explain_result_valid(value: &generated::AgentExplainResult) -> bool {
    generated::AgentDetectionState::try_from(value.state)
        .is_ok_and(|state| state != generated::AgentDetectionState::Unspecified)
        && [
            value.agent.as_deref(),
            value.manifest_source.as_deref(),
            value.manifest_version.as_deref(),
            value.cached_remote_version.as_deref(),
            value.remote_update_status.as_deref(),
            value.remote_update_error.as_deref(),
            value.skipped_update_reason.as_deref(),
            value.fallback_reason.as_deref(),
            value.warning.as_deref(),
            value.screen_detection_skip_reason.as_deref(),
        ]
        .into_iter()
        .flatten()
        .all(valid_argument_string)
        && value.evaluated_rules.len() <= MAX_ARGUMENT_ITEMS
        && value.evaluated_rules.iter().all(|rule| {
            valid_argument_string(&rule.id)
                && valid_argument_string(&rule.region)
                && generated::AgentDetectionState::try_from(rule.state)
                    .is_ok_and(|state| state != generated::AgentDetectionState::Unspecified)
                && rule.evidence.as_ref().is_some_and(|evidence| {
                    evidence.contains.len() <= MAX_ARGUMENT_ITEMS
                        && evidence.regex.len() <= MAX_ARGUMENT_ITEMS
                        && evidence.line_regex.len() <= MAX_ARGUMENT_ITEMS
                        && evidence
                            .contains
                            .iter()
                            .chain(&evidence.regex)
                            .chain(&evidence.line_regex)
                            .all(|item| item.len() <= MAX_ARGUMENT_STRING_BYTES)
                        && evidence.region_preview.len() <= MAX_ARGUMENT_STRING_BYTES
                })
        })
        && value.matched_rule.as_ref().is_none_or(|rule| {
            valid_argument_string(&rule.id)
                && valid_argument_string(&rule.region)
                && generated::AgentDetectionState::try_from(rule.state)
                    .is_ok_and(|state| state != generated::AgentDetectionState::Unspecified)
        })
        && (!value.screen_detection_skipped || value.screen_detection_skip_reason.is_some())
}

fn worktree_list_result_valid(value: &generated::WorktreeListResult) -> bool {
    value.source.as_ref().is_some_and(|source| {
        [
            source.repo_key.as_str(),
            source.repo_name.as_str(),
            source.repo_root.as_str(),
            source.source_checkout_path.as_str(),
        ]
        .into_iter()
        .all(valid_argument_string)
            && source
                .source_workspace_id
                .as_deref()
                .is_none_or(valid_argument_string)
    }) && value.worktrees.len() <= MAX_ARGUMENT_ITEMS
        && unique_by(&value.worktrees, |worktree| worktree.path.as_str())
        && value.worktrees.iter().all(|worktree| {
            valid_argument_string(&worktree.path)
                && valid_argument_string(&worktree.label)
                && worktree.branch.as_deref().is_none_or(valid_argument_string)
                && worktree
                    .open_workspace_id
                    .as_deref()
                    .is_none_or(valid_argument_string)
        })
}

fn workspace_candidates_result_valid(value: &generated::WorkspaceCandidatesResult) -> bool {
    value.candidates.len() <= MAX_ARGUMENT_ITEMS
        && unique_by(&value.candidates, |candidate| candidate.path.as_str())
        && value.candidates.iter().all(|candidate| {
            valid_argument_string(&candidate.path)
                && valid_argument_string(&candidate.suggested_name)
        })
}

fn workspace_resources_result_valid(value: &generated::WorkspaceResourcesResult) -> bool {
    valid_argument_string(&value.workspace_id)
        && [
            value.reason.as_deref(),
            value.placement_error.as_deref(),
            value.cgroup.as_deref(),
        ]
        .into_iter()
        .flatten()
        .all(valid_argument_string)
        && value.lifecycle.as_ref().is_some_and(|lifecycle| {
            generated::WorkspaceLifecyclePhase::try_from(lifecycle.phase)
                .is_ok_and(|phase| phase != generated::WorkspaceLifecyclePhase::Unspecified)
                && lifecycle
                    .preservation_reason
                    .as_deref()
                    .is_none_or(valid_argument_string)
        })
}

fn rectangle_valid(value: &generated::PaneRectangle) -> bool {
    value.width > 0
        && value.height > 0
        && value.x.checked_add(value.width).is_some()
        && value.y.checked_add(value.height).is_some()
}

fn rectangle_contains(outer: &generated::PaneRectangle, inner: &generated::PaneRectangle) -> bool {
    rectangle_valid(outer)
        && rectangle_valid(inner)
        && inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x.checked_add(inner.width) <= outer.x.checked_add(outer.width)
        && inner.y.checked_add(inner.height) <= outer.y.checked_add(outer.height)
}

fn layout_counts_valid(panes: usize, splits: usize) -> bool {
    panes <= MAX_LAYOUT_PANES && splits <= MAX_LAYOUT_SPLITS && panes + splits <= MAX_LAYOUT_NODES
}

fn pane_layout_valid(layout: &generated::PaneLayoutState) -> bool {
    if !valid_argument_string(&layout.workspace_id)
        || !valid_argument_string(&layout.tab_id)
        || layout.ownership_generation == 0
        || !valid_argument_string(&layout.focused_pane_id)
        || layout.panes.is_empty()
        || !layout_counts_valid(layout.panes.len(), layout.splits.len())
        || layout
            .outer_area
            .as_ref()
            .is_none_or(|area| !rectangle_valid(area))
        || layout.content_area.as_ref().is_none_or(|area| {
            layout
                .outer_area
                .as_ref()
                .is_none_or(|outer| !rectangle_contains(outer, area))
        })
    {
        return false;
    }
    let (Some(root), Some(outer_area)) = (layout.root.as_ref(), layout.outer_area.as_ref()) else {
        return false;
    };
    let mut path = Vec::new();
    let mut panes = Vec::new();
    let mut splits = Vec::new();
    if !walk_layout(root, outer_area, &mut path, 0, &mut panes, &mut splits)
        || !layout_counts_valid(panes.len(), splits.len())
        || panes.len() != layout.panes.len()
        || splits.len() != layout.splits.len()
    {
        return false;
    }
    for (actual, flattened) in panes.iter().zip(&layout.panes) {
        if actual.pane_id != flattened.pane_id
            || actual.outer_rectangle != flattened.outer_rectangle
            || actual.content_rectangle != flattened.content_rectangle
            || actual.path != flattened.path
            || actual.order != flattened.order
            || actual.focused != flattened.focused
        {
            return false;
        }
    }
    for (actual, flattened) in splits.iter().zip(&layout.splits) {
        if actual.node_id != flattened.node_id
            || actual.axis != flattened.axis
            || actual.ratio_basis_points != flattened.ratio_basis_points
            || actual.outer_rectangle != flattened.outer_rectangle
            || actual.path != flattened.path
        {
            return false;
        }
    }
    if !unique_by(&layout.panes, |pane| pane.pane_id.as_str())
        || !unique_by(&layout.splits, |split| split.node_id.as_str())
        || layout.panes.iter().filter(|pane| pane.focused).count() != 1
        || !layout
            .panes
            .iter()
            .any(|pane| pane.focused && pane.pane_id == layout.focused_pane_id)
    {
        return false;
    }
    match (layout.zoomed, layout.zoomed_pane_id.as_deref()) {
        (false, None) => true,
        (true, Some(pane_id)) => {
            pane_id == layout.focused_pane_id
                && layout.panes.iter().any(|pane| pane.pane_id == pane_id)
        }
        _ => false,
    }
}

fn walk_layout<'a>(
    node: &'a generated::PaneLayoutNode,
    expected_outer: &generated::PaneRectangle,
    path: &mut Vec<bool>,
    depth: usize,
    panes: &mut Vec<&'a generated::PaneLayoutLeaf>,
    splits: &mut Vec<&'a generated::PaneLayoutBranch>,
) -> bool {
    if depth > MAX_LAYOUT_DEPTH {
        return false;
    }
    match node.value.as_ref() {
        Some(generated::pane_layout_node::Value::Pane(pane)) => {
            if panes.len() >= MAX_LAYOUT_PANES || panes.len() + splits.len() >= MAX_LAYOUT_NODES {
                return false;
            }
            let Some(outer) = pane.outer_rectangle.as_ref() else {
                return false;
            };
            let valid = valid_argument_string(&pane.pane_id)
                && pane.order as usize == panes.len()
                && pane.path == *path
                && outer == expected_outer
                && pane
                    .content_rectangle
                    .as_ref()
                    .is_some_and(|content| rectangle_contains(outer, content));
            panes.push(pane);
            valid
        }
        Some(generated::pane_layout_node::Value::Split(split)) => {
            if splits.len() >= MAX_LAYOUT_SPLITS || panes.len() + splits.len() >= MAX_LAYOUT_NODES {
                return false;
            }
            let (Some(outer), Some(first), Some(second)) = (
                split.outer_rectangle.as_ref(),
                split.first.as_ref(),
                split.second.as_ref(),
            ) else {
                return false;
            };
            let Ok(axis) = generated::SplitAxis::try_from(split.axis) else {
                return false;
            };
            if axis == generated::SplitAxis::Unspecified
                || !valid_argument_string(&split.node_id)
                || split.path != *path
                || outer != expected_outer
                || !(1..10_000).contains(&split.ratio_basis_points)
            {
                return false;
            }
            let (Some(first_outer), Some(second_outer)) = (node_outer(first), node_outer(second))
            else {
                return false;
            };
            if !split_partition_valid(
                outer,
                first_outer,
                second_outer,
                axis,
                split.ratio_basis_points,
            ) {
                return false;
            }
            splits.push(split);
            path.push(false);
            let first_valid = walk_layout(first, first_outer, path, depth + 1, panes, splits);
            path.pop();
            path.push(true);
            let second_valid = walk_layout(second, second_outer, path, depth + 1, panes, splits);
            path.pop();
            first_valid && second_valid
        }
        None => false,
    }
}

fn node_outer(node: &generated::PaneLayoutNode) -> Option<&generated::PaneRectangle> {
    match node.value.as_ref()? {
        generated::pane_layout_node::Value::Pane(pane) => pane.outer_rectangle.as_ref(),
        generated::pane_layout_node::Value::Split(split) => split.outer_rectangle.as_ref(),
    }
}

fn split_partition_valid(
    parent: &generated::PaneRectangle,
    first: &generated::PaneRectangle,
    second: &generated::PaneRectangle,
    axis: generated::SplitAxis,
    ratio: u32,
) -> bool {
    if !rectangle_valid(parent) || !rectangle_valid(first) || !rectangle_valid(second) {
        return false;
    }
    let (Some(first_right), Some(first_bottom)) = (
        first.x.checked_add(first.width),
        first.y.checked_add(first.height),
    ) else {
        return false;
    };
    let (span, total, partitioned) = match axis {
        generated::SplitAxis::Horizontal => (
            first.width,
            parent.width,
            first.x == parent.x
                && first.y == parent.y
                && first.height == parent.height
                && second.x == first_right
                && second.y == parent.y
                && second.height == parent.height
                && second.x.checked_add(second.width) == parent.x.checked_add(parent.width),
        ),
        generated::SplitAxis::Vertical => (
            first.height,
            parent.height,
            first.x == parent.x
                && first.y == parent.y
                && first.width == parent.width
                && second.x == parent.x
                && second.y == first_bottom
                && second.width == parent.width
                && second.y.checked_add(second.height) == parent.y.checked_add(parent.height),
        ),
        generated::SplitAxis::Unspecified => return false,
    };
    partitioned
        && ((u64::from(span) * 10_000 + u64::from(total) / 2) / u64::from(total))
            == u64::from(ratio)
}

fn pane_neighbor_result_valid(value: &generated::PaneNeighborResult) -> bool {
    let Some(layout) = value.layout.as_ref() else {
        return false;
    };
    pane_layout_valid(layout)
        && valid_argument_string(&value.pane_id)
        && layout
            .panes
            .iter()
            .any(|pane| pane.pane_id == value.pane_id)
        && valid_direction(value.direction)
        && value.neighbor_pane_id.as_deref()
            == directional_neighbor(layout, &value.pane_id, value.direction)
}

fn pane_edges_result_valid(value: &generated::PaneEdgesResult) -> bool {
    let Some(layout) = value.layout.as_ref() else {
        return false;
    };
    let Some(area) = layout.outer_area.as_ref() else {
        return false;
    };
    let Some(pane) = layout
        .panes
        .iter()
        .find(|pane| pane.pane_id == value.pane_id)
    else {
        return false;
    };
    let Some(rectangle) = pane.outer_rectangle.as_ref() else {
        return false;
    };
    pane_layout_valid(layout)
        && value.left == (rectangle.x == area.x)
        && value.up == (rectangle.y == area.y)
        && value.right
            == (rectangle.x.checked_add(rectangle.width) == area.x.checked_add(area.width))
        && value.down
            == (rectangle.y.checked_add(rectangle.height) == area.y.checked_add(area.height))
}

fn directional_neighbor<'a>(
    layout: &'a generated::PaneLayoutState,
    pane_id: &str,
    direction: i32,
) -> Option<&'a str> {
    let source = layout.panes.iter().find(|pane| pane.pane_id == pane_id)?;
    let source_rect = source.outer_rectangle.as_ref()?;
    let direction = generated::Direction::try_from(direction).ok()?;
    layout
        .panes
        .iter()
        .filter(|candidate| candidate.pane_id != pane_id)
        .filter_map(|candidate| {
            let rectangle = candidate.outer_rectangle.as_ref()?;
            let (gap, overlap, center_distance) =
                directional_score(source_rect, rectangle, direction)?;
            Some((
                (gap, u32::MAX - overlap, center_distance, candidate.order),
                candidate.pane_id.as_str(),
            ))
        })
        .min_by_key(|(score, _)| *score)
        .map(|(_, pane_id)| pane_id)
}

fn directional_score(
    source: &generated::PaneRectangle,
    candidate: &generated::PaneRectangle,
    direction: generated::Direction,
) -> Option<(u32, u32, u64)> {
    let source_right = source.x.checked_add(source.width)?;
    let source_bottom = source.y.checked_add(source.height)?;
    let candidate_right = candidate.x.checked_add(candidate.width)?;
    let candidate_bottom = candidate.y.checked_add(candidate.height)?;
    let overlap_x = source_right
        .min(candidate_right)
        .saturating_sub(source.x.max(candidate.x));
    let overlap_y = source_bottom
        .min(candidate_bottom)
        .saturating_sub(source.y.max(candidate.y));
    let center_x = u64::from(source.x) * 2 + u64::from(source.width);
    let center_y = u64::from(source.y) * 2 + u64::from(source.height);
    let candidate_center_x = u64::from(candidate.x) * 2 + u64::from(candidate.width);
    let candidate_center_y = u64::from(candidate.y) * 2 + u64::from(candidate.height);
    match direction {
        generated::Direction::Left if candidate_right <= source.x && overlap_y > 0 => Some((
            source.x - candidate_right,
            overlap_y,
            center_y.abs_diff(candidate_center_y),
        )),
        generated::Direction::Right if candidate.x >= source_right && overlap_y > 0 => Some((
            candidate.x - source_right,
            overlap_y,
            center_y.abs_diff(candidate_center_y),
        )),
        generated::Direction::Up if candidate_bottom <= source.y && overlap_x > 0 => Some((
            source.y - candidate_bottom,
            overlap_x,
            center_x.abs_diff(candidate_center_x),
        )),
        generated::Direction::Down if candidate.y >= source_bottom && overlap_x > 0 => Some((
            candidate.y - source_bottom,
            overlap_x,
            center_x.abs_diff(candidate_center_x),
        )),
        _ => None,
    }
}

impl OperationMetadata {
    pub const fn argument_fields(&self) -> &'static [&'static str] {
        operation_argument_fields(self.operation)
    }

    pub const fn allowed_errors(&self) -> &'static [ErrorCode] {
        operation_allowed_errors(self.operation)
    }

    pub const fn handoff(&self) -> HandoffPolicy {
        operation_handoff(self.operation)
    }

    pub const fn required_fields(&self) -> RequiredFields {
        operation_required_fields(self.operation)
    }
}

pub fn validate_arguments(
    metadata: &OperationMetadata,
    arguments: &generated::OperationArguments,
) -> bool {
    let Some(value) = arguments.value.as_ref() else {
        return false;
    };
    let present = present_fields(value);
    let required = metadata.required_fields();
    if !metadata.argument.matches(Some(value))
        || arguments.encoded_len() > MAX_FRAME_BYTES
        || !present
            .iter()
            .all(|field| metadata.argument_fields().contains(field))
        || !required.all.iter().all(|field| {
            (metadata.operation == OperationCode::OperationBrowserOpen
                && *field == "api.authority.target_attachment_id")
                || present.contains(field)
        })
        || !required.any.is_empty() && !required.any.iter().any(|field| present.contains(field))
    {
        return false;
    }
    semantic_arguments_valid(metadata.operation, value)
}

macro_rules! push_present {
    ($fields:expr, $condition:expr, $name:literal) => {
        if $condition {
            $fields.push($name);
        }
    };
}

fn present_fields(value: &operation_arguments::Value) -> Vec<&'static str> {
    use operation_arguments::Value;
    let mut fields = Vec::new();
    match value {
        Value::Empty(_) => {}
        Value::Api(value) => fields.extend(api_argument_fields(value)),
        Value::AgentExplain(value) => {
            push_present!(fields, !value.target.is_empty(), "agent_explain.target");
        }
        Value::Selector(value) => selector_fields("selector", value, &mut fields),
        Value::Mutation(value) => {
            if let Some(target) = value.target.as_ref() {
                selector_fields("mutation.target", target, &mut fields);
            }
            push_present!(fields, value.name.is_some(), "mutation.name");
            push_present!(
                fields,
                value.destination_id.is_some(),
                "mutation.destination_id"
            );
            push_present!(fields, value.position.is_some(), "mutation.position");
            push_present!(fields, value.enabled.is_some(), "mutation.enabled");
            push_present!(
                fields,
                value.ownership_generation.is_some(),
                "mutation.ownership_generation"
            );
        }
        Value::PaneInput(value) => {
            push_present!(fields, !value.pane_id.is_empty(), "pane_input.pane_id");
            push_present!(fields, !value.raw_bytes.is_empty(), "pane_input.raw_bytes");
            push_present!(fields, !value.events.is_empty(), "pane_input.events");
            push_present!(
                fields,
                value.ownership_generation != 0,
                "pane_input.ownership_generation"
            );
        }
        Value::PaneResize(value) => {
            push_present!(fields, !value.pane_id.is_empty(), "pane_resize.pane_id");
            push_present!(fields, value.dimensions.is_some(), "pane_resize.dimensions");
        }
        Value::PaneNeighbor(value) => {
            push_present!(fields, value.target.is_some(), "pane_neighbor.target");
            if let Some(target) = value.target.as_ref() {
                pane_target_fields("pane_neighbor.target", target, &mut fields);
            }
            push_present!(fields, value.direction != 0, "pane_neighbor.direction");
        }
        Value::PaneFocusDirection(value) => {
            push_present!(
                fields,
                value.target.is_some(),
                "pane_focus_direction.target"
            );
            if let Some(target) = value.target.as_ref() {
                pane_target_fields("pane_focus_direction.target", target, &mut fields);
            }
            push_present!(
                fields,
                value.direction != 0,
                "pane_focus_direction.direction"
            );
        }
        Value::PaneDirectionalResize(value) => {
            push_present!(
                fields,
                value.target.is_some(),
                "pane_directional_resize.target"
            );
            if let Some(target) = value.target.as_ref() {
                pane_target_fields("pane_directional_resize.target", target, &mut fields);
            }
            push_present!(
                fields,
                value.direction != 0,
                "pane_directional_resize.direction"
            );
            push_present!(
                fields,
                value.amount.is_some(),
                "pane_directional_resize.amount"
            );
        }
        Value::PaneMove(value) => {
            push_present!(fields, !value.pane_id.is_empty(), "pane_move.pane_id");
            push_present!(
                fields,
                value.destination_tab_id.is_some(),
                "pane_move.destination_tab_id"
            );
            push_present!(fields, value.position.is_some(), "pane_move.position");
            push_present!(fields, value.direction.is_some(), "pane_move.direction");
        }
        Value::PaneSplit(value) => {
            push_present!(fields, !value.pane_id.is_empty(), "pane_split.pane_id");
            push_present!(fields, value.direction != 0, "pane_split.direction");
            push_present!(
                fields,
                value.working_directory_id.is_some(),
                "pane_split.working_directory_id"
            );
        }
        Value::Wait(value) => {
            push_present!(fields, value.target.is_some(), "wait.target");
            push_present!(fields, !value.pattern.is_empty(), "wait.pattern");
            push_present!(fields, value.timeout_ms != 0, "wait.timeout_ms");
            push_present!(fields, value.literal, "wait.literal");
        }
        Value::Layout(value) => {
            push_present!(
                fields,
                !value.workspace_id.is_empty(),
                "layout.workspace_id"
            );
            push_present!(fields, !value.nodes.is_empty(), "layout.nodes");
        }
        Value::Ratio(value) => {
            push_present!(fields, !value.node_id.is_empty(), "ratio.node_id");
            push_present!(
                fields,
                value.ratio_basis_points != 0,
                "ratio.ratio_basis_points"
            );
        }
        Value::Browser(value) => {
            push_present!(fields, !value.url.is_empty(), "browser.url");
            push_present!(
                fields,
                !value.workspace_id.is_empty(),
                "browser.workspace_id"
            );
            push_present!(fields, !value.pane_id.is_empty(), "browser.pane_id");
            push_present!(
                fields,
                value.ownership_generation != 0,
                "browser.ownership_generation"
            );
            push_present!(
                fields,
                !value.target_attachment_id.is_empty(),
                "browser.target_attachment_id"
            );
        }
        Value::Clipboard(value) => {
            push_present!(fields, value.media_class != 0, "clipboard.media_class");
            push_present!(fields, value.object_id.is_some(), "clipboard.object_id");
            push_present!(fields, value.offer.is_some(), "clipboard.offer");
            push_present!(
                fields,
                !value.workspace_id.is_empty(),
                "clipboard.workspace_id"
            );
            push_present!(fields, !value.pane_id.is_empty(), "clipboard.pane_id");
            push_present!(
                fields,
                value.ownership_generation != 0,
                "clipboard.ownership_generation"
            );
            push_present!(
                fields,
                !value.target_attachment_id.is_empty(),
                "clipboard.target_attachment_id"
            );
        }
        Value::Port(value) => match value.action.as_ref() {
            Some(generated::port_operation::Action::Publish(_)) => fields.push("port.publish"),
            Some(generated::port_operation::Action::ListenerId(_)) => {
                fields.push("port.listener_id")
            }
            None => {}
        },
        Value::Integration(value) => {
            push_present!(
                fields,
                !value.integration_id.is_empty(),
                "integration.integration_id"
            );
            push_present!(fields, value.version.is_some(), "integration.version");
        }
        Value::Plugin(value) => {
            push_present!(fields, !value.plugin_id.is_empty(), "plugin.plugin_id");
            push_present!(fields, value.action_id.is_some(), "plugin.action_id");
            push_present!(fields, value.pane_id.is_some(), "plugin.pane_id");
            push_present!(fields, value.enabled.is_some(), "plugin.enabled");
        }
        Value::Agent(value) => {
            push_present!(fields, value.agent_id.is_some(), "agent.agent_id");
            push_present!(fields, value.pane_id.is_some(), "agent.pane_id");
            push_present!(fields, value.name.is_some(), "agent.name");
            push_present!(fields, value.text.is_some(), "agent.text");
            push_present!(fields, value.session_id.is_some(), "agent.session_id");
        }
        Value::Worktree(value) => {
            push_present!(fields, value.worktree_id.is_some(), "worktree.worktree_id");
            push_present!(
                fields,
                value.workspace_id.is_some(),
                "worktree.workspace_id"
            );
            push_present!(
                fields,
                value.repository_id.is_some(),
                "worktree.repository_id"
            );
            push_present!(fields, value.name.is_some(), "worktree.name");
            push_present!(fields, value.branch.is_some(), "worktree.branch");
        }
        Value::Update(value) => {
            push_present!(
                fields,
                value.staged_object_id.is_some(),
                "update.staged_object_id"
            );
            push_present!(
                fields,
                value.anti_rollback_sequence.is_some(),
                "update.anti_rollback_sequence"
            );
            push_present!(fields, value.channel.is_some(), "update.channel");
        }
        Value::EventSubscription(value) => {
            push_present!(
                fields,
                !value.domains.is_empty(),
                "event_subscription.domains"
            );
            push_present!(
                fields,
                value.after_revision.is_some(),
                "event_subscription.after_revision"
            );
            push_present!(fields, value.wait.is_some(), "event_subscription.wait");
        }
        Value::Connection(value) => {
            push_present!(fields, !value.name.is_empty(), "connection.name");
            push_present!(fields, !value.target.is_empty(), "connection.target");
            push_present!(
                fields,
                value.auto_forward_ports,
                "connection.auto_forward_ports"
            );
        }
        Value::WorkspaceCandidates(value) => {
            push_present!(
                fields,
                !value.roots.is_empty(),
                "workspace_candidates.roots"
            );
            push_present!(
                fields,
                value.max_depth.is_some(),
                "workspace_candidates.max_depth"
            );
            push_present!(fields, value.limit.is_some(), "workspace_candidates.limit");
        }
        Value::WorktreeList(value) => {
            push_present!(
                fields,
                value.workspace_id.is_some(),
                "worktree_list.workspace_id"
            );
            push_present!(fields, value.cwd.is_some(), "worktree_list.cwd");
        }
        Value::Text(_) | Value::Binary(_) | Value::ResourcePolicy(_) => {}
    }
    fields
}

fn pane_target_fields(
    prefix: &'static str,
    value: &generated::ResourceSelector,
    fields: &mut Vec<&'static str>,
) {
    if value.pane_id.is_some() {
        fields.push(match prefix {
            "pane_neighbor.target" => "pane_neighbor.target.pane_id",
            "pane_focus_direction.target" => "pane_focus_direction.target.pane_id",
            _ => "pane_directional_resize.target.pane_id",
        });
    }
}

fn selector_fields(
    prefix: &str,
    value: &generated::ResourceSelector,
    fields: &mut Vec<&'static str>,
) {
    let names = match prefix {
        "selector" => [
            "selector.session_id",
            "selector.workspace_id",
            "selector.tab_id",
            "selector.pane_id",
            "selector.agent_id",
            "selector.plugin_id",
            "selector.integration_id",
            "selector.worktree_id",
            "selector.limit",
            "selector.cursor",
        ],
        _ => [
            "mutation.target.session_id",
            "mutation.target.workspace_id",
            "mutation.target.tab_id",
            "mutation.target.pane_id",
            "mutation.target.agent_id",
            "mutation.target.plugin_id",
            "mutation.target.integration_id",
            "mutation.target.worktree_id",
            "mutation.target.limit",
            "mutation.target.cursor",
        ],
    };
    let present = [
        value.session_id.is_some(),
        value.workspace_id.is_some(),
        value.tab_id.is_some(),
        value.pane_id.is_some(),
        value.agent_id.is_some(),
        value.plugin_id.is_some(),
        value.integration_id.is_some(),
        value.worktree_id.is_some(),
        value.limit.is_some(),
        value.cursor.is_some(),
    ];
    fields.extend(
        names
            .into_iter()
            .zip(present)
            .filter_map(|(name, present)| present.then_some(name)),
    );
}

fn opaque_clipboard_object_id(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn clipboard_text_offer(offer: &generated::ClipboardOffer) -> bool {
    offer
        .text
        .as_ref()
        .is_some_and(|text| text.len() <= MAX_CLIPBOARD_TEXT_BYTES)
        && offer.object_id.is_empty()
        && offer.media_type.is_empty()
        && offer.declared_size == 0
        && offer.sha256.is_empty()
}

fn clipboard_media_type(value: &str) -> bool {
    matches!(
        value,
        "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/bmp"
    )
}

fn clipboard_media_offer(offer: &generated::ClipboardOffer) -> bool {
    offer.text.is_none()
        && opaque_clipboard_object_id(&offer.object_id)
        && clipboard_media_type(&offer.media_type)
        && (1..=MAX_CLIPBOARD_MEDIA_BYTES).contains(&offer.declared_size)
        && offer.sha256.len() == 32
}

fn clipboard_text_reference_offer(offer: &generated::ClipboardOffer) -> bool {
    offer.text.is_none()
        && opaque_clipboard_object_id(&offer.object_id)
        && offer.media_type == "text/plain"
        && (1..=MAX_CLIPBOARD_TEXT_BYTES as u64).contains(&offer.declared_size)
        && offer.sha256.len() == 32
}

fn clipboard_reference_matches(
    request: &generated::ClipboardRequest,
    offer_valid: impl FnOnce(&generated::ClipboardOffer) -> bool,
) -> bool {
    let request_id = request.object_id.as_deref();
    if request_id.is_some_and(|id| !opaque_clipboard_object_id(id)) {
        return false;
    }
    let offer_id = request.offer.as_ref().map(|offer| offer.object_id.as_str());
    request_id.or(offer_id).is_some()
        && request.offer.as_ref().is_none_or(offer_valid)
        && request_id
            .zip(offer_id)
            .is_none_or(|(left, right)| left == right)
}

pub(crate) fn valid_clipboard_request(
    operation: OperationCode,
    request: &generated::ClipboardRequest,
) -> bool {
    use generated::ClipboardMediaClass::{Image, Text};
    use OperationCode::*;
    let Ok(class) = generated::ClipboardMediaClass::try_from(request.media_class) else {
        return false;
    };
    match operation {
        OperationClipboardReadText => {
            class == Text && request.object_id.is_none() && request.offer.is_none()
        }
        OperationClipboardReadMedia => {
            class == Image && request.object_id.is_none() && request.offer.is_none()
        }
        OperationClipboardWriteText => {
            class == Text
                && request.object_id.is_none()
                && request.offer.as_ref().is_some_and(clipboard_text_offer)
        }
        OperationClipboardWriteMedia => {
            class == Image
                && request.offer.is_some()
                && clipboard_reference_matches(request, clipboard_media_offer)
        }
        OperationClipboardContentRequestText => {
            class == Text && clipboard_reference_matches(request, clipboard_text_reference_offer)
        }
        OperationClipboardContentRequestMedia => {
            class == Image && clipboard_reference_matches(request, clipboard_media_offer)
        }
        _ => false,
    }
}

fn semantic_arguments_valid(operation: OperationCode, value: &operation_arguments::Value) -> bool {
    use operation_arguments::Value;
    let strings_valid = match value {
        Value::Browser(browser) => {
            !browser.url.is_empty()
                && browser.url.len() <= MAX_BROWSER_URL_BYTES
                && [browser.workspace_id.as_str(), browser.pane_id.as_str()]
                    .into_iter()
                    .all(valid_argument_string)
        }
        _ => argument_strings(value)
            .into_iter()
            .all(valid_argument_string),
    };
    if !strings_valid {
        return false;
    }
    match value {
        Value::Empty(_) => true,
        Value::Api(value) => {
            api_arguments_match_operation(operation, value)
                && api_arguments_semantically_valid(operation, value)
                && value.authority.as_ref().is_none_or(api_authority_valid)
        }
        Value::AgentExplain(value) => valid_argument_string(&value.target),
        Value::Selector(value) => value
            .limit
            .is_none_or(|limit| limit > 0 && limit <= MAX_ARGUMENT_ITEMS as u32),
        Value::Mutation(value) => {
            operation_argument_fields(operation).is_empty()
                || value.target.is_some()
                || value.name.is_some()
        }
        Value::PaneInput(value) => {
            !value.pane_id.is_empty()
                && value.raw_bytes.len() <= MAX_PANE_INPUT_BYTES
                && value.events.len() <= MAX_ARGUMENT_ITEMS
                && value.events.iter().all(input_event_valid)
                && (!value.raw_bytes.is_empty() ^ !value.events.is_empty())
        }
        Value::PaneResize(value) => value
            .dimensions
            .as_ref()
            .is_some_and(|dimensions| dimensions.columns > 0 && dimensions.rows > 0),
        Value::PaneNeighbor(value) => value.target.is_some() && valid_direction(value.direction),
        Value::PaneFocusDirection(value) => {
            value.target.is_some() && valid_direction(value.direction)
        }
        Value::PaneDirectionalResize(value) => {
            value.target.is_some()
                && valid_direction(value.direction)
                && value
                    .amount
                    .is_none_or(|amount| amount.is_finite() && amount > 0.0)
        }
        Value::PaneMove(value) => {
            !value.pane_id.is_empty()
                && (value.destination_tab_id.is_some() || value.direction.is_some())
        }
        Value::PaneSplit(value) => {
            !value.pane_id.is_empty()
                && generated::Direction::try_from(value.direction)
                    .is_ok_and(|direction| direction != generated::Direction::Unspecified)
        }
        Value::Wait(value) => {
            value.target.is_some() && !value.pattern.is_empty() && value.timeout_ms > 0
        }
        Value::Layout(value) => {
            !value.workspace_id.is_empty()
                && !value.nodes.is_empty()
                && value.nodes.len() <= MAX_ARGUMENT_ITEMS
                && value.nodes.iter().all(|node| {
                    valid_argument_string(&node.node_id)
                        && node.parent_id.as_deref().is_none_or(valid_argument_string)
                        && node.pane_id.as_deref().is_none_or(valid_argument_string)
                        && node.ratio_basis_points <= 10_000
                })
                && unique_by(&value.nodes, |node| node.node_id.as_str())
        }
        Value::Ratio(value) => {
            !value.node_id.is_empty() && (1..10_000).contains(&value.ratio_basis_points)
        }
        Value::Browser(value) => {
            !value.url.is_empty() && exact_nonzero_id(&value.target_attachment_id, 16)
        }
        Value::Clipboard(value) => {
            exact_nonzero_id(&value.target_attachment_id, 16)
                && valid_clipboard_request(operation, value)
        }
        Value::Port(value) => match (&value.action, operation) {
            (
                Some(generated::port_operation::Action::Publish(publish)),
                OperationCode::OperationPortPublish,
            ) => publish.port > 0 && valid_argument_string(&publish.local_address),
            (
                Some(generated::port_operation::Action::ListenerId(id)),
                OperationCode::OperationPortUnpublish,
            ) => exact_nonzero_id(id, 32),
            _ => false,
        },
        Value::Integration(value) => !value.integration_id.is_empty(),
        Value::Plugin(value) => {
            operation_required_fields(operation).all.is_empty() || !value.plugin_id.is_empty()
        }
        Value::Agent(value) => {
            value.agent_id.is_some()
                || value.pane_id.is_some()
                || matches!(
                    operation,
                    OperationCode::OperationAgentList | OperationCode::OperationAgentStart
                )
        }
        Value::Worktree(value) => {
            value.worktree_id.is_some()
                || value.workspace_id.is_some()
                || matches!(operation, OperationCode::OperationWorktreeList)
        }
        Value::Update(value) => match operation {
            OperationCode::OperationUpdateStage => value.channel.is_some(),
            OperationCode::OperationUpdateActivateRequest => {
                value.staged_object_id.is_some()
                    && value.anti_rollback_sequence.is_some()
                    && value.channel.is_some()
            }
            _ => false,
        },
        Value::EventSubscription(value) => {
            value.domains.len() <= MAX_ARGUMENT_ITEMS
                && value.domains.iter().all(|domain| {
                    Domain::try_from(*domain).is_ok_and(|domain| domain != Domain::Unspecified)
                })
                && unique_by(&value.domains, |domain| domain)
                && value.wait.as_ref().is_none_or(|wait| {
                    wait.target.is_some()
                        && valid_argument_string(&wait.pattern)
                        && wait.timeout_ms > 0
                })
        }
        Value::Connection(value) => !value.name.is_empty() && !value.target.is_empty(),
        Value::WorkspaceCandidates(value) => {
            value.roots.len() <= MAX_ARGUMENT_ITEMS
                && value.max_depth.is_none_or(|depth| depth > 0)
                && value
                    .limit
                    .is_none_or(|limit| limit > 0 && limit <= MAX_ARGUMENT_ITEMS as u32)
        }
        Value::WorktreeList(_) => true,
        Value::Text(_) | Value::Binary(_) | Value::ResourcePolicy(_) => false,
    }
}

fn api_authority_valid(value: &generated::ApiOperationAuthority) -> bool {
    [
        value.workspace_id.as_deref(),
        value.tab_id.as_deref(),
        value.pane_id.as_deref(),
    ]
    .into_iter()
    .flatten()
    .all(valid_argument_string)
        && value
            .ownership_generation
            .is_none_or(|generation| generation > 0)
        && value
            .target_attachment_id
            .as_deref()
            .is_none_or(|id| exact_nonzero_id(id, 16))
}

fn valid_direction(value: i32) -> bool {
    generated::Direction::try_from(value)
        .is_ok_and(|direction| direction != generated::Direction::Unspecified)
}

fn valid_argument_string(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_ARGUMENT_STRING_BYTES
}

fn exact_nonzero_id(value: &[u8], bytes: usize) -> bool {
    value.len() == bytes && value.iter().any(|byte| *byte != 0)
}

fn unique_by<T, K: Eq + ?Sized>(values: &[T], key: impl Fn(&T) -> &K) -> bool {
    values
        .iter()
        .enumerate()
        .all(|(index, value)| values[..index].iter().all(|old| key(old) != key(value)))
}

fn input_event_valid(value: &generated::InputEvent) -> bool {
    use generated::input_event::Event;
    match value.event.as_ref() {
        Some(Event::Key(event)) => valid_argument_string(&event.key),
        Some(Event::Mouse(event)) => valid_argument_string(&event.action),
        Some(Event::Paste(event)) => event.text.len() <= MAX_PANE_INPUT_BYTES,
        Some(Event::Raw(event)) => event.data.len() <= MAX_PANE_INPUT_BYTES,
        Some(Event::Focus(_)) | Some(Event::Scroll(_)) => true,
        Some(Event::Resize(event)) => event
            .dimensions
            .as_ref()
            .is_some_and(|dimensions| dimensions.columns > 0 && dimensions.rows > 0),
        None => false,
    }
}

fn argument_strings(value: &operation_arguments::Value) -> Vec<&str> {
    use operation_arguments::Value;
    match value {
        Value::Api(_) => Vec::new(),
        Value::AgentExplain(v) => vec![v.target.as_str()],
        Value::Selector(v) => [
            v.session_id.as_deref(),
            v.workspace_id.as_deref(),
            v.tab_id.as_deref(),
            v.pane_id.as_deref(),
            v.agent_id.as_deref(),
            v.plugin_id.as_deref(),
            v.integration_id.as_deref(),
            v.worktree_id.as_deref(),
            v.cursor.as_deref(),
        ]
        .into_iter()
        .flatten()
        .collect(),
        Value::Mutation(v) => selector_strings(v.target.as_ref())
            .chain(
                [v.name.as_deref(), v.destination_id.as_deref()]
                    .into_iter()
                    .flatten(),
            )
            .collect(),
        Value::PaneInput(v) => vec![v.pane_id.as_str()],
        Value::PaneResize(v) => vec![v.pane_id.as_str()],
        Value::PaneNeighbor(v) => selector_strings(v.target.as_ref()).collect(),
        Value::PaneFocusDirection(v) => selector_strings(v.target.as_ref()).collect(),
        Value::PaneDirectionalResize(v) => selector_strings(v.target.as_ref()).collect(),
        Value::PaneMove(v) => std::iter::once(v.pane_id.as_str())
            .chain(v.destination_tab_id.as_deref())
            .collect(),
        Value::PaneSplit(v) => std::iter::once(v.pane_id.as_str())
            .chain(v.working_directory_id.as_deref())
            .collect(),
        Value::Wait(v) => selector_strings(v.target.as_ref())
            .chain(std::iter::once(v.pattern.as_str()))
            .collect(),
        Value::Layout(v) => vec![v.workspace_id.as_str()],
        Value::Ratio(v) => vec![v.node_id.as_str()],
        Value::Browser(v) => vec![v.url.as_str(), v.workspace_id.as_str(), v.pane_id.as_str()],
        Value::Clipboard(v) => std::iter::once(v.workspace_id.as_str())
            .chain(std::iter::once(v.pane_id.as_str()))
            .chain(v.object_id.as_deref())
            .collect(),
        Value::Integration(v) => std::iter::once(v.integration_id.as_str())
            .chain(v.version.as_deref())
            .collect(),
        Value::Plugin(v) => (!v.plugin_id.is_empty())
            .then_some(v.plugin_id.as_str())
            .into_iter()
            .chain(v.action_id.as_deref())
            .chain(v.pane_id.as_deref())
            .collect(),
        Value::Agent(v) => [
            v.agent_id.as_deref(),
            v.pane_id.as_deref(),
            v.name.as_deref(),
            v.text.as_deref(),
            v.session_id.as_deref(),
        ]
        .into_iter()
        .flatten()
        .collect(),
        Value::Worktree(v) => [
            v.worktree_id.as_deref(),
            v.workspace_id.as_deref(),
            v.repository_id.as_deref(),
            v.name.as_deref(),
            v.branch.as_deref(),
        ]
        .into_iter()
        .flatten()
        .collect(),
        Value::Update(v) => v.staged_object_id.as_deref().into_iter().collect(),
        Value::Connection(v) => vec![v.name.as_str(), v.target.as_str()],
        Value::WorkspaceCandidates(v) => v.roots.iter().map(String::as_str).collect(),
        Value::WorktreeList(v) => [v.workspace_id.as_deref(), v.cwd.as_deref()]
            .into_iter()
            .flatten()
            .collect(),
        _ => Vec::new(),
    }
}

fn selector_strings(selector: Option<&generated::ResourceSelector>) -> impl Iterator<Item = &str> {
    selector.into_iter().flat_map(|value| {
        [
            value.session_id.as_deref(),
            value.workspace_id.as_deref(),
            value.tab_id.as_deref(),
            value.pane_id.as_deref(),
            value.agent_id.as_deref(),
            value.plugin_id.as_deref(),
            value.integration_id.as_deref(),
            value.worktree_id.as_deref(),
            value.cursor.as_deref(),
        ]
        .into_iter()
        .flatten()
    })
}

include!("operation_contract.rs");
include!("operation_required.rs");
include!("operation_api_contract.rs");

#[cfg(test)]
mod schema_amendment_tests {
    use super::*;

    fn rectangle(x: u32, y: u32, width: u32, height: u32) -> generated::PaneRectangle {
        generated::PaneRectangle {
            x,
            y,
            width,
            height,
        }
    }

    fn pane(id: &str, area: generated::PaneRectangle, order: u32) -> generated::PaneLayoutLeaf {
        generated::PaneLayoutLeaf {
            pane_id: id.into(),
            outer_rectangle: Some(area),
            order,
            focused: order == 0,
            content_rectangle: Some(area),
            path: Vec::new(),
        }
    }

    fn balanced_layout(pane_count: u32) -> generated::PaneLayoutState {
        fn build(
            start: u32,
            count: u32,
            path: Vec<bool>,
        ) -> (
            generated::PaneLayoutNode,
            Vec<generated::PaneLayoutLeaf>,
            Vec<generated::PaneLayoutSplit>,
        ) {
            let area = rectangle(start, 0, count, 1);
            if count == 1 {
                let mut leaf = pane(&format!("pane-{start}"), area, start);
                leaf.path = path;
                return (
                    generated::PaneLayoutNode {
                        value: Some(generated::pane_layout_node::Value::Pane(leaf.clone())),
                    },
                    vec![leaf],
                    Vec::new(),
                );
            }
            let first_count = count / 2;
            let mut first_path = path.clone();
            first_path.push(false);
            let mut second_path = path.clone();
            second_path.push(true);
            let (first, mut panes, first_splits) = build(start, first_count, first_path);
            let (second, second_panes, second_splits) =
                build(start + first_count, count - first_count, second_path);
            panes.extend(second_panes);
            let branch = generated::PaneLayoutBranch {
                node_id: format!("split-{start}-{count}"),
                axis: generated::SplitAxis::Horizontal.into(),
                ratio_basis_points: ((u64::from(first_count) * 10_000 + u64::from(count) / 2)
                    / u64::from(count)) as u32,
                outer_rectangle: Some(area),
                path,
                first: Some(Box::new(first)),
                second: Some(Box::new(second)),
            };
            let mut splits = vec![generated::PaneLayoutSplit {
                node_id: branch.node_id.clone(),
                axis: branch.axis,
                ratio_basis_points: branch.ratio_basis_points,
                outer_rectangle: branch.outer_rectangle,
                path: branch.path.clone(),
            }];
            splits.extend(first_splits);
            splits.extend(second_splits);
            (
                generated::PaneLayoutNode {
                    value: Some(generated::pane_layout_node::Value::Split(Box::new(branch))),
                },
                panes,
                splits,
            )
        }

        let (root, panes, splits) = build(0, pane_count, Vec::new());
        let area = rectangle(0, 0, pane_count, 1);
        generated::PaneLayoutState {
            workspace_id: "workspace".into(),
            tab_id: "tab".into(),
            ownership_generation: 1,
            zoomed: false,
            focused_pane_id: "pane-0".into(),
            outer_area: Some(area),
            root: Some(root),
            panes,
            splits,
            content_area: Some(area),
            zoomed_pane_id: None,
        }
    }

    fn single_pane_layout() -> generated::PaneLayoutState {
        let area = rectangle(0, 0, 80, 24);
        let pane = pane("source", area, 0);
        generated::PaneLayoutState {
            workspace_id: "workspace".into(),
            tab_id: "tab".into(),
            ownership_generation: 1,
            zoomed: false,
            focused_pane_id: pane.pane_id.clone(),
            outer_area: Some(area),
            root: Some(generated::PaneLayoutNode {
                value: Some(generated::pane_layout_node::Value::Pane(pane.clone())),
            }),
            panes: vec![pane],
            splits: Vec::new(),
            content_area: Some(area),
            zoomed_pane_id: None,
        }
    }

    #[test]
    fn maximal_layout_and_each_count_boundary_are_exact() {
        let maximal = balanced_layout(MAX_LAYOUT_PANES as u32);
        assert_eq!(maximal.panes.len(), MAX_LAYOUT_PANES);
        assert_eq!(maximal.splits.len(), MAX_LAYOUT_SPLITS);
        assert!(pane_layout_valid(&maximal));
        assert!(layout_counts_valid(24, 23));
        assert!(!layout_counts_valid(25, 22));
        assert!(!layout_counts_valid(24, 24));
        assert!(!layout_counts_valid(25, 23));

        let mut pane_25 = maximal.clone();
        pane_25
            .panes
            .push(pane("pane-24", rectangle(24, 0, 1, 1), 24));
        assert!(!pane_layout_valid(&pane_25));
        let mut split_24 = maximal.clone();
        split_24.splits.push(split_24.splits[0].clone());
        assert!(!pane_layout_valid(&split_24));

        let mut wrong_id = maximal.clone();
        wrong_id.panes[0].pane_id = "wrong".into();
        assert!(!pane_layout_valid(&wrong_id));
        let mut wrong_order = maximal.clone();
        wrong_order.panes[0].order = 1;
        assert!(!pane_layout_valid(&wrong_order));
        let mut wrong_rectangle = maximal;
        wrong_rectangle.panes[0].outer_rectangle.as_mut().unwrap().x += 1;
        assert!(!pane_layout_valid(&wrong_rectangle));
    }

    #[test]
    fn clipboard_operation_shapes_are_exact_and_bounded() {
        use generated::ClipboardMediaClass::{Image, Text};
        use OperationCode::*;

        let object = "a".repeat(64);
        let text = |value: &str| generated::ClipboardOffer {
            text: Some(value.into()),
            ..Default::default()
        };
        let media = || generated::ClipboardOffer {
            object_id: object.clone(),
            media_type: "image/png".into(),
            declared_size: 1,
            sha256: vec![7; 32],
            text: None,
        };
        let request = |class, object_id, offer| generated::ClipboardRequest {
            media_class: class as i32,
            object_id,
            offer,
            ..Default::default()
        };

        assert!(valid_clipboard_request(
            OperationClipboardReadText,
            &request(Text, None, None)
        ));
        assert!(valid_clipboard_request(
            OperationClipboardReadMedia,
            &request(Image, None, None)
        ));
        for value in ["", "text"] {
            assert!(valid_clipboard_request(
                OperationClipboardWriteText,
                &request(Text, None, Some(text(value)))
            ));
        }
        assert!(valid_clipboard_request(
            OperationClipboardWriteMedia,
            &request(Image, Some(object.clone()), Some(media()))
        ));
        assert!(valid_clipboard_request(
            OperationClipboardContentRequestText,
            &request(Text, Some(object.clone()), None)
        ));
        assert!(valid_clipboard_request(
            OperationClipboardContentRequestMedia,
            &request(Image, Some(object.clone()), Some(media()))
        ));

        assert!(!valid_clipboard_request(
            OperationClipboardWriteText,
            &request(Text, None, Some(text(&"x".repeat(4097))))
        ));
        let mut mixed = text("text");
        mixed.object_id = object.clone();
        assert!(!valid_clipboard_request(
            OperationClipboardWriteText,
            &request(Text, None, Some(mixed))
        ));
        for mutate in 0..5 {
            let mut invalid = media();
            match mutate {
                0 => invalid.object_id = "A".repeat(64),
                1 => invalid.media_type = "text/plain".into(),
                2 => invalid.declared_size = 0,
                3 => invalid.declared_size = MAX_CLIPBOARD_MEDIA_BYTES + 1,
                _ => {
                    invalid.sha256.pop();
                }
            }
            assert!(!valid_clipboard_request(
                OperationClipboardWriteMedia,
                &request(Image, None, Some(invalid))
            ));
        }
        assert!(!valid_clipboard_request(
            OperationClipboardReadText,
            &request(Image, None, None)
        ));
        assert!(!valid_clipboard_request(
            OperationClipboardContentRequestText,
            &request(Text, None, None)
        ));
    }

    #[test]
    fn directional_pane_operations_require_nested_pane_id() {
        assert_eq!(
            operation_required_fields(OperationCode::OperationPaneNeighbor).all,
            &["pane_neighbor.target.pane_id", "pane_neighbor.direction"]
        );
        assert_eq!(
            operation_required_fields(OperationCode::OperationPaneFocusDirection).all,
            &[
                "pane_focus_direction.target.pane_id",
                "pane_focus_direction.direction"
            ]
        );
        assert_eq!(
            operation_required_fields(OperationCode::OperationPaneResize).all,
            &[
                "pane_directional_resize.target.pane_id",
                "pane_directional_resize.direction"
            ]
        );
    }

    #[test]
    fn pane_geometry_is_bounded_checked_and_directionally_deterministic() {
        let layout = single_pane_layout();
        assert!(pane_layout_valid(&layout));

        let mut invalid = layout.clone();
        invalid.outer_area = Some(rectangle(u32::MAX, 0, 2, 1));
        assert!(!pane_layout_valid(&invalid));
        let mut invalid = layout.clone();
        invalid.zoomed = true;
        assert!(!pane_layout_valid(&invalid));
        let mut invalid = layout;
        invalid.panes = (0..25)
            .map(|order| pane(&format!("pane-{order}"), rectangle(order, 0, 1, 1), order))
            .collect();
        assert!(!pane_layout_valid(&invalid));

        let source = pane("source", rectangle(10, 0, 10, 10), 0);
        let overlap_winner = pane("overlap", rectangle(20, 0, 5, 10), 2);
        let smaller_overlap = pane("smaller", rectangle(20, 2, 5, 5), 1);
        let tie_order_winner = pane("order", rectangle(20, 0, 5, 10), 1);
        let directional = generated::PaneLayoutState {
            panes: vec![source, overlap_winner, smaller_overlap, tie_order_winner],
            ..Default::default()
        };
        assert_eq!(
            directional_neighbor(&directional, "source", generated::Direction::Right.into()),
            Some("order")
        );
        assert_eq!(
            directional_neighbor(&directional, "source", generated::Direction::Left.into()),
            None
        );
        assert!(!pane_neighbor_result_valid(
            &generated::PaneNeighborResult {
                pane_id: "missing".into(),
                direction: generated::Direction::Right.into(),
                neighbor_pane_id: None,
                layout: Some(single_pane_layout()),
            }
        ));
    }
}
