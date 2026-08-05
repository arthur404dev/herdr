use crate::api::client::{ApiClient, ApiClientError};
use crate::protocol::axis_link_v1::generated::{
    api_operation_arguments, api_operation_result, operation_arguments, operation_result,
    ApiOperationArguments, ApiRequestEmptyParams, ApiRequestServerLiveHandoffParams,
    ApiResultResponseAgentManifestStatus, OperationArguments, OperationCode, OperationResult,
};

pub(super) fn run_server_command(args: &[String]) -> std::io::Result<Option<i32>> {
    let Some(subcommand) = args.first().map(|arg| arg.as_str()) else {
        return Ok(None);
    };

    match subcommand {
        "stop" => server_stop(&args[1..]).map(Some),
        "live-handoff" => server_live_handoff(&args[1..]).map(Some),
        "--handoff-import" => Ok(None),
        "reload-config" => server_reload_config(&args[1..]).map(Some),
        "agent-manifests" => server_agent_manifests(&args[1..]).map(Some),
        "update-agent-manifests" => server_update_agent_manifests(&args[1..]).map(Some),
        "reload-agent-manifests" => server_reload_agent_manifests(&args[1..]).map(Some),
        "help" | "--help" | "-h" => {
            print_server_help();
            Ok(Some(0))
        }
        _ => {
            print_server_help();
            Ok(Some(2))
        }
    }
}

fn server_stop(args: &[String]) -> std::io::Result<i32> {
    if !args.is_empty() {
        eprintln!("usage: axis server stop");
        return Ok(2);
    }

    match crate::session::stop_socket_with_timeout(
        crate::api::link_socket_path(),
        crate::api::client::DEFAULT_API_IO_TIMEOUT,
        "server",
    ) {
        Ok(()) => Ok(0),
        Err(error) => {
            eprintln!("{error}");
            Ok(1)
        }
    }
}

fn server_reload_config(args: &[String]) -> std::io::Result<i32> {
    if !args.is_empty() {
        eprintln!("usage: axis server reload-config");
        return Ok(2);
    }

    print_typed_result(request_api(
        OperationCode::OperationServerReloadConfig,
        api_operation_arguments::Value::ServerReloadConfig(ApiRequestEmptyParams {}),
        crate::api::client::DEFAULT_API_IO_TIMEOUT,
    ))
}

fn server_agent_manifests(args: &[String]) -> std::io::Result<i32> {
    let json = match args {
        [] => false,
        [flag] if flag == "--json" => true,
        _ => {
            eprintln!("usage: axis server agent-manifests [--json]");
            return Ok(2);
        }
    };

    let response = request_manifest_status(OperationCode::OperationServerAgentManifests)?;
    if json {
        println!(
            "{}",
            serde_json::to_string(&response).map_err(std::io::Error::other)?
        );
    } else {
        print_agent_manifest_status(&response);
    }
    Ok(0)
}

fn server_reload_agent_manifests(args: &[String]) -> std::io::Result<i32> {
    if !args.is_empty() {
        eprintln!("usage: axis server reload-agent-manifests");
        return Ok(2);
    }

    print_typed_result(request_api(
        OperationCode::OperationServerReloadAgentManifests,
        api_operation_arguments::Value::ServerReloadAgentManifests(ApiRequestEmptyParams {}),
        crate::api::client::DEFAULT_API_IO_TIMEOUT,
    ))
}

fn server_update_agent_manifests(args: &[String]) -> std::io::Result<i32> {
    let json = match args {
        [] => false,
        [flag] if flag == "--json" => true,
        _ => {
            eprintln!("usage: axis server update-agent-manifests [--json]");
            return Ok(2);
        }
    };

    let response = match update_agent_manifest_status(request_empty, || {
        crate::detect::manifest_update::check_and_update().map(|_| ())
    })? {
        Ok(response) => response,
        Err(err) => {
            if json {
                println!("{}", agent_manifest_update_error_response(&err));
            } else {
                eprintln!("failed to update agent detection manifests: {err}");
            }
            return Ok(1);
        }
    };
    if json {
        println!(
            "{}",
            serde_json::to_string(&response).map_err(std::io::Error::other)?
        );
    } else {
        print_agent_manifest_status(&response);
    }
    Ok(0)
}

fn update_agent_manifest_status(
    mut request: impl FnMut(OperationCode) -> std::io::Result<OperationResult>,
    update_manifests: impl FnOnce() -> Result<(), String>,
) -> std::io::Result<Result<ApiResultResponseAgentManifestStatus, String>> {
    if let Err(err) = update_manifests() {
        return Ok(Err(err));
    }
    request(OperationCode::OperationServerReloadAgentManifests)?;
    manifest_status(request(OperationCode::OperationServerAgentManifests)?).map(Ok)
}

fn request_api(
    operation: OperationCode,
    value: api_operation_arguments::Value,
    timeout: std::time::Duration,
) -> Result<OperationResult, ApiClientError> {
    let mut client = ApiClient::connect()?;
    client.request(
        operation,
        OperationArguments {
            value: Some(operation_arguments::Value::Api(ApiOperationArguments {
                value: Some(value),
                authority: None,
            })),
        },
        timeout,
    )
}

fn request_empty(operation: OperationCode) -> std::io::Result<OperationResult> {
    let value = match operation {
        OperationCode::OperationServerAgentManifests => {
            api_operation_arguments::Value::ServerAgentManifests(ApiRequestEmptyParams {})
        }
        OperationCode::OperationServerReloadAgentManifests => {
            api_operation_arguments::Value::ServerReloadAgentManifests(ApiRequestEmptyParams {})
        }
        _ => return Err(std::io::Error::other("unsupported empty server operation")),
    };
    request_api(operation, value, crate::api::client::DEFAULT_API_IO_TIMEOUT)
        .map_err(api_client_error_to_io)
}

fn request_manifest_status(
    operation: OperationCode,
) -> std::io::Result<ApiResultResponseAgentManifestStatus> {
    manifest_status(request_empty(operation)?)
}

fn manifest_status(
    result: OperationResult,
) -> std::io::Result<ApiResultResponseAgentManifestStatus> {
    match result.value {
        Some(operation_result::Value::Api(result)) => match result.value {
            Some(api_operation_result::Value::AgentManifestStatus(status)) => Ok(status),
            _ => Err(std::io::Error::other(
                "Axis Link returned the wrong manifest result",
            )),
        },
        _ => Err(std::io::Error::other(
            "Axis Link returned the wrong server result",
        )),
    }
}

fn print_typed_result(result: Result<OperationResult, ApiClientError>) -> std::io::Result<i32> {
    match result {
        Ok(result) => {
            let json = match result.value.as_ref() {
                Some(operation_result::Value::Api(api)) => serde_json::to_string(api),
                _ => serde_json::to_string(&result),
            }
            .map_err(std::io::Error::other)?;
            println!("{json}");
            Ok(0)
        }
        Err(err) => {
            eprintln!(
                "{}",
                serde_json::json!({ "error": { "message": err.to_string() } })
            );
            Ok(1)
        }
    }
}

fn api_client_error_to_io(err: ApiClientError) -> std::io::Error {
    match err {
        ApiClientError::Io(err) => err,
        err => std::io::Error::other(err),
    }
}

fn agent_manifest_update_error_response(err: &str) -> serde_json::Value {
    serde_json::json!({
        "id": "cli:server:update-agent-manifests",
        "error": {
            "code": "agent_manifest_update_failed",
            "message": err,
        }
    })
}

fn print_agent_manifest_status(result: &ApiResultResponseAgentManifestStatus) {
    let last_check = result
        .last_check_unix
        .map(|value| value.to_string())
        .unwrap_or_else(|| "never".to_string());
    let last_result = result.last_result.as_deref().unwrap_or("not checked");
    println!("last check: {last_check}");
    println!("result: {last_result}");
    println!();

    for manifest in &result.manifests {
        let agent = manifest.agent.as_deref().unwrap_or("-");
        let source = manifest.source_kind.as_deref().unwrap_or("-");
        let active_version = manifest.active_version.as_deref().unwrap_or("-");
        let remote_version = manifest.cached_remote_version.as_deref().unwrap_or("-");
        let remote_result = manifest
            .remote_update_result
            .as_deref()
            .unwrap_or("not checked");
        let local_override_shadowing_remote =
            manifest.local_override_shadowing_remote.unwrap_or(false);
        let marker = if local_override_shadowing_remote {
            "!"
        } else if manifest.remote_update_error.is_some() {
            "x"
        } else {
            " "
        };
        println!(
            "{marker} {agent:<9} {source:<14} active {active_version:<14} remote {remote_version:<14} {remote_result}"
        );
        if let Some(error) = manifest.remote_update_error.as_deref() {
            println!("  {error}");
        } else if local_override_shadowing_remote {
            println!("  local override shadows cached remote rules");
        } else if let Some(warning) = manifest.warning.as_deref() {
            println!("  {warning}");
        }
    }
}

fn server_live_handoff(args: &[String]) -> std::io::Result<i32> {
    let Some(params) = parse_live_handoff_params(args) else {
        eprintln!(
            "usage: axis server live-handoff [--expected-protocol <n>] [--expected-version <version>]"
        );
        return Ok(2);
    };

    let mut client = match ApiClient::connect() {
        Ok(client) => client,
        Err(error) => return print_handoff_error(error),
    };
    let old_process_epoch = client.server_hello().process_epoch.clone();
    if let Err(error) = complete_live_handoff(
        client.request(
            OperationCode::OperationServerLiveHandoff,
            OperationArguments {
                value: Some(operation_arguments::Value::Api(ApiOperationArguments {
                    value: Some(api_operation_arguments::Value::ServerLiveHandoff(params)),
                    authority: None,
                })),
            },
            crate::api::client::HANDOFF_API_IO_TIMEOUT,
        ),
        || observe_handoff_replacement(&old_process_epoch),
    ) {
        return print_handoff_error(error);
    }

    eprintln!(
        "live handoff complete; server log: {}",
        crate::session::data_dir().join("axis-server.log").display()
    );
    Ok(0)
}

fn print_handoff_error(error: ApiClientError) -> std::io::Result<i32> {
    eprintln!(
        "{}",
        serde_json::json!({ "error": { "message": error.to_string() } })
    );
    Ok(1)
}

fn complete_live_handoff(
    result: Result<OperationResult, ApiClientError>,
    observe_replacement: impl FnOnce() -> bool,
) -> Result<(), ApiClientError> {
    match result {
        Ok(_) => Ok(()),
        Err(error) if handoff_carrier_lost(&error) && observe_replacement() => Ok(()),
        Err(error) => Err(error),
    }
}

fn handoff_carrier_lost(error: &ApiClientError) -> bool {
    match error {
        ApiClientError::Closed => true,
        ApiClientError::Io(error) => matches!(
            error.kind(),
            std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::UnexpectedEof
        ),
        _ => false,
    }
}

fn observe_handoff_replacement(old_process_epoch: &[u8]) -> bool {
    const OBSERVATION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
    const PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(250);
    let deadline = std::time::Instant::now() + OBSERVATION_TIMEOUT;
    let endpoint = crate::protocol::axis_link_v1::carrier::canonical_endpoint_path();

    while std::time::Instant::now() < deadline {
        match crate::protocol::axis_link_v1::automation_client::AutomationClient::connect_at_with_timeout(
            &endpoint,
            PROBE_TIMEOUT,
        ) {
            Ok(mut replacement) => {
                if replacement.server_hello().process_epoch == old_process_epoch {
                    return false;
                }
                return replacement.ping(PROBE_TIMEOUT).is_ok();
            }
            Err(ApiClientError::Closed) => {
                std::thread::sleep(std::time::Duration::from_millis(25))
            }
            Err(ApiClientError::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::BrokenPipe
                        | std::io::ErrorKind::ConnectionAborted
                        | std::io::ErrorKind::ConnectionRefused
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::NotFound
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::UnexpectedEof
                        | std::io::ErrorKind::WouldBlock
                ) => std::thread::sleep(std::time::Duration::from_millis(25)),
            Err(_) => return false,
        }
    }
    false
}

fn parse_live_handoff_params(args: &[String]) -> Option<ApiRequestServerLiveHandoffParams> {
    let mut params = ApiRequestServerLiveHandoffParams::default();
    let mut idx = 0;
    while idx < args.len() {
        let arg = &args[idx];
        let (flag, value) = if let Some((flag, value)) = arg.split_once('=') {
            (flag, Some(value.to_string()))
        } else {
            let value = args.get(idx + 1).cloned();
            idx += 1;
            (arg.as_str(), value)
        };
        let value = value?;
        match flag {
            "--expected-protocol" => {
                params.expected_protocol = Some(value.parse().ok()?);
            }
            "--expected-version" => params.expected_version = Some(value),
            _ => return None,
        }
        idx += 1;
    }
    Some(params)
}

fn print_server_help() {
    eprintln!("axis server commands:");
    eprintln!("  axis server                run as headless server");
    eprintln!("  axis server stop           stop the running server via the API socket");
    eprintln!("  axis server live-handoff   hand off live panes to a new local server");
    eprintln!("  axis server reload-config  reload config.toml in the running server");
    eprintln!("  axis server agent-manifests [--json]  show agent detection manifest status");
    eprintln!(
        "  axis server update-agent-manifests [--json]  fetch and reload agent detection manifests"
    );
    eprintln!("  axis server reload-agent-manifests  reload agent detection manifests in the running server");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api_result(value: api_operation_result::Value) -> OperationResult {
        OperationResult {
            code: Default::default(),
            value: Some(operation_result::Value::Api(
                crate::protocol::axis_link_v1::generated::ApiOperationResult { value: Some(value) },
            )),
        }
    }

    #[test]
    fn manifest_update_maps_reload_then_status_to_closed_operations() {
        let mut operations = Vec::new();
        let response = update_agent_manifest_status(
            |operation| {
                operations.push(operation);
                Ok(match operation {
                    OperationCode::OperationServerReloadAgentManifests => api_result(
                        api_operation_result::Value::AgentManifestReload(Default::default()),
                    ),
                    OperationCode::OperationServerAgentManifests => {
                        api_result(api_operation_result::Value::AgentManifestStatus(
                            ApiResultResponseAgentManifestStatus {
                                last_result: Some("checked".into()),
                                ..Default::default()
                            },
                        ))
                    }
                    _ => panic!("unexpected operation"),
                })
            },
            || Ok(()),
        )
        .unwrap()
        .unwrap();

        assert_eq!(response.last_result.as_deref(), Some("checked"));
        assert_eq!(
            operations,
            [
                OperationCode::OperationServerReloadAgentManifests,
                OperationCode::OperationServerAgentManifests,
            ]
        );
    }

    #[test]
    fn manifest_update_skips_server_when_fetch_fails() {
        let response = update_agent_manifest_status(
            |_operation| panic!("server should not be called after fetch failure"),
            || Err("network unavailable".to_string()),
        )
        .unwrap();

        assert_eq!(response, Err("network unavailable".to_string()));
        assert_eq!(
            agent_manifest_update_error_response("network unavailable")["error"]["code"],
            "agent_manifest_update_failed"
        );
    }

    #[test]
    fn live_handoff_accepts_carrier_loss_only_after_observed_replacement() {
        for error in [
            ApiClientError::Closed,
            ApiClientError::Io(std::io::Error::from(std::io::ErrorKind::UnexpectedEof)),
        ] {
            let mut observed = false;
            assert!(complete_live_handoff(Err(error), || {
                observed = true;
                true
            })
            .is_ok());
            assert!(observed);
        }
    }

    #[test]
    fn live_handoff_preserves_carrier_loss_when_replacement_is_not_observed() {
        let mut observed = false;
        let error = complete_live_handoff(
            Err(ApiClientError::Io(std::io::Error::from(
                std::io::ErrorKind::UnexpectedEof,
            ))),
            || {
                observed = true;
                false
            },
        )
        .unwrap_err();

        assert!(observed);
        assert!(matches!(
            error,
            ApiClientError::Io(error) if error.kind() == std::io::ErrorKind::UnexpectedEof
        ));
    }

    #[test]
    fn live_handoff_does_not_observe_permission_failure() {
        let mut observed = false;
        let error = complete_live_handoff(
            Err(ApiClientError::Remote(
                crate::protocol::axis_link_v1::generated::Error {
                    code: crate::protocol::axis_link_v1::generated::ErrorCode::PermissionDenied
                        as i32,
                    detail: "denied".into(),
                },
            )),
            || {
                observed = true;
                true
            },
        )
        .unwrap_err();

        assert!(!observed);
        assert!(matches!(error, ApiClientError::Remote(_)));
    }

    #[test]
    fn live_handoff_does_not_observe_success() {
        let mut observed = false;
        assert!(complete_live_handoff(Ok(OperationResult::default()), || {
            observed = true;
            true
        })
        .is_ok());
        assert!(!observed);
    }

    #[test]
    fn live_handoff_params_parse_remote_update_fields() {
        let args = vec![
            "--expected-protocol=9".to_string(),
            "--expected-version".to_string(),
            "0.6.2".to_string(),
        ];

        let params = parse_live_handoff_params(&args).expect("params");

        assert_eq!(params.expected_protocol, Some(9));
        assert_eq!(params.expected_version.as_deref(), Some("0.6.2"));
        assert!(parse_live_handoff_params(&["--import-exe=/tmp/axis".into()]).is_none());
    }
}
