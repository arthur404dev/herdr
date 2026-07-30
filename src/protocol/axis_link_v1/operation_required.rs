// Runtime semantic requirements layered on the ratified allowed-field masks.
pub const fn operation_required_fields(operation: OperationCode) -> RequiredFields {
    match api_operation_required_fields(operation) {
        Some(fields) => RequiredFields {
            all: fields,
            any: &[],
        },
        None => legacy_operation_required_fields(operation),
    }
}

const fn legacy_operation_required_fields(operation: OperationCode) -> RequiredFields {
    match operation {
        OperationCode::OperationUnspecified => RequiredFields::NONE,
        OperationCode::OperationAgentExplain => RequiredFields {
            all: &["agent_explain.target"],
            any: &[],
        },
        OperationCode::OperationAgentGet => RequiredFields {
            all: &["agent.agent_id"],
            any: &[],
        },
        OperationCode::OperationAgentFocus | OperationCode::OperationAgentRead => RequiredFields {
            all: &[],
            any: &["agent.agent_id", "agent.pane_id"],
        },
        OperationCode::OperationAgentList
        | OperationCode::OperationAttentionClear
        | OperationCode::OperationAttentionList
        | OperationCode::OperationAttentionRaise
        | OperationCode::OperationClientWindowTitleClear
        | OperationCode::OperationClientWindowTitleSet
        | OperationCode::OperationLayoutExport
        | OperationCode::OperationNotificationShow
        | OperationCode::OperationPaneCurrent
        | OperationCode::OperationPaneList
        | OperationCode::OperationPing
        | OperationCode::OperationPluginList
        | OperationCode::OperationPluginLogList
        | OperationCode::OperationServerAgentManifests
        | OperationCode::OperationServerLiveHandoff
        | OperationCode::OperationServerReloadAgentManifests
        | OperationCode::OperationServerReloadConfig
        | OperationCode::OperationServerStop
        | OperationCode::OperationTabList
        | OperationCode::OperationWorkspaceCandidates
        | OperationCode::OperationWorkspaceList
        | OperationCode::OperationWorktreeList
        | OperationCode::OperationPortList
        | OperationCode::OperationPortMappings
        | OperationCode::OperationReconnectNonceRequest
        | OperationCode::OperationSessionDefault
        | OperationCode::OperationLinkPeers
        | OperationCode::OperationLinkInspect
        | OperationCode::OperationLinkCapabilities
        | OperationCode::OperationLinkDomains
        | OperationCode::OperationLinkStreams
        | OperationCode::OperationLinkEvents
        | OperationCode::OperationLinkDoctor => RequiredFields { all: &[], any: &[] },
        OperationCode::OperationAgentRename => RequiredFields {
            all: &["agent.agent_id", "agent.name"],
            any: &[],
        },
        OperationCode::OperationAgentSend => RequiredFields {
            all: &["agent.text"],
            any: &["agent.agent_id", "agent.pane_id"],
        },
        OperationCode::OperationAgentStart => RequiredFields {
            all: &["agent.pane_id", "agent.name"],
            any: &[],
        },
        OperationCode::OperationBrowserOpen => RequiredFields {
            all: &[
                "browser.url",
                "browser.workspace_id",
                "browser.pane_id",
                "browser.ownership_generation",
                "browser.target_attachment_id",
            ],
            any: &[],
        },
        OperationCode::OperationEventsSubscribe => RequiredFields {
            all: &["event_subscription.domains"],
            any: &[],
        },
        OperationCode::OperationEventsWait => RequiredFields {
            all: &["event_subscription.wait"],
            any: &[],
        },
        OperationCode::OperationIntegrationInstall
        | OperationCode::OperationIntegrationUninstall => RequiredFields {
            all: &["integration.integration_id"],
            any: &[],
        },
        OperationCode::OperationLayoutApply => RequiredFields {
            all: &["layout.workspace_id", "layout.nodes"],
            any: &[],
        },
        OperationCode::OperationLayoutSetSplitRatio => RequiredFields {
            all: &["ratio.node_id", "ratio.ratio_basis_points"],
            any: &[],
        },
        OperationCode::OperationPaneClearAgentAuthority
        | OperationCode::OperationPaneFocus
        | OperationCode::OperationPaneReleaseAgent => RequiredFields {
            all: &["mutation.target.pane_id", "mutation.ownership_generation"],
            any: &[],
        },
        OperationCode::OperationPaneClose
        | OperationCode::OperationPaneReportAgent
        | OperationCode::OperationPaneReportAgentSession
        | OperationCode::OperationPaneReportMetadata
        | OperationCode::OperationPaneSwap
        | OperationCode::OperationPaneTcpListenerResolve
        | OperationCode::OperationPaneZoom => RequiredFields {
            all: &["mutation.target.pane_id"],
            any: &[],
        },
        OperationCode::OperationPaneEdges
        | OperationCode::OperationPaneGet
        | OperationCode::OperationPaneLayout
        | OperationCode::OperationPaneProcessInfo
        | OperationCode::OperationPaneRead
        | OperationCode::OperationPaneTcpListeners => RequiredFields {
            all: &["selector.pane_id"],
            any: &[],
        },
        OperationCode::OperationPaneNeighbor => RequiredFields {
            all: &["pane_neighbor.target.pane_id", "pane_neighbor.direction"],
            any: &[],
        },
        OperationCode::OperationPaneFocusDirection => RequiredFields {
            all: &[
                "pane_focus_direction.target.pane_id",
                "pane_focus_direction.direction",
            ],
            any: &[],
        },
        OperationCode::OperationPaneMove => RequiredFields {
            all: &["pane_move.pane_id"],
            any: &["pane_move.destination_tab_id", "pane_move.direction"],
        },
        OperationCode::OperationPaneRename => RequiredFields {
            all: &["mutation.target.pane_id", "mutation.name"],
            any: &[],
        },
        OperationCode::OperationPaneResize => RequiredFields {
            all: &[
                "pane_directional_resize.target.pane_id",
                "pane_directional_resize.direction",
            ],
            any: &[],
        },
        OperationCode::OperationPaneSendInput
        | OperationCode::OperationPaneSendKeys
        | OperationCode::OperationPaneSendText => RequiredFields {
            all: &["pane_input.pane_id", "pane_input.ownership_generation"],
            any: &["pane_input.raw_bytes", "pane_input.events"],
        },
        OperationCode::OperationPaneSplit => RequiredFields {
            all: &["pane_split.pane_id", "pane_split.direction"],
            any: &[],
        },
        OperationCode::OperationPaneWaitForOutput => RequiredFields {
            all: &["wait.target", "wait.pattern", "wait.timeout_ms"],
            any: &[],
        },
        OperationCode::OperationPluginActionInvoke => RequiredFields {
            all: &["plugin.plugin_id", "plugin.action_id"],
            any: &[],
        },
        OperationCode::OperationPluginActionList
        | OperationCode::OperationPluginDisable
        | OperationCode::OperationPluginEnable
        | OperationCode::OperationPluginLink
        | OperationCode::OperationPluginUnlink => RequiredFields {
            all: &["plugin.plugin_id"],
            any: &[],
        },
        OperationCode::OperationPluginPaneClose
        | OperationCode::OperationPluginPaneFocus
        | OperationCode::OperationPluginPaneOpen => RequiredFields {
            all: &["plugin.plugin_id", "plugin.pane_id"],
            any: &[],
        },
        OperationCode::OperationSessionSnapshot => RequiredFields {
            all: &["selector.session_id"],
            any: &[],
        },
        OperationCode::OperationTabClose | OperationCode::OperationTabFocus => RequiredFields {
            all: &["mutation.target.tab_id"],
            any: &[],
        },
        OperationCode::OperationTabCreate
        | OperationCode::OperationWorkspaceCreate
        | OperationCode::OperationSessionCreate => RequiredFields {
            all: &["mutation.name"],
            any: &[],
        },
        OperationCode::OperationTabGet => RequiredFields {
            all: &["selector.tab_id"],
            any: &[],
        },
        OperationCode::OperationTabMove => RequiredFields {
            all: &[
                "mutation.target.tab_id",
                "mutation.destination_id",
                "mutation.position",
            ],
            any: &[],
        },
        OperationCode::OperationTabRename => RequiredFields {
            all: &["mutation.target.tab_id", "mutation.name"],
            any: &[],
        },
        OperationCode::OperationWorkspaceClose
        | OperationCode::OperationWorkspaceCollect
        | OperationCode::OperationWorkspaceExtend
        | OperationCode::OperationWorkspaceFocus
        | OperationCode::OperationWorkspacePin
        | OperationCode::OperationWorkspaceStop
        | OperationCode::OperationWorkspaceUnpin => RequiredFields {
            all: &["mutation.target.workspace_id"],
            any: &[],
        },
        OperationCode::OperationWorkspaceGet | OperationCode::OperationWorkspaceResources => {
            RequiredFields {
                all: &["selector.workspace_id"],
                any: &[],
            }
        }
        OperationCode::OperationWorkspaceMove => RequiredFields {
            all: &[
                "mutation.target.workspace_id",
                "mutation.destination_id",
                "mutation.position",
            ],
            any: &[],
        },
        OperationCode::OperationWorkspaceRename => RequiredFields {
            all: &["mutation.target.workspace_id", "mutation.name"],
            any: &[],
        },
        OperationCode::OperationWorktreeCreate => RequiredFields {
            all: &[
                "worktree.workspace_id",
                "worktree.repository_id",
                "worktree.name",
                "worktree.branch",
            ],
            any: &[],
        },
        OperationCode::OperationWorktreeOpen | OperationCode::OperationWorktreeRemove => {
            RequiredFields {
                all: &["worktree.worktree_id"],
                any: &[],
            }
        }
        OperationCode::OperationPortPublish => RequiredFields {
            all: &["port.publish"],
            any: &[],
        },
        OperationCode::OperationPortUnpublish => RequiredFields {
            all: &["port.listener_id"],
            any: &[],
        },
        OperationCode::OperationClipboardReadText | OperationCode::OperationClipboardReadMedia => {
            RequiredFields {
                all: &[
                    "clipboard.media_class",
                    "clipboard.workspace_id",
                    "clipboard.pane_id",
                    "clipboard.ownership_generation",
                    "clipboard.target_attachment_id",
                ],
                any: &[],
            }
        }
        OperationCode::OperationClipboardWriteText
        | OperationCode::OperationClipboardWriteMedia
        | OperationCode::OperationClipboardContentRequestText
        | OperationCode::OperationClipboardContentRequestMedia => RequiredFields {
            all: &[
                "clipboard.media_class",
                "clipboard.workspace_id",
                "clipboard.pane_id",
                "clipboard.ownership_generation",
                "clipboard.target_attachment_id",
            ],
            any: &["clipboard.object_id", "clipboard.offer"],
        },
        OperationCode::OperationUpdateStage => RequiredFields {
            all: &["update.channel"],
            any: &[],
        },
        OperationCode::OperationUpdateActivateRequest => RequiredFields {
            all: &[
                "update.staged_object_id",
                "update.anti_rollback_sequence",
                "update.channel",
            ],
            any: &[],
        },
        OperationCode::OperationSessionDelete
        | OperationCode::OperationSessionRefresh
        | OperationCode::OperationSessionReset
        | OperationCode::OperationSessionStart
        | OperationCode::OperationSessionStop => RequiredFields {
            all: &["mutation.target.session_id"],
            any: &[],
        },
        OperationCode::OperationConnectionAdd => RequiredFields {
            all: &["connection.name", "connection.target"],
            any: &[],
        },
    }
}
