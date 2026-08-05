# Current communication inventory

This reviewed inventory enforces the Axis Link-only runtime architecture and its finite bootstrap/handoff exceptions.

The JSON manifest is authoritative. Every physical site has a stable path + enclosing-symbol + primitive + line-anchor fingerprint ID and exactly one reviewed category/classification/disposition. Logical application surfaces are separate records, so a Unix carrier cannot conflict with its request or presentation payload.

## Logical messages, methods, and surfaces

| Stable ID | Site/item | Classification | Final disposition |
|---|---|---|---|
| `message:api_event:AttentionCleared` | `src/api/schema/events.rs::AttentionCleared` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:AttentionRaised` | `src/api/schema/events.rs::AttentionRaised` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:AttentionUpdated` | `src/api/schema/events.rs::AttentionUpdated` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:LayoutUpdated` | `src/api/schema/events.rs::LayoutUpdated` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:PaneAgentDetected` | `src/api/schema/events.rs::PaneAgentDetected` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:PaneAgentStatusChanged` | `src/api/schema/events.rs::PaneAgentStatusChanged` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:PaneClosed` | `src/api/schema/events.rs::PaneClosed` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:PaneCreated` | `src/api/schema/events.rs::PaneCreated` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:PaneExited` | `src/api/schema/events.rs::PaneExited` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:PaneFocused` | `src/api/schema/events.rs::PaneFocused` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:PaneMoved` | `src/api/schema/events.rs::PaneMoved` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:PaneOutputChanged` | `src/api/schema/events.rs::PaneOutputChanged` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:PaneTcpListenersChanged` | `src/api/schema/events.rs::PaneTcpListenersChanged` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:TabClosed` | `src/api/schema/events.rs::TabClosed` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:TabCreated` | `src/api/schema/events.rs::TabCreated` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:TabFocused` | `src/api/schema/events.rs::TabFocused` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:TabMoved` | `src/api/schema/events.rs::TabMoved` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:TabRenamed` | `src/api/schema/events.rs::TabRenamed` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:WorkspaceClosed` | `src/api/schema/events.rs::WorkspaceClosed` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:WorkspaceCreated` | `src/api/schema/events.rs::WorkspaceCreated` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:WorkspaceFocused` | `src/api/schema/events.rs::WorkspaceFocused` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:WorkspaceLifecycleChanged` | `src/api/schema/events.rs::WorkspaceLifecycleChanged` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:WorkspaceMoved` | `src/api/schema/events.rs::WorkspaceMoved` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:WorkspacePinChanged` | `src/api/schema/events.rs::WorkspacePinChanged` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:WorkspaceRenamed` | `src/api/schema/events.rs::WorkspaceRenamed` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:WorkspaceResourcesChanged` | `src/api/schema/events.rs::WorkspaceResourcesChanged` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:WorkspaceUpdated` | `src/api/schema/events.rs::WorkspaceUpdated` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:WorktreeCreated` | `src/api/schema/events.rs::WorktreeCreated` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:WorktreeOpened` | `src/api/schema/events.rs::WorktreeOpened` | `LINK_STREAM` | typed subscription event/data |
| `message:api_event:WorktreeRemoved` | `src/api/schema/events.rs::WorktreeRemoved` | `LINK_STREAM` | typed subscription event/data |
| `message:api_method:AgentExplain` | `src/api/schema.rs::AgentExplain` | `LINK_REQUEST` | typed operation |
| `message:api_method:AgentFocus` | `src/api/schema.rs::AgentFocus` | `LINK_REQUEST` | typed operation |
| `message:api_method:AgentGet` | `src/api/schema.rs::AgentGet` | `LINK_REQUEST` | typed operation |
| `message:api_method:AgentList` | `src/api/schema.rs::AgentList` | `LINK_REQUEST` | typed operation |
| `message:api_method:AgentRead` | `src/api/schema.rs::AgentRead` | `LINK_REQUEST` | typed operation |
| `message:api_method:AgentRename` | `src/api/schema.rs::AgentRename` | `LINK_REQUEST` | typed operation |
| `message:api_method:AgentSend` | `src/api/schema.rs::AgentSend` | `LINK_REQUEST` | typed operation |
| `message:api_method:AgentStart` | `src/api/schema.rs::AgentStart` | `LINK_REQUEST` | typed operation |
| `message:api_method:AttentionClear` | `src/api/schema.rs::AttentionClear` | `LINK_REQUEST` | typed operation |
| `message:api_method:AttentionList` | `src/api/schema.rs::AttentionList` | `LINK_REQUEST` | typed operation |
| `message:api_method:AttentionRaise` | `src/api/schema.rs::AttentionRaise` | `LINK_REQUEST` | typed operation |
| `message:api_method:BrowserOpen` | `src/api/schema.rs::BrowserOpen` | `LINK_REQUEST` | typed operation |
| `message:api_method:ClientWindowTitleClear` | `src/api/schema.rs::ClientWindowTitleClear` | `LINK_REQUEST` | typed operation |
| `message:api_method:ClientWindowTitleSet` | `src/api/schema.rs::ClientWindowTitleSet` | `LINK_REQUEST` | typed operation |
| `message:api_method:EventsSubscribe` | `src/api/schema.rs::EventsSubscribe` | `LINK_STREAM` | typed operation |
| `message:api_method:EventsWait` | `src/api/schema.rs::EventsWait` | `LINK_STREAM` | typed operation |
| `message:api_method:IntegrationInstall` | `src/api/schema.rs::IntegrationInstall` | `LINK_REQUEST` | typed operation |
| `message:api_method:IntegrationUninstall` | `src/api/schema.rs::IntegrationUninstall` | `LINK_REQUEST` | typed operation |
| `message:api_method:LayoutApply` | `src/api/schema.rs::LayoutApply` | `LINK_REQUEST` | typed operation |
| `message:api_method:LayoutExport` | `src/api/schema.rs::LayoutExport` | `LINK_REQUEST` | typed operation |
| `message:api_method:LayoutSetSplitRatio` | `src/api/schema.rs::LayoutSetSplitRatio` | `LINK_REQUEST` | typed operation |
| `message:api_method:NotificationShow` | `src/api/schema.rs::NotificationShow` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneClearAgentAuthority` | `src/api/schema.rs::PaneClearAgentAuthority` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneClose` | `src/api/schema.rs::PaneClose` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneCurrent` | `src/api/schema.rs::PaneCurrent` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneEdges` | `src/api/schema.rs::PaneEdges` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneFocus` | `src/api/schema.rs::PaneFocus` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneFocusDirection` | `src/api/schema.rs::PaneFocusDirection` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneGet` | `src/api/schema.rs::PaneGet` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneLayout` | `src/api/schema.rs::PaneLayout` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneList` | `src/api/schema.rs::PaneList` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneMove` | `src/api/schema.rs::PaneMove` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneNeighbor` | `src/api/schema.rs::PaneNeighbor` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneProcessInfo` | `src/api/schema.rs::PaneProcessInfo` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneRead` | `src/api/schema.rs::PaneRead` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneReleaseAgent` | `src/api/schema.rs::PaneReleaseAgent` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneRename` | `src/api/schema.rs::PaneRename` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneReportAgent` | `src/api/schema.rs::PaneReportAgent` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneReportAgentSession` | `src/api/schema.rs::PaneReportAgentSession` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneReportMetadata` | `src/api/schema.rs::PaneReportMetadata` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneResize` | `src/api/schema.rs::PaneResize` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneSendInput` | `src/api/schema.rs::PaneSendInput` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneSendKeys` | `src/api/schema.rs::PaneSendKeys` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneSendText` | `src/api/schema.rs::PaneSendText` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneSplit` | `src/api/schema.rs::PaneSplit` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneSwap` | `src/api/schema.rs::PaneSwap` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneTcpListenerResolve` | `src/api/schema.rs::PaneTcpListenerResolve` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneTcpListeners` | `src/api/schema.rs::PaneTcpListeners` | `LINK_REQUEST` | typed operation |
| `message:api_method:PaneWaitForOutput` | `src/api/schema.rs::PaneWaitForOutput` | `LINK_STREAM` | typed operation |
| `message:api_method:PaneZoom` | `src/api/schema.rs::PaneZoom` | `LINK_REQUEST` | typed operation |
| `message:api_method:Ping` | `src/api/schema.rs::Ping` | `LINK_REQUEST` | typed operation |
| `message:api_method:PluginActionInvoke` | `src/api/schema.rs::PluginActionInvoke` | `LINK_REQUEST` | typed operation |
| `message:api_method:PluginActionList` | `src/api/schema.rs::PluginActionList` | `LINK_REQUEST` | typed operation |
| `message:api_method:PluginDisable` | `src/api/schema.rs::PluginDisable` | `LINK_REQUEST` | typed operation |
| `message:api_method:PluginEnable` | `src/api/schema.rs::PluginEnable` | `LINK_REQUEST` | typed operation |
| `message:api_method:PluginLink` | `src/api/schema.rs::PluginLink` | `LINK_REQUEST` | typed operation |
| `message:api_method:PluginList` | `src/api/schema.rs::PluginList` | `LINK_REQUEST` | typed operation |
| `message:api_method:PluginLogList` | `src/api/schema.rs::PluginLogList` | `LINK_REQUEST` | typed operation |
| `message:api_method:PluginPaneClose` | `src/api/schema.rs::PluginPaneClose` | `LINK_REQUEST` | typed operation |
| `message:api_method:PluginPaneFocus` | `src/api/schema.rs::PluginPaneFocus` | `LINK_REQUEST` | typed operation |
| `message:api_method:PluginPaneOpen` | `src/api/schema.rs::PluginPaneOpen` | `LINK_REQUEST` | typed operation |
| `message:api_method:PluginUnlink` | `src/api/schema.rs::PluginUnlink` | `LINK_REQUEST` | typed operation |
| `message:api_method:ServerAgentManifests` | `src/api/schema.rs::ServerAgentManifests` | `LINK_REQUEST` | typed operation |
| `message:api_method:ServerLiveHandoff` | `src/api/schema.rs::ServerLiveHandoff` | `LINK_CONTROL` | Link request that triggers handoff; carrier exception is separate |
| `message:api_method:ServerReloadAgentManifests` | `src/api/schema.rs::ServerReloadAgentManifests` | `LINK_REQUEST` | typed operation |
| `message:api_method:ServerReloadConfig` | `src/api/schema.rs::ServerReloadConfig` | `LINK_REQUEST` | typed operation |
| `message:api_method:ServerStop` | `src/api/schema.rs::ServerStop` | `LINK_REQUEST` | typed operation |
| `message:api_method:SessionSnapshot` | `src/api/schema.rs::SessionSnapshot` | `LINK_REQUEST` | typed operation |
| `message:api_method:TabClose` | `src/api/schema.rs::TabClose` | `LINK_REQUEST` | typed operation |
| `message:api_method:TabCreate` | `src/api/schema.rs::TabCreate` | `LINK_REQUEST` | typed operation |
| `message:api_method:TabFocus` | `src/api/schema.rs::TabFocus` | `LINK_REQUEST` | typed operation |
| `message:api_method:TabGet` | `src/api/schema.rs::TabGet` | `LINK_REQUEST` | typed operation |
| `message:api_method:TabList` | `src/api/schema.rs::TabList` | `LINK_REQUEST` | typed operation |
| `message:api_method:TabMove` | `src/api/schema.rs::TabMove` | `LINK_REQUEST` | typed operation |
| `message:api_method:TabRename` | `src/api/schema.rs::TabRename` | `LINK_REQUEST` | typed operation |
| `message:api_method:WorkspaceCandidates` | `src/api/schema.rs::WorkspaceCandidates` | `LINK_REQUEST` | typed operation |
| `message:api_method:WorkspaceClose` | `src/api/schema.rs::WorkspaceClose` | `LINK_REQUEST` | typed operation |
| `message:api_method:WorkspaceCollect` | `src/api/schema.rs::WorkspaceCollect` | `LINK_REQUEST` | typed operation |
| `message:api_method:WorkspaceCreate` | `src/api/schema.rs::WorkspaceCreate` | `LINK_REQUEST` | typed operation |
| `message:api_method:WorkspaceExtend` | `src/api/schema.rs::WorkspaceExtend` | `LINK_REQUEST` | typed operation |
| `message:api_method:WorkspaceFocus` | `src/api/schema.rs::WorkspaceFocus` | `LINK_REQUEST` | typed operation |
| `message:api_method:WorkspaceGet` | `src/api/schema.rs::WorkspaceGet` | `LINK_REQUEST` | typed operation |
| `message:api_method:WorkspaceList` | `src/api/schema.rs::WorkspaceList` | `LINK_REQUEST` | typed operation |
| `message:api_method:WorkspaceMove` | `src/api/schema.rs::WorkspaceMove` | `LINK_REQUEST` | typed operation |
| `message:api_method:WorkspacePin` | `src/api/schema.rs::WorkspacePin` | `LINK_REQUEST` | typed operation |
| `message:api_method:WorkspaceRename` | `src/api/schema.rs::WorkspaceRename` | `LINK_REQUEST` | typed operation |
| `message:api_method:WorkspaceResources` | `src/api/schema.rs::WorkspaceResources` | `LINK_REQUEST` | typed operation |
| `message:api_method:WorkspaceStop` | `src/api/schema.rs::WorkspaceStop` | `LINK_REQUEST` | typed operation |
| `message:api_method:WorkspaceUnpin` | `src/api/schema.rs::WorkspaceUnpin` | `LINK_REQUEST` | typed operation |
| `message:api_method:WorktreeCreate` | `src/api/schema.rs::WorktreeCreate` | `LINK_REQUEST` | typed operation |
| `message:api_method:WorktreeList` | `src/api/schema.rs::WorktreeList` | `LINK_REQUEST` | typed operation |
| `message:api_method:WorktreeOpen` | `src/api/schema.rs::WorktreeOpen` | `LINK_REQUEST` | typed operation |
| `message:api_method:WorktreeRemove` | `src/api/schema.rs::WorktreeRemove` | `LINK_REQUEST` | typed operation |
| `message:api_result:AgentExplain` | `src/api/schema/response.rs::AgentExplain` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:AgentInfo` | `src/api/schema/response.rs::AgentInfo` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:AgentList` | `src/api/schema/response.rs::AgentList` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:AgentManifestReload` | `src/api/schema/response.rs::AgentManifestReload` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:AgentManifestStatus` | `src/api/schema/response.rs::AgentManifestStatus` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:AgentStarted` | `src/api/schema/response.rs::AgentStarted` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:AttentionCleared` | `src/api/schema/response.rs::AttentionCleared` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:AttentionList` | `src/api/schema/response.rs::AttentionList` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:AttentionRaised` | `src/api/schema/response.rs::AttentionRaised` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:ClientWindowTitle` | `src/api/schema/response.rs::ClientWindowTitle` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:ConfigReload` | `src/api/schema/response.rs::ConfigReload` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:IntegrationInstall` | `src/api/schema/response.rs::IntegrationInstall` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:IntegrationUninstall` | `src/api/schema/response.rs::IntegrationUninstall` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:LayoutApply` | `src/api/schema/response.rs::LayoutApply` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:LayoutExport` | `src/api/schema/response.rs::LayoutExport` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:LayoutSplitRatioSet` | `src/api/schema/response.rs::LayoutSplitRatioSet` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:NotificationShow` | `src/api/schema/response.rs::NotificationShow` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:Ok` | `src/api/schema/response.rs::Ok` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:OutputMatched` | `src/api/schema/response.rs::OutputMatched` | `LINK_STREAM` | typed correlated result/status/error |
| `message:api_result:PaneCurrent` | `src/api/schema/response.rs::PaneCurrent` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PaneEdges` | `src/api/schema/response.rs::PaneEdges` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PaneFocusDirection` | `src/api/schema/response.rs::PaneFocusDirection` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PaneInfo` | `src/api/schema/response.rs::PaneInfo` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PaneLayout` | `src/api/schema/response.rs::PaneLayout` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PaneList` | `src/api/schema/response.rs::PaneList` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PaneMove` | `src/api/schema/response.rs::PaneMove` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PaneNeighbor` | `src/api/schema/response.rs::PaneNeighbor` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PaneProcessInfo` | `src/api/schema/response.rs::PaneProcessInfo` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PaneRead` | `src/api/schema/response.rs::PaneRead` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PaneResize` | `src/api/schema/response.rs::PaneResize` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PaneSwap` | `src/api/schema/response.rs::PaneSwap` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PaneTcpListenerResolved` | `src/api/schema/response.rs::PaneTcpListenerResolved` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PaneTcpListeners` | `src/api/schema/response.rs::PaneTcpListeners` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PaneZoom` | `src/api/schema/response.rs::PaneZoom` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PluginActionInvoked` | `src/api/schema/response.rs::PluginActionInvoked` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PluginActionList` | `src/api/schema/response.rs::PluginActionList` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PluginDisabled` | `src/api/schema/response.rs::PluginDisabled` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PluginEnabled` | `src/api/schema/response.rs::PluginEnabled` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PluginLinked` | `src/api/schema/response.rs::PluginLinked` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PluginList` | `src/api/schema/response.rs::PluginList` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PluginLogList` | `src/api/schema/response.rs::PluginLogList` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PluginPaneClosed` | `src/api/schema/response.rs::PluginPaneClosed` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PluginPaneFocused` | `src/api/schema/response.rs::PluginPaneFocused` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PluginPaneOpened` | `src/api/schema/response.rs::PluginPaneOpened` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:PluginUnlinked` | `src/api/schema/response.rs::PluginUnlinked` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:Pong` | `src/api/schema/response.rs::Pong` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:SessionSnapshot` | `src/api/schema/response.rs::SessionSnapshot` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:SubscriptionStarted` | `src/api/schema/response.rs::SubscriptionStarted` | `LINK_STREAM` | typed correlated result/status/error |
| `message:api_result:TabCreated` | `src/api/schema/response.rs::TabCreated` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:TabInfo` | `src/api/schema/response.rs::TabInfo` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:TabList` | `src/api/schema/response.rs::TabList` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:WaitMatched` | `src/api/schema/response.rs::WaitMatched` | `LINK_STREAM` | typed correlated result/status/error |
| `message:api_result:WorkspaceCandidates` | `src/api/schema/response.rs::WorkspaceCandidates` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:WorkspaceCreated` | `src/api/schema/response.rs::WorkspaceCreated` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:WorkspaceInfo` | `src/api/schema/response.rs::WorkspaceInfo` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:WorkspaceList` | `src/api/schema/response.rs::WorkspaceList` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:WorkspaceResources` | `src/api/schema/response.rs::WorkspaceResources` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:WorktreeCreated` | `src/api/schema/response.rs::WorktreeCreated` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:WorktreeList` | `src/api/schema/response.rs::WorktreeList` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:WorktreeOpened` | `src/api/schema/response.rs::WorktreeOpened` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_result:WorktreeRemoved` | `src/api/schema/response.rs::WorktreeRemoved` | `LINK_REQUEST` | typed correlated result/status/error |
| `message:api_subscription:AttentionCleared` | `src/api/schema/events.rs::AttentionCleared` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:AttentionRaised` | `src/api/schema/events.rs::AttentionRaised` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:AttentionUpdated` | `src/api/schema/events.rs::AttentionUpdated` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:LayoutUpdated` | `src/api/schema/events.rs::LayoutUpdated` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:PaneAgentDetected` | `src/api/schema/events.rs::PaneAgentDetected` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:PaneAgentStatusChanged` | `src/api/schema/events.rs::PaneAgentStatusChanged` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:PaneClosed` | `src/api/schema/events.rs::PaneClosed` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:PaneCreated` | `src/api/schema/events.rs::PaneCreated` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:PaneExited` | `src/api/schema/events.rs::PaneExited` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:PaneFocused` | `src/api/schema/events.rs::PaneFocused` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:PaneMoved` | `src/api/schema/events.rs::PaneMoved` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:PaneOutputMatched` | `src/api/schema/events.rs::PaneOutputMatched` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:PaneScrollChanged` | `src/api/schema/events.rs::PaneScrollChanged` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:PaneTcpListenersChanged` | `src/api/schema/events.rs::PaneTcpListenersChanged` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:TabClosed` | `src/api/schema/events.rs::TabClosed` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:TabCreated` | `src/api/schema/events.rs::TabCreated` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:TabFocused` | `src/api/schema/events.rs::TabFocused` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:TabMoved` | `src/api/schema/events.rs::TabMoved` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:TabRenamed` | `src/api/schema/events.rs::TabRenamed` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:WorkspaceClosed` | `src/api/schema/events.rs::WorkspaceClosed` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:WorkspaceCreated` | `src/api/schema/events.rs::WorkspaceCreated` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:WorkspaceFocused` | `src/api/schema/events.rs::WorkspaceFocused` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:WorkspaceLifecycleChanged` | `src/api/schema/events.rs::WorkspaceLifecycleChanged` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:WorkspaceMoved` | `src/api/schema/events.rs::WorkspaceMoved` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:WorkspacePinChanged` | `src/api/schema/events.rs::WorkspacePinChanged` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:WorkspaceRenamed` | `src/api/schema/events.rs::WorkspaceRenamed` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:WorkspaceResourcesChanged` | `src/api/schema/events.rs::WorkspaceResourcesChanged` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:WorkspaceUpdated` | `src/api/schema/events.rs::WorkspaceUpdated` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:WorktreeCreated` | `src/api/schema/events.rs::WorktreeCreated` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:WorktreeOpened` | `src/api/schema/events.rs::WorktreeOpened` | `LINK_STREAM` | typed subscription event/data |
| `message:api_subscription:WorktreeRemoved` | `src/api/schema/events.rs::WorktreeRemoved` | `LINK_STREAM` | typed subscription event/data |
| `message:attachment_state:Connected` | `src/connection.rs::Connected` | `LINK_CONTROL` | attachment lifecycle state |
| `message:attachment_state:Disconnected` | `src/connection.rs::Disconnected` | `LINK_CONTROL` | attachment lifecycle state |
| `message:subscription_event_kind:PaneAgentStatusChanged` | `src/api/schema/events.rs::PaneAgentStatusChanged` | `LINK_STREAM` | typed subscription event/data |
| `message:subscription_event_kind:PaneOutputMatched` | `src/api/schema/events.rs::PaneOutputMatched` | `LINK_STREAM` | typed subscription event/data |
| `message:subscription_event_kind:ScrollChanged` | `src/api/schema/events.rs::ScrollChanged` | `LINK_STREAM` | typed subscription event/data |
| `surface:bootstrap_installer` | `src/bootstrap.rs::bootstrap_installer` | `BOOTSTRAP_EXCEPTION` | finite signed AXIS_BOOTSTRAP/1 incompatible-host installer |
| `surface:control_plane` | `src/app/control_plane.rs::control_plane` | `LINK_REQUEST` | client-owned Sessions operations |
| `surface:effects` | `src/protocol/axis_link_v1/client_runtime.rs::effects` | `LINK_STATE` | mouse, input source, config, sound, title, notification, clipboard, browser effects |
| `surface:full_tui` | `src/client/mod.rs::full_tui` | `LINK_PRESENTATION` | full TUI attachment and presentation |
| `surface:pane_listener_projection` | `src/client/port_loopback.rs::pane_listener_projection` | `LINK_STREAM` | Axis Link Port relay stream |
| `surface:platform_effect_helpers` | `src/platform/mod.rs::platform_effect_helpers` | `IN_PROCESS_NO_BOUNDARY` | local clipboard/browser/notification helpers |
| `surface:plugin_integration` | `src/app/api/plugins/env.rs::plugin_integration` | `LINK_REQUEST` | plugin/integration endpoint and capability injection |
| `surface:reconnect` | `src/connection.rs::reconnect` | `LINK_CONTROL` | attachment reconnect lifecycle |
| `surface:remote_carriers` | `src/remote/transport.rs::remote_carriers` | `TRANSPORT_ONLY` | OpenSSH, NetBird, bridge, and remote shell/stdin carry transparent Link bytes |
| `surface:runtime_api_client` | `src/connection.rs::runtime_api_client` | `LINK_REQUEST` | in-process facade to typed operations |
| `surface:semantic_ansi_kitty` | `src/server/render_stream.rs::semantic_ansi_kitty` | `LINK_PRESENTATION` | semantic, ANSI, and Kitty presentation |
| `surface:terminal_attach` | `src/server/terminal_attach.rs::terminal_attach` | `LINK_CONTROL` | attach/observe/control/takeover lifecycle |
| `surface:terminal_input_scroll_resize` | `src/server/terminal_attach.rs::terminal_input_scroll_resize` | `LINK_STREAM` | input, scroll, and resize streams |

## Reviewed physical sites

| Stable ID | Line | Primitive | Category | Classification | Final disposition |
|---|---:|---|---|---|---|
| `source:src/api/mod.rs:module:endpoint_env:128c808fcb80:1` | 13 | `endpoint_env` | `production` | `LINK_REQUEST` | physical carrier for Link request/stream semantics |
| `source:src/api/mod.rs:module:endpoint_env:d979eef5ec4b:1` | 13 | `endpoint_env` | `production` | `LINK_REQUEST` | physical carrier for Link request/stream semantics |
| `source:src/app/api/plugins/mod.rs:link_plugin_pane_launch_env:endpoint_env:8f6535ec0c1b:1` | 672 | `endpoint_env` | `production` | `LINK_CONTROL` | injects the sole canonical Axis Link endpoint into a bounded plugin pane child |
| `source:src/app/api/plugins/mod.rs:link_plugin_pane_protected_env_key:endpoint_env:a3332a4addc3:1` | 1009 | `endpoint_env` | `production` | `IN_PROCESS_NO_BOUNDARY` | in-process policy check that prevents plugin override of the canonical Link endpoint |
| `source:src/app/api/plugins/panes.rs:plugin_pane_launch_env:endpoint_env:8f6535ec0c1b:1` | 212 | `endpoint_env` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/app/api/plugins/panes.rs:plugin_pane_protected_env_key:endpoint_env:a3332a4addc3:1` | 308 | `endpoint_env` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/app/api/plugins/runtime.rs:start_plugin_command:child_stdio:3474ab04e0d0:1` | 125 | `child_stdio` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/app/api/plugins/runtime.rs:start_plugin_command:child_stdio:7b2a892e1d4c:1` | 126 | `child_stdio` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/app/api/plugins/runtime.rs:start_plugin_command:child_stdio:d1a87c0f7719:1` | 130 | `child_stdio` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/app/api/plugins/runtime.rs:start_plugin_command:endpoint_env:8f6535ec0c1b:1` | 42 | `endpoint_env` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/app/input/navigate.rs:custom_command_env:endpoint_env:8f6535ec0c1b:1` | 804 | `endpoint_env` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/app/input/navigate.rs:write_scrollback_temp_file:framing_write:5c18274a80ea:1` | 1807 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/app/mod.rs:begin:framing_write:5578d5c33d22:1` | 196 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/app/mod.rs:drop:framing_write:d0312398e516:1` | 205 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/app/theme_sync.rs:query_host_terminal_theme:framing_write:f2916a4c2b54:1` | 10 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/bootstrap.rs:read_block:framing_read:a82570845033:1` | 534 | `framing_read` | `production` | `BOOTSTRAP_EXCEPTION` | finite signed AXIS_BOOTSTRAP/1 incompatible-host installer |
| `source:src/bootstrap.rs:read_len:framing_read:74f9db44eb86:1` | 522 | `framing_read` | `production` | `BOOTSTRAP_EXCEPTION` | finite signed AXIS_BOOTSTRAP/1 incompatible-host installer |
| `source:src/cli/completion.rs:run_completion_command:framing_write:c0b560c38b0e:1` | 38 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/cli/plugin.rs:git_output:process_spawn:337a5da3a6a7:1` | 923 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/cli/plugin.rs:run_git:process_spawn:337a5da3a6a7:1` | 907 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/cli/plugin.rs:run_plugin_build_command:child_stdio:3474ab04e0d0:1` | 1147 | `child_stdio` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/cli/plugin.rs:run_plugin_build_command:child_stdio:7b2a892e1d4c:1` | 1148 | `child_stdio` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/cli/plugin.rs:run_plugin_build_command:child_stdio:d1a87c0f7719:1` | 1160 | `child_stdio` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/cli/plugin.rs:scrub_axis_runtime_env:endpoint_env:bb49373297d9:1` | 1330 | `endpoint_env` | `production` | `IN_PROCESS_NO_BOUNDARY` | scrubs inherited runtime identity from a local plugin installer child |
| `source:src/client/mod.rs:drop:framing_write:736c505cf3a0:1` | 330 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/client/mod.rs:impl_Write:framing_write:51939b9ee73f:1` | 1476 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/client/mod.rs:impl_Write:framing_write:91a6a630d86e:1` | 1477 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/client/mod.rs:impl_Write:framing_write:d39e6237c9c7:1` | 1478 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/client/mod.rs:impl_Write:framing_write:de87b7a25d56:1` | 1435 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/client/mod.rs:render_projection:framing_write:ff4eceb0c673:1` | 1420 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/client/port_loopback.rs:reconcile:tcp_socket:bd3052b7c6ab:1` | 146 | `tcp_socket` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/client/port_loopback.rs:tick:listener_accept:43889f0984ca:1` | 178 | `listener_accept` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/config/io.rs:create_remote_connection:framing_write:5c18274a80ea:1` | 647 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/config/io.rs:delete_remote_connection:framing_write:f7cc557ca2d1:1` | 710 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/config/io.rs:write_config_candidate:framing_write:c11f155edbd8:1` | 364 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/detect/manifest_update.rs:atomic_write:framing_write:de87b7a25d56:1` | 416 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/detect/manifest_update.rs:fetch_text:child_stdio:3474ab04e0d0:1` | 486 | `child_stdio` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/detect/manifest_update.rs:fetch_text:child_stdio:67303c034622:1` | 496 | `child_stdio` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/integration/env.rs:apply_pane_base_env:endpoint_env:66c52c9c495c:1` | 22 | `endpoint_env` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/integration/version.rs:enforce_agent_version:process_spawn:02ebc6b52c9a:1` | 50 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/ipc.rs:bind_local_listener:interprocess_socket:6d1cf0fa6b94:1` | 58 | `interprocess_socket` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/ipc.rs:bind_local_listener:interprocess_socket:6d1cf0fa6b94:2` | 70 | `interprocess_socket` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/ipc.rs:bind_local_listener:interprocess_socket:82977e04950a:1` | 55 | `interprocess_socket` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/ipc.rs:bind_local_listener:interprocess_socket:82977e04950a:2` | 67 | `interprocess_socket` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/ipc.rs:connect_local_stream:interprocess_socket:075c275bf1d7:1` | 28 | `interprocess_socket` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/ipc.rs:connect_local_stream:interprocess_socket:075c275bf1d7:2` | 42 | `interprocess_socket` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/ipc.rs:connect_local_stream:interprocess_socket:bc06387294d9:1` | 31 | `interprocess_socket` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/ipc.rs:connect_local_stream:interprocess_socket:bc06387294d9:2` | 45 | `interprocess_socket` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/kitty_graphics.rs:clear_all_host_graphics:framing_write:d3ff90eb8562:1` | 589 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/kitty_graphics.rs:paint_local_pane_graphics:framing_write:981445715cf7:1` | 173 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/main.rs:main:endpoint_env:0d186d459f85:1` | 925 | `endpoint_env` | `production` | `IN_PROCESS_NO_BOUNDARY` | explicit user socket override check before development default-connection dispatch; not a client-server transport or legacy fallback |
| `source:src/main.rs:main:framing_write:59b9e7fc2fe8:1` | 1041 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/main.rs:main:framing_write:5dcd1628655a:1` | 1025 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/main.rs:main:framing_write:8eeb9c3e7ca4:1` | 977 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/main.rs:set_host_color_scheme_reports:framing_write:3e7f0929f9df:1` | 53 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/pane.rs:from_handoff_fd:inherited_fd:5f1ad1de86cc:1` | 1702 | `inherited_fd` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/fallback.rs:detached_custom_command_process_platform:process_spawn:55c7e837cbef:1` | 71 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/linux.rs:detached_custom_command_process_platform:process_spawn:55c7e837cbef:1` | 1071 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/linux.rs:exec_staged_client_platform:process_spawn:f5f05bdd0562:1` | 92 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/linux.rs:impl_Fn:framing_read:74f9db44eb86:1` | 219 | `framing_read` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/linux.rs:impl_Fn:inherited_fd:6d29786fdff8:1` | 216 | `inherited_fd` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/linux.rs:read_clipboard_image_with_spawned_command_max:child_stdio:3474ab04e0d0:1` | 2347 | `child_stdio` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/linux.rs:read_clipboard_image_with_spawned_command_max:child_stdio:d1a87c0f7719:1` | 2351 | `child_stdio` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/linux.rs:read_clipboard_text_with_command:child_stdio:3474ab04e0d0:1` | 2437 | `child_stdio` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/linux.rs:read_clipboard_text_with_command:child_stdio:d1a87c0f7719:1` | 2442 | `child_stdio` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/linux.rs:run_clipboard_command:child_stdio:95eb105ddf47:1` | 2506 | `child_stdio` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/linux.rs:run_clipboard_command:child_stdio:e5ed18108d8e:1` | 2497 | `child_stdio` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/linux.rs:run_clipboard_command:framing_write:de87b7a25d56:1` | 2512 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/linux.rs:run_clipboard_image_command:child_stdio:95eb105ddf47:1` | 2480 | `child_stdio` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/linux.rs:run_clipboard_image_command:child_stdio:e5ed18108d8e:1` | 2472 | `child_stdio` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/linux.rs:run_clipboard_image_command:framing_write:de87b7a25d56:1` | 2485 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/linux.rs:write_managed_live_handoff_drop_in:framing_write:be72912f4f4f:1` | 812 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/macos.rs:detached_custom_command_process_platform:process_spawn:55c7e837cbef:1` | 229 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/macos.rs:exec_staged_client_platform:process_spawn:f5f05bdd0562:1` | 82 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/macos.rs:impl_Fn:framing_read:74f9db44eb86:1` | 198 | `framing_read` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/macos.rs:impl_Fn:inherited_fd:6d29786fdff8:1` | 195 | `inherited_fd` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/macos.rs:open_url:process_spawn:8303ab00c435:1` | 856 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/macos.rs:read_clipboard_image:process_spawn:960c82203401:1` | 870 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/macos.rs:read_clipboard_text:child_stdio:3474ab04e0d0:1` | 826 | `child_stdio` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/macos.rs:read_clipboard_text:child_stdio:d1a87c0f7719:1` | 830 | `child_stdio` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/macos.rs:read_clipboard_text:process_spawn:d3fafb0ede45:1` | 824 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/macos.rs:run_clipboard_command:child_stdio:95eb105ddf47:1` | 1116 | `child_stdio` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/macos.rs:run_clipboard_command:child_stdio:e5ed18108d8e:1` | 1107 | `child_stdio` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/macos.rs:run_clipboard_command:framing_write:de87b7a25d56:1` | 1122 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/macos.rs:run_clipboard_command:process_spawn:e1b6ce5862b2:1` | 1105 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/macos.rs:show_desktop_notification:process_spawn:05a7d5f9569c:1` | 960 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/macos.rs:write_clipboard_image:framing_write:de87b7a25d56:1` | 802 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/macos.rs:write_clipboard_image:process_spawn:960c82203401:1` | 806 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/mod.rs:acquire_with_timeout:framing_write:b8a5fa7dc530:1` | 681 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/mod.rs:attest_managed_server_child:framing_write:2f6380257e85:1` | 467 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/mod.rs:terminate_managed_daemon:process_spawn:531a2700630b:1` | 384 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/platform/windows.rs:detached_custom_command_process_with_comspec:process_spawn:72ed5dbf038f:1` | 596 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/plugin_command.rs:command_for_program:process_spawn:05a7d5f9569c:1` | 15 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/plugin_command.rs:command_for_program:process_spawn:67ff42cafba6:1` | 36 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/plugin_command.rs:command_for_program:process_spawn:ca78767147ed:1` | 32 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/protocol/axis_link_v1/carrier.rs:accept:listener_accept:43889f0984ca:1` | 63 | `listener_accept` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/protocol/axis_link_v1/carrier.rs:bridge_unchanged:framing_write:fb1a01d3368b:1` | 327 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/protocol/axis_link_v1/carrier.rs:write_envelope:framing_write:e55576538169:1` | 141 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/protocol/axis_link_v1/staging.rs:delete_finalized:filesystem_unlinkat:878f27027742:1` | 347 | `filesystem_unlinkat` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:link_anonymous_payload:filesystem_linkat:bd256f29cd72:1` | 515 | `filesystem_linkat` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:mac_create_file:filesystem_openat:6a11196b1436:1` | 985 | `filesystem_openat` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:mac_create_file:inherited_fd:13dd9b917e21:1` | 995 | `inherited_fd` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:mac_link:filesystem_linkat:8a6947c2cf50:1` | 1023 | `filesystem_linkat` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:mac_open_directory:filesystem_openat:41b3528a17ae:1` | 959 | `filesystem_openat` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:mac_open_directory:inherited_fd:13dd9b917e21:1` | 968 | `inherited_fd` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:mac_open_file:filesystem_openat:7b9d4dbf668a:1` | 1004 | `filesystem_openat` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:mac_open_file:inherited_fd:13dd9b917e21:1` | 1013 | `inherited_fd` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:mac_open_root:filesystem_mkdirat:8008e122d5de:1` | 939 | `filesystem_mkdirat` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:mac_open_root:inherited_fd:13dd9b917e21:1` | 924 | `inherited_fd` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:mac_read_dir_names:filesystem_dirfd:388be43bbc9d:1` | 1076 | `filesystem_dirfd` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:mac_read_dir_names:filesystem_dirfd:7a26aa7c0d36:1` | 1085 | `filesystem_dirfd` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:mac_read_dir_names:filesystem_dirfd:c4778682cfd7:1` | 1069 | `filesystem_dirfd` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:mac_read_dir_names:filesystem_openat:65223e581624:1` | 1060 | `filesystem_openat` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:mac_unlink_exact:filesystem_unlinkat:2ae797097bea:1` | 1047 | `filesystem_unlinkat` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:open_anonymous_payload:filesystem_openat:4107bcf9e98c:1` | 480 | `filesystem_openat` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:open_anonymous_payload:inherited_fd:13dd9b917e21:1` | 490 | `inherited_fd` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:open_root:filesystem_mkdirat:93925077fdba:1` | 444 | `filesystem_mkdirat` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:open_root:filesystem_openat:0cc607758353:1` | 416 | `filesystem_openat` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:open_root:inherited_fd:13dd9b917e21:1` | 425 | `inherited_fd` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:openat_directory:filesystem_openat:41b3528a17ae:1` | 463 | `filesystem_openat` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:openat_directory:inherited_fd:13dd9b917e21:1` | 472 | `inherited_fd` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:openat_file:filesystem_openat:65f883efedf3:1` | 497 | `filesystem_openat` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:openat_file:inherited_fd:13dd9b917e21:1` | 507 | `inherited_fd` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:read_dir_names:filesystem_dirfd:388be43bbc9d:1` | 614 | `filesystem_dirfd` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:read_dir_names:filesystem_dirfd:7a26aa7c0d36:1` | 623 | `filesystem_dirfd` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:read_dir_names:filesystem_dirfd:c4778682cfd7:1` | 607 | `filesystem_dirfd` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:read_dir_names:filesystem_openat:51761cb77ad1:1` | 597 | `filesystem_openat` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/axis_link_v1/staging.rs:write:framing_write:de87b7a25d56:1` | 794 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | private in-process blob storage anchored to reviewed filesystem descriptors; not client-server IPC |
| `source:src/protocol/render_ansi.rs:close_hyperlink:framing_write:6072126a86ff:1` | 658 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/protocol/render_ansi.rs:impl_Write:framing_write:08429fd90c2c:1` | 684 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/protocol/render_ansi.rs:impl_Write:framing_write:3a7534f665b7:1` | 425 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/protocol/render_ansi.rs:impl_Write:framing_write:5578d5c33d22:1` | 412 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/protocol/render_ansi.rs:impl_Write:framing_write:6072126a86ff:1` | 421 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/protocol/render_ansi.rs:impl_Write:framing_write:6072126a86ff:2` | 648 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/protocol/render_ansi.rs:impl_Write:framing_write:719b687ae6cb:1` | 416 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/protocol/render_ansi.rs:impl_Write:framing_write:d0312398e516:1` | 447 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/protocol/render_ansi.rs:impl_Write:framing_write:fffb646e9164:1` | 679 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/protocol/render_ansi.rs:write_all_cells:framing_write:08429fd90c2c:1` | 597 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/protocol/render_ansi.rs:write_all_cells:framing_write:a9aab158f92e:1` | 605 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/protocol/render_ansi.rs:write_all_cells:framing_write:fffb646e9164:1` | 588 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/protocol/render_ansi.rs:write_changed_cells:framing_write:a9aab158f92e:1` | 748 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/protocol/render_ansi.rs:write_host_cursor_state:framing_write:719b687ae6cb:1` | 553 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/protocol/render_ansi.rs:write_host_cursor_state:framing_write:9d52ae16260d:1` | 551 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/protocol/render_ansi.rs:write_ime_anchor_cursor_state:framing_write:719b687ae6cb:1` | 562 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/protocol/render_ansi.rs:write_ime_anchor_cursor_state:framing_write:9d52ae16260d:1` | 560 | `framing_write` | `production` | `TRANSPORT_ONLY` | physical carrier for Link |
| `source:src/pty/actor.rs:write_all_locked:framing_write:de87b7a25d56:1` | 222 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/pty/backend/unix.rs:spawn_with_portable_pty:inherited_fd:ccf237dd7f76:1` | 31 | `inherited_fd` | `pty_internal` | `IN_PROCESS_NO_BOUNDARY` | explicit PTY-internal allowlist |
| `source:src/pty/fd.rs:create_wake_pipe:inherited_fd:690544dbc894:1` | 92 | `inherited_fd` | `pty_internal` | `IN_PROCESS_NO_BOUNDARY` | explicit PTY-internal allowlist |
| `source:src/pty/fd.rs:create_wake_pipe:inherited_fd:6d29786fdff8:1` | 91 | `inherited_fd` | `pty_internal` | `IN_PROCESS_NO_BOUNDARY` | explicit PTY-internal allowlist |
| `source:src/remote/bridge.rs:bridge_command_process:process_spawn:bc05e2cc1408:1` | 347 | `process_spawn` | `production` | `TRANSPORT_ONLY` | transparent OpenSSH/NetBird Axis Link carrier |
| `source:src/remote/bridge.rs:bridge_command_process:process_spawn:bc3d871eb0b6:1` | 334 | `process_spawn` | `production` | `TRANSPORT_ONLY` | transparent OpenSSH/NetBird Axis Link carrier |
| `source:src/remote/bridge.rs:bridge_connection:child_stdio:95eb105ddf47:1` | 381 | `child_stdio` | `production` | `TRANSPORT_ONLY` | carrier/helper; application protocol migrates to Link |
| `source:src/remote/bridge.rs:bridge_connection:child_stdio:d1a87c0f7719:1` | 381 | `child_stdio` | `production` | `TRANSPORT_ONLY` | carrier/helper; application protocol migrates to Link |
| `source:src/remote/bridge.rs:copy_flush_counted:framing_write:8e4ccc8a3504:1` | 513 | `framing_write` | `production` | `TRANSPORT_ONLY` | carrier/helper; application protocol migrates to Link |
| `source:src/remote/bridge.rs:copy_flush_until_exit:framing_write:8e4ccc8a3504:1` | 479 | `framing_write` | `production` | `TRANSPORT_ONLY` | carrier/helper; application protocol migrates to Link |
| `source:src/remote/bridge.rs:impl_FnOnce:endpoint_env:24d7f35c05b9:1` | 724 | `endpoint_env` | `production` | `TRANSPORT_ONLY` | passes the canonical local endpoint to a transparent Axis Link client carrier |
| `source:src/remote/bridge.rs:impl_FnOnce:process_spawn:e078c0ea21bd:1` | 721 | `process_spawn` | `production` | `TRANSPORT_ONLY` | carrier/helper; application protocol migrates to Link |
| `source:src/remote/bridge.rs:spawn_bridge_child:child_stdio:3474ab04e0d0:1` | 529 | `child_stdio` | `production` | `TRANSPORT_ONLY` | carrier/helper; application protocol migrates to Link |
| `source:src/remote/bridge.rs:spawn_bridge_child:child_stdio:7b2a892e1d4c:1` | 530 | `child_stdio` | `production` | `TRANSPORT_ONLY` | carrier/helper; application protocol migrates to Link |
| `source:src/remote/bridge.rs:spawn_bridge_child:child_stdio:e5ed18108d8e:1` | 528 | `child_stdio` | `production` | `TRANSPORT_ONLY` | carrier/helper; application protocol migrates to Link |
| `source:src/remote/bridge.rs:start:listener_accept:43889f0984ca:1` | 78 | `listener_accept` | `production` | `TRANSPORT_ONLY` | carrier/helper; application protocol migrates to Link |
| `source:src/remote/bridge.rs:start:unix_socket:60bab16295db:1` | 65 | `unix_socket` | `production` | `TRANSPORT_ONLY` | carrier/helper; application protocol migrates to Link |
| `source:src/remote/bridge.rs:write_managed_ssh_config:framing_write:c6cc57c568fe:1` | 312 | `framing_write` | `production` | `TRANSPORT_ONLY` | carrier/helper; application protocol migrates to Link |
| `source:src/remote/host.rs:base_command:process_spawn:bc3d871eb0b6:1` | 212 | `process_spawn` | `production` | `BOOTSTRAP_EXCEPTION` | finite signed AXIS_BOOTSTRAP/1 incompatible-host installer |
| `source:src/remote/host.rs:command:process_spawn:bc05e2cc1408:1` | 122 | `process_spawn` | `production` | `BOOTSTRAP_EXCEPTION` | finite signed AXIS_BOOTSTRAP/1 incompatible-host installer |
| `source:src/remote/host.rs:run_bootstrap_command:child_stdio:3474ab04e0d0:1` | 235 | `child_stdio` | `production` | `BOOTSTRAP_EXCEPTION` | finite signed AXIS_BOOTSTRAP/1 incompatible-host installer |
| `source:src/remote/host.rs:run_bootstrap_command:child_stdio:7b2a892e1d4c:1` | 236 | `child_stdio` | `production` | `BOOTSTRAP_EXCEPTION` | finite signed AXIS_BOOTSTRAP/1 incompatible-host installer |
| `source:src/remote/host.rs:run_bootstrap_command:child_stdio:95eb105ddf47:1` | 238 | `child_stdio` | `production` | `BOOTSTRAP_EXCEPTION` | finite signed AXIS_BOOTSTRAP/1 incompatible-host installer |
| `source:src/remote/host.rs:run_bootstrap_command:child_stdio:e5ed18108d8e:1` | 234 | `child_stdio` | `production` | `BOOTSTRAP_EXCEPTION` | finite signed AXIS_BOOTSTRAP/1 incompatible-host installer |
| `source:src/remote/unix.rs:run_remote_client_bridge:unix_socket:1e264d1f1039:1` | 300 | `unix_socket` | `production` | `TRANSPORT_ONLY` | carrier/helper; application protocol migrates to Link |
| `source:src/selection.rs:write_osc52_bytes:framing_write:3e7f0929f9df:1` | 337 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/server/autodetect.rs:build_server_daemon_command:endpoint_env:65c4028d2c34:1` | 321 | `endpoint_env` | `production` | `IN_PROCESS_NO_BOUNDARY` | local daemon/session orchestration; not a client-server protocol |
| `source:src/server/autodetect.rs:build_server_daemon_command:process_spawn:5ed2b05bc206:1` | 297 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local daemon/session orchestration; not a client-server protocol |
| `source:src/server/client_transport.rs:fill:framing_read:5b5846d2bd50:1` | 169 | `framing_read` | `production` | `IN_PROCESS_NO_BOUNDARY` | OS entropy read for typed reconnect nonce; not client-server IPC |
| `source:src/server/handoff.rs:accept_and_validate_on:framing_write:ff4eceb0c673:1` | 286 | `framing_write` | `production` | `SERVER_HANDOFF_EXCEPTION` | finite reviewed live-server handoff operation |
| `source:src/server/handoff.rs:accept_with_timeout:listener_accept:43889f0984ca:1` | 532 | `listener_accept` | `production` | `SERVER_HANDOFF_EXCEPTION` | finite reviewed live-server handoff operation |
| `source:src/server/handoff.rs:bind_listener:unix_socket:12143bcca95a:1` | 260 | `unix_socket` | `production` | `SERVER_HANDOFF_EXCEPTION` | finite reviewed live-server handoff operation |
| `source:src/server/handoff.rs:receive:framing_write:2b8144716312:1` | 430 | `framing_write` | `production` | `SERVER_HANDOFF_EXCEPTION` | finite reviewed live-server handoff operation |
| `source:src/server/handoff.rs:receive:framing_write:42b719957551:1` | 370 | `framing_write` | `production` | `SERVER_HANDOFF_EXCEPTION` | finite reviewed live-server handoff operation |
| `source:src/server/handoff.rs:receive:framing_write:ff4eceb0c673:1` | 371 | `framing_write` | `production` | `SERVER_HANDOFF_EXCEPTION` | finite reviewed live-server handoff operation |
| `source:src/server/handoff.rs:receive:unix_socket:2ba41579b3ca:1` | 369 | `unix_socket` | `production` | `SERVER_HANDOFF_EXCEPTION` | finite reviewed live-server handoff operation |
| `source:src/server/handoff.rs:report_committed:framing_write:ece0da2c98a9:1` | 330 | `framing_write` | `production` | `SERVER_HANDOFF_EXCEPTION` | finite reviewed live-server handoff operation |
| `source:src/server/handoff.rs:report_owned:framing_write:b7067de991f5:1` | 464 | `framing_write` | `production` | `SERVER_HANDOFF_EXCEPTION` | finite reviewed live-server handoff operation |
| `source:src/server/handoff.rs:report_ready:framing_write:99dd3af1f2ec:1` | 448 | `framing_write` | `production` | `SERVER_HANDOFF_EXCEPTION` | finite reviewed live-server handoff operation |
| `source:src/server/handoff.rs:report_restored:framing_write:2c75c073c4b4:1` | 442 | `framing_write` | `production` | `SERVER_HANDOFF_EXCEPTION` | finite reviewed live-server handoff operation |
| `source:src/server/handoff.rs:spawn_handoff_import:process_spawn:5ed2b05bc206:1` | 95 | `process_spawn` | `production` | `SERVER_HANDOFF_EXCEPTION` | finite reviewed live-server handoff operation |
| `source:src/server/handoff.rs:spawn_handoff_import_from_verified_path:process_spawn:f4d75e18e800:1` | 133 | `process_spawn` | `production` | `SERVER_HANDOFF_EXCEPTION` | finite reviewed live-server handoff operation |
| `source:src/server/headless.rs:spawn_windows_client_accept_thread:listener_accept:43889f0984ca:1` | 609 | `listener_accept` | `production` | `TRANSPORT_ONLY` | canonical Axis Link listener acceptance |
| `source:src/server/update.rs:append:framing_write:583f62adaf6e:1` | 1482 | `framing_write` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:append:framing_write:d3ff90eb8562:1` | 1483 | `framing_write` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:append:framing_write:e47ac492d592:1` | 1484 | `framing_write` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:atomic_write:framing_write:de87b7a25d56:1` | 2811 | `framing_write` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:atomic_write:framing_write:de87b7a25d56:2` | 3358 | `framing_write` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:copy_bounded_hash:framing_write:0484b0eb24a5:1` | 2215 | `framing_write` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:create_private_file:filesystem_openat:6a11196b1436:1` | 2972 | `filesystem_openat` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:create_private_file:inherited_fd:13dd9b917e21:1` | 2982 | `inherited_fd` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:directory_names:filesystem_dirfd:388be43bbc9d:1` | 2384 | `filesystem_dirfd` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:directory_names:filesystem_dirfd:7a26aa7c0d36:1` | 2387 | `filesystem_dirfd` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:directory_names:filesystem_dirfd:c4778682cfd7:1` | 2376 | `filesystem_dirfd` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:directory_names:filesystem_openat:65223e581624:1` | 2367 | `filesystem_openat` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:impl_Read:framing_read:09cedc257c82:1` | 1197 | `framing_read` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:impl_Read:framing_write:d7cb09e1ed2a:1` | 1198 | `framing_write` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:link_named_noreplace:filesystem_linkat:483f0e9d8c8a:1` | 2303 | `filesystem_linkat` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:open_artifact_unverified:filesystem_openat:65f883efedf3:1` | 2284 | `filesystem_openat` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:open_artifact_unverified:inherited_fd:13dd9b917e21:1` | 2294 | `inherited_fd` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:open_private_file:filesystem_openat:230cbf93bc51:1` | 2952 | `filesystem_openat` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:open_private_file:inherited_fd:13dd9b917e21:1` | 2956 | `inherited_fd` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:open_private_file_unverified:filesystem_openat:bc35772a3813:1` | 3040 | `filesystem_openat` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:open_private_file_unverified:inherited_fd:13dd9b917e21:1` | 3050 | `inherited_fd` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:open_source_artifact:inherited_fd:13dd9b917e21:1` | 2156 | `inherited_fd` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:open_update_root_with_creation:filesystem_mkdirat:8008e122d5de:1` | 2902 | `filesystem_mkdirat` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:open_update_root_with_creation:inherited_fd:13dd9b917e21:1` | 2885 | `inherited_fd` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:openat_directory:filesystem_openat:41b3528a17ae:1` | 2924 | `filesystem_openat` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:openat_directory:inherited_fd:13dd9b917e21:1` | 2933 | `inherited_fd` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:persist_staged_index:framing_write:d3ff90eb8562:1` | 2124 | `framing_write` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:recover_journal:framing_read:0f263d3f436e:1` | 2482 | `framing_read` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:recover_journal:framing_read:112c306e5767:1` | 2495 | `framing_read` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:recover_journal:framing_read:74f9db44eb86:1` | 2494 | `framing_read` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:remove_named:filesystem_unlinkat:2ae797097bea:1` | 3075 | `filesystem_unlinkat` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/server/update.rs:rename_named:filesystem_renameat:31bdb5b26d5f:1` | 3059 | `filesystem_renameat` | `administrative` | `ADMINISTRATIVE_EXCEPTION` | finite update filesystem and journal operation; not Link transport |
| `source:src/session.rs:active_api_socket_path:endpoint_env:14d952511f85:1` | 176 | `endpoint_env` | `production` | `IN_PROCESS_NO_BOUNDARY` | local daemon/session orchestration; not a client-server protocol |
| `source:src/session.rs:active_restart_after_update_guidance:endpoint_env:23327ca308bd:1` | 132 | `endpoint_env` | `production` | `IN_PROCESS_NO_BOUNDARY` | local daemon/session orchestration; not a client-server protocol |
| `source:src/session.rs:active_restart_after_update_guidance:endpoint_env:5bf1022b2e68:1` | 136 | `endpoint_env` | `production` | `IN_PROCESS_NO_BOUNDARY` | local daemon/session orchestration; not a client-server protocol |
| `source:src/session.rs:configure_from_args:endpoint_env:0d186d459f85:1` | 79 | `endpoint_env` | `production` | `IN_PROCESS_NO_BOUNDARY` | local daemon/session orchestration; not a client-server protocol |
| `source:src/session.rs:impl_FnOnce:endpoint_env:65c4028d2c34:1` | 423 | `endpoint_env` | `production` | `IN_PROCESS_NO_BOUNDARY` | local daemon/session orchestration; not a client-server protocol |
| `source:src/session.rs:impl_FnOnce:process_spawn:e078c0ea21bd:1` | 414 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local daemon/session orchestration; not a client-server protocol |
| `source:src/sound.rs:output:process_spawn:fffab0dc8bff:1` | 170 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/sound.rs:play_bytes:framing_write:528f9e7ec13c:1` | 74 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/sound.rs:run_player:process_spawn:cfb16d6364f8:1` | 100 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/sound.rs:run_windows_player:process_spawn:4dd2b204a0d7:1` | 145 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/terminal_modes.rs:clear_host_mouse_reporting:framing_write:c35e2cdede9e:1` | 9 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/terminal_notify.rs:show_notification:framing_write:9278c652102c:1` | 53 | `framing_write` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/update.rs:check_homebrew_latest:process_spawn:93608dbba91b:1` | 552 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/update.rs:download_signed_artifact:process_spawn:93608dbba91b:1` | 809 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/update.rs:fetch_json_manifest:process_spawn:93608dbba91b:1` | 334 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/update.rs:running_update_targets:endpoint_env:9781959c9362:1` | 1114 | `endpoint_env` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/update.rs:write_framed:framing_write:45fa685b5cc6:1` | 639 | `framing_write` | `production` | `BOOTSTRAP_EXCEPTION` | finite signed AXIS_BOOTSTRAP/1 incompatible-host installer |
| `source:src/update.rs:write_framed:framing_write:8114cb18c03c:1` | 634 | `framing_write` | `production` | `BOOTSTRAP_EXCEPTION` | finite signed AXIS_BOOTSTRAP/1 incompatible-host installer |
| `source:src/update.rs:write_framed:framing_write:b51fb0f78e2d:1` | 635 | `framing_write` | `production` | `BOOTSTRAP_EXCEPTION` | finite signed AXIS_BOOTSTRAP/1 incompatible-host installer |
| `source:src/workspace/git/discovery.rs:git_trimmed_stdout:process_spawn:16ac8e4591bf:1` | 219 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/workspace/git/status.rs:git_ahead_behind_between:process_spawn:16ac8e4591bf:1` | 221 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/workspace/git/test_support.rs:run_git:process_spawn:16ac8e4591bf:1` | 39 | `process_spawn` | `test_only` | `IN_PROCESS_NO_BOUNDARY` | explicit test-only helper allowlist |
| `source:src/worktree.rs:checkout_has_dirty_files:process_spawn:16ac8e4591bf:1` | 202 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/worktree.rs:git_common_worktrees_dir:process_spawn:16ac8e4591bf:1` | 378 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/worktree.rs:list_existing_worktrees:process_spawn:16ac8e4591bf:1` | 474 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/worktree.rs:local_branch_exists:process_spawn:16ac8e4591bf:1` | 268 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |
| `source:src/worktree.rs:run_worktree_command:process_spawn:f6ce5449a4fa:1` | 309 | `process_spawn` | `production` | `IN_PROCESS_NO_BOUNDARY` | local helper, not a client-server boundary |

## Semantic schema input

**168 public declarations** are captured verbatim in the machine manifest, including payload fields/types, serde defaults/renames, status/error/correlation envelopes, subscription event kind/data, attachment state, and presentation/input supporting declarations.

## Closed exception grammar

### `bootstrap`
Sites: `source:src/bootstrap.rs:read_block:framing_read:a82570845033:1`, `source:src/bootstrap.rs:read_len:framing_read:74f9db44eb86:1`, `source:src/remote/host.rs:base_command:process_spawn:bc3d871eb0b6:1`, `source:src/remote/host.rs:command:process_spawn:bc05e2cc1408:1`, `source:src/remote/host.rs:run_bootstrap_command:child_stdio:3474ab04e0d0:1`, `source:src/remote/host.rs:run_bootstrap_command:child_stdio:7b2a892e1d4c:1`, `source:src/remote/host.rs:run_bootstrap_command:child_stdio:95eb105ddf47:1`, `source:src/remote/host.rs:run_bootstrap_command:child_stdio:e5ed18108d8e:1`, `source:src/update.rs:write_framed:framing_write:45fa685b5cc6:1`, `source:src/update.rs:write_framed:framing_write:8114cb18c03c:1`, `source:src/update.rs:write_framed:framing_write:b51fb0f78e2d:1`.
Operations: `probe`, `install`.
Messages/files: `AXIS_BOOTSTRAP/1`, `STATE`, `READY`, `ERROR`, `signed_manifest`, `artifact`.

### `server_handoff`
Sites: `source:src/server/handoff.rs:accept_and_validate_on:framing_write:ff4eceb0c673:1`, `source:src/server/handoff.rs:accept_with_timeout:listener_accept:43889f0984ca:1`, `source:src/server/handoff.rs:bind_listener:unix_socket:12143bcca95a:1`, `source:src/server/handoff.rs:receive:framing_write:2b8144716312:1`, `source:src/server/handoff.rs:receive:framing_write:42b719957551:1`, `source:src/server/handoff.rs:receive:framing_write:ff4eceb0c673:1`, `source:src/server/handoff.rs:receive:unix_socket:2ba41579b3ca:1`, `source:src/server/handoff.rs:report_committed:framing_write:ece0da2c98a9:1`, `source:src/server/handoff.rs:report_owned:framing_write:b7067de991f5:1`, `source:src/server/handoff.rs:report_ready:framing_write:99dd3af1f2ec:1`, `source:src/server/handoff.rs:report_restored:framing_write:2c75c073c4b4:1`, `source:src/server/handoff.rs:spawn_handoff_import:process_spawn:5ed2b05bc206:1`, `source:src/server/handoff.rs:spawn_handoff_import_from_verified_path:process_spawn:f4d75e18e800:1`.
Operations: `prepare`, `transfer_listener`, `transfer_state`, `acknowledge`, `abort`.
Messages/files: `PREPARE`, `LISTENER`, `STATE`, `ACK`, `ABORT`.

### `pty_internal`
Sites: `source:src/pty/backend/unix.rs:spawn_with_portable_pty:inherited_fd:ccf237dd7f76:1`, `source:src/pty/fd.rs:create_wake_pipe:inherited_fd:690544dbc894:1`, `source:src/pty/fd.rs:create_wake_pipe:inherited_fd:6d29786fdff8:1`.
Operations: `allocate_pty`, `transfer_pty_fd`.
Messages/files: none.

### `test_only`
Sites: `source:src/workspace/git/test_support.rs:run_git:process_spawn:16ac8e4591bf:1`.
Operations: `create_git_fixture`.
Messages/files: `src/workspace/git/test_support.rs`.

### `administrative`
Sites: `source:src/server/update.rs:append:framing_write:583f62adaf6e:1`, `source:src/server/update.rs:append:framing_write:d3ff90eb8562:1`, `source:src/server/update.rs:append:framing_write:e47ac492d592:1`, `source:src/server/update.rs:atomic_write:framing_write:de87b7a25d56:1`, `source:src/server/update.rs:atomic_write:framing_write:de87b7a25d56:2`, `source:src/server/update.rs:copy_bounded_hash:framing_write:0484b0eb24a5:1`, `source:src/server/update.rs:create_private_file:filesystem_openat:6a11196b1436:1`, `source:src/server/update.rs:create_private_file:inherited_fd:13dd9b917e21:1`, `source:src/server/update.rs:directory_names:filesystem_dirfd:388be43bbc9d:1`, `source:src/server/update.rs:directory_names:filesystem_dirfd:7a26aa7c0d36:1`, `source:src/server/update.rs:directory_names:filesystem_dirfd:c4778682cfd7:1`, `source:src/server/update.rs:directory_names:filesystem_openat:65223e581624:1`, `source:src/server/update.rs:impl_Read:framing_read:09cedc257c82:1`, `source:src/server/update.rs:impl_Read:framing_write:d7cb09e1ed2a:1`, `source:src/server/update.rs:link_named_noreplace:filesystem_linkat:483f0e9d8c8a:1`, `source:src/server/update.rs:open_artifact_unverified:filesystem_openat:65f883efedf3:1`, `source:src/server/update.rs:open_artifact_unverified:inherited_fd:13dd9b917e21:1`, `source:src/server/update.rs:open_private_file:filesystem_openat:230cbf93bc51:1`, `source:src/server/update.rs:open_private_file:inherited_fd:13dd9b917e21:1`, `source:src/server/update.rs:open_private_file_unverified:filesystem_openat:bc35772a3813:1`, `source:src/server/update.rs:open_private_file_unverified:inherited_fd:13dd9b917e21:1`, `source:src/server/update.rs:open_source_artifact:inherited_fd:13dd9b917e21:1`, `source:src/server/update.rs:open_update_root_with_creation:filesystem_mkdirat:8008e122d5de:1`, `source:src/server/update.rs:open_update_root_with_creation:inherited_fd:13dd9b917e21:1`, `source:src/server/update.rs:openat_directory:filesystem_openat:41b3528a17ae:1`, `source:src/server/update.rs:openat_directory:inherited_fd:13dd9b917e21:1`, `source:src/server/update.rs:persist_staged_index:framing_write:d3ff90eb8562:1`, `source:src/server/update.rs:recover_journal:framing_read:0f263d3f436e:1`, `source:src/server/update.rs:recover_journal:framing_read:112c306e5767:1`, `source:src/server/update.rs:recover_journal:framing_read:74f9db44eb86:1`, `source:src/server/update.rs:remove_named:filesystem_unlinkat:2ae797097bea:1`, `source:src/server/update.rs:rename_named:filesystem_renameat:31bdb5b26d5f:1`.
Operations: `stage`, `recover`, `activate`, `rollback`.
Messages/files: `src/server/update.rs`.

## Coverage

Total records: **648**; physical sites: **247**; logical/typed records: **233**; semantic declarations: **168**.

Classifications: `ADMINISTRATIVE_EXCEPTION`=32, `BOOTSTRAP_EXCEPTION`=12, `IN_PROCESS_NO_BOUNDARY`=137, `LINK_CONTROL`=6, `LINK_PRESENTATION`=2, `LINK_REQUEST`=152, `LINK_STATE`=1, `LINK_STREAM`=72, `SCHEMA_INPUT`=168, `SERVER_HANDOFF_EXCEPTION`=13, `TRANSPORT_ONLY`=53.

Physical primitives: `child_stdio`=29, `endpoint_env`=19, `filesystem_dirfd`=9, `filesystem_linkat`=3, `filesystem_mkdirat`=3, `filesystem_openat`=15, `filesystem_renameat`=1, `filesystem_unlinkat`=3, `framing_read`=9, `framing_write`=75, `inherited_fd`=21, `interprocess_socket`=8, `listener_accept`=5, `process_spawn`=42, `tcp_socket`=1, `unix_socket`=4.

The guard rejects new, removed, moved, or edited production sites; arbitrary `.accept()` and clap `Command` are not communication primitives. Test-only and PTY-internal boundaries are finite exact-path/site allowlists.
