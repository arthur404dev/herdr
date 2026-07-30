pub mod client;
mod event_hub;
pub mod schema;
mod status;

pub use event_hub::EventHub;
pub use status::{read_runtime_status_at, RuntimeStatus};

use std::path::PathBuf;

use crate::api::schema::{Method, Request};

pub const SOCKET_PATH_ENV_VAR: &str = "AXIS_SOCKET_PATH";

pub(crate) fn request_changes_ui(request: &Request) -> bool {
    matches!(
        &request.method,
        Method::ServerReloadConfig(_)
            | Method::ServerReloadAgentManifests(_)
            | Method::NotificationShow(_)
            | Method::AttentionRaise(_)
            | Method::AttentionClear(_)
            | Method::WorkspaceCreate(_)
            | Method::WorkspaceFocus(_)
            | Method::WorkspaceRename(_)
            | Method::WorkspaceMove(_)
            | Method::WorkspaceClose(_)
            | Method::WorktreeCreate(_)
            | Method::WorktreeOpen(_)
            | Method::WorktreeRemove(_)
            | Method::TabCreate(_)
            | Method::TabFocus(_)
            | Method::TabRename(_)
            | Method::TabMove(_)
            | Method::TabClose(_)
            | Method::LayoutApply(_)
            | Method::LayoutSetSplitRatio(_)
            | Method::AgentRename(_)
            | Method::AgentFocus(_)
            | Method::AgentStart(_)
            | Method::PaneSplit(_)
            | Method::PaneSwap(_)
            | Method::PaneMove(_)
            | Method::PaneZoom(_)
            | Method::PaneFocusDirection(_)
            | Method::PaneResize(_)
            | Method::PaneFocus(_)
            | Method::PaneRename(_)
            | Method::PaneReportAgent(_)
            | Method::PaneReportAgentSession(_)
            | Method::PaneReportMetadata(_)
            | Method::PaneClearAgentAuthority(_)
            | Method::PaneReleaseAgent(_)
            | Method::PaneClose(_)
            | Method::PluginActionInvoke(_)
            | Method::PluginPaneOpen(_)
            | Method::PluginPaneFocus(_)
            | Method::PluginPaneClose(_)
    )
}

pub struct ApiRequestMessage {
    pub request: Request,
    pub respond_to: std::sync::mpsc::Sender<String>,
    pub response_written: Option<std::sync::mpsc::Receiver<std::io::Result<()>>>,
}

pub fn link_socket_path() -> PathBuf {
    crate::session::active_api_socket_path()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::schema::{
        AttentionClearParams, AttentionRaiseParams, AttentionSeverity, EmptyParams,
    };

    #[test]
    fn explicit_attention_mutations_request_client_redraws_but_list_does_not() {
        let request = |method| Request {
            id: "attention".into(),
            method,
        };
        assert!(request_changes_ui(&request(Method::AttentionRaise(
            AttentionRaiseParams {
                source: "plugin".into(),
                key: "review".into(),
                title: "Review".into(),
                body: None,
                severity: AttentionSeverity::Warning,
                workspace_id: None,
                tab_id: None,
                pane_id: None,
            },
        ))));
        assert!(request_changes_ui(&request(Method::AttentionClear(
            AttentionClearParams {
                source: "plugin".into(),
                key: "review".into(),
            },
        ))));
        assert!(!request_changes_ui(&request(Method::AttentionList(
            EmptyParams::default(),
        ))));
    }
}
