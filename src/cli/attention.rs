use std::io::{self, IsTerminal, Read};

use crate::api::schema::AttentionSeverity;
use crate::protocol::axis_link_v1::generated::{
    api_operation_arguments, ApiOperationArguments, ApiRequestAttentionClearParams,
    ApiRequestAttentionRaiseParams, ApiRequestAttentionSeverity, ApiRequestEmptyParams,
    OperationArguments, OperationCode,
};

const RAISE_USAGE: &str = "usage: axis attention raise <key> [title] [--source SOURCE] [--body TEXT] [--severity info|warning|critical] [--global | --workspace ID | --tab ID | --pane ID]";
const CLEAR_USAGE: &str = "usage: axis attention clear <key> [--source SOURCE]";
const LIST_USAGE: &str = "usage: axis attention list";

pub(super) fn run_attention_command(args: &[String]) -> io::Result<i32> {
    match args.first().map(String::as_str) {
        Some("raise") => attention_raise(&args[1..]),
        Some("clear") => attention_clear(&args[1..]),
        Some("list") => attention_list(&args[1..]),
        Some("help" | "--help" | "-h") => {
            print_attention_help();
            Ok(0)
        }
        _ => {
            print_attention_help();
            Ok(2)
        }
    }
}

fn attention_raise(args: &[String]) -> io::Result<i32> {
    let mut parsed = match parse_attention_raise_args(args) {
        Ok(parsed) => parsed,
        Err(error) => return Ok(print_attention_arg_error(error, RAISE_USAGE)),
    };
    let stdin = io::stdin();
    let title =
        match resolve_attention_title(parsed.title.take(), stdin.is_terminal(), stdin.lock())? {
            Ok(title) => title,
            Err(error) => return Ok(print_attention_arg_error(error, RAISE_USAGE)),
        };
    let env_pane_id = std::env::var(crate::integration::AXIS_PANE_ID_ENV_VAR)
        .ok()
        .filter(|value| !value.trim().is_empty());
    apply_implicit_pane_target(&mut parsed, env_pane_id.as_deref());
    send_attention(
        OperationCode::OperationAttentionRaise,
        attention_raise_arguments(parsed, title),
    )
}

fn attention_clear(args: &[String]) -> io::Result<i32> {
    let arguments = match attention_clear_arguments(args) {
        Ok(arguments) => arguments,
        Err(error) => return Ok(print_attention_arg_error(error, CLEAR_USAGE)),
    };
    send_attention(OperationCode::OperationAttentionClear, arguments)
}

fn attention_list(args: &[String]) -> io::Result<i32> {
    let arguments = match attention_list_arguments(args) {
        Ok(arguments) => arguments,
        Err(error) => return Ok(print_attention_arg_error(error, LIST_USAGE)),
    };
    send_attention(OperationCode::OperationAttentionList, arguments)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AttentionRaiseArgs {
    source: String,
    key: String,
    title: Option<String>,
    body: Option<String>,
    severity: AttentionSeverity,
    global: bool,
    workspace_id: Option<String>,
    tab_id: Option<String>,
    pane_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum AttentionArgError {
    Usage,
    Message(String),
}

fn parse_attention_raise_args(args: &[String]) -> Result<AttentionRaiseArgs, AttentionArgError> {
    let Some(key) = args.first().filter(|key| !key.starts_with('-')) else {
        return Err(AttentionArgError::Usage);
    };
    let mut parsed = AttentionRaiseArgs {
        source: "cli".into(),
        key: key.clone(),
        title: None,
        body: None,
        severity: AttentionSeverity::default(),
        global: false,
        workspace_id: None,
        tab_id: None,
        pane_id: None,
    };
    let mut index = 1;
    if args.get(index).is_some_and(|value| !value.starts_with('-')) {
        parsed.title = Some(args[index].clone());
        index += 1;
    }
    let mut source_set = false;
    let mut severity_set = false;

    while index < args.len() {
        let option = args[index].as_str();
        match option {
            "--source" => {
                if source_set {
                    return Err(AttentionArgError::Message(
                        "--source may only be used once".into(),
                    ));
                }
                source_set = true;
                parsed.source = option_value(args, &mut index, option)?;
            }
            "--body" => {
                if parsed.body.is_some() {
                    return Err(AttentionArgError::Message(
                        "--body may only be used once".into(),
                    ));
                }
                parsed.body = Some(option_value(args, &mut index, option)?);
            }
            "--severity" => {
                if severity_set {
                    return Err(AttentionArgError::Message(
                        "--severity may only be used once".into(),
                    ));
                }
                severity_set = true;
                let value = option_value(args, &mut index, option)?;
                parsed.severity = parse_attention_severity(&value)?;
            }
            "--global" => {
                if parsed.global
                    || parsed.workspace_id.is_some()
                    || parsed.tab_id.is_some()
                    || parsed.pane_id.is_some()
                {
                    return Err(AttentionArgError::Message(
                        "only one of --global, --workspace, --tab, or --pane may be used".into(),
                    ));
                }
                parsed.global = true;
                index += 1;
            }
            "--workspace" | "--tab" | "--pane" => {
                if parsed.global
                    || parsed.workspace_id.is_some()
                    || parsed.tab_id.is_some()
                    || parsed.pane_id.is_some()
                {
                    return Err(AttentionArgError::Message(
                        "only one of --global, --workspace, --tab, or --pane may be used".into(),
                    ));
                }
                let value = option_value(args, &mut index, option)?;
                match option {
                    "--workspace" => {
                        parsed.workspace_id = Some(super::normalize_workspace_id(&value))
                    }
                    "--tab" => parsed.tab_id = Some(super::normalize_tab_id(&value)),
                    "--pane" => parsed.pane_id = Some(super::normalize_pane_id(&value)),
                    _ => unreachable!(),
                }
            }
            other => {
                return Err(AttentionArgError::Message(format!(
                    "unknown option: {other}"
                )));
            }
        }
    }

    Ok(parsed)
}

fn apply_implicit_pane_target(parsed: &mut AttentionRaiseArgs, env_pane_id: Option<&str>) {
    if !parsed.global
        && parsed.workspace_id.is_none()
        && parsed.tab_id.is_none()
        && parsed.pane_id.is_none()
    {
        parsed.pane_id = env_pane_id.map(super::normalize_pane_id);
    }
}

fn option_value(
    args: &[String],
    index: &mut usize,
    option: &str,
) -> Result<String, AttentionArgError> {
    let Some(value) = args.get(*index + 1) else {
        return Err(AttentionArgError::Message(format!(
            "missing value for {option}"
        )));
    };
    if matches!(
        value.as_str(),
        "--source" | "--body" | "--severity" | "--global" | "--workspace" | "--tab" | "--pane"
    ) {
        return Err(AttentionArgError::Message(format!(
            "missing value for {option}"
        )));
    }
    *index += 2;
    Ok(value.clone())
}

fn parse_attention_severity(value: &str) -> Result<AttentionSeverity, AttentionArgError> {
    match value {
        "info" => Ok(AttentionSeverity::Info),
        "warning" => Ok(AttentionSeverity::Warning),
        "critical" => Ok(AttentionSeverity::Critical),
        _ => Err(AttentionArgError::Message(format!(
            "invalid severity: {value} (expected info, warning, or critical)"
        ))),
    }
}

fn resolve_attention_title(
    explicit: Option<String>,
    stdin_is_terminal: bool,
    mut input: impl Read,
) -> io::Result<Result<String, AttentionArgError>> {
    let title = match explicit {
        Some(title) => title,
        None if stdin_is_terminal => return Ok(Err(AttentionArgError::Usage)),
        None => {
            let mut title = String::new();
            input.read_to_string(&mut title)?;
            if title.ends_with('\n') {
                title.pop();
                if title.ends_with('\r') {
                    title.pop();
                }
            }
            title
        }
    };
    if title.trim().is_empty() || title.contains(['\n', '\r']) {
        return Ok(Err(AttentionArgError::Message(
            "attention title must be a single non-empty line".into(),
        )));
    }
    Ok(Ok(title))
}

fn attention_raise_arguments(parsed: AttentionRaiseArgs, title: String) -> ApiOperationArguments {
    let severity = match parsed.severity {
        AttentionSeverity::Info => ApiRequestAttentionSeverity::Info,
        AttentionSeverity::Warning => ApiRequestAttentionSeverity::Warning,
        AttentionSeverity::Critical => ApiRequestAttentionSeverity::Critical,
    };
    api_arguments(api_operation_arguments::Value::AttentionRaise(
        ApiRequestAttentionRaiseParams {
            source: Some(parsed.source),
            key: Some(parsed.key),
            title: Some(title),
            body: parsed.body,
            severity: Some(severity as i32),
            workspace_id: parsed.workspace_id,
            tab_id: parsed.tab_id,
            pane_id: parsed.pane_id,
        },
    ))
}

fn attention_clear_arguments(args: &[String]) -> Result<ApiOperationArguments, AttentionArgError> {
    let Some(key) = args.first().filter(|key| !key.starts_with('-')) else {
        return Err(AttentionArgError::Usage);
    };
    let mut source = "cli".to_string();
    let mut source_set = false;
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--source" => {
                if source_set {
                    return Err(AttentionArgError::Message(
                        "--source may only be used once".into(),
                    ));
                }
                source_set = true;
                source = option_value(args, &mut index, "--source")?;
            }
            other => {
                return Err(AttentionArgError::Message(format!(
                    "unknown option: {other}"
                )));
            }
        }
    }
    Ok(api_arguments(
        api_operation_arguments::Value::AttentionClear(ApiRequestAttentionClearParams {
            source: Some(source),
            key: Some(key.clone()),
        }),
    ))
}

fn attention_list_arguments(args: &[String]) -> Result<ApiOperationArguments, AttentionArgError> {
    if !args.is_empty() {
        return Err(AttentionArgError::Usage);
    }
    Ok(api_arguments(
        api_operation_arguments::Value::AttentionList(ApiRequestEmptyParams {}),
    ))
}

fn api_arguments(value: api_operation_arguments::Value) -> ApiOperationArguments {
    ApiOperationArguments {
        authority: None,
        value: Some(value),
    }
}

fn send_attention(operation: OperationCode, api: ApiOperationArguments) -> io::Result<i32> {
    let mut client = crate::api::client::ApiClient::connect().map_err(io::Error::other)?;
    let result = client
        .request(
            operation,
            OperationArguments {
                value: Some(
                    crate::protocol::axis_link_v1::generated::operation_arguments::Value::Api(api),
                ),
            },
            crate::api::client::DEFAULT_API_IO_TIMEOUT,
        )
        .map_err(io::Error::other)?;
    println!(
        "{}",
        serde_json::to_string(&result).map_err(io::Error::other)?
    );
    Ok(0)
}

fn print_attention_arg_error(error: AttentionArgError, usage: &str) -> i32 {
    match error {
        AttentionArgError::Usage => eprintln!("{usage}"),
        AttentionArgError::Message(message) => eprintln!("{message}"),
    }
    2
}

fn print_attention_help() {
    eprintln!("axis attention commands:");
    for usage in [RAISE_USAGE, CLEAR_USAGE, LIST_USAGE] {
        eprintln!("  {}", usage.trim_start_matches("usage: "));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    #[test]
    fn attention_raise_request_maps_all_severities_and_targets_exactly() {
        for (severity, expected) in [
            ("info", ApiRequestAttentionSeverity::Info),
            ("warning", ApiRequestAttentionSeverity::Warning),
            ("critical", ApiRequestAttentionSeverity::Critical),
        ] {
            let parsed = parse_attention_raise_args(&args(&[
                "tests",
                "tests failed",
                "--source",
                "build",
                "--body",
                "api suite",
                "--severity",
                severity,
                "--pane",
                "workspace:p2",
            ]))
            .unwrap();
            let request = attention_raise_arguments(parsed, "tests failed".into());
            let Some(crate::protocol::axis_link_v1::generated::api_operation_arguments::Value::AttentionRaise(params)) = request.value else {
                panic!("expected attention.raise");
            };

            assert_eq!(params.source.as_deref(), Some("build"));
            assert_eq!(params.key.as_deref(), Some("tests"));
            assert_eq!(params.title.as_deref(), Some("tests failed"));
            assert_eq!(params.body.as_deref(), Some("api suite"));
            assert_eq!(params.severity, Some(expected as i32));
            assert_eq!(params.workspace_id, None);
            assert_eq!(params.tab_id, None);
            assert_eq!(params.pane_id.as_deref(), Some("workspace:p2"));
        }
    }

    #[test]
    fn attention_raise_target_forms_map_to_the_matching_api_field() {
        for (flag, id, expected) in [
            ("--workspace", "workspace", (Some("workspace"), None, None)),
            ("--tab", "workspace:t2", (None, Some("workspace:t2"), None)),
            ("--pane", "workspace:p2", (None, None, Some("workspace:p2"))),
        ] {
            let parsed = parse_attention_raise_args(&args(&["tests", "title", flag, id])).unwrap();
            assert_eq!(parsed.workspace_id.as_deref(), expected.0);
            assert_eq!(parsed.tab_id.as_deref(), expected.1);
            assert_eq!(parsed.pane_id.as_deref(), expected.2);
        }
    }

    #[test]
    fn attention_raise_defaults_to_calling_pane_unless_global_or_explicit() {
        let mut implicit = parse_attention_raise_args(&args(&["tests", "title"])).unwrap();
        apply_implicit_pane_target(&mut implicit, Some("workspace:p2"));
        let Some(crate::protocol::axis_link_v1::generated::api_operation_arguments::Value::AttentionRaise(implicit_params)) =
            attention_raise_arguments(implicit, "title".into()).value
        else {
            panic!("expected attention.raise");
        };
        assert_eq!(implicit_params.pane_id.as_deref(), Some("workspace:p2"));

        let mut global =
            parse_attention_raise_args(&args(&["tests", "title", "--global"])).unwrap();
        apply_implicit_pane_target(&mut global, Some("workspace:p2"));
        let Some(crate::protocol::axis_link_v1::generated::api_operation_arguments::Value::AttentionRaise(global_params)) =
            attention_raise_arguments(global, "title".into()).value
        else {
            panic!("expected attention.raise");
        };
        assert_eq!(global_params.pane_id, None);

        let mut explicit =
            parse_attention_raise_args(&args(&["tests", "title", "--workspace", "other"])).unwrap();
        apply_implicit_pane_target(&mut explicit, Some("workspace:p2"));
        let Some(crate::protocol::axis_link_v1::generated::api_operation_arguments::Value::AttentionRaise(explicit_params)) =
            attention_raise_arguments(explicit, "title".into()).value
        else {
            panic!("expected attention.raise");
        };
        assert_eq!(explicit_params.workspace_id.as_deref(), Some("other"));
        assert_eq!(explicit_params.pane_id, None);
    }

    #[test]
    fn attention_raise_defaults_source_and_reads_single_line_stdin_title() {
        let parsed =
            parse_attention_raise_args(&args(&["tests", "--workspace", "workspace"])).unwrap();
        let title = resolve_attention_title(parsed.title.clone(), false, &b"tests failed\n"[..])
            .unwrap()
            .unwrap();
        let request = attention_raise_arguments(parsed, title);
        let Some(api_operation_arguments::Value::AttentionRaise(params)) = request.value else {
            panic!("expected attention.raise");
        };
        assert_eq!(params.source.as_deref(), Some("cli"));
        assert_eq!(params.title.as_deref(), Some("tests failed"));
        assert_eq!(params.workspace_id.as_deref(), Some("workspace"));
    }

    #[test]
    fn attention_raise_args_reject_missing_unknown_invalid_and_conflicting_options() {
        for option in [
            "--source",
            "--body",
            "--severity",
            "--workspace",
            "--tab",
            "--pane",
        ] {
            assert_eq!(
                parse_attention_raise_args(&args(&["tests", option])).unwrap_err(),
                AttentionArgError::Message(format!("missing value for {option}"))
            );
        }
        for (values, expected) in [
            (vec![], AttentionArgError::Usage),
            (vec!["--source"], AttentionArgError::Usage),
            (
                vec!["tests", "title", "extra"],
                AttentionArgError::Message("unknown option: extra".into()),
            ),
            (
                vec!["tests", "--severity", "urgent"],
                AttentionArgError::Message(
                    "invalid severity: urgent (expected info, warning, or critical)".into(),
                ),
            ),
            (
                vec!["tests", "--workspace", "w1", "--tab", "w1:t1"],
                AttentionArgError::Message(
                    "only one of --global, --workspace, --tab, or --pane may be used".into(),
                ),
            ),
            (
                vec!["tests", "--global", "--pane", "w1:p1"],
                AttentionArgError::Message(
                    "only one of --global, --workspace, --tab, or --pane may be used".into(),
                ),
            ),
            (
                vec!["tests", "--unknown"],
                AttentionArgError::Message("unknown option: --unknown".into()),
            ),
        ] {
            assert_eq!(
                parse_attention_raise_args(&args(&values)).unwrap_err(),
                expected
            );
        }
    }

    #[test]
    fn attention_raise_args_reject_recognized_options_as_values() {
        for (option, next_option) in [
            ("--source", "--body"),
            ("--body", "--severity"),
            ("--severity", "--workspace"),
            ("--workspace", "--tab"),
            ("--tab", "--pane"),
            ("--pane", "--source"),
        ] {
            assert_eq!(
                parse_attention_raise_args(&args(&["tests", option, next_option])).unwrap_err(),
                AttentionArgError::Message(format!("missing value for {option}"))
            );
        }
        assert_eq!(
            attention_clear_arguments(&args(&["tests", "--source", "--body"])).unwrap_err(),
            AttentionArgError::Message("missing value for --source".into())
        );
    }

    #[test]
    fn attention_args_reject_duplicate_scalar_options() {
        for values in [
            ["tests", "--source", "build", "--source", "cli"],
            ["tests", "--body", "first", "--body", "second"],
            ["tests", "--severity", "info", "--severity", "warning"],
        ] {
            let option = values[1];
            assert_eq!(
                parse_attention_raise_args(&args(&values)).unwrap_err(),
                AttentionArgError::Message(format!("{option} may only be used once"))
            );
        }
        assert_eq!(
            attention_clear_arguments(&args(&["tests", "--source", "build", "--source", "cli",]))
                .unwrap_err(),
            AttentionArgError::Message("--source may only be used once".into())
        );
    }

    #[test]
    fn attention_title_rejects_terminal_empty_and_multiline_input() {
        assert_eq!(
            resolve_attention_title(None, true, &b"ignored"[..])
                .unwrap()
                .unwrap_err(),
            AttentionArgError::Usage
        );
        for title in ["", "\n", "   \n", "first\nsecond\n"] {
            assert_eq!(
                resolve_attention_title(None, false, title.as_bytes())
                    .unwrap()
                    .unwrap_err(),
                AttentionArgError::Message(
                    "attention title must be a single non-empty line".into()
                )
            );
        }
        assert_eq!(
            resolve_attention_title(None, false, &b"windows title\r\n"[..])
                .unwrap()
                .unwrap(),
            "windows title"
        );
        assert_eq!(
            resolve_attention_title(Some("first\nsecond".into()), true, &b""[..])
                .unwrap()
                .unwrap_err(),
            AttentionArgError::Message("attention title must be a single non-empty line".into())
        );
    }

    #[test]
    fn attention_clear_and_list_requests_are_exact() {
        let clear = attention_clear_arguments(&args(&["tests", "--source", "build"])).unwrap();
        let list = attention_list_arguments(&[]).unwrap();

        assert!(matches!(
            clear.value,
            Some(api_operation_arguments::Value::AttentionClear(_))
        ));
        assert!(matches!(
            list.value,
            Some(api_operation_arguments::Value::AttentionList(_))
        ));
        let default_clear = attention_clear_arguments(&args(&["tests"])).unwrap();
        let Some(crate::protocol::axis_link_v1::generated::api_operation_arguments::Value::AttentionClear(params)) = default_clear.value else {
            panic!("expected attention.clear");
        };
        assert_eq!(params.source.as_deref(), Some("cli"));
    }

    #[test]
    fn attention_clear_and_list_reject_extra_or_missing_arguments() {
        assert_eq!(
            attention_clear_arguments(&[]).unwrap_err(),
            AttentionArgError::Usage
        );
        assert_eq!(
            attention_clear_arguments(&args(&["tests", "--source"])).unwrap_err(),
            AttentionArgError::Message("missing value for --source".into())
        );
        assert_eq!(
            attention_clear_arguments(&args(&["tests", "--body", "no"])).unwrap_err(),
            AttentionArgError::Message("unknown option: --body".into())
        );
        assert_eq!(
            attention_list_arguments(&args(&["extra"])).unwrap_err(),
            AttentionArgError::Usage
        );
    }
}
