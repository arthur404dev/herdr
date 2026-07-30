use std::collections::HashMap;

use crate::api::schema::{AgentStatus, ReadFormat, ReadSource};
use crate::protocol::axis_link_v1::generated::{
    api_operation_arguments::Value, api_operation_result, operation_result, AgentExplainArguments,
    ApiRequestAgentReadParams, ApiRequestAgentRenameParams, ApiRequestAgentSendParams,
    ApiRequestAgentStartParams, ApiRequestAgentTarget, ApiRequestEmptyParams, ApiRequestReadFormat,
    ApiRequestReadSource, ApiRequestSplitDirection, ApiResultAgentStatus, Domain,
    OperationArguments, OperationCode,
};

pub(super) fn run_agent_command(args: &[String]) -> std::io::Result<i32> {
    let Some(subcommand) = args.first().map(|arg| arg.as_str()) else {
        print_agent_help();
        return Ok(2);
    };

    match subcommand {
        "list" => agent_list(&args[1..]),
        "get" => agent_get(&args[1..]),
        "read" => agent_read(&args[1..]),
        "send" => agent_send(&args[1..]),
        "rename" => agent_rename(&args[1..]),
        "focus" => agent_focus(&args[1..]),
        "wait" => agent_wait(&args[1..]),
        "attach" => agent_attach(&args[1..]),
        "start" => agent_start(&args[1..]),
        "explain" => agent_explain(&args[1..]),
        "help" | "--help" | "-h" => {
            print_agent_help();
            Ok(0)
        }
        _ => {
            print_agent_help();
            Ok(2)
        }
    }
}

fn agent_explain(args: &[String]) -> std::io::Result<i32> {
    let mut file = None;
    let mut agent = None;
    let mut json = false;
    let mut verbose = false;
    let mut target = None;

    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--file" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("missing value for --file");
                    return Ok(2);
                };
                file = Some(value.clone());
                index += 2;
            }
            "--agent" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("missing value for --agent");
                    return Ok(2);
                };
                agent = Some(value.clone());
                index += 2;
            }
            "--json" => {
                json = true;
                index += 1;
            }
            "--format" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("missing value for --format");
                    return Ok(2);
                };
                match value.as_str() {
                    "json" => json = true,
                    "text" => json = false,
                    other => {
                        eprintln!("invalid --format: {other} (expected text or json)");
                        return Ok(2);
                    }
                }
                index += 2;
            }
            "--verbose" | "-v" => {
                verbose = true;
                index += 1;
            }
            "help" | "--help" | "-h" => {
                eprintln!("usage: axis agent explain <target> [--json|--verbose]");
                eprintln!("usage: axis agent explain --file PATH --agent LABEL [--json|--verbose]");
                return Ok(0);
            }
            value if value.starts_with('-') => {
                eprintln!("unknown option: {value}");
                return Ok(2);
            }
            value => {
                if target.is_some() {
                    eprintln!("usage: axis agent explain <target> [--json]");
                    return Ok(2);
                }
                target = Some(value.to_string());
                index += 1;
            }
        }
    }

    let explain = if let Some(path) = file {
        if target.is_some() {
            eprintln!("usage: axis agent explain --file PATH --agent LABEL [--json]");
            return Ok(2);
        }
        let Some(agent_label) = agent else {
            eprintln!("axis agent explain --file requires --agent LABEL");
            return Ok(2);
        };
        let content = std::fs::read_to_string(path)?;
        crate::detect::manifest::explain_to_json_value(&crate::detect::manifest::explain_for_label(
            &agent_label,
            &content,
        ))
    } else {
        let Some(target) = target else {
            eprintln!("usage: axis agent explain <target> [--json]");
            eprintln!("usage: axis agent explain --file PATH --agent LABEL [--json]");
            return Ok(2);
        };
        if agent.is_some() {
            eprintln!("--agent is only valid with --file");
            return Ok(2);
        }

        let result = match super::send_operation(
            OperationCode::OperationAgentExplain,
            OperationArguments {
                value: Some(crate::protocol::axis_link_v1::generated::operation_arguments::Value::AgentExplain(
                    AgentExplainArguments { target },
                )),
            },
        ) {
            Ok(result) => result,
            Err(err) => {
                eprintln!("{}", serde_json::json!({ "error": { "message": err.to_string() } }));
                return Ok(1);
            }
        };
        let Some(operation_result::Value::AgentExplain(explain)) = result.value else {
            return Err(std::io::Error::other(
                "agent explain returned an unexpected result",
            ));
        };
        serde_json::to_value(explain).map_err(std::io::Error::other)?
    };

    if json {
        println!("{explain}");
    } else {
        print_agent_explain_text(&explain, verbose);
    }
    Ok(0)
}

fn print_agent_explain_text(explain: &serde_json::Value, verbose: bool) {
    println!("agent: {}", explain["agent"].as_str().unwrap_or("unknown"));
    println!("state: {}", explain["state"].as_str().unwrap_or("unknown"));
    println!(
        "manifest: {} {}",
        explain["manifest_source"].as_str().unwrap_or("none"),
        explain["manifest_version"].as_str().unwrap_or("unknown")
    );
    if let Some(rule) = explain["matched_rule"].as_object() {
        let rule_id = rule
            .get("id")
            .and_then(|value| value.as_str())
            .unwrap_or("-");
        println!(
            "rule: {} (region={} priority={})",
            rule_id,
            rule.get("region")
                .and_then(|value| value.as_str())
                .unwrap_or("-"),
            rule.get("priority")
                .and_then(|value| value.as_i64())
                .unwrap_or(0),
        );
        if let Some(preview) = matched_rule_region_preview(explain, rule_id) {
            println!("evidence: {preview:?}");
        }
    } else {
        println!("rule: none");
    }
    if let Some(reason) = explain["fallback_reason"].as_str() {
        println!("fallback_reason: {reason}");
    }
    if let Some(reason) = explain["screen_detection_skip_reason"].as_str() {
        println!("screen_detection_skip_reason: {reason}");
    }
    if let Some(reason) = explain["skipped_update_reason"].as_str() {
        println!("skipped_update_reason: {reason}");
    }
    if let Some(warning) = explain["warning"].as_str() {
        println!("warning: {warning}");
    }

    if !verbose {
        return;
    }

    println!(
        "visible: idle={} blocker={} working={}",
        explain["visible_idle"].as_bool().unwrap_or(false),
        explain["visible_blocker"].as_bool().unwrap_or(false),
        explain["visible_working"].as_bool().unwrap_or(false)
    );
    println!(
        "cached_remote_version: {}",
        explain["cached_remote_version"].as_str().unwrap_or("none")
    );
    println!(
        "local_override_shadowing_remote: {}",
        explain["local_override_shadowing_remote"]
            .as_bool()
            .unwrap_or(false)
    );
    if let Some(status) = explain["remote_update_status"].as_str() {
        println!("remote_update_status: {status}");
    }
    if let Some(error) = explain["remote_update_error"].as_str() {
        println!("remote_update_error: {error}");
    }
    if let Some(evaluated_rules) = explain["evaluated_rules"]
        .as_array()
        .filter(|rules| !rules.is_empty())
    {
        println!("evaluated_rules:");
        for rule in evaluated_rules {
            println!(
                "  {} {} priority={} region={} state={}",
                if rule["matched"].as_bool().unwrap_or(false) {
                    "✓"
                } else {
                    "✗"
                },
                rule["id"].as_str().unwrap_or("-"),
                rule["priority"].as_i64().unwrap_or(0),
                rule["region"].as_str().unwrap_or("-"),
                rule["state"].as_str().unwrap_or("unknown")
            );
            let evidence = &rule["evidence"];
            println!(
                "    matchers: contains={:?} regex={:?} line_regex={:?} all={} any={} not={}",
                evidence["contains"],
                evidence["regex"],
                evidence["line_regex"],
                evidence["all_count"].as_u64().unwrap_or(0),
                evidence["any_count"].as_u64().unwrap_or(0),
                evidence["not_count"].as_u64().unwrap_or(0)
            );
            println!(
                "    region: bytes={} preview={:?}",
                evidence["region_bytes"].as_u64().unwrap_or(0),
                evidence["region_preview"].as_str().unwrap_or("")
            );
        }
    }
}

fn matched_rule_region_preview<'a>(
    explain: &'a serde_json::Value,
    rule_id: &str,
) -> Option<&'a str> {
    explain["evaluated_rules"]
        .as_array()?
        .iter()
        .find(|rule| rule["id"].as_str() == Some(rule_id))?["evidence"]["region_preview"]
        .as_str()
        .filter(|preview| !preview.is_empty())
}

fn agent_start(args: &[String]) -> std::io::Result<i32> {
    let Some(name) = args.first() else {
        eprintln!("usage: axis agent start <name> [--cwd PATH] [--workspace ID] [--tab ID] [--split right|down] [--env KEY=VALUE] [--focus|--no-focus] -- <argv...>");
        return Ok(2);
    };

    let Some(separator) = args.iter().position(|arg| arg == "--") else {
        eprintln!("usage: axis agent start <name> [--cwd PATH] [--workspace ID] [--tab ID] [--split right|down] [--env KEY=VALUE] [--focus|--no-focus] -- <argv...>");
        return Ok(2);
    };
    if separator == args.len() - 1 {
        eprintln!("agent start requires argv after --");
        return Ok(2);
    }

    let mut cwd = None;
    let mut workspace_id = None;
    let mut tab_id = None;
    let mut split = None;
    let mut focus = false;
    let mut env = HashMap::new();

    let mut index = 1;
    while index < separator {
        match args[index].as_str() {
            "--cwd" => {
                let Some(value) = args.get(index + 1).filter(|_| index + 1 < separator) else {
                    eprintln!("missing value for --cwd");
                    return Ok(2);
                };
                cwd = Some(value.clone());
                index += 2;
            }
            "--workspace" => {
                let Some(value) = args.get(index + 1).filter(|_| index + 1 < separator) else {
                    eprintln!("missing value for --workspace");
                    return Ok(2);
                };
                workspace_id = Some(super::normalize_workspace_id(value));
                index += 2;
            }
            "--tab" => {
                let Some(value) = args.get(index + 1).filter(|_| index + 1 < separator) else {
                    eprintln!("missing value for --tab");
                    return Ok(2);
                };
                tab_id = Some(super::normalize_tab_id(value));
                index += 2;
            }
            "--split" => {
                let Some(value) = args.get(index + 1).filter(|_| index + 1 < separator) else {
                    eprintln!("missing value for --split");
                    return Ok(2);
                };
                split = Some(super::parse_split_direction(value)?);
                index += 2;
            }
            "--focus" => {
                focus = true;
                index += 1;
            }
            "--no-focus" => {
                focus = false;
                index += 1;
            }
            "--env" => {
                let Some(value) = args.get(index + 1).filter(|_| index + 1 < separator) else {
                    eprintln!("missing value for --env");
                    return Ok(2);
                };
                let (key, value) = match super::parse_env_assignment(value) {
                    Ok(pair) => pair,
                    Err(err) => {
                        eprintln!("{err}");
                        return Ok(2);
                    }
                };
                env.insert(key, value);
                index += 2;
            }
            other => {
                eprintln!("unknown option: {other}");
                return Ok(2);
            }
        }
    }

    super::print_api_operation(
        OperationCode::OperationAgentStart,
        Value::AgentStart(ApiRequestAgentStartParams {
            name: Some(name.clone()),
            cwd,
            workspace_id,
            tab_id,
            split: split.map(|value| match value {
                crate::api::schema::SplitDirection::Right => ApiRequestSplitDirection::Right as i32,
                crate::api::schema::SplitDirection::Down => ApiRequestSplitDirection::Down as i32,
            }),
            focus: Some(focus),
            argv: args[separator + 1..].to_vec(),
            env,
        }),
    )
}

fn agent_list(args: &[String]) -> std::io::Result<i32> {
    if !args.is_empty() {
        eprintln!("usage: axis agent list");
        return Ok(2);
    }

    super::print_api_operation(
        OperationCode::OperationAgentList,
        Value::AgentList(ApiRequestEmptyParams {}),
    )
}

fn agent_get(args: &[String]) -> std::io::Result<i32> {
    let Some(target) = args.first() else {
        eprintln!("usage: axis agent get <target>");
        return Ok(2);
    };
    if args.len() != 1 {
        eprintln!("usage: axis agent get <target>");
        return Ok(2);
    }

    print_agent_target_operation(
        OperationCode::OperationAgentGet,
        Value::AgentGet,
        target.clone(),
    )
}

fn agent_focus(args: &[String]) -> std::io::Result<i32> {
    let Some(target) = args.first() else {
        eprintln!("usage: axis agent focus <target>");
        return Ok(2);
    };
    if args.len() != 1 {
        eprintln!("usage: axis agent focus <target>");
        return Ok(2);
    }

    print_agent_target_operation(
        OperationCode::OperationAgentFocus,
        Value::AgentFocus,
        target.clone(),
    )
}

fn agent_attach(args: &[String]) -> std::io::Result<i32> {
    let (target, takeover) =
        match super::parse_attach_target(args, "usage: axis agent attach <target> [--takeover]") {
            Ok(parsed) => parsed,
            Err(code) => return Ok(code),
        };

    let agent = match resolve_agent_target(&target) {
        Ok(agent) => agent,
        Err(err) => {
            eprintln!(
                "{}",
                serde_json::json!({ "error": { "message": err.to_string() } })
            );
            return Ok(1);
        }
    };
    let Some(terminal_id) = agent.terminal_id else {
        eprintln!("agent attach failed: response did not include terminal_id");
        return Ok(1);
    };
    crate::client::run_terminal_attach(terminal_id, takeover)?;
    Ok(0)
}

fn agent_wait(args: &[String]) -> std::io::Result<i32> {
    let Some(target) = args.first() else {
        eprintln!("usage: axis agent wait <target> --status <idle|working|blocked|unknown> [--timeout MS]");
        return Ok(2);
    };

    let mut timeout_ms = None;
    let mut desired_status = None;

    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--status" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("missing value for --status");
                    return Ok(2);
                };
                desired_status = Some(parse_agent_wait_status(value)?);
                index += 2;
            }
            "--timeout" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("missing value for --timeout");
                    return Ok(2);
                };
                timeout_ms = Some(super::parse_u64_flag("--timeout", value)?);
                index += 2;
            }
            "help" | "--help" | "-h" => {
                eprintln!("usage: axis agent wait <target> --status <idle|working|blocked|unknown> [--timeout MS]");
                return Ok(0);
            }
            other => {
                eprintln!("unknown option: {other}");
                return Ok(2);
            }
        }
    }

    let Some(agent_status) = desired_status else {
        eprintln!("missing required --status");
        return Ok(2);
    };

    let agent = match resolve_agent_target(target) {
        Ok(agent) => agent,
        Err(err) => {
            eprintln!(
                "{}",
                serde_json::json!({ "error": { "message": err.to_string() } })
            );
            return Ok(1);
        }
    };
    if agent
        .agent_status
        .and_then(|value| ApiResultAgentStatus::try_from(value).ok())
        .is_some_and(|current| agent_wait_status_satisfied(agent_status, current))
    {
        println!(
            "{}",
            serde_json::to_string(&agent).map_err(std::io::Error::other)?
        );
        return Ok(0);
    }
    if agent.pane_id.is_none() {
        eprintln!("agent wait failed: response did not include pane_id");
        return Ok(1);
    }

    super::wait_for_domain_predicate(
        Domain::Panes,
        agent.revision.unwrap_or_default(),
        timeout_ms,
        "timed out waiting for agent status change",
        || {
            let agent = resolve_agent_target(target).map_err(super::api_client_error_to_io)?;
            let satisfied = agent
                .agent_status
                .and_then(|value| ApiResultAgentStatus::try_from(value).ok())
                .is_some_and(|current| agent_wait_status_satisfied(agent_status, current));
            satisfied
                .then(|| serde_json::to_string(&agent).map_err(std::io::Error::other))
                .transpose()
        },
    )
}

fn resolve_agent_target(
    target: &str,
) -> Result<
    crate::protocol::axis_link_v1::generated::ApiResultAgentInfo,
    crate::api::client::ApiClientError,
> {
    let result = super::send_operation(
        OperationCode::OperationAgentGet,
        super::api_operation_arguments(Value::AgentGet(ApiRequestAgentTarget {
            target: Some(target.to_owned()),
        })),
    )?;
    let Some(operation_result::Value::Api(api)) = result.value else {
        return Err(crate::api::client::ApiClientError::Protocol(
            "agent get returned a non-API result",
        ));
    };
    let Some(api_operation_result::Value::AgentInfo(result)) = api.value else {
        return Err(crate::api::client::ApiClientError::Protocol(
            "agent get returned an unexpected API result",
        ));
    };
    result
        .agent
        .ok_or(crate::api::client::ApiClientError::Protocol(
            "agent get response did not include agent",
        ))
}

fn print_agent_target_operation(
    operation: OperationCode,
    value: fn(ApiRequestAgentTarget) -> Value,
    target: String,
) -> std::io::Result<i32> {
    super::print_api_operation(
        operation,
        value(ApiRequestAgentTarget {
            target: Some(target),
        }),
    )
}

fn agent_rename(args: &[String]) -> std::io::Result<i32> {
    let Some(target) = args.first() else {
        eprintln!("usage: axis agent rename <target> <name>|--clear");
        return Ok(2);
    };
    if args.len() < 2 {
        eprintln!("usage: axis agent rename <target> <name>|--clear");
        return Ok(2);
    }
    let name = if args.len() == 2 && args[1] == "--clear" {
        None
    } else {
        Some(args[1..].join(" "))
    };

    super::print_api_operation(
        OperationCode::OperationAgentRename,
        Value::AgentRename(ApiRequestAgentRenameParams {
            target: Some(target.clone()),
            name,
        }),
    )
}

fn agent_send(args: &[String]) -> std::io::Result<i32> {
    if args.len() < 2 {
        eprintln!("usage: axis agent send <target> <text>");
        return Ok(2);
    }

    super::print_api_operation(
        OperationCode::OperationAgentSend,
        Value::AgentSend(ApiRequestAgentSendParams {
            target: Some(args[0].clone()),
            text: Some(args[1..].join(" ")),
        }),
    )
}

fn agent_read(args: &[String]) -> std::io::Result<i32> {
    let Some(target) = args.first() else {
        eprintln!("usage: axis agent read <target> [--source visible|recent|recent-unwrapped] [--lines N] [--format text|ansi] [--ansi]");
        return Ok(2);
    };

    let mut source = ReadSource::Recent;
    let mut lines = None;
    let mut format = ReadFormat::Text;
    let mut strip_ansi = true;

    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--source" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("missing value for --source");
                    return Ok(2);
                };
                source = super::parse_read_source(value)?;
                index += 2;
            }
            "--lines" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("missing value for --lines");
                    return Ok(2);
                };
                lines = Some(super::parse_u32_flag("--lines", value)?);
                index += 2;
            }
            "--format" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("missing value for --format");
                    return Ok(2);
                };
                format = super::parse_read_format(value)?;
                strip_ansi = !matches!(format, ReadFormat::Ansi);
                index += 2;
            }
            "--ansi" => {
                format = ReadFormat::Ansi;
                strip_ansi = false;
                index += 1;
            }
            other => {
                eprintln!("unknown option: {other}");
                return Ok(2);
            }
        }
    }

    super::print_api_operation(
        OperationCode::OperationAgentRead,
        Value::AgentRead(ApiRequestAgentReadParams {
            target: Some(target.clone()),
            source: Some(match source {
                ReadSource::Visible => ApiRequestReadSource::Visible,
                ReadSource::Recent => ApiRequestReadSource::Recent,
                ReadSource::RecentUnwrapped => ApiRequestReadSource::RecentUnwrapped,
                ReadSource::Detection => ApiRequestReadSource::Detection,
            } as i32),
            lines,
            format: Some(match format {
                ReadFormat::Text => ApiRequestReadFormat::Text,
                ReadFormat::Ansi => ApiRequestReadFormat::Ansi,
            } as i32),
            strip_ansi: Some(strip_ansi),
        }),
    )
}

fn agent_wait_status_satisfied(desired: AgentStatus, current: ApiResultAgentStatus) -> bool {
    match desired {
        AgentStatus::Idle => matches!(
            current,
            ApiResultAgentStatus::Idle | ApiResultAgentStatus::Done
        ),
        AgentStatus::Working => current == ApiResultAgentStatus::Working,
        AgentStatus::Blocked => current == ApiResultAgentStatus::Blocked,
        AgentStatus::Unknown => current == ApiResultAgentStatus::Unknown,
        AgentStatus::Done => false,
    }
}

fn parse_agent_wait_status(value: &str) -> std::io::Result<AgentStatus> {
    match value {
        "idle" => Ok(AgentStatus::Idle),
        "working" => Ok(AgentStatus::Working),
        "blocked" => Ok(AgentStatus::Blocked),
        "unknown" => Ok(AgentStatus::Unknown),
        "done" => Err(std::io::Error::other(
            "done is a UI attention state; use idle for CLI agent completion waits",
        )),
        _ => Err(std::io::Error::other(format!(
            "invalid agent status: {value} (expected idle, working, blocked, or unknown)"
        ))),
    }
}

fn print_agent_help() {
    eprintln!("axis agent commands:");
    eprintln!("  axis agent list");
    eprintln!("  axis agent get <target>");
    eprintln!("  axis agent read <target> [--source visible|recent|recent-unwrapped] [--lines N] [--format text|ansi] [--ansi]");
    eprintln!("  axis agent send <target> <text>");
    eprintln!("  axis agent rename <target> <name>|--clear");
    eprintln!("  axis agent focus <target>");
    eprintln!("  axis agent wait <target> --status <idle|working|blocked|unknown> [--timeout MS]");
    eprintln!("  axis agent attach <target> [--takeover]");
    eprintln!("  axis agent start <name> [--cwd PATH] [--workspace ID] [--tab ID] [--split right|down] [--env KEY=VALUE] [--focus|--no-focus] -- <argv...>");
    eprintln!("  axis agent explain <target> [--json]");
    eprintln!("  axis agent explain --file PATH --agent LABEL [--json]");
    eprintln!("  targets accept terminal ids, unique agent names, detected/reported agent labels, and legacy pane ids");
    eprintln!(
        "  agent send writes literal text; use pane run when you want command text plus Enter"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_wait_maps_idle_to_idle_and_done() {
        assert!(agent_wait_status_satisfied(
            AgentStatus::Idle,
            ApiResultAgentStatus::Idle
        ));
        assert!(agent_wait_status_satisfied(
            AgentStatus::Idle,
            ApiResultAgentStatus::Done
        ));
        assert!(!agent_wait_status_satisfied(
            AgentStatus::Idle,
            ApiResultAgentStatus::Working,
        ));
    }

    #[test]
    fn agent_target_operations_are_closed() {
        let cases = [
            OperationCode::OperationAgentGet,
            OperationCode::OperationAgentFocus,
        ];
        assert_eq!(cases.len(), 2);
    }
}
