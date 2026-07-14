//! Host-local session control and its bounded, protocol-only stdio adapter.

use std::io::{BufRead, BufReader, Read, Write};

use crate::control_plane::{
    ControlError, ControlErrorCode, ControlErrorData, HostCapabilities, HostControlRequest,
    HostControlResponse, HostRequest, HostResult, SessionCandidate, SessionRecord, SessionRef,
    HOST_CONTROL_PROTOCOL_VERSION,
};

const LOCAL_CONNECTION: &str = "local";
const MAX_MESSAGE_BYTES: usize = 64 * 1024;

pub struct HostControl;

impl HostControl {
    pub fn execute(&self, request: HostControlRequest) -> HostControlResponse {
        let id = request.id.clone();
        if let Err(code) = request.validate() {
            return error(id, code, error_message(code));
        }
        match self.execute_valid(request.request) {
            Ok(result) => HostControlResponse::Success {
                version: HOST_CONTROL_PROTOCOL_VERSION,
                id,
                result,
            },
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
                        "stop".into(),
                        "reset".into(),
                    ],
                },
            }),
            HostRequest::SessionList {} => {
                session_catalog().map(|(sessions, candidates)| HostResult::SessionList {
                    sessions,
                    candidates,
                })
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
            | "session.create"
            | "session.inspect"
            | "session.stop"
            | "session.reset"
            | "session.delete"
    )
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
    let sessions = records.into_values().collect::<Vec<_>>();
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
    let candidates =
        crate::workspace_discovery::discover(crate::api::schema::WorkspaceCandidatesParams {
            roots: roots
                .iter()
                .map(|root| root.to_string_lossy().into_owned())
                .collect(),
            max_depth: Some(discovery.max_depth),
            limit: Some(crate::workspace_discovery::MAX_CANDIDATES),
            zoxide: false,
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
        .collect();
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
    fn response_size_uses_bounded_fallback() {
        let response = HostControlResponse::Success {
            version: HOST_CONTROL_PROTOCOL_VERSION,
            id: "large".into(),
            result: HostResult::SessionList {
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
            },
        };
        let mut output = Vec::new();
        write_response(&mut output, response).unwrap();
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
