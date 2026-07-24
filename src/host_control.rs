//! Host-local session control and its bounded, protocol-only stdio adapter.

use std::io::{BufRead, BufReader, Read, Write};
use std::time::{Duration, Instant};

use crate::control_plane::{
    ControlError, ControlErrorCode, ControlErrorData, HostCapabilities, HostControlRequest,
    HostControlResponse, HostRequest, HostResult, SessionCandidate, SessionRecord, SessionRef,
    SessionRuntimeProjection, HOST_CONTROL_PROTOCOL_VERSION, MAX_CATALOG_ENTITIES,
    MAX_CATALOG_SESSIONS, MAX_REQUEST_ID_LEN,
};

const LOCAL_CONNECTION: &str = "local";
const MAX_MESSAGE_BYTES: usize = 64 * 1024;
const SESSION_CATALOG_API_TIMEOUT: Duration = Duration::from_millis(250);
const SESSION_CATALOG_TOTAL_TIMEOUT: Duration = Duration::from_secs(1);
// Covers the response envelope and worst-case JSON escaping of a maximum-length request ID.
const SESSION_CATALOG_RESPONSE_MARGIN: usize = MAX_REQUEST_ID_LEN * 6 + 128;

pub struct HostControl;

impl HostControl {
    pub fn execute(&self, request: HostControlRequest) -> HostControlResponse {
        let id = request.id.clone();
        if let Err(code) = request.validate() {
            return error(id, code, error_message(code));
        }
        match self.execute_valid(request.request) {
            Ok(result) => bounded_success(id, result),
            Err((code, message)) => error(id, code, message),
        }
    }

    fn execute_valid(
        &self,
        request: HostRequest,
    ) -> Result<HostResult, (ControlErrorCode, String)> {
        match request {
            HostRequest::HostStatus {} => Ok(HostResult::HostStatus {
                axis_version: env!("CARGO_PKG_VERSION").into(),
                protocol_version: HOST_CONTROL_PROTOCOL_VERSION,
                executable: std::env::current_exe()
                    .map(|path| path.to_string_lossy().into_owned())
                    .unwrap_or_else(|_| "axis".into()),
                capabilities: HostCapabilities {
                    host: vec!["inspect".into()],
                    session: vec![
                        "inspect".into(),
                        "focus".into(),
                        "start".into(),
                        "stop".into(),
                        "reset".into(),
                        "catalog".into(),
                    ],
                },
            }),
            HostRequest::SessionList {} => {
                session_catalog().map(|(sessions, candidates)| HostResult::SessionList {
                    sessions,
                    candidates,
                })
            }
            HostRequest::SessionCatalog {} => {
                session_runtime_catalog().map(|sessions| HostResult::SessionCatalog { sessions })
            }
            HostRequest::SessionCreate { session, root } => {
                let target = target(&session)?;
                let configured = crate::config::Config::load()
                    .config
                    .sessions
                    .get(&session)
                    .map(|configured| configured.root.clone());
                let root = root.as_deref().or(configured.as_deref());
                let root = root
                    .map(crate::session::resolve_root)
                    .transpose()
                    .map_err(|message| (ControlErrorCode::Validation, message))?;
                crate::session::create_session(target.as_deref(), root.as_deref())
                    .map(|info| HostResult::SessionCreated {
                        session: record(info),
                    })
                    .map_err(create_error)
            }
            HostRequest::SessionStart { session } => {
                let target = target(&session)?;
                crate::session::start_existing_session(target.as_deref())
                    .map(|info| HostResult::SessionStarted {
                        session: record(info),
                    })
                    .map_err(start_error)
            }
            HostRequest::SessionInspect { session } => {
                let target = target(&session)?;
                let info = existing(target.as_deref(), &session)?;
                Ok(HostResult::SessionInspected {
                    session: record(info),
                })
            }
            HostRequest::SessionStop { session } => {
                let target = target(&session)?;
                let info = existing(target.as_deref(), &session)?;
                let already_stopped = !info.running;
                if !already_stopped {
                    crate::session::stop_session(target.as_deref()).map_err(stop_error)?;
                }
                Ok(HostResult::SessionStopped {
                    session: reference(&session),
                    already_stopped,
                })
            }
            HostRequest::SessionReset { session } => {
                let target = target(&session)?;
                let info = existing(target.as_deref(), &session)?;
                let already_stopped = !info.running;
                if !already_stopped {
                    crate::session::stop_session(target.as_deref()).map_err(stop_error)?;
                }
                crate::persist::clear_for(target.as_deref()).map_err(internal)?;
                Ok(HostResult::SessionReset {
                    session: reference(&session),
                    already_stopped,
                })
            }
            HostRequest::SessionDelete { session } => {
                let target = target(&session)?;
                if target.is_none() {
                    return Err((
                        ControlErrorCode::Validation,
                        "default session metadata cannot be deleted".into(),
                    ));
                }
                if !crate::session::session_exists(target.as_deref()) {
                    return Ok(HostResult::SessionDeleted {
                        session: reference(&session),
                        already_absent: true,
                    });
                }
                if crate::session::session_info(target.as_deref()).running {
                    return Err((ControlErrorCode::InUse, "session is running".into()));
                }
                crate::session::delete_session(&session).map_err(internal_message)?;
                Ok(HostResult::SessionDeleted {
                    session: reference(&session),
                    already_absent: false,
                })
            }
        }
    }
}

/// Serve exactly one newline-delimited request and write exactly one response.
pub fn serve_stdio<R: Read, W: Write>(reader: R, mut writer: W) -> std::io::Result<()> {
    let mut input = BufReader::new(reader.take((MAX_MESSAGE_BYTES + 1) as u64));
    let mut bytes = Vec::new();
    input.read_until(b'\n', &mut bytes)?;
    let response = if bytes.len() > MAX_MESSAGE_BYTES {
        error(
            String::new(),
            ControlErrorCode::InvalidRequest,
            "request exceeds 65536 bytes".into(),
        )
    } else {
        decode_and_execute(&bytes)
    };
    write_response(&mut writer, response)?;
    writer.write_all(b"\n")?;
    writer.flush()
}

fn decode_and_execute(bytes: &[u8]) -> HostControlResponse {
    match serde_json::from_slice::<HostControlRequest>(bytes) {
        Ok(request) => HostControl.execute(request),
        Err(parse_error) => {
            let value = serde_json::from_slice::<serde_json::Value>(bytes).ok();
            let id = value
                .as_ref()
                .and_then(|value| value.get("id"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string();
            let code = value
                .as_ref()
                .and_then(|value| value.get("method"))
                .and_then(serde_json::Value::as_str)
                .filter(|method| !known_method(method))
                .map(|_| ControlErrorCode::UnknownMethod)
                .unwrap_or(ControlErrorCode::MalformedRequest);
            error(
                id,
                code,
                format!("request could not be decoded: {parse_error}"),
            )
        }
    }
}

fn known_method(method: &str) -> bool {
    matches!(
        method,
        "host.status"
            | "session.list"
            | "session.catalog"
            | "session.create"
            | "session.start"
            | "session.inspect"
            | "session.stop"
            | "session.reset"
            | "session.delete"
    )
}

fn start_error(error: crate::session::StartSessionError) -> (ControlErrorCode, String) {
    use crate::session::StartSessionError;
    let code = match error {
        StartSessionError::NotFound(_) => ControlErrorCode::NotFound,
        StartSessionError::AlreadyRunning(_) => ControlErrorCode::Conflict,
        StartSessionError::Timeout(_) => ControlErrorCode::Timeout,
        StartSessionError::Unavailable(_) => ControlErrorCode::Unavailable,
        StartSessionError::Internal(_) => ControlErrorCode::InternalError,
    };
    (code, error.to_string())
}

fn target(session: &str) -> Result<Option<String>, (ControlErrorCode, String)> {
    crate::session::parse_target_name(session)
        .map_err(|message| (ControlErrorCode::Validation, message))
}

fn existing(
    name: Option<&str>,
    display_name: &str,
) -> Result<crate::session::SessionInfo, (ControlErrorCode, String)> {
    if crate::session::session_exists(name) {
        Ok(crate::session::session_info(name))
    } else {
        Err((
            ControlErrorCode::NotFound,
            format!("session {display_name} was not found"),
        ))
    }
}

fn session_runtime_catalog() -> Result<Vec<SessionRuntimeProjection>, (ControlErrorCode, String)> {
    let deadline = Instant::now() + SESSION_CATALOG_TOTAL_TIMEOUT;
    let mut projections = Vec::new();
    let mut entity_count = 0usize;
    let mut response_bytes = SESSION_CATALOG_RESPONSE_MARGIN;
    for session in crate::session::list_sessions()
        .map_err(internal)?
        .into_iter()
        .filter(|session| session.running)
        .take(MAX_CATALOG_SESSIONS)
    {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let Some(projection) =
            session_runtime_projection(session, remaining.min(SESSION_CATALOG_API_TIMEOUT))
        else {
            continue;
        };
        let Ok(projection_entities) = projection.validate() else {
            continue;
        };
        let Some(total) = entity_count.checked_add(projection_entities) else {
            continue;
        };
        if total > MAX_CATALOG_ENTITIES {
            break;
        }
        if !push_projection_within_budget(&mut projections, &mut response_bytes, projection) {
            continue;
        }
        entity_count = total;
    }
    Ok(projections)
}

fn push_projection_within_budget(
    projections: &mut Vec<SessionRuntimeProjection>,
    response_bytes: &mut usize,
    projection: SessionRuntimeProjection,
) -> bool {
    let Ok(projection_bytes) = serde_json::to_vec(&projection).map(|bytes| bytes.len()) else {
        return false;
    };
    let Some(total_bytes) = response_bytes
        .checked_add(projection_bytes)
        .and_then(|bytes| bytes.checked_add(usize::from(!projections.is_empty())))
    else {
        return false;
    };
    if total_bytes > MAX_MESSAGE_BYTES {
        return false;
    }
    *response_bytes = total_bytes;
    projections.push(projection);
    true
}

fn session_runtime_projection(
    session: crate::session::SessionInfo,
    timeout: Duration,
) -> Option<SessionRuntimeProjection> {
    let client = crate::api::client::ApiClient::for_target(
        crate::api::client::ConnectionTarget::SocketPath(session.socket_path.clone().into()),
    );
    let request = crate::api::schema::Request {
        id: format!("host-control:session-catalog:{}", session.name),
        method: crate::api::schema::Method::SessionSnapshot(
            crate::api::schema::EmptyParams::default(),
        ),
    };
    let response = client
        .request_value_with_timeout_and_limit(&request, timeout, Some(MAX_MESSAGE_BYTES))
        .ok()
        .and_then(|value| crate::api::client::parse_response_value(value).ok())?;
    if response.id != request.id {
        return None;
    }
    let crate::api::schema::ResponseResult::SessionSnapshot { snapshot } = response.result else {
        return None;
    };
    if snapshot.protocol != crate::protocol::PROTOCOL_VERSION {
        return None;
    }
    Some(project_session_snapshot(&session.name, *snapshot))
}

fn project_session_snapshot(
    session: &str,
    snapshot: crate::api::schema::SessionSnapshot,
) -> SessionRuntimeProjection {
    SessionRuntimeProjection {
        session: reference(session),
        workspaces: snapshot.workspaces.into_iter().map(Into::into).collect(),
        activities: snapshot.agents.into_iter().map(Into::into).collect(),
    }
}

fn session_catalog(
) -> Result<(Vec<SessionRecord>, Vec<SessionCandidate>), (ControlErrorCode, String)> {
    let mut records = crate::session::list_sessions()
        .map_err(internal)?
        .into_iter()
        .map(record)
        .map(|record| (record.reference.session.clone(), record))
        .collect::<std::collections::BTreeMap<_, _>>();
    let loaded = crate::config::Config::load();
    if loaded
        .invalid_sections
        .iter()
        .any(|section| matches!(section.as_str(), "sessions" | "discovery"))
    {
        return Err((ControlErrorCode::Validation, loaded.diagnostics.join("; ")));
    }
    let config = loaded.config;
    let mut configured_roots = std::collections::HashSet::new();
    for (name, configured) in config.sessions {
        if crate::session::validate_name(&name).is_err() {
            continue;
        }
        let root = crate::session::resolve_root(&configured.root)
            .unwrap_or_else(|_| crate::worktree::expand_tilde_absolute_path(&configured.root));
        configured_roots.insert(root.clone());
        let root = root.to_string_lossy().into_owned();
        records
            .entry(name.clone())
            .and_modify(|record| {
                record.configured = true;
                if let Some(stored) = &record.root {
                    record.root_conflict =
                        crate::worktree::canonical_or_original(std::path::Path::new(stored))
                            != crate::worktree::canonical_or_original(std::path::Path::new(&root));
                } else {
                    record.root = Some(root.clone());
                }
            })
            .or_insert_with(|| SessionRecord {
                reference: reference(&name),
                running: false,
                root: Some(root),
                configured: true,
                root_conflict: false,
            });
    }
    let mut sessions = records.into_values().collect::<Vec<_>>();
    sessions.truncate(MAX_CATALOG_SESSIONS);
    let mut known_roots = sessions
        .iter()
        .filter_map(|session| session.root.as_deref())
        .filter_map(|root| std::fs::canonicalize(root).ok())
        .collect::<std::collections::HashSet<_>>();
    known_roots.extend(configured_roots);
    let discovery = config.discovery.sessions;
    let roots = discovery
        .roots
        .iter()
        .map(|root| crate::worktree::expand_tilde_absolute_path(root))
        .filter(|root| root.is_dir())
        .collect::<Vec<_>>();
    if roots.is_empty() {
        return Ok((sessions, Vec::new()));
    }
    let root_set = roots
        .iter()
        .filter_map(|root| std::fs::canonicalize(root).ok())
        .collect::<std::collections::HashSet<_>>();
    let mut candidates =
        crate::workspace_discovery::discover(crate::api::schema::WorkspaceCandidatesParams {
            roots: roots
                .iter()
                .map(|root| root.to_string_lossy().into_owned())
                .collect(),
            max_depth: Some(discovery.max_depth),
            limit: Some(crate::workspace_discovery::MAX_CANDIDATES),
        })
        .unwrap_or_default()
        .into_iter()
        .filter(|candidate| {
            let path = std::path::PathBuf::from(&candidate.path);
            !root_set.contains(&path) && !known_roots.contains(&path)
        })
        .map(|candidate| SessionCandidate {
            suggested_name: candidate.suggested_name,
            root: candidate.path,
        })
        .collect::<Vec<_>>();
    candidates.truncate(MAX_CATALOG_SESSIONS);
    Ok((sessions, candidates))
}

fn record(info: crate::session::SessionInfo) -> SessionRecord {
    let target = crate::session::parse_target_name(&info.name).ok().flatten();
    SessionRecord {
        reference: reference(&info.name),
        running: info.running,
        root: crate::session::stored_root(target.as_deref())
            .map(|root| root.to_string_lossy().into_owned()),
        configured: false,
        root_conflict: false,
    }
}

fn reference(session: &str) -> SessionRef {
    SessionRef {
        connection: LOCAL_CONNECTION.into(),
        session: session.into(),
    }
}

fn create_error(error: crate::session::CreateSessionError) -> (ControlErrorCode, String) {
    let code = match error {
        crate::session::CreateSessionError::AlreadyExists(_) => ControlErrorCode::Conflict,
        crate::session::CreateSessionError::Timeout(_) => ControlErrorCode::Timeout,
        crate::session::CreateSessionError::Unavailable(_) => ControlErrorCode::Unavailable,
        crate::session::CreateSessionError::Internal(_) => ControlErrorCode::InternalError,
    };
    (code, error.to_string())
}

fn stop_error(error: crate::session::StopSessionError) -> (ControlErrorCode, String) {
    let code = match error {
        crate::session::StopSessionError::Timeout(_) => ControlErrorCode::Timeout,
        crate::session::StopSessionError::Unavailable(_) => ControlErrorCode::Unavailable,
        crate::session::StopSessionError::Internal(_) => ControlErrorCode::InternalError,
    };
    (code, error.to_string())
}

fn internal_message(message: String) -> (ControlErrorCode, String) {
    (ControlErrorCode::InternalError, message)
}

fn internal(error: std::io::Error) -> (ControlErrorCode, String) {
    internal_message(error.to_string())
}

fn bounded_success(id: String, result: HostResult) -> HostControlResponse {
    let response = HostControlResponse::Success {
        version: HOST_CONTROL_PROTOCOL_VERSION,
        id: id.clone(),
        result,
    };
    if serde_json::to_vec(&response).is_ok_and(|encoded| encoded.len() <= MAX_MESSAGE_BYTES) {
        response
    } else {
        error(
            id,
            ControlErrorCode::InternalError,
            "response exceeds 65536 bytes".into(),
        )
    }
}

fn write_response(writer: &mut impl Write, response: HostControlResponse) -> std::io::Result<()> {
    let encoded = serde_json::to_vec(&response).map_err(std::io::Error::other)?;
    if encoded.len() > MAX_MESSAGE_BYTES {
        let fallback = error(
            response_id(&response).to_string(),
            ControlErrorCode::InternalError,
            "response exceeds 65536 bytes".into(),
        );
        serde_json::to_writer(writer, &fallback).map_err(std::io::Error::other)
    } else {
        writer.write_all(&encoded)
    }
}

fn error(id: String, code: ControlErrorCode, message: String) -> HostControlResponse {
    HostControlResponse::Error {
        version: HOST_CONTROL_PROTOCOL_VERSION,
        id,
        error: ControlError {
            code,
            message,
            data: (code == ControlErrorCode::UnsupportedVersion).then_some(ControlErrorData {
                field: Some("version".into()),
                limit: Some(HOST_CONTROL_PROTOCOL_VERSION.into()),
            }),
        },
    }
}

fn error_message(code: ControlErrorCode) -> String {
    match code {
        ControlErrorCode::UnsupportedVersion => "unsupported protocol version",
        ControlErrorCode::InvalidRequest => "invalid request envelope",
        ControlErrorCode::Validation => "invalid request parameters",
        _ => "request failed",
    }
    .into()
}

fn response_id(response: &HostControlResponse) -> &str {
    match response {
        HostControlResponse::Success { id, .. } | HostControlResponse::Error { id, .. } => id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exchange(input: &str) -> serde_json::Value {
        let mut output = Vec::new();
        serve_stdio(input.as_bytes(), &mut output).unwrap();
        assert_eq!(output.iter().filter(|byte| **byte == b'\n').count(), 1);
        serde_json::from_slice(&output).unwrap()
    }

    fn response_error(response: HostControlResponse) -> ControlErrorCode {
        match response {
            HostControlResponse::Error { error, .. } => error.code,
            HostControlResponse::Success { .. } => panic!("expected error response"),
        }
    }

    #[cfg(unix)]
    fn serve_runtime_snapshot(
        socket: std::path::PathBuf,
        workspace_id: &str,
        agent_id: &str,
    ) -> std::thread::JoinHandle<()> {
        serve_runtime_snapshot_envelope(
            socket,
            workspace_id,
            agent_id,
            None,
            crate::protocol::PROTOCOL_VERSION,
        )
    }

    #[cfg(unix)]
    fn serve_runtime_snapshot_envelope(
        socket: std::path::PathBuf,
        workspace_id: &str,
        agent_id: &str,
        response_id: Option<String>,
        protocol: u32,
    ) -> std::thread::JoinHandle<()> {
        let workspace_id = workspace_id.to_string();
        let agent_id = agent_id.to_string();
        use std::os::unix::ffi::OsStrExt as _;
        assert!(
            socket.as_os_str().as_bytes().len() < 104,
            "test socket exceeds portable Unix limit: {}",
            socket.display()
        );
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut line = String::new();
                BufReader::new(stream.try_clone().unwrap())
                    .read_line(&mut line)
                    .unwrap();
                if line.is_empty() {
                    continue;
                }
                let request: crate::api::schema::Request = serde_json::from_str(&line).unwrap();
                let response = crate::api::schema::SuccessResponse {
                    id: response_id.clone().unwrap_or(request.id),
                    result: crate::api::schema::ResponseResult::SessionSnapshot {
                        snapshot: Box::new(crate::api::schema::SessionSnapshot {
                            version: env!("CARGO_PKG_VERSION").into(),
                            protocol,
                            focused_workspace_id: Some(workspace_id.clone()),
                            focused_tab_id: None,
                            focused_pane_id: None,
                            workspaces: vec![crate::api::schema::WorkspaceInfo {
                                workspace_id: workspace_id.clone(),
                                number: 1,
                                label: "runtime workspace".into(),
                                focused: true,
                                pane_count: 1,
                                tab_count: 1,
                                active_tab_id: "tab-exact".into(),
                                agent_status: crate::api::schema::AgentStatus::Working,
                                worktree: None,
                            }],
                            tabs: Vec::new(),
                            panes: Vec::new(),
                            layouts: Vec::new(),
                            agents: vec![crate::api::schema::AgentInfo {
                                terminal_id: agent_id.clone(),
                                name: Some("builder".into()),
                                agent: None,
                                title: None,
                                display_agent: None,
                                agent_status: crate::api::schema::AgentStatus::Working,
                                screen_detection_skipped: false,
                                custom_status: None,
                                state_labels: Default::default(),
                                agent_session: None,
                                workspace_id: workspace_id.clone(),
                                tab_id: "tab-exact".into(),
                                pane_id: "pane-exact".into(),
                                focused: true,
                                cwd: None,
                                foreground_cwd: None,
                                revision: 7,
                            }],
                        }),
                    },
                };
                serde_json::to_writer(&mut stream, &response).unwrap();
                stream.write_all(b"\n").unwrap();
                break;
            }
        })
    }

    #[cfg(unix)]
    fn serve_detection_only(socket: std::path::PathBuf) -> std::thread::JoinHandle<()> {
        use std::os::unix::ffi::OsStrExt as _;
        assert!(
            socket.as_os_str().as_bytes().len() < 104,
            "test socket exceeds portable Unix limit: {}",
            socket.display()
        );
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        std::thread::spawn(move || {
            for _ in 0..2 {
                let _ = listener.accept().unwrap();
            }
            drop(listener);
            let _ = std::fs::remove_file(socket);
        })
    }

    #[test]
    fn execute_handles_typed_requests_directly() {
        let response = HostControl.execute(HostControlRequest {
            version: HOST_CONTROL_PROTOCOL_VERSION,
            id: "direct".into(),
            request: HostRequest::HostStatus {},
        });
        assert!(matches!(
            response,
            HostControlResponse::Success {
                id,
                result: HostResult::HostStatus { .. },
                ..
            } if id == "direct"
        ));

        let invalid = HostControl.execute(HostControlRequest {
            version: HOST_CONTROL_PROTOCOL_VERSION,
            id: String::new(),
            request: HostRequest::HostStatus {},
        });
        assert_eq!(response_error(invalid), ControlErrorCode::InvalidRequest);
    }

    #[test]
    fn session_list_includes_configured_stopped_sessions() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let base = std::env::temp_dir().join(format!(
            "axis-configured-session-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let discovery_root = base.join("projects");
        let root = discovery_root.join("tao");
        let candidate = discovery_root.join("project-x");
        let config_dir = base.join(crate::config::app_dir_name());
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&candidate).unwrap();
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::write(
            config_dir.join("config.toml"),
            format!(
                "[sessions.tao]\nroot = {:?}\n\n[discovery.sessions]\nroots = [{:?}]\nmax_depth = 1\n",
                root.to_string_lossy(),
                discovery_root.to_string_lossy()
            ),
        )
        .unwrap();
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        unsafe { std::env::set_var("XDG_CONFIG_HOME", &base) };

        let response = HostControl.execute(HostControlRequest {
            version: HOST_CONTROL_PROTOCOL_VERSION,
            id: "configured-list".into(),
            request: HostRequest::SessionList {},
        });
        let HostControlResponse::Success {
            result:
                HostResult::SessionList {
                    sessions,
                    candidates,
                },
            ..
        } = response
        else {
            panic!("expected session list");
        };
        assert!(sessions.iter().any(|session| {
            session.reference.session == "tao"
                && !session.running
                && session.configured
                && session.root.as_deref() == Some(root.to_string_lossy().as_ref())
        }));
        assert_eq!(
            candidates,
            vec![SessionCandidate {
                suggested_name: "project-x".into(),
                root: candidate.to_string_lossy().into_owned(),
            }]
        );

        match previous {
            Some(value) => unsafe { std::env::set_var("XDG_CONFIG_HOME", value) },
            None => unsafe { std::env::remove_var("XDG_CONFIG_HOME") },
        }
        std::fs::remove_dir_all(base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn session_catalog_reads_only_reachable_running_runtimes() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let base = std::path::PathBuf::from("/tmp").join(format!(
            "axis-cat-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        let previous_session = std::env::var_os(crate::session::SESSION_ENV_VAR);
        let previous_socket = std::env::var_os(crate::api::SOCKET_PATH_ENV_VAR);
        unsafe {
            std::env::set_var("XDG_CONFIG_HOME", &base);
            std::env::remove_var(crate::session::SESSION_ENV_VAR);
            std::env::remove_var(crate::api::SOCKET_PATH_ENV_VAR);
        }

        for session in ["running", "raced", "stopped"] {
            std::fs::create_dir_all(crate::session::data_dir_for(Some(session))).unwrap();
        }
        let running_socket = crate::session::api_socket_path_for(Some("running"));
        let raced_socket = crate::session::api_socket_path_for(Some("raced"));
        let stopped_socket = crate::session::api_socket_path_for(Some("stopped"));
        let running =
            serve_runtime_snapshot(running_socket.clone(), "workspace-exact", "agent-exact");
        let raced = serve_detection_only(raced_socket);

        let HostControlResponse::Success {
            result: HostResult::SessionList { sessions, .. },
            ..
        } = HostControl.execute(HostControlRequest {
            version: HOST_CONTROL_PROTOCOL_VERSION,
            id: "catalog-list".into(),
            request: HostRequest::SessionList {},
        })
        else {
            panic!("expected session list");
        };
        assert!(sessions
            .iter()
            .any(|session| session.reference.session == "running" && session.running));
        assert!(sessions
            .iter()
            .any(|session| session.reference.session == "raced" && session.running));
        assert!(sessions
            .iter()
            .any(|session| session.reference.session == "stopped" && !session.running));

        let HostControlResponse::Success {
            result: HostResult::SessionCatalog { sessions },
            ..
        } = HostControl.execute(HostControlRequest {
            version: HOST_CONTROL_PROTOCOL_VERSION,
            id: "catalog".into(),
            request: HostRequest::SessionCatalog {},
        })
        else {
            panic!("expected session catalog");
        };
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].session, reference("running"));
        assert_eq!(sessions[0].workspaces[0].workspace_id, "workspace-exact");
        assert_eq!(sessions[0].activities[0].agent_id, "agent-exact");
        assert!(
            !stopped_socket.exists(),
            "stopped session must not be started"
        );
        assert!(!crate::session::session_info(Some("stopped")).running);

        running.join().unwrap();
        raced.join().unwrap();
        for (key, value) in [
            ("XDG_CONFIG_HOME", previous),
            (crate::session::SESSION_ENV_VAR, previous_session),
            (crate::api::SOCKET_PATH_ENV_VAR, previous_socket),
        ] {
            match value {
                Some(value) => unsafe { std::env::set_var(key, value) },
                None => unsafe { std::env::remove_var(key) },
            }
        }
        std::fs::remove_dir_all(base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn default_runtime_projection_uses_listed_socket_despite_environment_overrides() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let base = std::path::PathBuf::from("/tmp").join(format!(
            "axis-defcat-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let previous_config = std::env::var_os("XDG_CONFIG_HOME");
        let previous_session = std::env::var_os(crate::session::SESSION_ENV_VAR);
        let previous_socket = std::env::var_os(crate::api::SOCKET_PATH_ENV_VAR);
        unsafe {
            std::env::set_var("XDG_CONFIG_HOME", &base);
            std::env::set_var(crate::session::SESSION_ENV_VAR, "elsewhere");
            std::env::set_var(crate::api::SOCKET_PATH_ENV_VAR, base.join("elsewhere.sock"));
        }
        let socket = crate::session::api_socket_path_for(None);
        std::fs::create_dir_all(socket.parent().unwrap()).unwrap();
        let runtime = serve_runtime_snapshot(socket, "default-workspace", "default-agent");

        let projections = session_runtime_catalog().unwrap();
        assert_eq!(projections.len(), 1);
        assert_eq!(projections[0].session, reference("default"));
        assert_eq!(
            projections[0].workspaces[0].workspace_id,
            "default-workspace"
        );

        runtime.join().unwrap();
        for (key, value) in [
            ("XDG_CONFIG_HOME", previous_config),
            (crate::session::SESSION_ENV_VAR, previous_session),
            (crate::api::SOCKET_PATH_ENV_VAR, previous_socket),
        ] {
            match value {
                Some(value) => unsafe { std::env::set_var(key, value) },
                None => unsafe { std::env::remove_var(key) },
            }
        }
        std::fs::remove_dir_all(base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn runtime_projection_rejects_wrong_correlation_protocol_and_oversized_response() {
        fn info(name: &str, socket: &std::path::Path) -> crate::session::SessionInfo {
            crate::session::SessionInfo {
                name: name.into(),
                default: false,
                running: true,
                socket_path: socket.to_string_lossy().into_owned(),
                session_dir: socket.parent().unwrap().to_string_lossy().into_owned(),
            }
        }

        let base = std::path::PathBuf::from("/tmp").join(format!(
            "axis-badcat-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&base).unwrap();

        let wrong_id = base.join("wrong-id.sock");
        let wrong_id_server = serve_runtime_snapshot_envelope(
            wrong_id.clone(),
            "workspace",
            "agent",
            Some("wrong".into()),
            crate::protocol::PROTOCOL_VERSION,
        );
        assert!(session_runtime_projection(
            info("wrong-id", &wrong_id),
            SESSION_CATALOG_API_TIMEOUT,
        )
        .is_none());
        wrong_id_server.join().unwrap();

        let wrong_protocol = base.join("wrong-protocol.sock");
        let wrong_protocol_server = serve_runtime_snapshot_envelope(
            wrong_protocol.clone(),
            "workspace",
            "agent",
            None,
            crate::protocol::PROTOCOL_VERSION + 1,
        );
        assert!(session_runtime_projection(
            info("wrong-protocol", &wrong_protocol),
            SESSION_CATALOG_API_TIMEOUT,
        )
        .is_none());
        wrong_protocol_server.join().unwrap();

        let oversized = base.join("oversized.sock");
        let listener = std::os::unix::net::UnixListener::bind(&oversized).unwrap();
        let oversized_server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = String::new();
            BufReader::new(stream.try_clone().unwrap())
                .read_line(&mut request)
                .unwrap();
            // The bounded client may close as soon as it has enough bytes to
            // reject the response, so a fixture-side broken pipe is expected.
            let _ = stream.write_all(&vec![b'x'; MAX_MESSAGE_BYTES + 1]);
            let _ = stream.write_all(b"\n");
        });
        assert!(session_runtime_projection(
            info("oversized", &oversized),
            SESSION_CATALOG_API_TIMEOUT,
        )
        .is_none());
        oversized_server.join().unwrap();

        std::fs::remove_dir_all(base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn runtime_catalog_collection_has_a_total_deadline() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let base = std::path::PathBuf::from("/tmp").join(format!(
            "axis-slowcat-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        unsafe { std::env::set_var("XDG_CONFIG_HOME", &base) };
        let mut servers = Vec::new();
        for index in 0..8 {
            let name = format!("slow-{index}");
            std::fs::create_dir_all(crate::session::data_dir_for(Some(&name))).unwrap();
            let socket = crate::session::api_socket_path_for(Some(&name));
            let listener = std::os::unix::net::UnixListener::bind(socket).unwrap();
            listener.set_nonblocking(true).unwrap();
            servers.push(std::thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_millis(1500);
                let mut accepted = 0;
                while Instant::now() < deadline {
                    match listener.accept() {
                        Ok((_stream, _)) => {
                            accepted += 1;
                            if accepted == 2 {
                                std::thread::sleep(Duration::from_millis(400));
                                break;
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(error) => panic!("slow catalog listener failed: {error}"),
                    }
                }
            }));
        }
        std::fs::create_dir_all(crate::session::data_dir_for(Some("unreachable"))).unwrap();

        let started = Instant::now();
        assert!(session_runtime_catalog().unwrap().is_empty());
        assert!(
            started.elapsed() < Duration::from_millis(1300),
            "catalog exceeded aggregate deadline: {:?}",
            started.elapsed()
        );

        for server in servers {
            server.join().unwrap();
        }
        match previous {
            Some(value) => unsafe { std::env::set_var("XDG_CONFIG_HOME", value) },
            None => unsafe { std::env::remove_var("XDG_CONFIG_HOME") },
        }
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn configured_root_conflict_is_visible_in_session_record() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let base = std::env::temp_dir().join(format!(
            "axis-session-root-conflict-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let stored = base.join("stored");
        let configured = base.join("configured");
        let config_dir = base.join(crate::config::app_dir_name());
        std::fs::create_dir_all(&stored).unwrap();
        std::fs::create_dir_all(&configured).unwrap();
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::write(
            config_dir.join("config.toml"),
            format!(
                "[sessions.tao]\nroot = {:?}\n",
                configured.to_string_lossy()
            ),
        )
        .unwrap();
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        unsafe { std::env::set_var("XDG_CONFIG_HOME", &base) };
        crate::session::remember_root_if_missing(Some("tao"), &stored).unwrap();

        let (sessions, _) = session_catalog().unwrap();
        let tao = sessions
            .iter()
            .find(|session| session.reference.session == "tao")
            .unwrap();
        assert!(tao.configured);
        assert!(tao.root_conflict);
        assert_eq!(tao.root.as_deref(), Some(stored.to_string_lossy().as_ref()));

        match previous {
            Some(value) => unsafe { std::env::set_var("XDG_CONFIG_HOME", value) },
            None => unsafe { std::env::remove_var("XDG_CONFIG_HOME") },
        }
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn invalid_configured_root_returns_validation_error() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let base = std::env::temp_dir().join(format!(
            "axis-invalid-session-root-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let config_dir = base.join(crate::config::app_dir_name());
        std::fs::create_dir_all(&config_dir).unwrap();
        std::fs::write(
            config_dir.join("config.toml"),
            format!(
                "[sessions.missing]\nroot = {:?}\n",
                base.join("missing").to_string_lossy()
            ),
        )
        .unwrap();
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        unsafe { std::env::set_var("XDG_CONFIG_HOME", &base) };

        let response = HostControl.execute(HostControlRequest {
            version: HOST_CONTROL_PROTOCOL_VERSION,
            id: "invalid-root".into(),
            request: HostRequest::SessionList {},
        });
        assert_eq!(response_error(response), ControlErrorCode::Validation);

        match previous {
            Some(value) => unsafe { std::env::set_var("XDG_CONFIG_HOME", value) },
            None => unsafe { std::env::remove_var("XDG_CONFIG_HOME") },
        }
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn missing_delete_succeeds_as_already_absent() {
        let response = HostControl.execute(HostControlRequest {
            version: HOST_CONTROL_PROTOCOL_VERSION,
            id: "delete-missing".into(),
            request: HostRequest::SessionDelete {
                session: format!("missing-{}", std::process::id()),
            },
        });
        assert!(matches!(
            response,
            HostControlResponse::Success {
                result: HostResult::SessionDeleted {
                    already_absent: true,
                    ..
                },
                ..
            }
        ));
    }

    #[test]
    fn reset_clears_saved_runtime_shape_but_preserves_session_metadata() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let root = std::env::temp_dir().join(format!(
            "axis-host-control-reset-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        unsafe { std::env::set_var("XDG_CONFIG_HOME", &root) };
        let session_dir = crate::session::data_dir_for(Some("work"));
        std::fs::create_dir_all(&session_dir).unwrap();
        std::fs::write(session_dir.join("session.json"), b"saved").unwrap();
        std::fs::write(session_dir.join("session-history.json"), b"history").unwrap();
        std::fs::write(session_dir.join("plugins.json"), b"plugins").unwrap();
        let project_root = root.join("project");
        std::fs::create_dir_all(&project_root).unwrap();
        crate::session::remember_root_if_missing(Some("work"), &project_root).unwrap();

        let response = HostControl.execute(HostControlRequest {
            version: HOST_CONTROL_PROTOCOL_VERSION,
            id: "reset".into(),
            request: HostRequest::SessionReset {
                session: "work".into(),
            },
        });

        assert!(matches!(
            response,
            HostControlResponse::Success {
                result: HostResult::SessionReset {
                    already_stopped: true,
                    ..
                },
                ..
            }
        ));
        assert!(!session_dir.join("session.json").exists());
        assert!(!session_dir.join("session-history.json").exists());
        assert!(session_dir.join("plugins.json").exists());
        assert_eq!(
            crate::session::stored_root(Some("work")),
            Some(project_root)
        );

        let default_dir = crate::session::data_dir_for(None);
        std::fs::write(default_dir.join("session.json"), b"default saved").unwrap();
        let default_response = HostControl.execute(HostControlRequest {
            version: HOST_CONTROL_PROTOCOL_VERSION,
            id: "reset-default".into(),
            request: HostRequest::SessionReset {
                session: crate::session::DEFAULT_SESSION_NAME.into(),
            },
        });
        assert!(matches!(
            default_response,
            HostControlResponse::Success {
                result: HostResult::SessionReset { .. },
                ..
            }
        ));
        assert!(!default_dir.join("session.json").exists());

        match previous {
            Some(value) => unsafe { std::env::set_var("XDG_CONFIG_HOME", value) },
            None => unsafe { std::env::remove_var("XDG_CONFIG_HOME") },
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn storage_failures_return_internal_error() {
        use std::os::unix::fs::PermissionsExt;

        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let root =
            std::env::temp_dir().join(format!("axis-host-control-failure-{}", std::process::id()));
        let previous = std::env::var_os("XDG_CONFIG_HOME");
        unsafe { std::env::set_var("XDG_CONFIG_HOME", &root) };

        let config = root.join(crate::config::app_dir_name());
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("sessions"), b"not a directory").unwrap();
        let list = HostControl.execute(HostControlRequest {
            version: HOST_CONTROL_PROTOCOL_VERSION,
            id: "list-failure".into(),
            request: HostRequest::SessionList {},
        });
        assert_eq!(response_error(list), ControlErrorCode::InternalError);

        std::fs::remove_file(config.join("sessions")).unwrap();
        let sessions = config.join("sessions");
        std::fs::create_dir_all(sessions.join("blocked")).unwrap();
        std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o500)).unwrap();
        let delete = HostControl.execute(HostControlRequest {
            version: HOST_CONTROL_PROTOCOL_VERSION,
            id: "delete-failure".into(),
            request: HostRequest::SessionDelete {
                session: "blocked".into(),
            },
        });
        assert_eq!(response_error(delete), ControlErrorCode::InternalError);

        std::fs::set_permissions(&sessions, std::fs::Permissions::from_mode(0o700)).unwrap();
        match previous {
            Some(value) => unsafe { std::env::set_var("XDG_CONFIG_HOME", value) },
            None => unsafe { std::env::remove_var("XDG_CONFIG_HOME") },
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn runtime_catalog_projection_drops_sensitive_session_snapshot_fields() {
        let sensitive = "SENSITIVE_SENTINEL";
        let snapshot = crate::api::schema::SessionSnapshot {
            version: sensitive.into(),
            protocol: crate::protocol::PROTOCOL_VERSION,
            focused_workspace_id: Some(sensitive.into()),
            focused_tab_id: Some(sensitive.into()),
            focused_pane_id: Some(sensitive.into()),
            workspaces: vec![crate::api::schema::WorkspaceInfo {
                workspace_id: "workspace-id".into(),
                number: 1,
                label: "workspace label".into(),
                focused: true,
                pane_count: 1,
                tab_count: 1,
                active_tab_id: sensitive.into(),
                agent_status: crate::api::schema::AgentStatus::Idle,
                worktree: Some(crate::api::schema::WorkspaceWorktreeInfo {
                    repo_key: sensitive.into(),
                    repo_name: sensitive.into(),
                    repo_root: sensitive.into(),
                    checkout_path: sensitive.into(),
                    is_linked_worktree: true,
                }),
            }],
            tabs: Vec::new(),
            panes: Vec::new(),
            layouts: Vec::new(),
            agents: vec![crate::api::schema::AgentInfo {
                terminal_id: "agent-id".into(),
                name: Some(sensitive.into()),
                agent: Some(sensitive.into()),
                title: Some(sensitive.into()),
                display_agent: Some("activity label".into()),
                agent_status: crate::api::schema::AgentStatus::Working,
                screen_detection_skipped: true,
                custom_status: Some(sensitive.into()),
                state_labels: [(sensitive.into(), sensitive.into())].into(),
                agent_session: Some(crate::api::schema::AgentSessionInfo {
                    source: sensitive.into(),
                    agent: sensitive.into(),
                    kind: crate::agent_resume::AgentSessionRefKind::Path,
                    value: sensitive.into(),
                }),
                workspace_id: "workspace-id".into(),
                tab_id: "tab-id".into(),
                pane_id: "pane-id".into(),
                focused: true,
                cwd: Some(sensitive.into()),
                foreground_cwd: Some(sensitive.into()),
                revision: u64::MAX,
            }],
        };

        let projection = project_session_snapshot("main", snapshot);
        let encoded = serde_json::to_string(&projection).unwrap();
        assert!(
            !encoded.contains(sensitive),
            "sensitive field leaked: {encoded}"
        );
        assert_eq!(projection.workspaces[0].workspace_id, "workspace-id");
        assert_eq!(projection.activities[0].agent_id, "agent-id");
        assert_eq!(projection.activities[0].label, "activity label");
    }

    #[test]
    fn runtime_catalog_omits_valid_projections_beyond_response_budget() {
        let mut projections = Vec::new();
        let mut response_bytes = SESSION_CATALOG_RESPONSE_MARGIN;
        for index in 0..MAX_CATALOG_SESSIONS {
            let projection = SessionRuntimeProjection {
                session: reference(&format!("session-{index}")),
                workspaces: (0..8)
                    .map(
                        |workspace| crate::control_plane::SessionWorkspaceProjection {
                            workspace_id: format!("workspace-{workspace}"),
                            label: "x".repeat(crate::control_plane::MAX_TARGET_LEN),
                            focused: false,
                            agent_status: crate::api::schema::AgentStatus::Idle,
                        },
                    )
                    .collect(),
                activities: Vec::new(),
            };
            push_projection_within_budget(&mut projections, &mut response_bytes, projection);
        }
        assert!(!projections.is_empty());
        assert!(projections.len() < MAX_CATALOG_SESSIONS);

        let response = bounded_success(
            "\0".repeat(MAX_REQUEST_ID_LEN),
            HostResult::SessionCatalog {
                sessions: projections,
            },
        );
        assert!(matches!(response, HostControlResponse::Success { .. }));
        assert!(serde_json::to_vec(&response).unwrap().len() <= MAX_MESSAGE_BYTES);
    }

    #[test]
    fn response_size_uses_bounded_fallback() {
        let result = HostResult::SessionList {
            sessions: (0..2_000)
                .map(|index| SessionRecord {
                    reference: SessionRef {
                        connection: LOCAL_CONNECTION.into(),
                        session: format!("session-{index:04}-{}", "x".repeat(40)),
                    },
                    running: false,
                    root: None,
                    configured: false,
                    root_conflict: false,
                })
                .collect(),
            candidates: Vec::new(),
        };
        assert_eq!(
            response_error(bounded_success("large".into(), result.clone())),
            ControlErrorCode::InternalError
        );

        let mut output = Vec::new();
        write_response(
            &mut output,
            HostControlResponse::Success {
                version: HOST_CONTROL_PROTOCOL_VERSION,
                id: "large".into(),
                result,
            },
        )
        .unwrap();
        let decoded: HostControlResponse = serde_json::from_slice(&output).unwrap();
        assert_eq!(response_error(decoded), ControlErrorCode::InternalError);
    }

    #[test]
    fn framing_correlates_one_request_with_one_response() {
        let response = exchange(
            "{\"version\":1,\"id\":\"status-1\",\"method\":\"host.status\",\"params\":{}}\nignored\n",
        );
        assert_eq!(response["id"], "status-1");
        assert_eq!(response["result"]["type"], "host_status");
        assert_eq!(response["result"]["protocol_version"], 1);
    }

    #[test]
    fn malformed_unknown_version_and_bounds_are_stable() {
        let cases = [
            ("", "malformed_request"),
            ("not-json\n", "malformed_request"),
            (
                "{\"version\":1,\"id\":\"x\",\"method\":\"host.status\",\"params\":{},\"extra\":true}\n",
                "malformed_request",
            ),
            (
                "{\"version\":1,\"id\":\"x\",\"method\":\"shell.exec\",\"params\":{}}\n",
                "unknown_method",
            ),
            (
                "{\"version\":2,\"id\":\"x\",\"method\":\"host.status\",\"params\":{}}\n",
                "unsupported_version",
            ),
        ];
        for (request, code) in cases {
            assert_eq!(exchange(request)["error"]["code"], code);
        }
        let oversized = format!("{}\n", "x".repeat(MAX_MESSAGE_BYTES));
        assert_eq!(exchange(&oversized)["error"]["code"], "invalid_request");
    }

    #[test]
    fn validation_and_not_found_are_stable() {
        assert_eq!(
            exchange("{\"version\":1,\"id\":\"v\",\"method\":\"session.inspect\",\"params\":{\"session\":\"../bad\"}}\n")["error"]["code"],
            "validation"
        );
        let missing = format!("missing-{}", std::process::id());
        let request = format!("{{\"version\":1,\"id\":\"n\",\"method\":\"session.inspect\",\"params\":{{\"session\":\"{missing}\"}}}}\n");
        assert_eq!(exchange(&request)["error"]["code"], "not_found");
    }
}
