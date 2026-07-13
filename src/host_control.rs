//! Host-local session control and its bounded, protocol-only stdio adapter.

use std::io::{BufRead, BufReader, Read, Write};

use crate::control_plane::{
    ControlError, ControlErrorCode, ControlErrorData, HostCapabilities, HostControlRequest,
    HostControlResponse, HostRequest, HostResult, SessionRecord, SessionRef,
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
                    session: vec!["inspect".into(), "focus".into(), "stop".into()],
                },
            }),
            HostRequest::SessionList {} => crate::session::list_sessions()
                .map(|sessions| HostResult::SessionList {
                    sessions: sessions.into_iter().map(record).collect(),
                })
                .map_err(internal),
            HostRequest::SessionCreate { session } => {
                let target = target(&session)?;
                crate::session::create_session(target.as_deref())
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

fn record(info: crate::session::SessionInfo) -> SessionRecord {
    SessionRecord {
        reference: reference(&info.name),
        running: info.running,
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
                    })
                    .collect(),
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
