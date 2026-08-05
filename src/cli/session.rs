use std::io::{self, IsTerminal, Write};

use crate::connection::{ConnectionError, ConnectionService};
use crate::control_plane::{HostRequest, HostResult, SessionRef};

const LOCAL: &str = "local";

pub(super) fn run_session_command(args: &[String]) -> io::Result<i32> {
    let loaded = crate::config::Config::load();
    if loaded
        .invalid_sections
        .iter()
        .any(|section| section == "connections")
    {
        return Ok(fail(ConnectionError {
            code: "invalid_config",
            message: loaded.diagnostics.join("; "),
        }));
    }
    let service = match ConnectionService::from_config(&loaded.config) {
        Ok(service) => service,
        Err(error) => return Ok(fail(error)),
    };
    match args.first().map(String::as_str) {
        Some("list") => list(&service, &args[1..]),
        Some("create") => named(&service, Operation::Create, &args[1..]),
        Some("inspect") => named(&service, Operation::Inspect, &args[1..]),
        Some("start") => named(&service, Operation::Start, &args[1..]),
        Some("attach") => attach(&service, &args[1..]),
        Some("stop") => named(&service, Operation::Stop, &args[1..]),
        Some("reset") => named(&service, Operation::Reset, &args[1..]),
        Some("delete") => named(&service, Operation::Delete, &args[1..]),
        Some("help" | "--help" | "-h") => {
            print_help();
            Ok(0)
        }
        _ => {
            print_help();
            Ok(2)
        }
    }
}

#[derive(Clone, Copy)]
enum Operation {
    Create,
    Inspect,
    Start,
    Stop,
    Reset,
    Delete,
}

impl Operation {
    fn name(self) -> &'static str {
        match self {
            Self::Create => "create",
            Self::Inspect => "inspect",
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Reset => "reset",
            Self::Delete => "delete",
        }
    }
}

fn list(service: &ConnectionService, args: &[String]) -> io::Result<i32> {
    let connection_aware = args.iter().any(|arg| arg == "--connection");
    let (connection, json) = match parse_list(args) {
        Ok(options) => options,
        Err(_) => return Ok(2),
    };
    let result = if connection == LOCAL {
        crate::control_plane_read::local_session_catalog().map(|(sessions, candidates)| {
            HostResult::SessionList {
                sessions,
                candidates,
            }
        })
    } else {
        crate::control_plane_read::linked_session_catalog(service, &connection).map(
            |(sessions, candidates, _, _, _)| HostResult::SessionList {
                sessions,
                candidates,
            },
        )
    }
    .map_err(|message| ConnectionError {
        code: "session",
        message,
    });
    match result {
        Ok(HostResult::SessionList {
            sessions,
            candidates,
        }) => {
            if !connection_aware {
                // Preserve the established local JSON/table shape while reading the
                // in-process registry/filesystem catalog directly.
                let sessions = sessions
                    .iter()
                    .map(|session| {
                        crate::session::session_info(
                            (session.reference.session != crate::session::DEFAULT_SESSION_NAME)
                                .then_some(session.reference.session.as_str()),
                        )
                    })
                    .collect::<Vec<_>>();
                if json {
                    print_json(&serde_json::json!({ "sessions": sessions }))?;
                } else {
                    println!("{:<20} {:<8} {:<48} socket", "name", "status", "directory");
                    for session in sessions {
                        println!(
                            "{:<20} {:<8} {:<48} {}",
                            session.name,
                            if session.running {
                                "running"
                            } else {
                                "stopped"
                            },
                            session.session_dir,
                            session.socket_path
                        );
                    }
                }
                return Ok(0);
            }
            if json {
                print_json(&serde_json::json!({
                    "sessions": sessions,
                    "candidates": candidates,
                }))?;
            } else {
                println!("{:<32} {:<12} root", "session", "status");
                for session in sessions {
                    println!(
                        "{:<32} {:<12} {}",
                        canonical(&session.reference),
                        if session.root_conflict {
                            "conflict"
                        } else if session.running {
                            "running"
                        } else if session.configured {
                            "configured"
                        } else {
                            "stopped"
                        },
                        session.root.as_deref().unwrap_or("-")
                    );
                }
                for candidate in candidates {
                    println!(
                        "{:<32} {:<12} {}",
                        candidate.suggested_name, "candidate", candidate.root
                    );
                }
            }
            Ok(0)
        }
        Ok(_) => Ok(fail(protocol_error())),
        Err(error) => Ok(fail(error)),
    }
}

fn named(service: &ConnectionService, operation: Operation, args: &[String]) -> io::Result<i32> {
    let connection_aware = args.first().is_some_and(|arg| arg.contains('/'))
        || args.iter().any(|arg| arg == "--connection");
    let (connection, session, root, json, force) = match parse_named(operation, args) {
        Ok(options) => options,
        Err(_) => return Ok(2),
    };
    if matches!(operation, Operation::Reset | Operation::Delete)
        && !force
        && !confirm_destructive(operation, &connection, &session)?
    {
        return Ok(fail(ConnectionError {
            code: "confirmation_required",
            message: format!(
                "session {} requires confirmation or --force",
                operation.name()
            ),
        }));
    }
    let request = match operation {
        Operation::Create => HostRequest::SessionCreate { session, root },
        Operation::Inspect => HostRequest::SessionInspect { session },
        Operation::Start => HostRequest::SessionStart { session },
        Operation::Stop => HostRequest::SessionStop { session },
        Operation::Reset => HostRequest::SessionReset { session },
        Operation::Delete => HostRequest::SessionDelete { session },
    };
    let reference = SessionRef {
        connection,
        session: match &request {
            HostRequest::SessionCreate { session, .. }
            | HostRequest::SessionInspect { session }
            | HostRequest::SessionStart { session }
            | HostRequest::SessionStop { session }
            | HostRequest::SessionReset { session }
            | HostRequest::SessionDelete { session } => session.clone(),
            _ => unreachable!(),
        },
    };
    let result = if reference.connection == LOCAL {
        crate::control_plane_read::local_session_action(&reference, request)
    } else {
        crate::control_plane_read::ControlPlaneClient::new(service.clone())
            .execute_session_action(&reference, request)
    };
    render_local_result(
        result.map_err(|message| ConnectionError {
            code: "session",
            message,
        }),
        operation,
        json,
        !connection_aware,
    )
}

fn render_local_result(
    result: Result<HostResult, ConnectionError>,
    operation: Operation,
    json: bool,
    legacy: bool,
) -> io::Result<i32> {
    match result {
        Ok(HostResult::SessionStopped { session, .. })
            if legacy && matches!(operation, Operation::Stop) =>
        {
            let target = crate::session::parse_target_name(&session.session)
                .ok()
                .flatten();
            let info = crate::session::session_info(target.as_deref());
            if json {
                print_json(&serde_json::json!({ "stopped": true, "session": info }))?;
            } else {
                println!("stopped session {}", session.session);
            }
            Ok(0)
        }
        Ok(HostResult::SessionReset { session, .. })
            if legacy && matches!(operation, Operation::Reset) =>
        {
            let target = crate::session::parse_target_name(&session.session)
                .ok()
                .flatten();
            let info = crate::session::session_info(target.as_deref());
            if json {
                print_json(&serde_json::json!({ "reset": true, "session": info }))?;
            } else {
                println!("reset session {}", session.session);
            }
            Ok(0)
        }
        Ok(HostResult::SessionDeleted { session, .. })
            if legacy && matches!(operation, Operation::Delete) =>
        {
            let info = crate::session::session_info(Some(&session.session));
            if json {
                print_json(&serde_json::json!({ "deleted": true, "session": info }))?;
            } else {
                println!("deleted session {}", session.session);
            }
            Ok(0)
        }
        Ok(result) => render_result_value(result, json),
        Err(mut error) => {
            if matches!(operation, Operation::Delete) && error.code == "in_use" {
                error.message = "session is running; stop it before deleting".into();
            }
            Ok(fail(error))
        }
    }
}

fn render_result_value(result: HostResult, json: bool) -> io::Result<i32> {
    if json {
        print_json(&result)?;
    } else {
        match &result {
            HostResult::SessionCreated { session } => {
                println!("created session {}", canonical(&session.reference))
            }
            HostResult::SessionStarted { session } => {
                println!("started session {}", canonical(&session.reference))
            }
            HostResult::SessionInspected { session } => println!(
                "{}: {}",
                canonical(&session.reference),
                if session.running {
                    "running"
                } else {
                    "stopped"
                }
            ),
            HostResult::SessionStopped {
                session,
                already_stopped,
            } => println!(
                "{} session {}",
                if *already_stopped {
                    "already stopped"
                } else {
                    "stopped"
                },
                canonical(session)
            ),
            HostResult::SessionReset { session, .. } => {
                println!("reset session {}", canonical(session))
            }
            HostResult::SessionDeleted {
                session,
                already_absent,
            } => println!(
                "{} session {}",
                if *already_absent {
                    "already absent"
                } else {
                    "deleted"
                },
                canonical(session)
            ),
            _ => return Ok(fail(protocol_error())),
        }
    }
    Ok(0)
}

fn attach(service: &ConnectionService, args: &[String]) -> io::Result<i32> {
    if matches!(args, [flag] if matches!(flag.as_str(), "help" | "--help" | "-h")) {
        usage("attach");
        return Ok(0);
    }
    let (connection, session, _, _, _) = match parse_named(Operation::Inspect, args) {
        Ok(options) => options,
        Err(_) => return Ok(2),
    };
    let result = if connection == LOCAL {
        crate::session::configure_from_args(&["axis".into(), "--session".into(), session])
            .map_err(|message| ConnectionError {
                code: "validation",
                message,
            })
            .and_then(|_| {
                crate::server::autodetect::auto_detect_launch().map_err(|error| ConnectionError {
                    code: "attach_failed",
                    message: error.to_string(),
                })
            })
    } else {
        service.attach(&connection, Some(&session))
    };
    match result {
        Ok(()) => Ok(0),
        Err(error) => Ok(fail(error)),
    }
}

fn parse_list(args: &[String]) -> Result<(String, bool), UsageError> {
    let mut connection = LOCAL.to_string();
    let mut json = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--json" if !json => {
                json = true;
                index += 1;
            }
            "--connection" if connection == LOCAL => {
                connection = args
                    .get(index + 1)
                    .filter(|value| !value.starts_with('-'))
                    .cloned()
                    .ok_or_else(|| usage("list"))?;
                index += 2;
            }
            _ => return Err(usage("list")),
        }
    }
    Ok((connection, json))
}

fn parse_named(
    operation: Operation,
    args: &[String],
) -> Result<(String, String, Option<String>, bool, bool), UsageError> {
    let Some(raw) = args.first().filter(|value| !value.starts_with('-')) else {
        return Err(usage(operation.name()));
    };
    let (mut connection, session) = match raw.split_once('/') {
        Some((connection, session)) if !connection.is_empty() && !session.is_empty() => {
            (connection.to_string(), session.to_string())
        }
        Some(_) => return Err(usage(operation.name())),
        None => (LOCAL.to_string(), raw.clone()),
    };
    crate::session::validate_name(&session).map_err(|_| usage(operation.name()))?;
    let mut root = None;
    let mut json = false;
    let mut force = false;
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--json" if !json => {
                json = true;
                index += 1;
            }
            "--force" if matches!(operation, Operation::Reset | Operation::Delete) && !force => {
                force = true;
                index += 1;
            }
            "--root" if matches!(operation, Operation::Create) && root.is_none() => {
                root = Some(
                    args.get(index + 1)
                        .filter(|value| !value.is_empty())
                        .cloned()
                        .ok_or_else(|| usage(operation.name()))?,
                );
                index += 2;
            }
            "--connection" if connection == LOCAL && !raw.contains('/') => {
                connection = args
                    .get(index + 1)
                    .filter(|value| !value.starts_with('-'))
                    .cloned()
                    .ok_or_else(|| usage(operation.name()))?;
                index += 2;
            }
            _ => return Err(usage(operation.name())),
        }
    }
    Ok((connection, session, root, json, force))
}

fn confirm_destructive(operation: Operation, connection: &str, session: &str) -> io::Result<bool> {
    if !io::stdin().is_terminal() {
        return Ok(false);
    }
    if matches!(operation, Operation::Reset) {
        eprintln!(
            "Reset stops pane processes and clears saved workspaces, tabs, panes, screen history, and Attention state. Project files and worktrees are preserved."
        );
    }
    eprint!(
        "{} session {}? [y/N] ",
        if matches!(operation, Operation::Reset) {
            "Reset"
        } else {
            "Delete"
        },
        canonical(&SessionRef {
            connection: connection.into(),
            session: session.into()
        })
    );
    io::stderr().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    Ok(matches!(answer.trim(), "y" | "Y" | "yes" | "YES"))
}

fn canonical(reference: &SessionRef) -> String {
    format!("{}/{}", reference.connection, reference.session)
}
fn protocol_error() -> ConnectionError {
    ConnectionError {
        code: "protocol",
        message: "host returned an incompatible session response".into(),
    }
}
fn fail(error: ConnectionError) -> i32 {
    eprintln!("{}", serde_json::json!({ "error": error }));
    1
}
fn print_json(value: &impl serde::Serialize) -> io::Result<()> {
    println!(
        "{}",
        serde_json::to_string(value).map_err(io::Error::other)?
    );
    Ok(())
}
struct UsageError;

fn usage(command: &str) -> UsageError {
    eprintln!(
        "usage: axis session {command} {}",
        if command == "list" {
            "[--connection <name>] [--json]"
        } else if matches!(command, "reset" | "delete") {
            "<name|connection/name> [--connection <name>] [--force] [--json]"
        } else if command == "create" {
            "<name|connection/name> [--root <path>] [--connection <name>] [--json]"
        } else {
            "<name|connection/name> [--connection <name>] [--json]"
        }
    );
    UsageError
}
fn print_help() {
    eprintln!("axis session commands:");
    eprintln!("  axis session list [--connection <name>] [--json]");
    eprintln!("  axis session create <name|connection/name> [--root <path>] [--connection <name>] [--json]");
    eprintln!(
        "  axis session inspect|start|attach|stop <name|connection/name> [--connection <name>] [--json]"
    );
    eprintln!(
        "  axis session reset|delete <name|connection/name> [--connection <name>] [--force] [--json]"
    );
    eprintln!("  create conflicts if present; stop and delete are idempotent");
}
