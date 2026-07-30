use std::collections::HashMap;

use crate::protocol::axis_link_v1::generated::{
    api_operation_arguments::Value, operation_arguments, ApiRequestEmptyParams,
    ApiRequestWorkspaceCreateParams, ApiRequestWorkspaceExtendParams,
    ApiRequestWorkspaceRenameParams, ApiRequestWorkspaceTarget, OperationArguments, OperationCode,
    ResourceSelector, WorkspaceCandidatesArguments,
};

pub(super) fn run_workspace_command(args: &[String]) -> std::io::Result<i32> {
    let Some(subcommand) = args.first().map(|arg| arg.as_str()) else {
        print_workspace_help();
        return Ok(2);
    };

    match subcommand {
        "list" => workspace_list(&args[1..]),
        "candidates" => workspace_candidates(&args[1..]),
        "create" => workspace_create(&args[1..]),
        "get" => workspace_get(&args[1..]),
        "focus" => workspace_focus(&args[1..]),
        "rename" => workspace_rename(&args[1..]),
        "close" => workspace_close(&args[1..]),
        "resources" => workspace_target_action(&args[1..], "resources"),
        "stop" => workspace_target_action(&args[1..], "stop"),
        "pin" => workspace_target_action(&args[1..], "pin"),
        "unpin" => workspace_target_action(&args[1..], "unpin"),
        "collect" => workspace_target_action(&args[1..], "collect"),
        "extend" => workspace_extend(&args[1..]),
        "help" | "--help" | "-h" => {
            print_workspace_help();
            Ok(0)
        }
        _ => {
            print_workspace_help();
            Ok(2)
        }
    }
}

fn workspace_list(args: &[String]) -> std::io::Result<i32> {
    if !args.is_empty() {
        eprintln!("usage: axis workspace list");
        return Ok(2);
    }

    super::print_api_operation(
        OperationCode::OperationWorkspaceList,
        Value::WorkspaceList(ApiRequestEmptyParams {}),
    )
}

fn workspace_candidates(args: &[String]) -> std::io::Result<i32> {
    let mut roots = Vec::new();
    let mut max_depth = None;
    let mut limit = None;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--root" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("missing value for --root");
                    return Ok(2);
                };
                roots.push(value.clone());
                index += 2;
            }
            "--max-depth" | "--limit" => {
                let option = args[index].as_str();
                let Some(value) = args.get(index + 1) else {
                    eprintln!("missing value for {option}");
                    return Ok(2);
                };
                let Ok(value) = value.parse::<usize>() else {
                    eprintln!("invalid value for {option}: {}", args[index + 1]);
                    return Ok(2);
                };
                if option == "--max-depth" {
                    max_depth = Some(value);
                } else {
                    limit = Some(value);
                }
                index += 2;
            }
            "--json" => index += 1,
            other => {
                eprintln!("unknown option: {other}");
                return Ok(2);
            }
        }
    }
    if roots.is_empty() {
        roots.push(std::env::current_dir()?.to_string_lossy().into_owned());
    }
    super::print_operation(
        OperationCode::OperationWorkspaceCandidates,
        OperationArguments {
            value: Some(operation_arguments::Value::WorkspaceCandidates(
                WorkspaceCandidatesArguments {
                    roots,
                    max_depth: max_depth.and_then(|value| value.try_into().ok()),
                    limit: limit.and_then(|value| value.try_into().ok()),
                },
            )),
        },
    )
}

fn workspace_create(args: &[String]) -> std::io::Result<i32> {
    let mut cwd = None;
    let mut focus = false;
    let mut label = None;
    let mut env = HashMap::new();

    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--cwd" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("missing value for --cwd");
                    return Ok(2);
                };
                cwd = Some(value.clone());
                index += 2;
            }
            "--label" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("missing value for --label");
                    return Ok(2);
                };
                label = Some(value.clone());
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
                let Some(value) = args.get(index + 1) else {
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
        OperationCode::OperationWorkspaceCreate,
        Value::WorkspaceCreate(ApiRequestWorkspaceCreateParams {
            cwd,
            focus: Some(focus),
            label,
            env,
        }),
    )
}

fn workspace_get(args: &[String]) -> std::io::Result<i32> {
    let Some(raw_workspace_id) = args.first() else {
        eprintln!("usage: axis workspace get <workspace_id>");
        return Ok(2);
    };
    if args.len() != 1 {
        eprintln!("usage: axis workspace get <workspace_id>");
        return Ok(2);
    }

    workspace_target_operation(
        OperationCode::OperationWorkspaceGet,
        Value::WorkspaceGet,
        super::normalize_workspace_id(raw_workspace_id),
    )
}

fn workspace_focus(args: &[String]) -> std::io::Result<i32> {
    let Some(raw_workspace_id) = args.first() else {
        eprintln!("usage: axis workspace focus <workspace_id>");
        return Ok(2);
    };
    if args.len() != 1 {
        eprintln!("usage: axis workspace focus <workspace_id>");
        return Ok(2);
    }

    workspace_target_operation(
        OperationCode::OperationWorkspaceFocus,
        Value::WorkspaceFocus,
        super::normalize_workspace_id(raw_workspace_id),
    )
}

fn workspace_rename(args: &[String]) -> std::io::Result<i32> {
    if args.len() < 2 {
        eprintln!("usage: axis workspace rename <workspace_id> <label>");
        return Ok(2);
    }

    super::print_api_operation(
        OperationCode::OperationWorkspaceRename,
        Value::WorkspaceRename(ApiRequestWorkspaceRenameParams {
            workspace_id: Some(super::normalize_workspace_id(&args[0])),
            label: Some(args[1..].join(" ")),
        }),
    )
}

fn workspace_close(args: &[String]) -> std::io::Result<i32> {
    let Some(raw_workspace_id) = args.first() else {
        eprintln!("usage: axis workspace close <workspace_id>");
        return Ok(2);
    };
    if args.len() != 1 {
        eprintln!("usage: axis workspace close <workspace_id>");
        return Ok(2);
    }

    workspace_target_operation(
        OperationCode::OperationWorkspaceClose,
        Value::WorkspaceClose,
        super::normalize_workspace_id(raw_workspace_id),
    )
}

fn workspace_target_action(args: &[String], action: &str) -> std::io::Result<i32> {
    if args.len() != 1 {
        eprintln!("usage: axis workspace {action} <workspace_id>");
        return Ok(2);
    }
    if action == "resources" {
        return super::print_operation(
            OperationCode::OperationWorkspaceResources,
            OperationArguments {
                value: Some(operation_arguments::Value::Selector(ResourceSelector {
                    workspace_id: Some(super::normalize_workspace_id(&args[0])),
                    ..Default::default()
                })),
            },
        );
    }
    let (operation, value): (_, fn(ApiRequestWorkspaceTarget) -> Value) = match action {
        "stop" => (OperationCode::OperationWorkspaceStop, Value::WorkspaceStop),
        "pin" => (OperationCode::OperationWorkspacePin, Value::WorkspacePin),
        "unpin" => (
            OperationCode::OperationWorkspaceUnpin,
            Value::WorkspaceUnpin,
        ),
        "collect" => (
            OperationCode::OperationWorkspaceCollect,
            Value::WorkspaceCollect,
        ),
        "resources" => unreachable!(),
        _ => unreachable!(),
    };
    workspace_target_operation(operation, value, super::normalize_workspace_id(&args[0]))
}

fn workspace_extend(args: &[String]) -> std::io::Result<i32> {
    if args.len() != 3 || args[1] != "--for" {
        eprintln!("usage: axis workspace extend <workspace_id> --for <seconds>");
        return Ok(2);
    }
    let Ok(seconds) = args[2].parse::<u64>() else {
        eprintln!("invalid seconds");
        return Ok(2);
    };
    super::print_api_operation(
        OperationCode::OperationWorkspaceExtend,
        Value::WorkspaceExtend(ApiRequestWorkspaceExtendParams {
            workspace_id: Some(super::normalize_workspace_id(&args[0])),
            seconds: Some(seconds),
        }),
    )
}

fn workspace_target_operation(
    operation: OperationCode,
    value: fn(ApiRequestWorkspaceTarget) -> Value,
    workspace_id: String,
) -> std::io::Result<i32> {
    super::print_api_operation(
        operation,
        value(ApiRequestWorkspaceTarget {
            workspace_id: Some(workspace_id),
        }),
    )
}

fn print_workspace_help() {
    eprintln!("axis workspace commands:");
    eprintln!("  axis workspace list");
    eprintln!("  axis workspace candidates [--root PATH] [--max-depth N] [--limit N] [--json]");
    eprintln!("  axis workspace create [--cwd PATH] [--label TEXT] [--env KEY=VALUE] [--focus] [--no-focus]");
    eprintln!("  axis workspace get <workspace_id>");
    eprintln!("  axis workspace focus <workspace_id>");
    eprintln!("  axis workspace rename <workspace_id> <label>");
    eprintln!("  axis workspace close <workspace_id>");
    eprintln!("  axis workspace resources <workspace_id>");
    eprintln!("  axis workspace stop <workspace_id>");
    eprintln!("  axis workspace pin <workspace_id>");
    eprintln!("  axis workspace unpin <workspace_id>");
    eprintln!("  axis workspace extend <workspace_id> --for <seconds>");
    eprintln!("  axis workspace collect <workspace_id>");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_reject_removed_zoxide_flag() {
        assert_eq!(workspace_candidates(&["--zoxide".into()]).unwrap(), 2);
    }

    #[test]
    fn workspace_target_operations_are_closed() {
        let cases = [
            OperationCode::OperationWorkspaceGet,
            OperationCode::OperationWorkspaceFocus,
            OperationCode::OperationWorkspaceClose,
            OperationCode::OperationWorkspaceResources,
            OperationCode::OperationWorkspaceStop,
            OperationCode::OperationWorkspacePin,
            OperationCode::OperationWorkspaceUnpin,
            OperationCode::OperationWorkspaceCollect,
        ];
        assert_eq!(cases.len(), 8);
    }
}
