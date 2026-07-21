use std::sync::{atomic::AtomicBool, Arc};
use std::time::Duration;

use crate::connection::{ConnectionError, ConnectionService};

pub(super) fn run_connection_command(args: &[String]) -> std::io::Result<i32> {
    let loaded = crate::config::Config::load();
    if loaded
        .invalid_sections
        .iter()
        .any(|section| section == "connections")
    {
        print_error(&ConnectionError {
            code: "invalid_config",
            message: loaded.diagnostics.join("; "),
        });
        return Ok(1);
    }
    let service = match ConnectionService::from_config(&loaded.config) {
        Ok(service) => service,
        Err(error) => {
            print_error(&error);
            return Ok(1);
        }
    };
    match args.first().map(String::as_str) {
        Some("list") => list(&service, &args[1..]),
        Some("show") => show(&service, &args[1..]),
        Some("check") => check(&service, &args[1..]),
        Some("attach") => attach(&service, &args[1..]),
        Some("add" | "create") => add(&args[1..]),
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

fn list(service: &ConnectionService, args: &[String]) -> std::io::Result<i32> {
    let json = json_only(args, "usage: axis connection list [--json]")?;
    let records = service.list();
    if json {
        println!(
            "{}",
            serde_json::to_string(&serde_json::json!({ "connections": records }))
                .map_err(std::io::Error::other)?
        );
    } else {
        println!("{:<20} {:<8} {:<10} target", "name", "type", "transport");
        for record in records {
            println!(
                "{:<20} {:<8} {:<10} {}",
                record.name,
                record.kind,
                record
                    .transport
                    .map(|value| match value {
                        crate::control_plane::RemoteTransport::Openssh => "openssh",
                        crate::control_plane::RemoteTransport::Netbird => "netbird",
                    })
                    .unwrap_or("-"),
                record.target.as_deref().unwrap_or("-")
            );
        }
    }
    Ok(0)
}

fn show(service: &ConnectionService, args: &[String]) -> std::io::Result<i32> {
    let (name, json) = name_and_json(args, "usage: axis connection show <name> [--json]")?;
    match service.show(&name) {
        Ok(record) => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string(&record).map_err(std::io::Error::other)?
                );
            } else {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&record).map_err(std::io::Error::other)?
                );
            }
            Ok(0)
        }
        Err(error) => {
            print_error(&error);
            Ok(1)
        }
    }
}

fn check(service: &ConnectionService, args: &[String]) -> std::io::Result<i32> {
    let (name, json, timeout) = parse_check(args)?;
    let cancelled = Arc::new(AtomicBool::new(false));
    let handler_flag = cancelled.clone();
    let _ =
        ctrlc::set_handler(move || handler_flag.store(true, std::sync::atomic::Ordering::Relaxed));
    let readiness = service.check(&name, timeout, cancelled);
    if json {
        println!(
            "{}",
            serde_json::to_string(&readiness).map_err(std::io::Error::other)?
        );
    } else if readiness.ready {
        println!("{}: ready", readiness.connection.name);
    } else if let Some(error) = &readiness.error {
        eprintln!("{}: {}", error.code, error.message);
    }
    Ok(if readiness.ready { 0 } else { 1 })
}

fn attach(service: &ConnectionService, args: &[String]) -> std::io::Result<i32> {
    let Some(name) = args.first() else {
        eprintln!("usage: axis connection attach <name> [--session <name>]");
        return Ok(2);
    };
    let session = match args.get(1..).unwrap_or_default() {
        [] => None,
        [flag, session] if flag == "--session" && !session.starts_with('-') => {
            Some(session.as_str())
        }
        _ => {
            eprintln!("usage: axis connection attach <name> [--session <name>]");
            return Ok(2);
        }
    };
    match service.attach(name, session) {
        Ok(()) => Ok(0),
        Err(error) => {
            print_error(&error);
            Ok(1)
        }
    }
}

fn add(args: &[String]) -> std::io::Result<i32> {
    let usage =
        "usage: axis connection add <name> --transport <openssh|netbird> --target <host> [--keybindings <local|server>] [--auto-forward-ports] [--json]";
    let json = args.iter().any(|argument| argument == "--json");
    let Some(name) = args.first().filter(|name| !name.starts_with('-')) else {
        print_add_usage(json, usage);
        return Ok(2);
    };
    let mut transport = None;
    let mut target = None;
    let mut propagate_keybindings = true;
    let mut keybindings_seen = false;
    let mut auto_forward_ports = false;
    let mut json_seen = false;
    let mut index = 1;
    while index < args.len() {
        if args[index] == "--json" && !json_seen {
            json_seen = true;
            index += 1;
            continue;
        }
        if args[index] == "--auto-forward-ports" && !auto_forward_ports {
            auto_forward_ports = true;
            index += 1;
            continue;
        }
        match (args[index].as_str(), args.get(index + 1)) {
            ("--transport", Some(value)) if transport.is_none() => {
                transport = match value.as_str() {
                    "openssh" => Some(crate::control_plane::RemoteTransport::Openssh),
                    "netbird" => Some(crate::control_plane::RemoteTransport::Netbird),
                    _ => None,
                };
                if transport.is_none() {
                    print_add_usage(json, usage);
                    return Ok(2);
                }
            }
            ("--target", Some(value)) if target.is_none() => target = Some(value.clone()),
            ("--keybindings", Some(value)) if !keybindings_seen => {
                keybindings_seen = true;
                propagate_keybindings = match value.as_str() {
                    "local" => true,
                    "server" => false,
                    _ => {
                        print_add_usage(json, usage);
                        return Ok(2);
                    }
                };
            }
            _ => {
                print_add_usage(json, usage);
                return Ok(2);
            }
        }
        index += 2;
    }
    let (Some(transport), Some(target)) = (transport, target) else {
        print_add_usage(json, usage);
        return Ok(2);
    };
    match crate::config::create_remote_connection(
        name,
        transport,
        &target,
        propagate_keybindings,
        auto_forward_ports,
    ) {
        Ok(()) => {
            if json {
                println!(
                    "{}",
                    serde_json::json!({
                        "type": "connection_added",
                        "connection": {
                            "name": name,
                            "kind": "remote",
                            "transport": match transport {
                                crate::control_plane::RemoteTransport::Openssh => "openssh",
                                crate::control_plane::RemoteTransport::Netbird => "netbird",
                            },
                            "target": target,
                            "propagate_keybindings": propagate_keybindings,
                            "auto_forward_ports": auto_forward_ports,
                        }
                    })
                );
            }
            Ok(0)
        }
        Err(error) => {
            if json {
                eprintln!(
                    "{}",
                    serde_json::json!({
                        "error": { "code": "invalid_config", "message": error }
                    })
                );
            } else {
                eprintln!("{error}");
            }
            Ok(1)
        }
    }
}

fn print_add_usage(json: bool, usage: &str) {
    if json {
        eprintln!(
            "{}",
            serde_json::json!({ "error": { "code": "invalid_arguments", "message": usage } })
        );
    } else {
        eprintln!("{usage}");
    }
}

fn parse_check(args: &[String]) -> std::io::Result<(String, bool, Option<Duration>)> {
    let Some(name) = args.first() else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "usage: axis connection check <name> [--timeout MS] [--json]",
        ));
    };
    let mut json = false;
    let mut timeout = None;
    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--json" if !json => {
                json = true;
                index += 1;
            }
            "--timeout" if timeout.is_none() => {
                let value = args.get(index + 1).ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "missing value for --timeout",
                    )
                })?;
                let millis = value.parse::<u64>().map_err(|_| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "--timeout must be milliseconds",
                    )
                })?;
                if millis == 0 || millis > 300_000 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "--timeout must be between 1 and 300000 milliseconds",
                    ));
                }
                timeout = Some(Duration::from_millis(millis));
                index += 2;
            }
            _ => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "usage: axis connection check <name> [--timeout MS] [--json]",
                ))
            }
        }
    }
    Ok((name.clone(), json, timeout))
}

fn json_only(args: &[String], usage: &str) -> std::io::Result<bool> {
    match args {
        [] => Ok(false),
        [flag] if flag == "--json" => Ok(true),
        _ => {
            eprintln!("{usage}");
            Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, usage))
        }
    }
}

fn name_and_json(args: &[String], usage: &str) -> std::io::Result<(String, bool)> {
    match args {
        [name] if !name.starts_with('-') => Ok((name.clone(), false)),
        [name, flag] if !name.starts_with('-') && flag == "--json" => Ok((name.clone(), true)),
        _ => {
            eprintln!("{usage}");
            Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, usage))
        }
    }
}

fn print_error(error: &ConnectionError) {
    eprintln!("{}", serde_json::json!({ "error": error }));
}

fn print_help() {
    eprintln!("axis connection commands:");
    eprintln!("  axis connection list [--json]");
    eprintln!("  axis connection show <name> [--json]");
    eprintln!("  axis connection check <name> [--timeout MS] [--json]");
    eprintln!("  axis connection attach <name> [--session <name>]");
    eprintln!(
        "  axis connection add <name> --transport <openssh|netbird> --target <host> [--keybindings <local|server>] [--auto-forward-ports] [--json]"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn check_options_are_bounded_and_order_independent() {
        let (_, json, timeout) = parse_check(&[
            "local".into(),
            "--json".into(),
            "--timeout".into(),
            "25".into(),
        ])
        .unwrap();
        assert!(json);
        assert_eq!(timeout, Some(Duration::from_millis(25)));
        assert!(parse_check(&["local".into(), "--timeout".into(), "0".into()]).is_err());
    }
}
