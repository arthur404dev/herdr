// Derived from proto/axis_link_v1_contract.json; runtime tests compare every row.
pub const fn operation_argument_fields(operation: OperationCode) -> &'static [&'static str] {
    match api_operation_argument_fields(operation) {
        Some(fields) => fields,
        None => legacy_operation_argument_fields(operation),
    }
}

const fn legacy_operation_argument_fields(operation: OperationCode) -> &'static [&'static str] {
    match operation {
        OperationCode::OperationUnspecified => &[],
        OperationCode::OperationAgentExplain
            => &["agent_explain.target"],
        OperationCode::OperationAgentGet
            => &["agent.agent_id"],
        OperationCode::OperationAgentFocus
        | OperationCode::OperationAgentRead
            => &["agent.agent_id", "agent.pane_id"],
        OperationCode::OperationAgentList
        | OperationCode::OperationAttentionClear
        | OperationCode::OperationAttentionRaise
        | OperationCode::OperationClientWindowTitleClear
        | OperationCode::OperationClientWindowTitleSet
        | OperationCode::OperationLayoutExport
        | OperationCode::OperationNotificationShow
        | OperationCode::OperationPaneCurrent
        | OperationCode::OperationPing
        | OperationCode::OperationServerAgentManifests
        | OperationCode::OperationServerLiveHandoff
        | OperationCode::OperationServerReloadAgentManifests
        | OperationCode::OperationServerReloadConfig
        | OperationCode::OperationServerStop
        | OperationCode::OperationPortList
        | OperationCode::OperationPortMappings
        | OperationCode::OperationSessionList
        | OperationCode::OperationSessionCatalog
        | OperationCode::OperationLinkPeers
        | OperationCode::OperationLinkInspect
        | OperationCode::OperationLinkCapabilities
        | OperationCode::OperationLinkDomains
        | OperationCode::OperationLinkStreams
        | OperationCode::OperationLinkEvents
        | OperationCode::OperationLinkDoctor
            => &[],
        OperationCode::OperationAgentRename
            => &["agent.agent_id", "agent.name"],
        OperationCode::OperationAgentSend
            => &["agent.agent_id", "agent.pane_id", "agent.text"],
        OperationCode::OperationAgentStart
            => &["agent.pane_id", "agent.name", "agent.session_id"],
        OperationCode::OperationAttentionList
        | OperationCode::OperationPaneList
        | OperationCode::OperationTabList
        | OperationCode::OperationWorkspaceList
            => &["selector.limit", "selector.cursor"],
        OperationCode::OperationBrowserOpen
            => &["browser.url", "browser.workspace_id", "browser.pane_id", "browser.ownership_generation", "browser.target_attachment_id"],
        OperationCode::OperationEventsSubscribe
        | OperationCode::OperationEventsWait
            => &["event_subscription.domains", "event_subscription.after_revision", "event_subscription.wait"],
        OperationCode::OperationIntegrationInstall
        | OperationCode::OperationIntegrationUninstall
            => &["integration.integration_id", "integration.version"],
        OperationCode::OperationLayoutApply
            => &["layout.workspace_id", "layout.nodes"],
        OperationCode::OperationLayoutSetSplitRatio
            => &["ratio.node_id", "ratio.ratio_basis_points"],
        OperationCode::OperationPaneClearAgentAuthority
        | OperationCode::OperationPaneFocus
        | OperationCode::OperationPaneReleaseAgent
            => &["mutation.target.pane_id", "mutation.ownership_generation"],
        OperationCode::OperationPaneClose
        | OperationCode::OperationPaneReportAgent
        | OperationCode::OperationPaneReportAgentSession
        | OperationCode::OperationPaneReportMetadata
        | OperationCode::OperationPaneSwap
        | OperationCode::OperationPaneTcpListenerResolve
        | OperationCode::OperationPaneZoom
            => &["mutation.target.pane_id"],
        OperationCode::OperationPaneEdges
        | OperationCode::OperationPaneGet
        | OperationCode::OperationPaneLayout
        | OperationCode::OperationPaneProcessInfo
        | OperationCode::OperationPaneRead
        | OperationCode::OperationPaneTcpListeners
            => &["selector.pane_id"],
        OperationCode::OperationPaneNeighbor
            => &["pane_neighbor.target", "pane_neighbor.target.pane_id", "pane_neighbor.direction"],
        OperationCode::OperationPaneFocusDirection
            => &["pane_focus_direction.target", "pane_focus_direction.target.pane_id", "pane_focus_direction.direction"],
        OperationCode::OperationPaneMove
            => &["pane_move.pane_id", "pane_move.destination_tab_id", "pane_move.position", "pane_move.direction"],
        OperationCode::OperationPaneRename
            => &["mutation.target.pane_id", "mutation.name"],
        OperationCode::OperationPaneResize
            => &["pane_directional_resize.target", "pane_directional_resize.target.pane_id", "pane_directional_resize.direction", "pane_directional_resize.amount"],
        OperationCode::OperationPaneSendInput
        | OperationCode::OperationPaneSendKeys
        | OperationCode::OperationPaneSendText
            => &["pane_input.pane_id", "pane_input.raw_bytes", "pane_input.events", "pane_input.ownership_generation"],
        OperationCode::OperationPaneSplit
            => &["pane_split.pane_id", "pane_split.direction", "pane_split.working_directory_id"],
        OperationCode::OperationPaneWaitForOutput
            => &["wait.target", "wait.pattern", "wait.timeout_ms", "wait.literal"],
        OperationCode::OperationPluginActionInvoke
        | OperationCode::OperationPluginActionList
            => &["plugin.plugin_id", "plugin.action_id"],
        OperationCode::OperationPluginDisable
        | OperationCode::OperationPluginEnable
            => &["plugin.plugin_id", "plugin.enabled"],
        OperationCode::OperationPluginLink
        | OperationCode::OperationPluginList
        | OperationCode::OperationPluginLogList
        | OperationCode::OperationPluginUnlink
            => &["plugin.plugin_id"],
        OperationCode::OperationPluginPaneClose
        | OperationCode::OperationPluginPaneFocus
        | OperationCode::OperationPluginPaneOpen
            => &["plugin.plugin_id", "plugin.pane_id"],
        OperationCode::OperationSessionSnapshot
        | OperationCode::OperationSessionInspect
            => &["selector.session_id"],
        OperationCode::OperationTabClose
        | OperationCode::OperationTabFocus
            => &["mutation.target.tab_id"],
        OperationCode::OperationTabCreate
        | OperationCode::OperationWorkspaceCreate
            => &["mutation.name"],
        OperationCode::OperationSessionCreate
            => &["mutation.name", "mutation.root"],
        OperationCode::OperationTabGet
            => &["selector.tab_id"],
        OperationCode::OperationTabMove
            => &["mutation.target.tab_id", "mutation.destination_id", "mutation.position"],
        OperationCode::OperationTabRename
            => &["mutation.target.tab_id", "mutation.name"],
        OperationCode::OperationWorkspaceCandidates
            => &["workspace_candidates.roots", "workspace_candidates.max_depth", "workspace_candidates.limit"],
        OperationCode::OperationWorkspaceClose
        | OperationCode::OperationWorkspaceCollect
        | OperationCode::OperationWorkspaceExtend
        | OperationCode::OperationWorkspaceFocus
        | OperationCode::OperationWorkspaceStop
            => &["mutation.target.workspace_id"],
        OperationCode::OperationWorkspaceGet
        | OperationCode::OperationWorkspaceResources
            => &["selector.workspace_id"],
        OperationCode::OperationWorkspaceMove
            => &["mutation.target.workspace_id", "mutation.destination_id", "mutation.position"],
        OperationCode::OperationWorkspacePin
        | OperationCode::OperationWorkspaceUnpin
            => &["mutation.target.workspace_id", "mutation.enabled"],
        OperationCode::OperationWorkspaceRename
            => &["mutation.target.workspace_id", "mutation.name"],
        OperationCode::OperationWorktreeCreate
            => &["worktree.workspace_id", "worktree.repository_id", "worktree.name", "worktree.branch"],
        OperationCode::OperationWorktreeList
            => &["worktree_list.workspace_id", "worktree_list.cwd"],
        OperationCode::OperationWorktreeOpen
            => &["worktree.worktree_id", "worktree.workspace_id"],
        OperationCode::OperationWorktreeRemove
            => &["worktree.worktree_id"],
        OperationCode::OperationPortPublish
            => &["port.publish"],
        OperationCode::OperationPortUnpublish
            => &["port.listener_id"],
        OperationCode::OperationClipboardReadText
        | OperationCode::OperationClipboardReadMedia
        | OperationCode::OperationClipboardWriteText
        | OperationCode::OperationClipboardWriteMedia
        | OperationCode::OperationClipboardContentRequestText
        | OperationCode::OperationClipboardContentRequestMedia
            => &["clipboard.media_class", "clipboard.object_id", "clipboard.offer", "clipboard.workspace_id", "clipboard.pane_id", "clipboard.ownership_generation", "clipboard.target_attachment_id"],
        OperationCode::OperationUpdateStage
        | OperationCode::OperationUpdateActivateRequest
            => &["update.staged_object_id", "update.anti_rollback_sequence", "update.channel"],
        OperationCode::OperationSessionDelete
        | OperationCode::OperationSessionReset
        | OperationCode::OperationSessionStart
        | OperationCode::OperationSessionStop
            => &["mutation.target.session_id"],
    }
}

pub const fn operation_allowed_errors(operation: OperationCode) -> &'static [ErrorCode] {
    match operation {
        OperationCode::OperationUnspecified => &[],
        OperationCode::OperationAgentExplain
        | OperationCode::OperationAgentGet
        | OperationCode::OperationAgentList
        | OperationCode::OperationAgentRead
        | OperationCode::OperationAttentionList
        | OperationCode::OperationLayoutExport
        | OperationCode::OperationPaneCurrent
        | OperationCode::OperationPaneEdges
        | OperationCode::OperationPaneGet
        | OperationCode::OperationPaneLayout
        | OperationCode::OperationPaneList
        | OperationCode::OperationPaneNeighbor
        | OperationCode::OperationPaneProcessInfo
        | OperationCode::OperationPaneRead
        | OperationCode::OperationPaneTcpListeners
        | OperationCode::OperationPing
        | OperationCode::OperationPluginActionList
        | OperationCode::OperationPluginList
        | OperationCode::OperationPluginLogList
        | OperationCode::OperationSessionSnapshot
        | OperationCode::OperationTabGet
        | OperationCode::OperationTabList
        | OperationCode::OperationWorkspaceCandidates
        | OperationCode::OperationWorkspaceGet
        | OperationCode::OperationWorkspaceList
        | OperationCode::OperationWorkspaceResources
        | OperationCode::OperationWorktreeList
        | OperationCode::OperationPortList
        | OperationCode::OperationPortMappings
            => &[ErrorCode::Cancelled, ErrorCode::DeadlineExceeded, ErrorCode::PermissionDenied, ErrorCode::ResourceExhausted, ErrorCode::Internal, ErrorCode::Unavailable, ErrorCode::NotFound],
        OperationCode::OperationSessionList | OperationCode::OperationSessionCatalog =>
            &[ErrorCode::Cancelled, ErrorCode::DeadlineExceeded, ErrorCode::PermissionDenied, ErrorCode::ResourceExhausted, ErrorCode::Internal, ErrorCode::Unavailable],
        OperationCode::OperationAgentFocus
        | OperationCode::OperationAgentRename
        | OperationCode::OperationAgentSend
        | OperationCode::OperationAgentStart
        | OperationCode::OperationAttentionClear
        | OperationCode::OperationAttentionRaise
        | OperationCode::OperationBrowserOpen
        | OperationCode::OperationClientWindowTitleClear
        | OperationCode::OperationClientWindowTitleSet
        | OperationCode::OperationEventsSubscribe
        | OperationCode::OperationEventsWait
        | OperationCode::OperationIntegrationInstall
        | OperationCode::OperationIntegrationUninstall
        | OperationCode::OperationLayoutApply
        | OperationCode::OperationLayoutSetSplitRatio
        | OperationCode::OperationNotificationShow
        | OperationCode::OperationPaneClearAgentAuthority
        | OperationCode::OperationPaneClose
        | OperationCode::OperationPaneFocus
        | OperationCode::OperationPaneFocusDirection
        | OperationCode::OperationPaneMove
        | OperationCode::OperationPaneReleaseAgent
        | OperationCode::OperationPaneRename
        | OperationCode::OperationPaneReportAgent
        | OperationCode::OperationPaneReportAgentSession
        | OperationCode::OperationPaneReportMetadata
        | OperationCode::OperationPaneResize
        | OperationCode::OperationPaneSendInput
        | OperationCode::OperationPaneSendKeys
        | OperationCode::OperationPaneSendText
        | OperationCode::OperationPaneSplit
        | OperationCode::OperationPaneSwap
        | OperationCode::OperationPaneTcpListenerResolve
        | OperationCode::OperationPaneWaitForOutput
        | OperationCode::OperationPaneZoom
        | OperationCode::OperationPluginActionInvoke
        | OperationCode::OperationPluginDisable
        | OperationCode::OperationPluginEnable
        | OperationCode::OperationPluginLink
        | OperationCode::OperationPluginPaneClose
        | OperationCode::OperationPluginPaneFocus
        | OperationCode::OperationPluginPaneOpen
        | OperationCode::OperationPluginUnlink
        | OperationCode::OperationServerAgentManifests
        | OperationCode::OperationServerLiveHandoff
        | OperationCode::OperationServerReloadAgentManifests
        | OperationCode::OperationServerReloadConfig
        | OperationCode::OperationServerStop
        | OperationCode::OperationTabClose
        | OperationCode::OperationTabCreate
        | OperationCode::OperationTabFocus
        | OperationCode::OperationTabMove
        | OperationCode::OperationTabRename
        | OperationCode::OperationWorkspaceClose
        | OperationCode::OperationWorkspaceCollect
        | OperationCode::OperationWorkspaceCreate
        | OperationCode::OperationWorkspaceExtend
        | OperationCode::OperationWorkspaceFocus
        | OperationCode::OperationWorkspaceMove
        | OperationCode::OperationWorkspacePin
        | OperationCode::OperationWorkspaceRename
        | OperationCode::OperationWorkspaceStop
        | OperationCode::OperationWorkspaceUnpin
        | OperationCode::OperationWorktreeCreate
        | OperationCode::OperationWorktreeOpen
        | OperationCode::OperationWorktreeRemove
        | OperationCode::OperationPortPublish
        | OperationCode::OperationPortUnpublish
        | OperationCode::OperationClipboardReadText
        | OperationCode::OperationClipboardReadMedia
        | OperationCode::OperationClipboardWriteText
        | OperationCode::OperationClipboardWriteMedia
        | OperationCode::OperationClipboardContentRequestText
        | OperationCode::OperationClipboardContentRequestMedia
        | OperationCode::OperationSessionCreate
        | OperationCode::OperationSessionDelete
        | OperationCode::OperationSessionReset
        | OperationCode::OperationSessionStart
        | OperationCode::OperationSessionStop
            => &[ErrorCode::Cancelled, ErrorCode::DeadlineExceeded, ErrorCode::PermissionDenied, ErrorCode::ResourceExhausted, ErrorCode::Internal, ErrorCode::Unavailable, ErrorCode::InvalidArgument, ErrorCode::NotFound, ErrorCode::Conflict, ErrorCode::FailedPrecondition],
        OperationCode::OperationSessionInspect =>
            &[ErrorCode::Cancelled, ErrorCode::DeadlineExceeded, ErrorCode::PermissionDenied, ErrorCode::ResourceExhausted, ErrorCode::Internal, ErrorCode::Unavailable, ErrorCode::InvalidArgument, ErrorCode::NotFound],
        OperationCode::OperationUpdateStage
        | OperationCode::OperationUpdateActivateRequest
            => &[ErrorCode::Cancelled, ErrorCode::DeadlineExceeded, ErrorCode::PermissionDenied, ErrorCode::ResourceExhausted, ErrorCode::Internal, ErrorCode::Unavailable, ErrorCode::InvalidArgument, ErrorCode::NotFound, ErrorCode::Conflict, ErrorCode::FailedPrecondition, ErrorCode::Busy, ErrorCode::IntegrityFailed, ErrorCode::WrongTarget, ErrorCode::RollbackRejected],
        OperationCode::OperationLinkPeers
        | OperationCode::OperationLinkInspect
        | OperationCode::OperationLinkCapabilities
        | OperationCode::OperationLinkDomains
        | OperationCode::OperationLinkStreams
        | OperationCode::OperationLinkEvents
        | OperationCode::OperationLinkDoctor
            => &[ErrorCode::Cancelled, ErrorCode::DeadlineExceeded, ErrorCode::PermissionDenied, ErrorCode::ResourceExhausted, ErrorCode::Internal, ErrorCode::Unavailable],
    }
}

pub const fn operation_handoff(operation: OperationCode) -> HandoffPolicy {
    match operation {
        OperationCode::OperationUnspecified => HandoffPolicy::CompleteOrAbortBeforeTransfer,
        OperationCode::OperationAgentExplain
        | OperationCode::OperationAgentFocus
        | OperationCode::OperationAgentGet
        | OperationCode::OperationAgentList
        | OperationCode::OperationAgentRead
        | OperationCode::OperationAgentRename
        | OperationCode::OperationAgentSend
        | OperationCode::OperationAgentStart
        | OperationCode::OperationAttentionClear
        | OperationCode::OperationAttentionList
        | OperationCode::OperationAttentionRaise
        | OperationCode::OperationBrowserOpen
        | OperationCode::OperationClientWindowTitleClear
        | OperationCode::OperationClientWindowTitleSet
        | OperationCode::OperationEventsSubscribe
        | OperationCode::OperationEventsWait
        | OperationCode::OperationIntegrationInstall
        | OperationCode::OperationIntegrationUninstall
        | OperationCode::OperationLayoutApply
        | OperationCode::OperationLayoutExport
        | OperationCode::OperationLayoutSetSplitRatio
        | OperationCode::OperationNotificationShow
        | OperationCode::OperationPaneClearAgentAuthority
        | OperationCode::OperationPaneClose
        | OperationCode::OperationPaneCurrent
        | OperationCode::OperationPaneEdges
        | OperationCode::OperationPaneFocus
        | OperationCode::OperationPaneFocusDirection
        | OperationCode::OperationPaneGet
        | OperationCode::OperationPaneLayout
        | OperationCode::OperationPaneList
        | OperationCode::OperationPaneMove
        | OperationCode::OperationPaneNeighbor
        | OperationCode::OperationPaneProcessInfo
        | OperationCode::OperationPaneRead
        | OperationCode::OperationPaneReleaseAgent
        | OperationCode::OperationPaneRename
        | OperationCode::OperationPaneReportAgent
        | OperationCode::OperationPaneReportAgentSession
        | OperationCode::OperationPaneReportMetadata
        | OperationCode::OperationPaneResize
        | OperationCode::OperationPaneSendInput
        | OperationCode::OperationPaneSendKeys
        | OperationCode::OperationPaneSendText
        | OperationCode::OperationPaneSplit
        | OperationCode::OperationPaneSwap
        | OperationCode::OperationPaneTcpListenerResolve
        | OperationCode::OperationPaneTcpListeners
        | OperationCode::OperationPaneWaitForOutput
        | OperationCode::OperationPaneZoom
        | OperationCode::OperationPing
        | OperationCode::OperationPluginActionInvoke
        | OperationCode::OperationPluginActionList
        | OperationCode::OperationPluginDisable
        | OperationCode::OperationPluginEnable
        | OperationCode::OperationPluginLink
        | OperationCode::OperationPluginList
        | OperationCode::OperationPluginLogList
        | OperationCode::OperationPluginPaneClose
        | OperationCode::OperationPluginPaneFocus
        | OperationCode::OperationPluginPaneOpen
        | OperationCode::OperationPluginUnlink
        | OperationCode::OperationServerAgentManifests
        | OperationCode::OperationServerReloadAgentManifests
        | OperationCode::OperationServerReloadConfig
        | OperationCode::OperationServerStop
        | OperationCode::OperationSessionSnapshot
        | OperationCode::OperationTabClose
        | OperationCode::OperationTabCreate
        | OperationCode::OperationTabFocus
        | OperationCode::OperationTabGet
        | OperationCode::OperationTabList
        | OperationCode::OperationTabMove
        | OperationCode::OperationTabRename
        | OperationCode::OperationWorkspaceCandidates
        | OperationCode::OperationWorkspaceClose
        | OperationCode::OperationWorkspaceCollect
        | OperationCode::OperationWorkspaceCreate
        | OperationCode::OperationWorkspaceExtend
        | OperationCode::OperationWorkspaceFocus
        | OperationCode::OperationWorkspaceGet
        | OperationCode::OperationWorkspaceList
        | OperationCode::OperationWorkspaceMove
        | OperationCode::OperationWorkspacePin
        | OperationCode::OperationWorkspaceRename
        | OperationCode::OperationWorkspaceResources
        | OperationCode::OperationWorkspaceStop
        | OperationCode::OperationWorkspaceUnpin
        | OperationCode::OperationWorktreeCreate
        | OperationCode::OperationWorktreeList
        | OperationCode::OperationWorktreeOpen
        | OperationCode::OperationWorktreeRemove
        | OperationCode::OperationPortPublish
        | OperationCode::OperationPortUnpublish
        | OperationCode::OperationPortList
        | OperationCode::OperationPortMappings
        | OperationCode::OperationClipboardReadText
        | OperationCode::OperationClipboardReadMedia
        | OperationCode::OperationClipboardWriteText
        | OperationCode::OperationClipboardWriteMedia
        | OperationCode::OperationClipboardContentRequestText
        | OperationCode::OperationClipboardContentRequestMedia
        | OperationCode::OperationUpdateStage
        | OperationCode::OperationSessionCreate
        | OperationCode::OperationSessionDelete
        | OperationCode::OperationSessionReset
        | OperationCode::OperationSessionStart
        | OperationCode::OperationSessionStop
        | OperationCode::OperationLinkPeers
        | OperationCode::OperationLinkInspect
        | OperationCode::OperationLinkCapabilities
        | OperationCode::OperationLinkDomains
        | OperationCode::OperationLinkStreams
        | OperationCode::OperationLinkEvents
        | OperationCode::OperationLinkDoctor
        | OperationCode::OperationSessionList
        | OperationCode::OperationSessionCatalog
        | OperationCode::OperationSessionInspect
            => HandoffPolicy::CompleteOrAbortBeforeTransfer,
        OperationCode::OperationServerLiveHandoff
        | OperationCode::OperationUpdateActivateRequest
            => HandoffPolicy::Transfer,
    }
}
