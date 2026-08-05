// Derived from proto/axis_link_v1_contract.json; do not edit by hand.
pub const fn api_operation_argument_fields(operation: OperationCode) -> Option<&'static [&'static str]> {
    Some(match operation {
        OperationCode::OperationAgentFocus => &["api.agent_focus"],
        OperationCode::OperationAgentGet => &["api.agent_get"],
        OperationCode::OperationAgentList => &["api.agent_list"],
        OperationCode::OperationAgentRead => &["api.agent_read"],
        OperationCode::OperationAgentRename => &["api.agent_rename"],
        OperationCode::OperationAgentSend => &["api.agent_send"],
        OperationCode::OperationAgentStart => &["api.agent_start"],
        OperationCode::OperationAttentionClear => &["api.attention_clear"],
        OperationCode::OperationAttentionList => &["api.attention_list"],
        OperationCode::OperationAttentionRaise => &["api.attention_raise"],
        OperationCode::OperationBrowserOpen => &["api.browser_open", "api.authority.workspace_id", "api.authority.pane_id", "api.authority.ownership_generation", "api.authority.target_attachment_id"],
        OperationCode::OperationClientWindowTitleClear => &["api.client_window_title_clear", "api.authority.workspace_id", "api.authority.pane_id", "api.authority.ownership_generation", "api.authority.target_attachment_id"],
        OperationCode::OperationClientWindowTitleSet => &["api.client_window_title_set", "api.authority.workspace_id", "api.authority.pane_id", "api.authority.ownership_generation", "api.authority.target_attachment_id"],
        OperationCode::OperationEventsSubscribe => &["api.events_subscribe"],
        OperationCode::OperationEventsWait => &["api.events_wait"],
        OperationCode::OperationIntegrationInstall => &["api.integration_install"],
        OperationCode::OperationIntegrationUninstall => &["api.integration_uninstall"],
        OperationCode::OperationLayoutApply => &["api.layout_apply"],
        OperationCode::OperationLayoutExport => &["api.layout_export"],
        OperationCode::OperationLayoutSetSplitRatio => &["api.layout_set_split_ratio"],
        OperationCode::OperationNotificationShow => &["api.notification_show", "api.authority.workspace_id", "api.authority.pane_id", "api.authority.ownership_generation", "api.authority.target_attachment_id"],
        OperationCode::OperationPaneClearAgentAuthority => &["api.pane_clear_agent_authority", "api.authority.pane_id", "api.authority.ownership_generation"],
        OperationCode::OperationPaneClose => &["api.pane_close"],
        OperationCode::OperationPaneCurrent => &["api.pane_current"],
        OperationCode::OperationPaneFocus => &["api.pane_focus", "api.authority.pane_id", "api.authority.ownership_generation"],
        OperationCode::OperationPaneGet => &["api.pane_get"],
        OperationCode::OperationPaneList => &["api.pane_list"],
        OperationCode::OperationPaneMove => &["api.pane_move"],
        OperationCode::OperationPaneProcessInfo => &["api.pane_process_info"],
        OperationCode::OperationPaneRead => &["api.pane_read"],
        OperationCode::OperationPaneReleaseAgent => &["api.pane_release_agent", "api.authority.pane_id", "api.authority.ownership_generation"],
        OperationCode::OperationPaneRename => &["api.pane_rename"],
        OperationCode::OperationPaneReportAgent => &["api.pane_report_agent"],
        OperationCode::OperationPaneReportAgentSession => &["api.pane_report_agent_session"],
        OperationCode::OperationPaneReportMetadata => &["api.pane_report_metadata"],
        OperationCode::OperationPaneSendInput => &["api.pane_send_input", "api.authority.pane_id", "api.authority.ownership_generation"],
        OperationCode::OperationPaneSendKeys => &["api.pane_send_keys", "api.authority.pane_id", "api.authority.ownership_generation"],
        OperationCode::OperationPaneSendText => &["api.pane_send_text", "api.authority.pane_id", "api.authority.ownership_generation"],
        OperationCode::OperationPaneSplit => &["api.pane_split"],
        OperationCode::OperationPaneSwap => &["api.pane_swap"],
        OperationCode::OperationPaneTcpListenerResolve => &["api.pane_tcp_listener_resolve"],
        OperationCode::OperationPaneTcpListeners => &["api.pane_tcp_listeners"],
        OperationCode::OperationPaneWaitForOutput => &["api.pane_wait_for_output"],
        OperationCode::OperationPaneZoom => &["api.pane_zoom"],
        OperationCode::OperationPing => &["api.ping"],
        OperationCode::OperationPluginActionInvoke => &["api.plugin_action_invoke"],
        OperationCode::OperationPluginActionList => &["api.plugin_action_list"],
        OperationCode::OperationPluginDisable => &["api.plugin_disable"],
        OperationCode::OperationPluginEnable => &["api.plugin_enable"],
        OperationCode::OperationPluginLink => &["api.plugin_link"],
        OperationCode::OperationPluginList => &["api.plugin_list"],
        OperationCode::OperationPluginLogList => &["api.plugin_log_list"],
        OperationCode::OperationPluginPaneClose => &["api.plugin_pane_close"],
        OperationCode::OperationPluginPaneFocus => &["api.plugin_pane_focus"],
        OperationCode::OperationPluginPaneOpen => &["api.plugin_pane_open"],
        OperationCode::OperationPluginUnlink => &["api.plugin_unlink"],
        OperationCode::OperationServerAgentManifests => &["api.server_agent_manifests"],
        OperationCode::OperationServerLiveHandoff => &["api.server_live_handoff"],
        OperationCode::OperationServerReloadAgentManifests => &["api.server_reload_agent_manifests"],
        OperationCode::OperationServerReloadConfig => &["api.server_reload_config"],
        OperationCode::OperationServerStop => &["api.server_stop"],
        OperationCode::OperationSessionSnapshot => &["api.session_snapshot"],
        OperationCode::OperationTabClose => &["api.tab_close"],
        OperationCode::OperationTabCreate => &["api.tab_create"],
        OperationCode::OperationTabFocus => &["api.tab_focus"],
        OperationCode::OperationTabGet => &["api.tab_get"],
        OperationCode::OperationTabList => &["api.tab_list"],
        OperationCode::OperationTabMove => &["api.tab_move"],
        OperationCode::OperationTabRename => &["api.tab_rename"],
        OperationCode::OperationWorkspaceClose => &["api.workspace_close"],
        OperationCode::OperationWorkspaceCollect => &["api.workspace_collect"],
        OperationCode::OperationWorkspaceCreate => &["api.workspace_create"],
        OperationCode::OperationWorkspaceExtend => &["api.workspace_extend"],
        OperationCode::OperationWorkspaceFocus => &["api.workspace_focus"],
        OperationCode::OperationWorkspaceGet => &["api.workspace_get"],
        OperationCode::OperationWorkspaceList => &["api.workspace_list"],
        OperationCode::OperationWorkspaceMove => &["api.workspace_move"],
        OperationCode::OperationWorkspacePin => &["api.workspace_pin"],
        OperationCode::OperationWorkspaceRename => &["api.workspace_rename"],
        OperationCode::OperationWorkspaceStop => &["api.workspace_stop"],
        OperationCode::OperationWorkspaceUnpin => &["api.workspace_unpin"],
        OperationCode::OperationWorktreeCreate => &["api.worktree_create"],
        OperationCode::OperationWorktreeOpen => &["api.worktree_open"],
        OperationCode::OperationWorktreeRemove => &["api.worktree_remove"],
        _ => return None,
    })
}

pub const fn api_operation_required_fields(operation: OperationCode) -> Option<&'static [&'static str]> {
    Some(match operation {
        OperationCode::OperationAgentFocus => &["api.agent_focus"],
        OperationCode::OperationAgentGet => &["api.agent_get"],
        OperationCode::OperationAgentList => &["api.agent_list"],
        OperationCode::OperationAgentRead => &["api.agent_read"],
        OperationCode::OperationAgentRename => &["api.agent_rename"],
        OperationCode::OperationAgentSend => &["api.agent_send"],
        OperationCode::OperationAgentStart => &["api.agent_start"],
        OperationCode::OperationAttentionClear => &["api.attention_clear"],
        OperationCode::OperationAttentionList => &["api.attention_list"],
        OperationCode::OperationAttentionRaise => &["api.attention_raise"],
        OperationCode::OperationBrowserOpen => &["api.browser_open", "api.authority.workspace_id", "api.authority.pane_id", "api.authority.ownership_generation", "api.authority.target_attachment_id"],
        OperationCode::OperationClientWindowTitleClear => &["api.client_window_title_clear", "api.authority.workspace_id", "api.authority.pane_id", "api.authority.ownership_generation", "api.authority.target_attachment_id"],
        OperationCode::OperationClientWindowTitleSet => &["api.client_window_title_set", "api.authority.workspace_id", "api.authority.pane_id", "api.authority.ownership_generation", "api.authority.target_attachment_id"],
        OperationCode::OperationEventsSubscribe => &["api.events_subscribe"],
        OperationCode::OperationEventsWait => &["api.events_wait"],
        OperationCode::OperationIntegrationInstall => &["api.integration_install"],
        OperationCode::OperationIntegrationUninstall => &["api.integration_uninstall"],
        OperationCode::OperationLayoutApply => &["api.layout_apply"],
        OperationCode::OperationLayoutExport => &["api.layout_export"],
        OperationCode::OperationLayoutSetSplitRatio => &["api.layout_set_split_ratio"],
        OperationCode::OperationNotificationShow => &["api.notification_show", "api.authority.workspace_id", "api.authority.pane_id", "api.authority.ownership_generation", "api.authority.target_attachment_id"],
        OperationCode::OperationPaneClearAgentAuthority => &["api.pane_clear_agent_authority", "api.authority.pane_id", "api.authority.ownership_generation"],
        OperationCode::OperationPaneClose => &["api.pane_close"],
        OperationCode::OperationPaneCurrent => &["api.pane_current"],
        OperationCode::OperationPaneFocus => &["api.pane_focus", "api.authority.pane_id", "api.authority.ownership_generation"],
        OperationCode::OperationPaneGet => &["api.pane_get"],
        OperationCode::OperationPaneList => &["api.pane_list"],
        OperationCode::OperationPaneMove => &["api.pane_move"],
        OperationCode::OperationPaneProcessInfo => &["api.pane_process_info"],
        OperationCode::OperationPaneRead => &["api.pane_read"],
        OperationCode::OperationPaneReleaseAgent => &["api.pane_release_agent", "api.authority.pane_id", "api.authority.ownership_generation"],
        OperationCode::OperationPaneRename => &["api.pane_rename"],
        OperationCode::OperationPaneReportAgent => &["api.pane_report_agent"],
        OperationCode::OperationPaneReportAgentSession => &["api.pane_report_agent_session"],
        OperationCode::OperationPaneReportMetadata => &["api.pane_report_metadata"],
        OperationCode::OperationPaneSendInput => &["api.pane_send_input", "api.authority.pane_id", "api.authority.ownership_generation"],
        OperationCode::OperationPaneSendKeys => &["api.pane_send_keys", "api.authority.pane_id", "api.authority.ownership_generation"],
        OperationCode::OperationPaneSendText => &["api.pane_send_text", "api.authority.pane_id", "api.authority.ownership_generation"],
        OperationCode::OperationPaneSplit => &["api.pane_split"],
        OperationCode::OperationPaneSwap => &["api.pane_swap"],
        OperationCode::OperationPaneTcpListenerResolve => &["api.pane_tcp_listener_resolve"],
        OperationCode::OperationPaneTcpListeners => &["api.pane_tcp_listeners"],
        OperationCode::OperationPaneWaitForOutput => &["api.pane_wait_for_output"],
        OperationCode::OperationPaneZoom => &["api.pane_zoom"],
        OperationCode::OperationPing => &["api.ping"],
        OperationCode::OperationPluginActionInvoke => &["api.plugin_action_invoke"],
        OperationCode::OperationPluginActionList => &["api.plugin_action_list"],
        OperationCode::OperationPluginDisable => &["api.plugin_disable"],
        OperationCode::OperationPluginEnable => &["api.plugin_enable"],
        OperationCode::OperationPluginLink => &["api.plugin_link"],
        OperationCode::OperationPluginList => &["api.plugin_list"],
        OperationCode::OperationPluginLogList => &["api.plugin_log_list"],
        OperationCode::OperationPluginPaneClose => &["api.plugin_pane_close"],
        OperationCode::OperationPluginPaneFocus => &["api.plugin_pane_focus"],
        OperationCode::OperationPluginPaneOpen => &["api.plugin_pane_open"],
        OperationCode::OperationPluginUnlink => &["api.plugin_unlink"],
        OperationCode::OperationServerAgentManifests => &["api.server_agent_manifests"],
        OperationCode::OperationServerLiveHandoff => &["api.server_live_handoff"],
        OperationCode::OperationServerReloadAgentManifests => &["api.server_reload_agent_manifests"],
        OperationCode::OperationServerReloadConfig => &["api.server_reload_config"],
        OperationCode::OperationServerStop => &["api.server_stop"],
        OperationCode::OperationSessionSnapshot => &["api.session_snapshot"],
        OperationCode::OperationTabClose => &["api.tab_close"],
        OperationCode::OperationTabCreate => &["api.tab_create"],
        OperationCode::OperationTabFocus => &["api.tab_focus"],
        OperationCode::OperationTabGet => &["api.tab_get"],
        OperationCode::OperationTabList => &["api.tab_list"],
        OperationCode::OperationTabMove => &["api.tab_move"],
        OperationCode::OperationTabRename => &["api.tab_rename"],
        OperationCode::OperationWorkspaceClose => &["api.workspace_close"],
        OperationCode::OperationWorkspaceCollect => &["api.workspace_collect"],
        OperationCode::OperationWorkspaceCreate => &["api.workspace_create"],
        OperationCode::OperationWorkspaceExtend => &["api.workspace_extend"],
        OperationCode::OperationWorkspaceFocus => &["api.workspace_focus"],
        OperationCode::OperationWorkspaceGet => &["api.workspace_get"],
        OperationCode::OperationWorkspaceList => &["api.workspace_list"],
        OperationCode::OperationWorkspaceMove => &["api.workspace_move"],
        OperationCode::OperationWorkspacePin => &["api.workspace_pin"],
        OperationCode::OperationWorkspaceRename => &["api.workspace_rename"],
        OperationCode::OperationWorkspaceStop => &["api.workspace_stop"],
        OperationCode::OperationWorkspaceUnpin => &["api.workspace_unpin"],
        OperationCode::OperationWorktreeCreate => &["api.worktree_create"],
        OperationCode::OperationWorktreeOpen => &["api.worktree_open"],
        OperationCode::OperationWorktreeRemove => &["api.worktree_remove"],
        _ => return None,
    })
}

pub fn default_api_arguments(operation: OperationCode) -> generated::ApiOperationArguments {
    use generated::api_operation_arguments::Value;
    generated::ApiOperationArguments {
        value: Some(match operation {
            OperationCode::OperationAgentFocus => Value::AgentFocus(Default::default()),
            OperationCode::OperationAgentGet => Value::AgentGet(Default::default()),
            OperationCode::OperationAgentList => Value::AgentList(Default::default()),
            OperationCode::OperationAgentRead => Value::AgentRead(Default::default()),
            OperationCode::OperationAgentRename => Value::AgentRename(Default::default()),
            OperationCode::OperationAgentSend => Value::AgentSend(Default::default()),
            OperationCode::OperationAgentStart => Value::AgentStart(Default::default()),
            OperationCode::OperationAttentionClear => Value::AttentionClear(Default::default()),
            OperationCode::OperationAttentionList => Value::AttentionList(Default::default()),
            OperationCode::OperationAttentionRaise => Value::AttentionRaise(Default::default()),
            OperationCode::OperationBrowserOpen => Value::BrowserOpen(Default::default()),
            OperationCode::OperationClientWindowTitleClear => Value::ClientWindowTitleClear(Default::default()),
            OperationCode::OperationClientWindowTitleSet => Value::ClientWindowTitleSet(Default::default()),
            OperationCode::OperationEventsSubscribe => Value::EventsSubscribe(Default::default()),
            OperationCode::OperationEventsWait => Value::EventsWait(Default::default()),
            OperationCode::OperationIntegrationInstall => Value::IntegrationInstall(Default::default()),
            OperationCode::OperationIntegrationUninstall => Value::IntegrationUninstall(Default::default()),
            OperationCode::OperationLayoutApply => Value::LayoutApply(Default::default()),
            OperationCode::OperationLayoutExport => Value::LayoutExport(Default::default()),
            OperationCode::OperationLayoutSetSplitRatio => Value::LayoutSetSplitRatio(Default::default()),
            OperationCode::OperationNotificationShow => Value::NotificationShow(Default::default()),
            OperationCode::OperationPaneClearAgentAuthority => Value::PaneClearAgentAuthority(Default::default()),
            OperationCode::OperationPaneClose => Value::PaneClose(Default::default()),
            OperationCode::OperationPaneCurrent => Value::PaneCurrent(Default::default()),
            OperationCode::OperationPaneFocus => Value::PaneFocus(Default::default()),
            OperationCode::OperationPaneGet => Value::PaneGet(Default::default()),
            OperationCode::OperationPaneList => Value::PaneList(Default::default()),
            OperationCode::OperationPaneMove => Value::PaneMove(Default::default()),
            OperationCode::OperationPaneProcessInfo => Value::PaneProcessInfo(Default::default()),
            OperationCode::OperationPaneRead => Value::PaneRead(Default::default()),
            OperationCode::OperationPaneReleaseAgent => Value::PaneReleaseAgent(Default::default()),
            OperationCode::OperationPaneRename => Value::PaneRename(Default::default()),
            OperationCode::OperationPaneReportAgent => Value::PaneReportAgent(Default::default()),
            OperationCode::OperationPaneReportAgentSession => Value::PaneReportAgentSession(Default::default()),
            OperationCode::OperationPaneReportMetadata => Value::PaneReportMetadata(Default::default()),
            OperationCode::OperationPaneSendInput => Value::PaneSendInput(Default::default()),
            OperationCode::OperationPaneSendKeys => Value::PaneSendKeys(Default::default()),
            OperationCode::OperationPaneSendText => Value::PaneSendText(Default::default()),
            OperationCode::OperationPaneSplit => Value::PaneSplit(Default::default()),
            OperationCode::OperationPaneSwap => Value::PaneSwap(Default::default()),
            OperationCode::OperationPaneTcpListenerResolve => Value::PaneTcpListenerResolve(Default::default()),
            OperationCode::OperationPaneTcpListeners => Value::PaneTcpListeners(Default::default()),
            OperationCode::OperationPaneWaitForOutput => Value::PaneWaitForOutput(Default::default()),
            OperationCode::OperationPaneZoom => Value::PaneZoom(Default::default()),
            OperationCode::OperationPing => Value::Ping(Default::default()),
            OperationCode::OperationPluginActionInvoke => Value::PluginActionInvoke(Default::default()),
            OperationCode::OperationPluginActionList => Value::PluginActionList(Default::default()),
            OperationCode::OperationPluginDisable => Value::PluginDisable(Default::default()),
            OperationCode::OperationPluginEnable => Value::PluginEnable(Default::default()),
            OperationCode::OperationPluginLink => Value::PluginLink(Default::default()),
            OperationCode::OperationPluginList => Value::PluginList(Default::default()),
            OperationCode::OperationPluginLogList => Value::PluginLogList(Default::default()),
            OperationCode::OperationPluginPaneClose => Value::PluginPaneClose(Default::default()),
            OperationCode::OperationPluginPaneFocus => Value::PluginPaneFocus(Default::default()),
            OperationCode::OperationPluginPaneOpen => Value::PluginPaneOpen(Default::default()),
            OperationCode::OperationPluginUnlink => Value::PluginUnlink(Default::default()),
            OperationCode::OperationServerAgentManifests => Value::ServerAgentManifests(Default::default()),
            OperationCode::OperationServerLiveHandoff => Value::ServerLiveHandoff(Default::default()),
            OperationCode::OperationServerReloadAgentManifests => Value::ServerReloadAgentManifests(Default::default()),
            OperationCode::OperationServerReloadConfig => Value::ServerReloadConfig(Default::default()),
            OperationCode::OperationServerStop => Value::ServerStop(Default::default()),
            OperationCode::OperationSessionSnapshot => Value::SessionSnapshot(Default::default()),
            OperationCode::OperationTabClose => Value::TabClose(Default::default()),
            OperationCode::OperationTabCreate => Value::TabCreate(Default::default()),
            OperationCode::OperationTabFocus => Value::TabFocus(Default::default()),
            OperationCode::OperationTabGet => Value::TabGet(Default::default()),
            OperationCode::OperationTabList => Value::TabList(Default::default()),
            OperationCode::OperationTabMove => Value::TabMove(Default::default()),
            OperationCode::OperationTabRename => Value::TabRename(Default::default()),
            OperationCode::OperationWorkspaceClose => Value::WorkspaceClose(Default::default()),
            OperationCode::OperationWorkspaceCollect => Value::WorkspaceCollect(Default::default()),
            OperationCode::OperationWorkspaceCreate => Value::WorkspaceCreate(Default::default()),
            OperationCode::OperationWorkspaceExtend => Value::WorkspaceExtend(Default::default()),
            OperationCode::OperationWorkspaceFocus => Value::WorkspaceFocus(Default::default()),
            OperationCode::OperationWorkspaceGet => Value::WorkspaceGet(Default::default()),
            OperationCode::OperationWorkspaceList => Value::WorkspaceList(Default::default()),
            OperationCode::OperationWorkspaceMove => Value::WorkspaceMove(Default::default()),
            OperationCode::OperationWorkspacePin => Value::WorkspacePin(Default::default()),
            OperationCode::OperationWorkspaceRename => Value::WorkspaceRename(Default::default()),
            OperationCode::OperationWorkspaceStop => Value::WorkspaceStop(Default::default()),
            OperationCode::OperationWorkspaceUnpin => Value::WorkspaceUnpin(Default::default()),
            OperationCode::OperationWorktreeCreate => Value::WorktreeCreate(Default::default()),
            OperationCode::OperationWorktreeOpen => Value::WorktreeOpen(Default::default()),
            OperationCode::OperationWorktreeRemove => Value::WorktreeRemove(Default::default()),
            _ => unreachable!("operation does not use ApiOperationArguments"),
        }),
        authority: None,
    }
}

pub fn default_api_result(operation: OperationCode) -> generated::ApiOperationResult {
    use generated::api_operation_result::Value;
    generated::ApiOperationResult {
        value: Some(match operation {
            OperationCode::OperationAgentFocus => Value::AgentInfo(Default::default()),
            OperationCode::OperationAgentGet => Value::AgentInfo(Default::default()),
            OperationCode::OperationAgentList => Value::AgentList(Default::default()),
            OperationCode::OperationAgentRead => Value::PaneRead(Default::default()),
            OperationCode::OperationAgentRename => Value::AgentInfo(Default::default()),
            OperationCode::OperationAgentSend => Value::Ok(Default::default()),
            OperationCode::OperationAgentStart => Value::AgentStarted(Default::default()),
            OperationCode::OperationAttentionClear => Value::AttentionCleared(Default::default()),
            OperationCode::OperationAttentionList => Value::AttentionList(Default::default()),
            OperationCode::OperationAttentionRaise => Value::AttentionRaised(Default::default()),
            OperationCode::OperationBrowserOpen => Value::Ok(Default::default()),
            OperationCode::OperationClientWindowTitleClear => Value::ClientWindowTitle(Default::default()),
            OperationCode::OperationClientWindowTitleSet => Value::ClientWindowTitle(Default::default()),
            OperationCode::OperationEventsSubscribe => Value::SubscriptionStarted(Default::default()),
            OperationCode::OperationEventsWait => Value::WaitMatched(Default::default()),
            OperationCode::OperationIntegrationInstall => Value::IntegrationInstall(Default::default()),
            OperationCode::OperationIntegrationUninstall => Value::IntegrationUninstall(Default::default()),
            OperationCode::OperationLayoutApply => Value::LayoutApply(Default::default()),
            OperationCode::OperationLayoutExport => Value::LayoutExport(Default::default()),
            OperationCode::OperationLayoutSetSplitRatio => Value::LayoutSplitRatioSet(Default::default()),
            OperationCode::OperationNotificationShow => Value::NotificationShow(Default::default()),
            OperationCode::OperationPaneClearAgentAuthority => Value::Ok(Default::default()),
            OperationCode::OperationPaneClose => Value::Ok(Default::default()),
            OperationCode::OperationPaneCurrent => Value::PaneCurrent(Default::default()),
            OperationCode::OperationPaneFocus => Value::PaneInfo(Default::default()),
            OperationCode::OperationPaneGet => Value::PaneInfo(Default::default()),
            OperationCode::OperationPaneList => Value::PaneList(Default::default()),
            OperationCode::OperationPaneMove => Value::PaneMove(Default::default()),
            OperationCode::OperationPaneProcessInfo => Value::PaneProcessInfo(Default::default()),
            OperationCode::OperationPaneRead => Value::PaneRead(Default::default()),
            OperationCode::OperationPaneReleaseAgent => Value::Ok(Default::default()),
            OperationCode::OperationPaneRename => Value::PaneInfo(Default::default()),
            OperationCode::OperationPaneReportAgent => Value::Ok(Default::default()),
            OperationCode::OperationPaneReportAgentSession => Value::Ok(Default::default()),
            OperationCode::OperationPaneReportMetadata => Value::Ok(Default::default()),
            OperationCode::OperationPaneSendInput => Value::Ok(Default::default()),
            OperationCode::OperationPaneSendKeys => Value::Ok(Default::default()),
            OperationCode::OperationPaneSendText => Value::Ok(Default::default()),
            OperationCode::OperationPaneSplit => Value::PaneInfo(Default::default()),
            OperationCode::OperationPaneSwap => Value::PaneSwap(Default::default()),
            OperationCode::OperationPaneTcpListenerResolve => Value::PaneTcpListenerResolved(Default::default()),
            OperationCode::OperationPaneTcpListeners => Value::PaneTcpListeners(Default::default()),
            OperationCode::OperationPaneWaitForOutput => Value::OutputMatched(Default::default()),
            OperationCode::OperationPaneZoom => Value::PaneZoom(Default::default()),
            OperationCode::OperationPing => Value::Pong(Default::default()),
            OperationCode::OperationPluginActionInvoke => Value::PluginActionInvoked(Default::default()),
            OperationCode::OperationPluginActionList => Value::PluginActionList(Default::default()),
            OperationCode::OperationPluginDisable => Value::PluginDisabled(Default::default()),
            OperationCode::OperationPluginEnable => Value::PluginEnabled(Default::default()),
            OperationCode::OperationPluginLink => Value::PluginLinked(Default::default()),
            OperationCode::OperationPluginList => Value::PluginList(Default::default()),
            OperationCode::OperationPluginLogList => Value::PluginLogList(Default::default()),
            OperationCode::OperationPluginPaneClose => Value::PluginPaneClosed(Default::default()),
            OperationCode::OperationPluginPaneFocus => Value::PluginPaneFocused(Default::default()),
            OperationCode::OperationPluginPaneOpen => Value::PluginPaneOpened(Default::default()),
            OperationCode::OperationPluginUnlink => Value::PluginUnlinked(Default::default()),
            OperationCode::OperationServerAgentManifests => Value::AgentManifestStatus(Default::default()),
            OperationCode::OperationServerLiveHandoff => Value::Ok(Default::default()),
            OperationCode::OperationServerReloadAgentManifests => Value::AgentManifestReload(Default::default()),
            OperationCode::OperationServerReloadConfig => Value::ConfigReload(Default::default()),
            OperationCode::OperationServerStop => Value::Ok(Default::default()),
            OperationCode::OperationSessionSnapshot => Value::SessionSnapshot(Default::default()),
            OperationCode::OperationTabClose => Value::Ok(Default::default()),
            OperationCode::OperationTabCreate => Value::TabCreated(Default::default()),
            OperationCode::OperationTabFocus => Value::TabInfo(Default::default()),
            OperationCode::OperationTabGet => Value::TabInfo(Default::default()),
            OperationCode::OperationTabList => Value::TabList(Default::default()),
            OperationCode::OperationTabMove => Value::TabList(Default::default()),
            OperationCode::OperationTabRename => Value::TabInfo(Default::default()),
            OperationCode::OperationWorkspaceClose => Value::Ok(Default::default()),
            OperationCode::OperationWorkspaceCollect => Value::Ok(Default::default()),
            OperationCode::OperationWorkspaceCreate => Value::WorkspaceCreated(Default::default()),
            OperationCode::OperationWorkspaceExtend => Value::WorkspaceResources(Default::default()),
            OperationCode::OperationWorkspaceFocus => Value::WorkspaceInfo(Default::default()),
            OperationCode::OperationWorkspaceGet => Value::WorkspaceInfo(Default::default()),
            OperationCode::OperationWorkspaceList => Value::WorkspaceList(Default::default()),
            OperationCode::OperationWorkspaceMove => Value::WorkspaceList(Default::default()),
            OperationCode::OperationWorkspacePin => Value::WorkspaceResources(Default::default()),
            OperationCode::OperationWorkspaceRename => Value::WorkspaceInfo(Default::default()),
            OperationCode::OperationWorkspaceStop => Value::Ok(Default::default()),
            OperationCode::OperationWorkspaceUnpin => Value::WorkspaceResources(Default::default()),
            OperationCode::OperationWorktreeCreate => Value::WorktreeCreated(Default::default()),
            OperationCode::OperationWorktreeOpen => Value::WorktreeOpened(Default::default()),
            OperationCode::OperationWorktreeRemove => Value::WorktreeRemoved(Default::default()),
            _ => unreachable!("operation does not use ApiOperationResult"),
        }),
    }
}

pub fn api_argument_fields(arguments: &generated::ApiOperationArguments) -> Vec<&'static str> {
    use generated::api_operation_arguments::Value;
    let mut fields = Vec::new();
    if let Some(value) = arguments.value.as_ref() {
        fields.push(match value {
            Value::AgentFocus(_) => "api.agent_focus",
            Value::AgentGet(_) => "api.agent_get",
            Value::AgentList(_) => "api.agent_list",
            Value::AgentRead(_) => "api.agent_read",
            Value::AgentRename(_) => "api.agent_rename",
            Value::AgentSend(_) => "api.agent_send",
            Value::AgentStart(_) => "api.agent_start",
            Value::AttentionClear(_) => "api.attention_clear",
            Value::AttentionList(_) => "api.attention_list",
            Value::AttentionRaise(_) => "api.attention_raise",
            Value::BrowserOpen(_) => "api.browser_open",
            Value::ClientWindowTitleClear(_) => "api.client_window_title_clear",
            Value::ClientWindowTitleSet(_) => "api.client_window_title_set",
            Value::EventsSubscribe(_) => "api.events_subscribe",
            Value::EventsWait(_) => "api.events_wait",
            Value::IntegrationInstall(_) => "api.integration_install",
            Value::IntegrationUninstall(_) => "api.integration_uninstall",
            Value::LayoutApply(_) => "api.layout_apply",
            Value::LayoutExport(_) => "api.layout_export",
            Value::LayoutSetSplitRatio(_) => "api.layout_set_split_ratio",
            Value::NotificationShow(_) => "api.notification_show",
            Value::PaneClearAgentAuthority(_) => "api.pane_clear_agent_authority",
            Value::PaneClose(_) => "api.pane_close",
            Value::PaneCurrent(_) => "api.pane_current",
            Value::PaneFocus(_) => "api.pane_focus",
            Value::PaneGet(_) => "api.pane_get",
            Value::PaneList(_) => "api.pane_list",
            Value::PaneMove(_) => "api.pane_move",
            Value::PaneProcessInfo(_) => "api.pane_process_info",
            Value::PaneRead(_) => "api.pane_read",
            Value::PaneReleaseAgent(_) => "api.pane_release_agent",
            Value::PaneRename(_) => "api.pane_rename",
            Value::PaneReportAgent(_) => "api.pane_report_agent",
            Value::PaneReportAgentSession(_) => "api.pane_report_agent_session",
            Value::PaneReportMetadata(_) => "api.pane_report_metadata",
            Value::PaneSendInput(_) => "api.pane_send_input",
            Value::PaneSendKeys(_) => "api.pane_send_keys",
            Value::PaneSendText(_) => "api.pane_send_text",
            Value::PaneSplit(_) => "api.pane_split",
            Value::PaneSwap(_) => "api.pane_swap",
            Value::PaneTcpListenerResolve(_) => "api.pane_tcp_listener_resolve",
            Value::PaneTcpListeners(_) => "api.pane_tcp_listeners",
            Value::PaneWaitForOutput(_) => "api.pane_wait_for_output",
            Value::PaneZoom(_) => "api.pane_zoom",
            Value::Ping(_) => "api.ping",
            Value::PluginActionInvoke(_) => "api.plugin_action_invoke",
            Value::PluginActionList(_) => "api.plugin_action_list",
            Value::PluginDisable(_) => "api.plugin_disable",
            Value::PluginEnable(_) => "api.plugin_enable",
            Value::PluginLink(_) => "api.plugin_link",
            Value::PluginList(_) => "api.plugin_list",
            Value::PluginLogList(_) => "api.plugin_log_list",
            Value::PluginPaneClose(_) => "api.plugin_pane_close",
            Value::PluginPaneFocus(_) => "api.plugin_pane_focus",
            Value::PluginPaneOpen(_) => "api.plugin_pane_open",
            Value::PluginUnlink(_) => "api.plugin_unlink",
            Value::ServerAgentManifests(_) => "api.server_agent_manifests",
            Value::ServerLiveHandoff(_) => "api.server_live_handoff",
            Value::ServerReloadAgentManifests(_) => "api.server_reload_agent_manifests",
            Value::ServerReloadConfig(_) => "api.server_reload_config",
            Value::ServerStop(_) => "api.server_stop",
            Value::SessionSnapshot(_) => "api.session_snapshot",
            Value::TabClose(_) => "api.tab_close",
            Value::TabCreate(_) => "api.tab_create",
            Value::TabFocus(_) => "api.tab_focus",
            Value::TabGet(_) => "api.tab_get",
            Value::TabList(_) => "api.tab_list",
            Value::TabMove(_) => "api.tab_move",
            Value::TabRename(_) => "api.tab_rename",
            Value::WorkspaceClose(_) => "api.workspace_close",
            Value::WorkspaceCollect(_) => "api.workspace_collect",
            Value::WorkspaceCreate(_) => "api.workspace_create",
            Value::WorkspaceExtend(_) => "api.workspace_extend",
            Value::WorkspaceFocus(_) => "api.workspace_focus",
            Value::WorkspaceGet(_) => "api.workspace_get",
            Value::WorkspaceList(_) => "api.workspace_list",
            Value::WorkspaceMove(_) => "api.workspace_move",
            Value::WorkspacePin(_) => "api.workspace_pin",
            Value::WorkspaceRename(_) => "api.workspace_rename",
            Value::WorkspaceStop(_) => "api.workspace_stop",
            Value::WorkspaceUnpin(_) => "api.workspace_unpin",
            Value::WorktreeCreate(_) => "api.worktree_create",
            Value::WorktreeOpen(_) => "api.worktree_open",
            Value::WorktreeRemove(_) => "api.worktree_remove",
        });
    }
    if let Some(authority) = arguments.authority.as_ref() {
        if authority.workspace_id.is_some() { fields.push("api.authority.workspace_id"); }
        if authority.tab_id.is_some() { fields.push("api.authority.tab_id"); }
        if authority.pane_id.is_some() { fields.push("api.authority.pane_id"); }
        if authority.ownership_generation.is_some() { fields.push("api.authority.ownership_generation"); }
        if authority.target_attachment_id.is_some() { fields.push("api.authority.target_attachment_id"); }
    }
    fields
}

pub fn api_arguments_match_operation(operation: OperationCode, arguments: &generated::ApiOperationArguments) -> bool {
    use generated::api_operation_arguments::Value;
    matches!((operation, arguments.value.as_ref()),
        (OperationCode::OperationAgentFocus, Some(Value::AgentFocus(_)))
        | (OperationCode::OperationAgentGet, Some(Value::AgentGet(_)))
        | (OperationCode::OperationAgentList, Some(Value::AgentList(_)))
        | (OperationCode::OperationAgentRead, Some(Value::AgentRead(_)))
        | (OperationCode::OperationAgentRename, Some(Value::AgentRename(_)))
        | (OperationCode::OperationAgentSend, Some(Value::AgentSend(_)))
        | (OperationCode::OperationAgentStart, Some(Value::AgentStart(_)))
        | (OperationCode::OperationAttentionClear, Some(Value::AttentionClear(_)))
        | (OperationCode::OperationAttentionList, Some(Value::AttentionList(_)))
        | (OperationCode::OperationAttentionRaise, Some(Value::AttentionRaise(_)))
        | (OperationCode::OperationBrowserOpen, Some(Value::BrowserOpen(_)))
        | (OperationCode::OperationClientWindowTitleClear, Some(Value::ClientWindowTitleClear(_)))
        | (OperationCode::OperationClientWindowTitleSet, Some(Value::ClientWindowTitleSet(_)))
        | (OperationCode::OperationEventsSubscribe, Some(Value::EventsSubscribe(_)))
        | (OperationCode::OperationEventsWait, Some(Value::EventsWait(_)))
        | (OperationCode::OperationIntegrationInstall, Some(Value::IntegrationInstall(_)))
        | (OperationCode::OperationIntegrationUninstall, Some(Value::IntegrationUninstall(_)))
        | (OperationCode::OperationLayoutApply, Some(Value::LayoutApply(_)))
        | (OperationCode::OperationLayoutExport, Some(Value::LayoutExport(_)))
        | (OperationCode::OperationLayoutSetSplitRatio, Some(Value::LayoutSetSplitRatio(_)))
        | (OperationCode::OperationNotificationShow, Some(Value::NotificationShow(_)))
        | (OperationCode::OperationPaneClearAgentAuthority, Some(Value::PaneClearAgentAuthority(_)))
        | (OperationCode::OperationPaneClose, Some(Value::PaneClose(_)))
        | (OperationCode::OperationPaneCurrent, Some(Value::PaneCurrent(_)))
        | (OperationCode::OperationPaneFocus, Some(Value::PaneFocus(_)))
        | (OperationCode::OperationPaneGet, Some(Value::PaneGet(_)))
        | (OperationCode::OperationPaneList, Some(Value::PaneList(_)))
        | (OperationCode::OperationPaneMove, Some(Value::PaneMove(_)))
        | (OperationCode::OperationPaneProcessInfo, Some(Value::PaneProcessInfo(_)))
        | (OperationCode::OperationPaneRead, Some(Value::PaneRead(_)))
        | (OperationCode::OperationPaneReleaseAgent, Some(Value::PaneReleaseAgent(_)))
        | (OperationCode::OperationPaneRename, Some(Value::PaneRename(_)))
        | (OperationCode::OperationPaneReportAgent, Some(Value::PaneReportAgent(_)))
        | (OperationCode::OperationPaneReportAgentSession, Some(Value::PaneReportAgentSession(_)))
        | (OperationCode::OperationPaneReportMetadata, Some(Value::PaneReportMetadata(_)))
        | (OperationCode::OperationPaneSendInput, Some(Value::PaneSendInput(_)))
        | (OperationCode::OperationPaneSendKeys, Some(Value::PaneSendKeys(_)))
        | (OperationCode::OperationPaneSendText, Some(Value::PaneSendText(_)))
        | (OperationCode::OperationPaneSplit, Some(Value::PaneSplit(_)))
        | (OperationCode::OperationPaneSwap, Some(Value::PaneSwap(_)))
        | (OperationCode::OperationPaneTcpListenerResolve, Some(Value::PaneTcpListenerResolve(_)))
        | (OperationCode::OperationPaneTcpListeners, Some(Value::PaneTcpListeners(_)))
        | (OperationCode::OperationPaneWaitForOutput, Some(Value::PaneWaitForOutput(_)))
        | (OperationCode::OperationPaneZoom, Some(Value::PaneZoom(_)))
        | (OperationCode::OperationPing, Some(Value::Ping(_)))
        | (OperationCode::OperationPluginActionInvoke, Some(Value::PluginActionInvoke(_)))
        | (OperationCode::OperationPluginActionList, Some(Value::PluginActionList(_)))
        | (OperationCode::OperationPluginDisable, Some(Value::PluginDisable(_)))
        | (OperationCode::OperationPluginEnable, Some(Value::PluginEnable(_)))
        | (OperationCode::OperationPluginLink, Some(Value::PluginLink(_)))
        | (OperationCode::OperationPluginList, Some(Value::PluginList(_)))
        | (OperationCode::OperationPluginLogList, Some(Value::PluginLogList(_)))
        | (OperationCode::OperationPluginPaneClose, Some(Value::PluginPaneClose(_)))
        | (OperationCode::OperationPluginPaneFocus, Some(Value::PluginPaneFocus(_)))
        | (OperationCode::OperationPluginPaneOpen, Some(Value::PluginPaneOpen(_)))
        | (OperationCode::OperationPluginUnlink, Some(Value::PluginUnlink(_)))
        | (OperationCode::OperationServerAgentManifests, Some(Value::ServerAgentManifests(_)))
        | (OperationCode::OperationServerLiveHandoff, Some(Value::ServerLiveHandoff(_)))
        | (OperationCode::OperationServerReloadAgentManifests, Some(Value::ServerReloadAgentManifests(_)))
        | (OperationCode::OperationServerReloadConfig, Some(Value::ServerReloadConfig(_)))
        | (OperationCode::OperationServerStop, Some(Value::ServerStop(_)))
        | (OperationCode::OperationSessionSnapshot, Some(Value::SessionSnapshot(_)))
        | (OperationCode::OperationTabClose, Some(Value::TabClose(_)))
        | (OperationCode::OperationTabCreate, Some(Value::TabCreate(_)))
        | (OperationCode::OperationTabFocus, Some(Value::TabFocus(_)))
        | (OperationCode::OperationTabGet, Some(Value::TabGet(_)))
        | (OperationCode::OperationTabList, Some(Value::TabList(_)))
        | (OperationCode::OperationTabMove, Some(Value::TabMove(_)))
        | (OperationCode::OperationTabRename, Some(Value::TabRename(_)))
        | (OperationCode::OperationWorkspaceClose, Some(Value::WorkspaceClose(_)))
        | (OperationCode::OperationWorkspaceCollect, Some(Value::WorkspaceCollect(_)))
        | (OperationCode::OperationWorkspaceCreate, Some(Value::WorkspaceCreate(_)))
        | (OperationCode::OperationWorkspaceExtend, Some(Value::WorkspaceExtend(_)))
        | (OperationCode::OperationWorkspaceFocus, Some(Value::WorkspaceFocus(_)))
        | (OperationCode::OperationWorkspaceGet, Some(Value::WorkspaceGet(_)))
        | (OperationCode::OperationWorkspaceList, Some(Value::WorkspaceList(_)))
        | (OperationCode::OperationWorkspaceMove, Some(Value::WorkspaceMove(_)))
        | (OperationCode::OperationWorkspacePin, Some(Value::WorkspacePin(_)))
        | (OperationCode::OperationWorkspaceRename, Some(Value::WorkspaceRename(_)))
        | (OperationCode::OperationWorkspaceStop, Some(Value::WorkspaceStop(_)))
        | (OperationCode::OperationWorkspaceUnpin, Some(Value::WorkspaceUnpin(_)))
        | (OperationCode::OperationWorktreeCreate, Some(Value::WorktreeCreate(_)))
        | (OperationCode::OperationWorktreeOpen, Some(Value::WorktreeOpen(_)))
        | (OperationCode::OperationWorktreeRemove, Some(Value::WorktreeRemove(_)))
    )
}

pub fn api_result_matches_operation(operation: OperationCode, result: &generated::ApiOperationResult) -> bool {
    use generated::api_operation_result::Value;
    matches!((operation, result.value.as_ref()),
        (OperationCode::OperationAgentFocus, Some(Value::AgentInfo(_)))
        | (OperationCode::OperationAgentGet, Some(Value::AgentInfo(_)))
        | (OperationCode::OperationAgentList, Some(Value::AgentList(_)))
        | (OperationCode::OperationAgentRead, Some(Value::PaneRead(_)))
        | (OperationCode::OperationAgentRename, Some(Value::AgentInfo(_)))
        | (OperationCode::OperationAgentSend, Some(Value::Ok(_)))
        | (OperationCode::OperationAgentStart, Some(Value::AgentStarted(_)))
        | (OperationCode::OperationAttentionClear, Some(Value::AttentionCleared(_)))
        | (OperationCode::OperationAttentionList, Some(Value::AttentionList(_)))
        | (OperationCode::OperationAttentionRaise, Some(Value::AttentionRaised(_)))
        | (OperationCode::OperationBrowserOpen, Some(Value::Ok(_)))
        | (OperationCode::OperationClientWindowTitleClear, Some(Value::ClientWindowTitle(_)))
        | (OperationCode::OperationClientWindowTitleSet, Some(Value::ClientWindowTitle(_)))
        | (OperationCode::OperationEventsSubscribe, Some(Value::SubscriptionStarted(_)))
        | (OperationCode::OperationEventsWait, Some(Value::WaitMatched(_)))
        | (OperationCode::OperationIntegrationInstall, Some(Value::IntegrationInstall(_)))
        | (OperationCode::OperationIntegrationUninstall, Some(Value::IntegrationUninstall(_)))
        | (OperationCode::OperationLayoutApply, Some(Value::LayoutApply(_)))
        | (OperationCode::OperationLayoutExport, Some(Value::LayoutExport(_)))
        | (OperationCode::OperationLayoutSetSplitRatio, Some(Value::LayoutSplitRatioSet(_)))
        | (OperationCode::OperationNotificationShow, Some(Value::NotificationShow(_)))
        | (OperationCode::OperationPaneClearAgentAuthority, Some(Value::Ok(_)))
        | (OperationCode::OperationPaneClose, Some(Value::Ok(_)))
        | (OperationCode::OperationPaneCurrent, Some(Value::PaneCurrent(_)))
        | (OperationCode::OperationPaneFocus, Some(Value::PaneInfo(_)))
        | (OperationCode::OperationPaneGet, Some(Value::PaneInfo(_)))
        | (OperationCode::OperationPaneList, Some(Value::PaneList(_)))
        | (OperationCode::OperationPaneMove, Some(Value::PaneMove(_)))
        | (OperationCode::OperationPaneProcessInfo, Some(Value::PaneProcessInfo(_)))
        | (OperationCode::OperationPaneRead, Some(Value::PaneRead(_)))
        | (OperationCode::OperationPaneReleaseAgent, Some(Value::Ok(_)))
        | (OperationCode::OperationPaneRename, Some(Value::PaneInfo(_)))
        | (OperationCode::OperationPaneReportAgent, Some(Value::Ok(_)))
        | (OperationCode::OperationPaneReportAgentSession, Some(Value::Ok(_)))
        | (OperationCode::OperationPaneReportMetadata, Some(Value::Ok(_)))
        | (OperationCode::OperationPaneSendInput, Some(Value::Ok(_)))
        | (OperationCode::OperationPaneSendKeys, Some(Value::Ok(_)))
        | (OperationCode::OperationPaneSendText, Some(Value::Ok(_)))
        | (OperationCode::OperationPaneSplit, Some(Value::PaneInfo(_)))
        | (OperationCode::OperationPaneSwap, Some(Value::PaneSwap(_)))
        | (OperationCode::OperationPaneTcpListenerResolve, Some(Value::PaneTcpListenerResolved(_)))
        | (OperationCode::OperationPaneTcpListeners, Some(Value::PaneTcpListeners(_)))
        | (OperationCode::OperationPaneWaitForOutput, Some(Value::OutputMatched(_)))
        | (OperationCode::OperationPaneZoom, Some(Value::PaneZoom(_)))
        | (OperationCode::OperationPing, Some(Value::Pong(_)))
        | (OperationCode::OperationPluginActionInvoke, Some(Value::PluginActionInvoked(_)))
        | (OperationCode::OperationPluginActionList, Some(Value::PluginActionList(_)))
        | (OperationCode::OperationPluginDisable, Some(Value::PluginDisabled(_)))
        | (OperationCode::OperationPluginEnable, Some(Value::PluginEnabled(_)))
        | (OperationCode::OperationPluginLink, Some(Value::PluginLinked(_)))
        | (OperationCode::OperationPluginList, Some(Value::PluginList(_)))
        | (OperationCode::OperationPluginLogList, Some(Value::PluginLogList(_)))
        | (OperationCode::OperationPluginPaneClose, Some(Value::PluginPaneClosed(_)))
        | (OperationCode::OperationPluginPaneFocus, Some(Value::PluginPaneFocused(_)))
        | (OperationCode::OperationPluginPaneOpen, Some(Value::PluginPaneOpened(_)))
        | (OperationCode::OperationPluginUnlink, Some(Value::PluginUnlinked(_)))
        | (OperationCode::OperationServerAgentManifests, Some(Value::AgentManifestStatus(_)))
        | (OperationCode::OperationServerLiveHandoff, Some(Value::Ok(_)))
        | (OperationCode::OperationServerReloadAgentManifests, Some(Value::AgentManifestReload(_)))
        | (OperationCode::OperationServerReloadConfig, Some(Value::ConfigReload(_)))
        | (OperationCode::OperationServerStop, Some(Value::Ok(_)))
        | (OperationCode::OperationSessionSnapshot, Some(Value::SessionSnapshot(_)))
        | (OperationCode::OperationTabClose, Some(Value::Ok(_)))
        | (OperationCode::OperationTabCreate, Some(Value::TabCreated(_)))
        | (OperationCode::OperationTabFocus, Some(Value::TabInfo(_)))
        | (OperationCode::OperationTabGet, Some(Value::TabInfo(_)))
        | (OperationCode::OperationTabList, Some(Value::TabList(_)))
        | (OperationCode::OperationTabMove, Some(Value::TabList(_)))
        | (OperationCode::OperationTabRename, Some(Value::TabInfo(_)))
        | (OperationCode::OperationWorkspaceClose, Some(Value::Ok(_)))
        | (OperationCode::OperationWorkspaceCollect, Some(Value::Ok(_)))
        | (OperationCode::OperationWorkspaceCreate, Some(Value::WorkspaceCreated(_)))
        | (OperationCode::OperationWorkspaceExtend, Some(Value::WorkspaceResources(_)))
        | (OperationCode::OperationWorkspaceFocus, Some(Value::WorkspaceInfo(_)))
        | (OperationCode::OperationWorkspaceGet, Some(Value::WorkspaceInfo(_)))
        | (OperationCode::OperationWorkspaceList, Some(Value::WorkspaceList(_)))
        | (OperationCode::OperationWorkspaceMove, Some(Value::WorkspaceList(_)))
        | (OperationCode::OperationWorkspacePin, Some(Value::WorkspaceResources(_)))
        | (OperationCode::OperationWorkspaceRename, Some(Value::WorkspaceInfo(_)))
        | (OperationCode::OperationWorkspaceStop, Some(Value::Ok(_)))
        | (OperationCode::OperationWorkspaceUnpin, Some(Value::WorkspaceResources(_)))
        | (OperationCode::OperationWorktreeCreate, Some(Value::WorktreeCreated(_)))
        | (OperationCode::OperationWorktreeOpen, Some(Value::WorktreeOpened(_)))
        | (OperationCode::OperationWorktreeRemove, Some(Value::WorktreeRemoved(_)))
    )
}

pub fn api_arguments_semantically_valid(operation: OperationCode, arguments: &generated::ApiOperationArguments) -> bool {
    use generated::api_operation_arguments::Value;
    match (operation, arguments.value.as_ref()) {
        (OperationCode::OperationPing, Some(Value::Ping(value))) => validate_api_request_ping_params(value),
        (OperationCode::OperationServerStop, Some(Value::ServerStop(value))) => validate_api_request_empty_params(value),
        (OperationCode::OperationServerLiveHandoff, Some(Value::ServerLiveHandoff(value))) => validate_api_request_server_live_handoff_params(value),
        (OperationCode::OperationServerReloadConfig, Some(Value::ServerReloadConfig(value))) => validate_api_request_empty_params(value),
        (OperationCode::OperationServerAgentManifests, Some(Value::ServerAgentManifests(value))) => validate_api_request_empty_params(value),
        (OperationCode::OperationServerReloadAgentManifests, Some(Value::ServerReloadAgentManifests(value))) => validate_api_request_empty_params(value),
        (OperationCode::OperationNotificationShow, Some(Value::NotificationShow(value))) => validate_api_request_notification_show_params(value),
        (OperationCode::OperationAttentionRaise, Some(Value::AttentionRaise(value))) => validate_api_request_attention_raise_params(value),
        (OperationCode::OperationAttentionClear, Some(Value::AttentionClear(value))) => validate_api_request_attention_clear_params(value),
        (OperationCode::OperationAttentionList, Some(Value::AttentionList(value))) => validate_api_request_empty_params(value),
        (OperationCode::OperationClientWindowTitleSet, Some(Value::ClientWindowTitleSet(value))) => validate_api_request_client_window_title_set_params(value),
        (OperationCode::OperationClientWindowTitleClear, Some(Value::ClientWindowTitleClear(value))) => validate_api_request_empty_params(value),
        (OperationCode::OperationBrowserOpen, Some(Value::BrowserOpen(value))) => validate_api_request_browser_open_params(value),
        (OperationCode::OperationSessionSnapshot, Some(Value::SessionSnapshot(value))) => validate_api_request_empty_params(value),
        (OperationCode::OperationWorkspaceCreate, Some(Value::WorkspaceCreate(value))) => validate_api_request_workspace_create_params(value),
        (OperationCode::OperationWorkspaceList, Some(Value::WorkspaceList(value))) => validate_api_request_empty_params(value),
        (OperationCode::OperationWorkspaceGet, Some(Value::WorkspaceGet(value))) => validate_api_request_workspace_target(value),
        (OperationCode::OperationWorkspaceFocus, Some(Value::WorkspaceFocus(value))) => validate_api_request_workspace_target(value),
        (OperationCode::OperationWorkspaceRename, Some(Value::WorkspaceRename(value))) => validate_api_request_workspace_rename_params(value),
        (OperationCode::OperationWorkspaceMove, Some(Value::WorkspaceMove(value))) => validate_api_request_workspace_move_params(value),
        (OperationCode::OperationWorkspaceClose, Some(Value::WorkspaceClose(value))) => validate_api_request_workspace_target(value),
        (OperationCode::OperationWorkspaceStop, Some(Value::WorkspaceStop(value))) => validate_api_request_workspace_target(value),
        (OperationCode::OperationWorkspacePin, Some(Value::WorkspacePin(value))) => validate_api_request_workspace_target(value),
        (OperationCode::OperationWorkspaceUnpin, Some(Value::WorkspaceUnpin(value))) => validate_api_request_workspace_target(value),
        (OperationCode::OperationWorkspaceExtend, Some(Value::WorkspaceExtend(value))) => validate_api_request_workspace_extend_params(value),
        (OperationCode::OperationWorkspaceCollect, Some(Value::WorkspaceCollect(value))) => validate_api_request_workspace_target(value),
        (OperationCode::OperationWorktreeCreate, Some(Value::WorktreeCreate(value))) => validate_api_request_worktree_create_params(value),
        (OperationCode::OperationWorktreeOpen, Some(Value::WorktreeOpen(value))) => validate_api_request_worktree_open_params(value),
        (OperationCode::OperationWorktreeRemove, Some(Value::WorktreeRemove(value))) => validate_api_request_worktree_remove_params(value),
        (OperationCode::OperationTabCreate, Some(Value::TabCreate(value))) => validate_api_request_tab_create_params(value),
        (OperationCode::OperationTabList, Some(Value::TabList(value))) => validate_api_request_tab_list_params(value),
        (OperationCode::OperationTabGet, Some(Value::TabGet(value))) => validate_api_request_tab_target(value),
        (OperationCode::OperationTabFocus, Some(Value::TabFocus(value))) => validate_api_request_tab_target(value),
        (OperationCode::OperationTabRename, Some(Value::TabRename(value))) => validate_api_request_tab_rename_params(value),
        (OperationCode::OperationTabMove, Some(Value::TabMove(value))) => validate_api_request_tab_move_params(value),
        (OperationCode::OperationTabClose, Some(Value::TabClose(value))) => validate_api_request_tab_target(value),
        (OperationCode::OperationAgentList, Some(Value::AgentList(value))) => validate_api_request_empty_params(value),
        (OperationCode::OperationAgentGet, Some(Value::AgentGet(value))) => validate_api_request_agent_target(value),
        (OperationCode::OperationAgentRead, Some(Value::AgentRead(value))) => validate_api_request_agent_read_params(value),
        (OperationCode::OperationAgentSend, Some(Value::AgentSend(value))) => validate_api_request_agent_send_params(value),
        (OperationCode::OperationAgentRename, Some(Value::AgentRename(value))) => validate_api_request_agent_rename_params(value),
        (OperationCode::OperationAgentFocus, Some(Value::AgentFocus(value))) => validate_api_request_agent_target(value),
        (OperationCode::OperationAgentStart, Some(Value::AgentStart(value))) => validate_api_request_agent_start_params(value),
        (OperationCode::OperationPaneSplit, Some(Value::PaneSplit(value))) => validate_api_request_pane_split_params(value),
        (OperationCode::OperationPaneSwap, Some(Value::PaneSwap(value))) => validate_api_request_pane_swap_params(value),
        (OperationCode::OperationPaneMove, Some(Value::PaneMove(value))) => validate_api_request_pane_move_params(value),
        (OperationCode::OperationPaneZoom, Some(Value::PaneZoom(value))) => validate_api_request_pane_zoom_params(value),
        (OperationCode::OperationPaneProcessInfo, Some(Value::PaneProcessInfo(value))) => validate_api_request_pane_process_info_params(value),
        (OperationCode::OperationPaneTcpListeners, Some(Value::PaneTcpListeners(value))) => validate_api_request_pane_tcp_listeners_params(value),
        (OperationCode::OperationPaneTcpListenerResolve, Some(Value::PaneTcpListenerResolve(value))) => validate_api_request_pane_tcp_listener_resolve_params(value),
        (OperationCode::OperationLayoutExport, Some(Value::LayoutExport(value))) => validate_api_request_layout_export_params(value),
        (OperationCode::OperationLayoutApply, Some(Value::LayoutApply(value))) => validate_api_request_layout_apply_params(value),
        (OperationCode::OperationLayoutSetSplitRatio, Some(Value::LayoutSetSplitRatio(value))) => validate_api_request_layout_set_split_ratio_params(value),
        (OperationCode::OperationPaneList, Some(Value::PaneList(value))) => validate_api_request_pane_list_params(value),
        (OperationCode::OperationPaneCurrent, Some(Value::PaneCurrent(value))) => validate_api_request_pane_current_params(value),
        (OperationCode::OperationPaneGet, Some(Value::PaneGet(value))) => validate_api_request_pane_target(value),
        (OperationCode::OperationPaneFocus, Some(Value::PaneFocus(value))) => validate_api_request_pane_target(value),
        (OperationCode::OperationPaneRename, Some(Value::PaneRename(value))) => validate_api_request_pane_rename_params(value),
        (OperationCode::OperationPaneSendText, Some(Value::PaneSendText(value))) => validate_api_request_pane_send_text_params(value),
        (OperationCode::OperationPaneSendKeys, Some(Value::PaneSendKeys(value))) => validate_api_request_pane_send_keys_params(value),
        (OperationCode::OperationPaneSendInput, Some(Value::PaneSendInput(value))) => validate_api_request_pane_send_input_params(value),
        (OperationCode::OperationPaneRead, Some(Value::PaneRead(value))) => validate_api_request_pane_read_params(value),
        (OperationCode::OperationPaneReportAgent, Some(Value::PaneReportAgent(value))) => validate_api_request_pane_report_agent_params(value),
        (OperationCode::OperationPaneReportAgentSession, Some(Value::PaneReportAgentSession(value))) => validate_api_request_pane_report_agent_session_params(value),
        (OperationCode::OperationPaneReportMetadata, Some(Value::PaneReportMetadata(value))) => validate_api_request_pane_report_metadata_params(value),
        (OperationCode::OperationPaneClearAgentAuthority, Some(Value::PaneClearAgentAuthority(value))) => validate_api_request_pane_clear_agent_authority_params(value),
        (OperationCode::OperationPaneReleaseAgent, Some(Value::PaneReleaseAgent(value))) => validate_api_request_pane_release_agent_params(value),
        (OperationCode::OperationPaneClose, Some(Value::PaneClose(value))) => validate_api_request_pane_target(value),
        (OperationCode::OperationEventsSubscribe, Some(Value::EventsSubscribe(value))) => validate_api_request_events_subscribe_params(value),
        (OperationCode::OperationEventsWait, Some(Value::EventsWait(value))) => validate_api_request_events_wait_params(value),
        (OperationCode::OperationPaneWaitForOutput, Some(Value::PaneWaitForOutput(value))) => validate_api_request_pane_wait_for_output_params(value),
        (OperationCode::OperationIntegrationInstall, Some(Value::IntegrationInstall(value))) => validate_api_request_integration_install_params(value),
        (OperationCode::OperationIntegrationUninstall, Some(Value::IntegrationUninstall(value))) => validate_api_request_integration_uninstall_params(value),
        (OperationCode::OperationPluginLink, Some(Value::PluginLink(value))) => validate_api_request_plugin_link_params(value),
        (OperationCode::OperationPluginList, Some(Value::PluginList(value))) => validate_api_request_plugin_list_params(value),
        (OperationCode::OperationPluginUnlink, Some(Value::PluginUnlink(value))) => validate_api_request_plugin_unlink_params(value),
        (OperationCode::OperationPluginEnable, Some(Value::PluginEnable(value))) => validate_api_request_plugin_set_enabled_params(value),
        (OperationCode::OperationPluginDisable, Some(Value::PluginDisable(value))) => validate_api_request_plugin_set_enabled_params(value),
        (OperationCode::OperationPluginActionList, Some(Value::PluginActionList(value))) => validate_api_request_plugin_action_list_params(value),
        (OperationCode::OperationPluginActionInvoke, Some(Value::PluginActionInvoke(value))) => validate_api_request_plugin_action_invoke_params(value),
        (OperationCode::OperationPluginLogList, Some(Value::PluginLogList(value))) => validate_api_request_plugin_log_list_params(value),
        (OperationCode::OperationPluginPaneOpen, Some(Value::PluginPaneOpen(value))) => validate_api_request_plugin_pane_open_params(value),
        (OperationCode::OperationPluginPaneFocus, Some(Value::PluginPaneFocus(value))) => validate_api_request_plugin_pane_focus_params(value),
        (OperationCode::OperationPluginPaneClose, Some(Value::PluginPaneClose(value))) => validate_api_request_plugin_pane_close_params(value),
        _ => false,
    }
}

fn validate_api_request_agent_read_params(value: &generated::ApiRequestAgentReadParams) -> bool {
    value.format.as_ref().is_none_or(|item| generated::ApiRequestReadFormat::try_from(*item).is_ok_and(|value| value as i32 != 0))
        && value.lines.as_ref().is_none_or(|_| true)
        && value.source.as_ref().is_some_and(|item| generated::ApiRequestReadSource::try_from(*item).is_ok_and(|value| value as i32 != 0))
        && value.strip_ansi.as_ref().is_none_or(|_| true)
        && value.target.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_agent_rename_params(value: &generated::ApiRequestAgentRenameParams) -> bool {
    value.name.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.target.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_agent_send_params(value: &generated::ApiRequestAgentSendParams) -> bool {
    value.target.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.text.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_agent_start_params(value: &generated::ApiRequestAgentStartParams) -> bool {
    !value.argv.is_empty() && value.argv.len() <= 64 && value.argv.iter().all(|item| !item.is_empty() && item.len() <= 4096)
        && value.cwd.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.env.len() <= 64 && value.env.iter().all(|(key, item)| !key.is_empty() && key.len() <= 4096 && !item.is_empty() && item.len() <= 4096)
        && value.focus.as_ref().is_none_or(|_| true)
        && value.name.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.split.as_ref().is_none_or(|item| generated::ApiRequestSplitDirection::try_from(*item).is_ok_and(|value| value as i32 != 0))
        && value.tab_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.workspace_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_agent_target(value: &generated::ApiRequestAgentTarget) -> bool {
    value.target.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_attention_clear_params(value: &generated::ApiRequestAttentionClearParams) -> bool {
    value.key.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.source.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_attention_raise_params(value: &generated::ApiRequestAttentionRaiseParams) -> bool {
    value.body.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.key.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.pane_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.severity.as_ref().is_none_or(|item| generated::ApiRequestAttentionSeverity::try_from(*item).is_ok_and(|value| value as i32 != 0))
        && value.source.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.tab_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.title.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.workspace_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_browser_open_params(value: &generated::ApiRequestBrowserOpenParams) -> bool {
    value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.url.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 16384 && valid_api_url(item))
}

fn validate_api_request_client_window_title_set_params(value: &generated::ApiRequestClientWindowTitleSetParams) -> bool {
    value.title.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_empty_params(_value: &generated::ApiRequestEmptyParams) -> bool {
    true
}

fn validate_api_request_event_match(value: &generated::ApiRequestEventMatch) -> bool {
    value.value.as_ref().is_some_and(|value| match value {
            generated::api_request_event_match::Value::WorkspaceCreated(item) => validate_api_request_event_match_workspace_created(item),
            generated::api_request_event_match::Value::WorkspaceUpdated(item) => validate_api_request_event_match_workspace_updated(item),
            generated::api_request_event_match::Value::WorkspaceClosed(item) => validate_api_request_event_match_workspace_closed(item),
            generated::api_request_event_match::Value::WorkspaceRenamed(item) => validate_api_request_event_match_workspace_renamed(item),
            generated::api_request_event_match::Value::WorkspaceMoved(item) => validate_api_request_event_match_workspace_moved(item),
            generated::api_request_event_match::Value::WorkspaceFocused(item) => validate_api_request_event_match_workspace_focused(item),
            generated::api_request_event_match::Value::TabCreated(item) => validate_api_request_event_match_tab_created(item),
            generated::api_request_event_match::Value::TabClosed(item) => validate_api_request_event_match_tab_closed(item),
            generated::api_request_event_match::Value::TabRenamed(item) => validate_api_request_event_match_tab_renamed(item),
            generated::api_request_event_match::Value::TabMoved(item) => validate_api_request_event_match_tab_moved(item),
            generated::api_request_event_match::Value::TabFocused(item) => validate_api_request_event_match_tab_focused(item),
            generated::api_request_event_match::Value::PaneCreated(item) => validate_api_request_event_match_pane_created(item),
            generated::api_request_event_match::Value::PaneClosed(item) => validate_api_request_event_match_pane_closed(item),
            generated::api_request_event_match::Value::PaneFocused(item) => validate_api_request_event_match_pane_focused(item),
            generated::api_request_event_match::Value::PaneMoved(item) => validate_api_request_event_match_pane_moved(item),
            generated::api_request_event_match::Value::PaneOutputChanged(item) => validate_api_request_event_match_pane_output_changed(item),
            generated::api_request_event_match::Value::PaneExited(item) => validate_api_request_event_match_pane_exited(item),
            generated::api_request_event_match::Value::PaneAgentDetected(item) => validate_api_request_event_match_pane_agent_detected(item),
            generated::api_request_event_match::Value::PaneAgentStatusChanged(item) => validate_api_request_event_match_pane_agent_status_changed(item),
        })
}

fn validate_api_request_event_match_pane_agent_detected(value: &generated::ApiRequestEventMatchPaneAgentDetected) -> bool {
    value.agent.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_event_match_pane_agent_status_changed(value: &generated::ApiRequestEventMatchPaneAgentStatusChanged) -> bool {
    value.agent_status.as_ref().is_some_and(|item| generated::ApiRequestAgentStatus::try_from(*item).is_ok_and(|value| value as i32 != 0))
        && value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_event_match_pane_closed(value: &generated::ApiRequestEventMatchPaneClosed) -> bool {
    value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_event_match_pane_created(value: &generated::ApiRequestEventMatchPaneCreated) -> bool {
    value.pane_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.workspace_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_event_match_pane_exited(value: &generated::ApiRequestEventMatchPaneExited) -> bool {
    value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_event_match_pane_focused(value: &generated::ApiRequestEventMatchPaneFocused) -> bool {
    value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_event_match_pane_moved(value: &generated::ApiRequestEventMatchPaneMoved) -> bool {
    value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_event_match_pane_output_changed(value: &generated::ApiRequestEventMatchPaneOutputChanged) -> bool {
    value.min_revision.as_ref().is_none_or(|_| true)
        && value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_event_match_tab_closed(value: &generated::ApiRequestEventMatchTabClosed) -> bool {
    value.tab_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_event_match_tab_created(value: &generated::ApiRequestEventMatchTabCreated) -> bool {
    value.tab_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.workspace_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_event_match_tab_focused(value: &generated::ApiRequestEventMatchTabFocused) -> bool {
    value.tab_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_event_match_tab_moved(value: &generated::ApiRequestEventMatchTabMoved) -> bool {
    value.tab_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_event_match_tab_renamed(value: &generated::ApiRequestEventMatchTabRenamed) -> bool {
    value.label.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.tab_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_event_match_workspace_closed(value: &generated::ApiRequestEventMatchWorkspaceClosed) -> bool {
    value.workspace_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_event_match_workspace_created(value: &generated::ApiRequestEventMatchWorkspaceCreated) -> bool {
    value.workspace_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_event_match_workspace_focused(value: &generated::ApiRequestEventMatchWorkspaceFocused) -> bool {
    value.workspace_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_event_match_workspace_moved(value: &generated::ApiRequestEventMatchWorkspaceMoved) -> bool {
    value.workspace_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_event_match_workspace_renamed(value: &generated::ApiRequestEventMatchWorkspaceRenamed) -> bool {
    value.label.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.workspace_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_event_match_workspace_updated(value: &generated::ApiRequestEventMatchWorkspaceUpdated) -> bool {
    value.workspace_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_events_subscribe_params(value: &generated::ApiRequestEventsSubscribeParams) -> bool {
    !value.subscriptions.is_empty() && value.subscriptions.len() <= 64 && value.subscriptions.iter().all(validate_api_request_subscription)
}

fn validate_api_request_events_wait_params(value: &generated::ApiRequestEventsWaitParams) -> bool {
    value.match_event.as_ref().is_some_and(validate_api_request_event_match)
        && value.timeout_ms.as_ref().is_none_or(|_| true)
}

fn validate_api_request_integration_install_params(value: &generated::ApiRequestIntegrationInstallParams) -> bool {
    value.target.as_ref().is_some_and(|item| generated::ApiRequestIntegrationTarget::try_from(*item).is_ok_and(|value| value as i32 != 0))
}

fn validate_api_request_integration_uninstall_params(value: &generated::ApiRequestIntegrationUninstallParams) -> bool {
    value.target.as_ref().is_some_and(|item| generated::ApiRequestIntegrationTarget::try_from(*item).is_ok_and(|value| value as i32 != 0))
}

fn validate_api_request_layout_apply_params(value: &generated::ApiRequestLayoutApplyParams) -> bool {
    value.focus.as_ref().is_none_or(|_| true)
        && value.root.as_ref().is_some_and(validate_api_request_layout_node)
        && value.tab_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.tab_label.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.workspace_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_layout_export_params(value: &generated::ApiRequestLayoutExportParams) -> bool {
    value.pane_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.tab_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_layout_node(value: &generated::ApiRequestLayoutNode) -> bool {
    value.value.as_ref().is_some_and(|value| match value {
            generated::api_request_layout_node::Value::Pane(item) => validate_api_request_layout_node_pane(item),
            generated::api_request_layout_node::Value::Split(item) => validate_api_request_layout_node_split(item),
        })
}

fn validate_api_request_layout_node_pane(value: &generated::ApiRequestLayoutNodePane) -> bool {
    value.command.len() <= 64 && value.command.iter().all(|item| !item.is_empty() && item.len() <= 4096)
        && value.cwd.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.env.len() <= 64 && value.env.iter().all(|(key, item)| !key.is_empty() && key.len() <= 4096 && !item.is_empty() && item.len() <= 4096)
        && value.label.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.pane_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_layout_node_split(value: &generated::ApiRequestLayoutNodeSplit) -> bool {
    value.direction.as_ref().is_some_and(|item| generated::ApiRequestSplitDirection::try_from(*item).is_ok_and(|value| value as i32 != 0))
        && value.first.as_ref().is_some_and(|item| validate_api_request_layout_node(item))
        && value.ratio.as_ref().is_some_and(|item| item.is_finite())
        && value.second.as_ref().is_some_and(|item| validate_api_request_layout_node(item))
}

fn validate_api_request_layout_set_split_ratio_params(value: &generated::ApiRequestLayoutSetSplitRatioParams) -> bool {
    value.pane_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && !value.path.is_empty() && value.path.len() <= 64 && value.path.iter().all(|_| true)
        && value.ratio.as_ref().is_some_and(|item| item.is_finite())
        && value.tab_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_notification_show_params(value: &generated::ApiRequestNotificationShowParams) -> bool {
    value.body.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.position.as_ref().is_none_or(|item| generated::ApiRequestToastAxisPosition::try_from(*item).is_ok_and(|value| value as i32 != 0))
        && value.sound.as_ref().is_none_or(|item| generated::ApiRequestNotificationShowSound::try_from(*item).is_ok_and(|value| value as i32 != 0))
        && value.title.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_output_match(value: &generated::ApiRequestOutputMatch) -> bool {
    value.value.as_ref().is_some_and(|value| match value {
            generated::api_request_output_match::Value::Substring(item) => validate_api_request_output_match_substring(item),
            generated::api_request_output_match::Value::Regex(item) => validate_api_request_output_match_regex(item),
        })
}

fn validate_api_request_output_match_regex(value: &generated::ApiRequestOutputMatchRegex) -> bool {
    value.value.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_output_match_substring(value: &generated::ApiRequestOutputMatchSubstring) -> bool {
    value.value.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_pane_clear_agent_authority_params(value: &generated::ApiRequestPaneClearAgentAuthorityParams) -> bool {
    value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.seq.as_ref().is_none_or(|_| true)
        && value.source.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_pane_current_params(value: &generated::ApiRequestPaneCurrentParams) -> bool {
    value.caller_pane_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_pane_list_params(value: &generated::ApiRequestPaneListParams) -> bool {
    value.workspace_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_pane_move_destination(value: &generated::ApiRequestPaneMoveDestination) -> bool {
    value.value.as_ref().is_some_and(|value| match value {
            generated::api_request_pane_move_destination::Value::Tab(item) => validate_api_request_pane_move_destination_tab(item),
            generated::api_request_pane_move_destination::Value::NewTab(item) => validate_api_request_pane_move_destination_new_tab(item),
            generated::api_request_pane_move_destination::Value::NewWorkspace(item) => validate_api_request_pane_move_destination_new_workspace(item),
        })
}

fn validate_api_request_pane_move_destination_new_tab(value: &generated::ApiRequestPaneMoveDestinationNewTab) -> bool {
    value.label.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.workspace_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_pane_move_destination_new_workspace(value: &generated::ApiRequestPaneMoveDestinationNewWorkspace) -> bool {
    value.label.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.tab_label.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_pane_move_destination_tab(value: &generated::ApiRequestPaneMoveDestinationTab) -> bool {
    value.ratio.as_ref().is_none_or(|item| item.is_finite())
        && value.split.as_ref().is_some_and(|item| generated::ApiRequestSplitDirection::try_from(*item).is_ok_and(|value| value as i32 != 0))
        && value.tab_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.target_pane_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_pane_move_params(value: &generated::ApiRequestPaneMoveParams) -> bool {
    value.destination.as_ref().is_some_and(validate_api_request_pane_move_destination)
        && value.focus.as_ref().is_none_or(|_| true)
        && value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_pane_process_info_params(value: &generated::ApiRequestPaneProcessInfoParams) -> bool {
    value.pane_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_pane_read_params(value: &generated::ApiRequestPaneReadParams) -> bool {
    value.format.as_ref().is_none_or(|item| generated::ApiRequestReadFormat::try_from(*item).is_ok_and(|value| value as i32 != 0))
        && value.lines.as_ref().is_none_or(|_| true)
        && value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.source.as_ref().is_some_and(|item| generated::ApiRequestReadSource::try_from(*item).is_ok_and(|value| value as i32 != 0))
        && value.strip_ansi.as_ref().is_none_or(|_| true)
}

fn validate_api_request_pane_release_agent_params(value: &generated::ApiRequestPaneReleaseAgentParams) -> bool {
    value.agent.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.seq.as_ref().is_none_or(|_| true)
        && value.source.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_pane_rename_params(value: &generated::ApiRequestPaneRenameParams) -> bool {
    value.label.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_pane_report_agent_params(value: &generated::ApiRequestPaneReportAgentParams) -> bool {
    value.agent.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.agent_session_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.agent_session_path.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.custom_status.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.message.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.seq.as_ref().is_none_or(|_| true)
        && value.source.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.state.as_ref().is_some_and(|item| generated::ApiRequestPaneAgentState::try_from(*item).is_ok_and(|value| value as i32 != 0))
}

fn validate_api_request_pane_report_agent_session_params(value: &generated::ApiRequestPaneReportAgentSessionParams) -> bool {
    value.agent.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.agent_session_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.agent_session_path.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.seq.as_ref().is_none_or(|_| true)
        && value.session_start_source.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.source.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_pane_report_metadata_params(value: &generated::ApiRequestPaneReportMetadataParams) -> bool {
    value.agent.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.applies_to_source.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.clear_custom_status.as_ref().is_none_or(|_| true)
        && value.clear_display_agent.as_ref().is_none_or(|_| true)
        && value.clear_state_labels.as_ref().is_none_or(|_| true)
        && value.clear_title.as_ref().is_none_or(|_| true)
        && value.custom_status.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.display_agent.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.seq.as_ref().is_none_or(|_| true)
        && value.source.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.state_labels.len() <= 64 && value.state_labels.iter().all(|(key, item)| !key.is_empty() && key.len() <= 4096 && !item.is_empty() && item.len() <= 4096)
        && value.title.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.ttl_ms.as_ref().is_none_or(|_| true)
}

fn validate_api_request_pane_send_input_params(value: &generated::ApiRequestPaneSendInputParams) -> bool {
    value.keys.len() <= 64 && value.keys.iter().all(|item| !item.is_empty() && item.len() <= 4096)
        && value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.text.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_pane_send_keys_params(value: &generated::ApiRequestPaneSendKeysParams) -> bool {
    !value.keys.is_empty() && value.keys.len() <= 64 && value.keys.iter().all(|item| !item.is_empty() && item.len() <= 4096)
        && value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_pane_send_text_params(value: &generated::ApiRequestPaneSendTextParams) -> bool {
    value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.text.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_pane_split_params(value: &generated::ApiRequestPaneSplitParams) -> bool {
    value.cwd.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.direction.as_ref().is_some_and(|item| generated::ApiRequestSplitDirection::try_from(*item).is_ok_and(|value| value as i32 != 0))
        && value.env.len() <= 64 && value.env.iter().all(|(key, item)| !key.is_empty() && key.len() <= 4096 && !item.is_empty() && item.len() <= 4096)
        && value.focus.as_ref().is_none_or(|_| true)
        && value.ratio.as_ref().is_none_or(|item| item.is_finite())
        && value.target_pane_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.workspace_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_pane_swap_params(value: &generated::ApiRequestPaneSwapParams) -> bool {
    value.direction.as_ref().is_none_or(|item| generated::ApiRequestPaneDirection::try_from(*item).is_ok_and(|value| value as i32 != 0))
        && value.pane_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.source_pane_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.target_pane_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_pane_target(value: &generated::ApiRequestPaneTarget) -> bool {
    value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_pane_tcp_listener_resolve_params(value: &generated::ApiRequestPaneTcpListenerResolveParams) -> bool {
    value.listener_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_pane_tcp_listeners_params(value: &generated::ApiRequestPaneTcpListenersParams) -> bool {
    value.pane_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_pane_wait_for_output_params(value: &generated::ApiRequestPaneWaitForOutputParams) -> bool {
    value.lines.as_ref().is_none_or(|_| true)
        && value.r#match.as_ref().is_some_and(validate_api_request_output_match)
        && value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.source.as_ref().is_some_and(|item| generated::ApiRequestReadSource::try_from(*item).is_ok_and(|value| value as i32 != 0))
        && value.strip_ansi.as_ref().is_none_or(|_| true)
        && value.timeout_ms.as_ref().is_none_or(|_| true)
}

fn validate_api_request_pane_zoom_params(value: &generated::ApiRequestPaneZoomParams) -> bool {
    value.mode.as_ref().is_none_or(|item| generated::ApiRequestPaneZoomMode::try_from(*item).is_ok_and(|value| value as i32 != 0))
        && value.pane_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_ping_params(_value: &generated::ApiRequestPingParams) -> bool {
    true
}

fn validate_api_request_plugin_action_invoke_params(value: &generated::ApiRequestPluginActionInvokeParams) -> bool {
    value.action_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.context.as_ref().is_none_or(validate_api_request_plugin_invocation_context)
        && value.plugin_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_plugin_action_list_params(value: &generated::ApiRequestPluginActionListParams) -> bool {
    value.plugin_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_plugin_invocation_context(value: &generated::ApiRequestPluginInvocationContext) -> bool {
    value.clicked_url.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.correlation_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.focused_pane_agent.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.focused_pane_cwd.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.focused_pane_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.focused_pane_status.as_ref().is_none_or(|item| generated::ApiRequestAgentStatus::try_from(*item).is_ok_and(|value| value as i32 != 0))
        && value.invocation_source.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.link_handler_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.selected_text.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.tab_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.tab_label.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.workspace_cwd.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.workspace_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.workspace_label.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.worktree.as_ref().is_none_or(validate_api_request_workspace_worktree_info)
}

fn validate_api_request_plugin_link_params(value: &generated::ApiRequestPluginLinkParams) -> bool {
    value.enabled.as_ref().is_none_or(|_| true)
        && value.path.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.source.as_ref().is_none_or(validate_api_request_plugin_source_info)
}

fn validate_api_request_plugin_list_params(value: &generated::ApiRequestPluginListParams) -> bool {
    value.plugin_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_plugin_log_list_params(value: &generated::ApiRequestPluginLogListParams) -> bool {
    value.limit.as_ref().is_none_or(|_| true)
        && value.plugin_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_plugin_pane_close_params(value: &generated::ApiRequestPluginPaneCloseParams) -> bool {
    value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_plugin_pane_focus_params(value: &generated::ApiRequestPluginPaneFocusParams) -> bool {
    value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_plugin_pane_open_params(value: &generated::ApiRequestPluginPaneOpenParams) -> bool {
    value.cwd.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.direction.as_ref().is_none_or(|item| generated::ApiRequestSplitDirection::try_from(*item).is_ok_and(|value| value as i32 != 0))
        && value.entrypoint.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.env.len() <= 64 && value.env.iter().all(|(key, item)| !key.is_empty() && key.len() <= 4096 && !item.is_empty() && item.len() <= 4096)
        && value.focus.as_ref().is_none_or(|_| true)
        && value.placement.as_ref().is_none_or(|item| generated::ApiRequestPluginPanePlacement::try_from(*item).is_ok_and(|value| value as i32 != 0))
        && value.plugin_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.target_pane_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.workspace_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_plugin_set_enabled_params(value: &generated::ApiRequestPluginSetEnabledParams) -> bool {
    value.plugin_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_plugin_source_info(value: &generated::ApiRequestPluginSourceInfo) -> bool {
    value.installed_unix_ms.as_ref().is_none_or(|_| true)
        && value.kind.as_ref().is_none_or(|item| generated::ApiRequestPluginSourceKind::try_from(*item).is_ok_and(|value| value as i32 != 0))
        && value.managed_path.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.owner.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.repo.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.requested_ref.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.resolved_commit.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.subdir.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_plugin_unlink_params(value: &generated::ApiRequestPluginUnlinkParams) -> bool {
    value.plugin_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_server_live_handoff_params(value: &generated::ApiRequestServerLiveHandoffParams) -> bool {
    value.expected_protocol.as_ref().is_none_or(|_| true)
        && value.expected_version.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_subscription(value: &generated::ApiRequestSubscription) -> bool {
    value.value.as_ref().is_some_and(|value| match value {
            generated::api_request_subscription::Value::WorkspaceCreated(item) => validate_api_request_subscription_workspace_created(item),
            generated::api_request_subscription::Value::WorkspaceUpdated(item) => validate_api_request_subscription_workspace_updated(item),
            generated::api_request_subscription::Value::WorkspaceRenamed(item) => validate_api_request_subscription_workspace_renamed(item),
            generated::api_request_subscription::Value::WorkspaceMoved(item) => validate_api_request_subscription_workspace_moved(item),
            generated::api_request_subscription::Value::WorkspaceClosed(item) => validate_api_request_subscription_workspace_closed(item),
            generated::api_request_subscription::Value::WorkspaceFocused(item) => validate_api_request_subscription_workspace_focused(item),
            generated::api_request_subscription::Value::WorkspaceResourcesChanged(item) => validate_api_request_subscription_workspace_resources_changed(item),
            generated::api_request_subscription::Value::WorkspacePinChanged(item) => validate_api_request_subscription_workspace_pin_changed(item),
            generated::api_request_subscription::Value::WorkspaceLifecycleChanged(item) => validate_api_request_subscription_workspace_lifecycle_changed(item),
            generated::api_request_subscription::Value::WorktreeCreated(item) => validate_api_request_subscription_worktree_created(item),
            generated::api_request_subscription::Value::WorktreeOpened(item) => validate_api_request_subscription_worktree_opened(item),
            generated::api_request_subscription::Value::WorktreeRemoved(item) => validate_api_request_subscription_worktree_removed(item),
            generated::api_request_subscription::Value::TabCreated(item) => validate_api_request_subscription_tab_created(item),
            generated::api_request_subscription::Value::TabClosed(item) => validate_api_request_subscription_tab_closed(item),
            generated::api_request_subscription::Value::TabFocused(item) => validate_api_request_subscription_tab_focused(item),
            generated::api_request_subscription::Value::TabRenamed(item) => validate_api_request_subscription_tab_renamed(item),
            generated::api_request_subscription::Value::TabMoved(item) => validate_api_request_subscription_tab_moved(item),
            generated::api_request_subscription::Value::PaneCreated(item) => validate_api_request_subscription_pane_created(item),
            generated::api_request_subscription::Value::PaneClosed(item) => validate_api_request_subscription_pane_closed(item),
            generated::api_request_subscription::Value::PaneFocused(item) => validate_api_request_subscription_pane_focused(item),
            generated::api_request_subscription::Value::PaneMoved(item) => validate_api_request_subscription_pane_moved(item),
            generated::api_request_subscription::Value::PaneExited(item) => validate_api_request_subscription_pane_exited(item),
            generated::api_request_subscription::Value::PaneAgentDetected(item) => validate_api_request_subscription_pane_agent_detected(item),
            generated::api_request_subscription::Value::PaneOutputMatched(item) => validate_api_request_subscription_pane_output_matched(item),
            generated::api_request_subscription::Value::PaneAgentStatusChanged(item) => validate_api_request_subscription_pane_agent_status_changed(item),
            generated::api_request_subscription::Value::PaneScrollChanged(item) => validate_api_request_subscription_pane_scroll_changed(item),
            generated::api_request_subscription::Value::PaneTcpListenersChanged(item) => validate_api_request_subscription_pane_tcp_listeners_changed(item),
            generated::api_request_subscription::Value::LayoutUpdated(item) => validate_api_request_subscription_layout_updated(item),
            generated::api_request_subscription::Value::AttentionRaised(item) => validate_api_request_subscription_attention_raised(item),
            generated::api_request_subscription::Value::AttentionUpdated(item) => validate_api_request_subscription_attention_updated(item),
            generated::api_request_subscription::Value::AttentionCleared(item) => validate_api_request_subscription_attention_cleared(item),
        })
}

fn validate_api_request_subscription_attention_cleared(_value: &generated::ApiRequestSubscriptionAttentionCleared) -> bool {
    true
}

fn validate_api_request_subscription_attention_raised(_value: &generated::ApiRequestSubscriptionAttentionRaised) -> bool {
    true
}

fn validate_api_request_subscription_attention_updated(_value: &generated::ApiRequestSubscriptionAttentionUpdated) -> bool {
    true
}

fn validate_api_request_subscription_layout_updated(_value: &generated::ApiRequestSubscriptionLayoutUpdated) -> bool {
    true
}

fn validate_api_request_subscription_pane_agent_detected(_value: &generated::ApiRequestSubscriptionPaneAgentDetected) -> bool {
    true
}

fn validate_api_request_subscription_pane_agent_status_changed(value: &generated::ApiRequestSubscriptionPaneAgentStatusChanged) -> bool {
    value.agent_status.as_ref().is_none_or(|item| generated::ApiRequestAgentStatus::try_from(*item).is_ok_and(|value| value as i32 != 0))
        && value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_subscription_pane_closed(_value: &generated::ApiRequestSubscriptionPaneClosed) -> bool {
    true
}

fn validate_api_request_subscription_pane_created(_value: &generated::ApiRequestSubscriptionPaneCreated) -> bool {
    true
}

fn validate_api_request_subscription_pane_exited(_value: &generated::ApiRequestSubscriptionPaneExited) -> bool {
    true
}

fn validate_api_request_subscription_pane_focused(_value: &generated::ApiRequestSubscriptionPaneFocused) -> bool {
    true
}

fn validate_api_request_subscription_pane_moved(_value: &generated::ApiRequestSubscriptionPaneMoved) -> bool {
    true
}

fn validate_api_request_subscription_pane_output_matched(value: &generated::ApiRequestSubscriptionPaneOutputMatched) -> bool {
    value.lines.as_ref().is_none_or(|_| true)
        && value.r#match.as_ref().is_some_and(validate_api_request_output_match)
        && value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.source.as_ref().is_some_and(|item| generated::ApiRequestReadSource::try_from(*item).is_ok_and(|value| value as i32 != 0))
        && value.strip_ansi.as_ref().is_none_or(|_| true)
}

fn validate_api_request_subscription_pane_scroll_changed(value: &generated::ApiRequestSubscriptionPaneScrollChanged) -> bool {
    value.pane_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_subscription_pane_tcp_listeners_changed(_value: &generated::ApiRequestSubscriptionPaneTcpListenersChanged) -> bool {
    true
}

fn validate_api_request_subscription_tab_closed(_value: &generated::ApiRequestSubscriptionTabClosed) -> bool {
    true
}

fn validate_api_request_subscription_tab_created(_value: &generated::ApiRequestSubscriptionTabCreated) -> bool {
    true
}

fn validate_api_request_subscription_tab_focused(_value: &generated::ApiRequestSubscriptionTabFocused) -> bool {
    true
}

fn validate_api_request_subscription_tab_moved(_value: &generated::ApiRequestSubscriptionTabMoved) -> bool {
    true
}

fn validate_api_request_subscription_tab_renamed(_value: &generated::ApiRequestSubscriptionTabRenamed) -> bool {
    true
}

fn validate_api_request_subscription_workspace_closed(_value: &generated::ApiRequestSubscriptionWorkspaceClosed) -> bool {
    true
}

fn validate_api_request_subscription_workspace_created(_value: &generated::ApiRequestSubscriptionWorkspaceCreated) -> bool {
    true
}

fn validate_api_request_subscription_workspace_focused(_value: &generated::ApiRequestSubscriptionWorkspaceFocused) -> bool {
    true
}

fn validate_api_request_subscription_workspace_lifecycle_changed(_value: &generated::ApiRequestSubscriptionWorkspaceLifecycleChanged) -> bool {
    true
}

fn validate_api_request_subscription_workspace_moved(_value: &generated::ApiRequestSubscriptionWorkspaceMoved) -> bool {
    true
}

fn validate_api_request_subscription_workspace_pin_changed(_value: &generated::ApiRequestSubscriptionWorkspacePinChanged) -> bool {
    true
}

fn validate_api_request_subscription_workspace_renamed(_value: &generated::ApiRequestSubscriptionWorkspaceRenamed) -> bool {
    true
}

fn validate_api_request_subscription_workspace_resources_changed(_value: &generated::ApiRequestSubscriptionWorkspaceResourcesChanged) -> bool {
    true
}

fn validate_api_request_subscription_workspace_updated(_value: &generated::ApiRequestSubscriptionWorkspaceUpdated) -> bool {
    true
}

fn validate_api_request_subscription_worktree_created(_value: &generated::ApiRequestSubscriptionWorktreeCreated) -> bool {
    true
}

fn validate_api_request_subscription_worktree_opened(_value: &generated::ApiRequestSubscriptionWorktreeOpened) -> bool {
    true
}

fn validate_api_request_subscription_worktree_removed(_value: &generated::ApiRequestSubscriptionWorktreeRemoved) -> bool {
    true
}

fn validate_api_request_tab_create_params(value: &generated::ApiRequestTabCreateParams) -> bool {
    value.cwd.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.env.len() <= 64 && value.env.iter().all(|(key, item)| !key.is_empty() && key.len() <= 4096 && !item.is_empty() && item.len() <= 4096)
        && value.focus.as_ref().is_none_or(|_| true)
        && value.label.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.workspace_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_tab_list_params(value: &generated::ApiRequestTabListParams) -> bool {
    value.workspace_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_tab_move_params(value: &generated::ApiRequestTabMoveParams) -> bool {
    value.insert_index.as_ref().is_some_and(|_| true)
        && value.tab_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_tab_rename_params(value: &generated::ApiRequestTabRenameParams) -> bool {
    value.label.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.tab_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_tab_target(value: &generated::ApiRequestTabTarget) -> bool {
    value.tab_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_workspace_create_params(value: &generated::ApiRequestWorkspaceCreateParams) -> bool {
    value.cwd.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.env.len() <= 64 && value.env.iter().all(|(key, item)| !key.is_empty() && key.len() <= 4096 && !item.is_empty() && item.len() <= 4096)
        && value.focus.as_ref().is_none_or(|_| true)
        && value.label.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_workspace_extend_params(value: &generated::ApiRequestWorkspaceExtendParams) -> bool {
    value.seconds.as_ref().is_some_and(|_| true)
        && value.workspace_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_workspace_move_params(value: &generated::ApiRequestWorkspaceMoveParams) -> bool {
    value.insert_index.as_ref().is_some_and(|_| true)
        && value.workspace_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_workspace_rename_params(value: &generated::ApiRequestWorkspaceRenameParams) -> bool {
    value.label.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.workspace_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_workspace_target(value: &generated::ApiRequestWorkspaceTarget) -> bool {
    value.workspace_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_workspace_worktree_info(value: &generated::ApiRequestWorkspaceWorktreeInfo) -> bool {
    value.checkout_path.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.is_linked_worktree.as_ref().is_some_and(|_| true)
        && value.repo_key.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.repo_name.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
        && value.repo_root.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_worktree_create_params(value: &generated::ApiRequestWorktreeCreateParams) -> bool {
    value.base.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.branch.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.cwd.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.focus.as_ref().is_none_or(|_| true)
        && value.label.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.path.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.workspace_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_worktree_open_params(value: &generated::ApiRequestWorktreeOpenParams) -> bool {
    value.branch.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.cwd.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.focus.as_ref().is_none_or(|_| true)
        && value.label.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.path.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
        && value.workspace_id.as_ref().is_none_or(|item| !item.is_empty() && item.len() <= 4096)
}

fn validate_api_request_worktree_remove_params(value: &generated::ApiRequestWorktreeRemoveParams) -> bool {
    value.force.as_ref().is_none_or(|_| true)
        && value.workspace_id.as_ref().is_some_and(|item| !item.is_empty() && item.len() <= 4096)
}

fn valid_api_url(value: &str) -> bool {
    if value.len() > 16_384 || value.bytes().any(|byte| byte.is_ascii_control()) {
        return false;
    }
    let (scheme, rest) = if let Some(rest) = value.strip_prefix("https://") {
        ("https", rest)
    } else if let Some(rest) = value.strip_prefix("http://") {
        ("http", rest)
    } else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    if scheme == "https" {
        return true;
    }
    let host = authority
        .strip_prefix('[')
        .and_then(|value| value.split_once(']').map(|(host, _)| host))
        .unwrap_or_else(|| authority.split(':').next().unwrap_or_default());
    host.eq_ignore_ascii_case("localhost")
        || host == "::1"
        || host.parse::<std::net::Ipv4Addr>().is_ok_and(|address| address.is_loopback())
}
