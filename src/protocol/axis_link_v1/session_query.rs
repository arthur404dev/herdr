use crate::api::schema::AgentStatus;
use crate::control_plane::{
    validate_session_catalog, HostCapabilities, SessionActivityProjection, SessionCandidate,
    SessionRecord, SessionRef, SessionRuntimeProjection, SessionWorkspaceProjection,
};

use super::generated;

const MAX_DIAGNOSTIC_BYTES: usize = 4096;

pub(crate) fn list_to_link(
    sessions: Vec<SessionRecord>,
    candidates: Vec<SessionCandidate>,
    capabilities: HostCapabilities,
) -> generated::HostSessionListResult {
    generated::HostSessionListResult {
        sessions: sessions.into_iter().map(record_to_link).collect(),
        candidates: candidates
            .into_iter()
            .map(|candidate| generated::HostSessionCandidate {
                suggested_name: candidate.suggested_name,
                root: candidate.root,
            })
            .collect(),
        capabilities: Some(generated::HostSessionCapabilities {
            host: capabilities.host,
            session: capabilities.session,
        }),
    }
}

pub(crate) fn list_from_link(
    value: generated::HostSessionListResult,
    connection: &str,
) -> Result<(Vec<SessionRecord>, Vec<SessionCandidate>, HostCapabilities), String> {
    if value.sessions.len() > crate::control_plane::MAX_CATALOG_SESSIONS
        || value.candidates.len() > crate::control_plane::MAX_CATALOG_SESSIONS
    {
        return Err("host session list is too large".into());
    }
    let sessions = value
        .sessions
        .into_iter()
        .map(|session| record_from_link(session, connection))
        .collect::<Result<Vec<_>, _>>()?;
    let candidates = value
        .candidates
        .into_iter()
        .map(|candidate| {
            valid_text("candidate name", &candidate.suggested_name)?;
            valid_text("candidate root", &candidate.root)?;
            Ok(SessionCandidate {
                suggested_name: candidate.suggested_name,
                root: candidate.root,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let capabilities = value.capabilities.ok_or("missing host capabilities")?;
    if capabilities.host.len() > 16
        || capabilities.session.len() > 16
        || capabilities
            .host
            .iter()
            .chain(&capabilities.session)
            .any(|action| valid_text("capability", action).is_err())
    {
        return Err("invalid host capabilities".into());
    }
    Ok((
        sessions,
        candidates,
        HostCapabilities {
            host: capabilities.host,
            session: capabilities.session,
        },
    ))
}

pub(crate) fn catalog_to_link(
    sessions: Vec<SessionRuntimeProjection>,
    diagnostics: Vec<(String, String)>,
) -> generated::HostSessionCatalogResult {
    generated::HostSessionCatalogResult {
        sessions: sessions.into_iter().map(projection_to_link).collect(),
        diagnostics: diagnostics
            .into_iter()
            .map(|(session_id, detail)| generated::HostSessionDiagnostic {
                session_id,
                detail: detail.chars().take(MAX_DIAGNOSTIC_BYTES).collect(),
            })
            .collect(),
    }
}

pub(crate) fn catalog_from_link(
    value: generated::HostSessionCatalogResult,
    connection: &str,
) -> Result<(Vec<SessionRuntimeProjection>, Vec<String>), String> {
    if value.sessions.len() > crate::control_plane::MAX_CATALOG_SESSIONS
        || value.diagnostics.len() > crate::control_plane::MAX_CATALOG_SESSIONS
    {
        return Err("host session catalog is too large".into());
    }
    let sessions = value
        .sessions
        .into_iter()
        .map(|projection| projection_from_link(projection, connection))
        .collect::<Result<Vec<_>, _>>()?;
    validate_session_catalog(&sessions).map_err(|_| "invalid host session catalog".to_owned())?;
    let diagnostics = value
        .diagnostics
        .into_iter()
        .map(|diagnostic| {
            valid_text("diagnostic session", &diagnostic.session_id)?;
            valid_text("diagnostic detail", &diagnostic.detail)?;
            Ok(format!("{}: {}", diagnostic.session_id, diagnostic.detail))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok((sessions, diagnostics))
}

pub(crate) fn inspect_to_link(session: SessionRecord) -> generated::HostSessionInspectResult {
    generated::HostSessionInspectResult {
        session: Some(record_to_link(session)),
    }
}

pub(crate) fn inspect_from_link(
    value: generated::HostSessionInspectResult,
    connection: &str,
) -> Result<SessionRecord, String> {
    record_from_link(
        value.session.ok_or("missing inspected session")?,
        connection,
    )
}

pub(crate) fn api_snapshot_projection(
    session: &str,
    snapshot: generated::ApiResultSessionSnapshot,
) -> Result<SessionRuntimeProjection, String> {
    let projection = SessionRuntimeProjection {
        session: SessionRef {
            connection: "local".into(),
            session: session.into(),
        },
        workspaces: snapshot
            .workspaces
            .into_iter()
            .map(|workspace| {
                Ok(SessionWorkspaceProjection {
                    workspace_id: required_text("workspace id", workspace.workspace_id)?,
                    label: required_text("workspace label", workspace.label)?,
                    focused: workspace.focused.unwrap_or(false),
                    agent_status: status_from_link(
                        workspace
                            .agent_status
                            .ok_or("missing workspace agent status")?,
                    )?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?,
        activities: snapshot
            .agents
            .into_iter()
            .map(|agent| {
                let agent_id = required_text("agent id", agent.terminal_id)?;
                let label = agent
                    .display_agent
                    .or(agent.name)
                    .or(agent.agent)
                    .unwrap_or_else(|| agent_id.clone());
                valid_text("agent label", &label)?;
                Ok(SessionActivityProjection {
                    agent_id,
                    workspace_id: required_text("agent workspace id", agent.workspace_id)?,
                    tab_id: required_text("agent tab id", agent.tab_id)?,
                    pane_id: required_text("agent pane id", agent.pane_id)?,
                    label,
                    agent_status: status_from_link(
                        agent.agent_status.ok_or("missing agent status")?,
                    )?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?,
    };
    projection
        .validate()
        .map_err(|_| "invalid session runtime projection".to_owned())?;
    Ok(projection)
}

fn record_to_link(session: SessionRecord) -> generated::HostSessionRecord {
    generated::HostSessionRecord {
        session_id: session.reference.session,
        running: session.running,
        root: session.root,
        configured: session.configured,
        root_conflict: session.root_conflict,
    }
}

fn record_from_link(
    session: generated::HostSessionRecord,
    connection: &str,
) -> Result<SessionRecord, String> {
    let record = SessionRecord {
        reference: SessionRef {
            connection: connection.into(),
            session: session.session_id,
        },
        running: session.running,
        root: session.root,
        configured: session.configured,
        root_conflict: session.root_conflict,
    };
    record
        .reference
        .validate()
        .map_err(|_| "invalid host session record".to_owned())?;
    if record
        .root
        .as_deref()
        .is_some_and(|root| root.is_empty() || root.len() > MAX_DIAGNOSTIC_BYTES)
    {
        return Err("invalid host session root".into());
    }
    Ok(record)
}

fn projection_to_link(session: SessionRuntimeProjection) -> generated::HostSessionProjection {
    generated::HostSessionProjection {
        session_id: session.session.session,
        workspaces: session
            .workspaces
            .into_iter()
            .map(|workspace| generated::HostWorkspaceProjection {
                workspace_id: workspace.workspace_id,
                label: workspace.label,
                focused: workspace.focused,
                agent_status: status_to_link(workspace.agent_status),
            })
            .collect(),
        activities: session
            .activities
            .into_iter()
            .map(|activity| generated::HostAgentProjection {
                agent_id: activity.agent_id,
                workspace_id: activity.workspace_id,
                tab_id: activity.tab_id,
                pane_id: activity.pane_id,
                label: activity.label,
                agent_status: status_to_link(activity.agent_status),
            })
            .collect(),
    }
}

fn projection_from_link(
    session: generated::HostSessionProjection,
    connection: &str,
) -> Result<SessionRuntimeProjection, String> {
    Ok(SessionRuntimeProjection {
        session: SessionRef {
            connection: connection.into(),
            session: session.session_id,
        },
        workspaces: session
            .workspaces
            .into_iter()
            .map(|workspace| {
                Ok(SessionWorkspaceProjection {
                    workspace_id: workspace.workspace_id,
                    label: workspace.label,
                    focused: workspace.focused,
                    agent_status: status_from_link(workspace.agent_status)?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?,
        activities: session
            .activities
            .into_iter()
            .map(|activity| {
                Ok(SessionActivityProjection {
                    agent_id: activity.agent_id,
                    workspace_id: activity.workspace_id,
                    tab_id: activity.tab_id,
                    pane_id: activity.pane_id,
                    label: activity.label,
                    agent_status: status_from_link(activity.agent_status)?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?,
    })
}

fn status_to_link(status: AgentStatus) -> i32 {
    (match status {
        AgentStatus::Idle => generated::ApiResultAgentStatus::Idle,
        AgentStatus::Working => generated::ApiResultAgentStatus::Working,
        AgentStatus::Blocked => generated::ApiResultAgentStatus::Blocked,
        AgentStatus::Done => generated::ApiResultAgentStatus::Done,
        AgentStatus::Unknown => generated::ApiResultAgentStatus::Unknown,
    }) as i32
}

pub(crate) fn status_from_link(status: i32) -> Result<AgentStatus, String> {
    match generated::ApiResultAgentStatus::try_from(status).map_err(|_| "invalid agent status")? {
        generated::ApiResultAgentStatus::Idle => Ok(AgentStatus::Idle),
        generated::ApiResultAgentStatus::Working => Ok(AgentStatus::Working),
        generated::ApiResultAgentStatus::Blocked => Ok(AgentStatus::Blocked),
        generated::ApiResultAgentStatus::Done => Ok(AgentStatus::Done),
        generated::ApiResultAgentStatus::Unknown => Ok(AgentStatus::Unknown),
        generated::ApiResultAgentStatus::Unspecified => Err("invalid agent status".into()),
    }
}

pub(crate) fn status_to_wire(status: AgentStatus) -> i32 {
    status_to_link(status)
}

fn required_text(field: &str, value: Option<String>) -> Result<String, String> {
    let value = value.ok_or_else(|| format!("missing {field}"))?;
    valid_text(field, &value)?;
    Ok(value)
}

fn valid_text(field: &str, value: &str) -> Result<(), String> {
    if value.is_empty() || value.len() > MAX_DIAGNOSTIC_BYTES {
        Err(format!("invalid {field}"))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_session_queries_bind_remote_connection_and_round_trip_projections() {
        let record = SessionRecord {
            reference: SessionRef {
                connection: "local".into(),
                session: "default".into(),
            },
            running: true,
            root: Some("/work".into()),
            configured: true,
            root_conflict: false,
        };
        let (records, _, capabilities) = list_from_link(
            list_to_link(
                vec![record],
                vec![SessionCandidate {
                    suggested_name: "next".into(),
                    root: "/next".into(),
                }],
                HostCapabilities {
                    host: vec!["inspect".into()],
                    session: vec!["focus".into()],
                },
            ),
            "dev-prometheus",
        )
        .unwrap();
        assert_eq!(records[0].reference.connection, "dev-prometheus");
        assert_eq!(capabilities.session, ["focus"]);

        let projection = SessionRuntimeProjection {
            session: records[0].reference.clone(),
            workspaces: vec![SessionWorkspaceProjection {
                workspace_id: "workspace-1".into(),
                label: "Workspace".into(),
                focused: true,
                agent_status: AgentStatus::Working,
            }],
            activities: vec![SessionActivityProjection {
                agent_id: "agent-1".into(),
                workspace_id: "workspace-1".into(),
                tab_id: "tab-1".into(),
                pane_id: "pane-1".into(),
                label: "Pi".into(),
                agent_status: AgentStatus::Working,
            }],
        };
        let (decoded, diagnostics) = catalog_from_link(
            catalog_to_link(vec![projection], vec![("other".into(), "offline".into())]),
            "dev-prometheus",
        )
        .unwrap();
        assert_eq!(decoded[0].session.connection, "dev-prometheus");
        assert_eq!(decoded[0].workspaces[0].label, "Workspace");
        assert_eq!(decoded[0].activities[0].label, "Pi");
        assert_eq!(diagnostics, ["other: offline"]);
    }
}
