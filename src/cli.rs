use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::api::client::{ApiClient, ApiClientError, SubscriptionUpdate};
use crate::api::schema::{AgentStatus, PaneAgentState, ReadFormat, ReadSource, SplitDirection};
use crate::protocol::axis_link_v1::generated::{
    api_operation_arguments, operation_arguments, operation_result, snapshot,
    ApiOperationArguments, ApiOperationAuthority, ApiRequestPaneTarget, ApiResultAgentStatus,
    Domain, OperationArguments, OperationCode, OperationResult,
};

mod agent;
mod api;
mod attention;
pub(crate) mod browser;

pub(crate) fn maybe_run_browser_opener(args: &[String]) -> std::io::Result<Option<i32>> {
    browser::maybe_run_opener(args)
}
mod catalog;
mod completion;
mod connection;
mod integration;
mod link;
mod notification;
mod pane;
mod plugin;
mod port;
mod runtime;
mod server;
mod session;
mod spec;
mod status;
mod tab;
mod workspace;
mod worktree;

const TERMINAL_SESSION_OBSERVE_USAGE: &str =
    "usage: axis terminal session observe <target> [--cols N] [--rows N]";
const TERMINAL_SESSION_CONTROL_USAGE: &str =
    "usage: axis terminal session control <target> [--takeover] [--cols N] [--rows N]";

pub(crate) fn parse_env_assignment(raw: &str) -> Result<(String, String), String> {
    let Some((key, value)) = raw.split_once('=') else {
        return Err("env must use KEY=VALUE".into());
    };
    if key.is_empty() {
        return Err("env key must not be empty".into());
    }
    if key.contains('\0') || value.contains('\0') {
        return Err("env must not contain NUL bytes".into());
    }
    Ok((key.to_string(), value.to_string()))
}

pub enum CommandOutcome {
    Handled(i32),
    NotCli,
}

pub(crate) fn extract_connection_args(
    args: &[String],
) -> Result<(Vec<String>, Option<String>), String> {
    let mut cleaned = Vec::with_capacity(args.len());
    let mut connection = None;
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--" {
            cleaned.extend_from_slice(&args[index..]);
            break;
        }
        let value = if arg == "--connection" {
            let value = args
                .get(index + 1)
                .filter(|value| !value.is_empty() && !value.starts_with('-'))
                .ok_or("missing value for --connection")?;
            index += 2;
            Some(value.clone())
        } else if let Some(value) = arg.strip_prefix("--connection=") {
            if value.is_empty() || value.starts_with('-') {
                return Err("missing value for --connection".into());
            }
            index += 1;
            Some(value.to_owned())
        } else {
            cleaned.push(arg.clone());
            index += 1;
            None
        };
        if let Some(value) = value {
            if connection.replace(value).is_some() {
                return Err("--connection can only be specified once".into());
            }
        }
    }
    if cleaned.get(1).is_some_and(|command| command == "session") {
        if let Some(connection) = &connection {
            cleaned.extend(["--connection".into(), connection.clone()]);
        }
    }
    Ok((cleaned, connection))
}

pub fn maybe_run(args: &[String]) -> std::io::Result<CommandOutcome> {
    let Some(command) = args.get(1).map(|arg| arg.as_str()) else {
        return Ok(CommandOutcome::NotCli);
    };

    let exit_code = match command {
        "server" => {
            let Some(exit_code) = server::run_server_command(&args[2..])? else {
                return Ok(CommandOutcome::NotCli);
            };
            exit_code
        }
        "api" => api::run_api_command(&args[2..])?,
        "status" => status::run_status_command(&args[2..])?,
        "completion" | "completions" => completion::run_completion_command(&args[2..])?,
        "config" => run_config_command(&args[2..])?,
        "connection" => connection::run_connection_command(&args[2..])?,
        "link" => link::run_link_command(&args[2..])?,
        "port" => port::run_port_command(&args[2..])?,
        "catalog" => catalog::run_catalog_command(&args[2..])?,
        "channel" => run_channel_command(&args[2..])?,
        "workspace" => workspace::run_workspace_command(&args[2..])?,
        "worktree" => worktree::run_worktree_command(&args[2..])?,
        "tab" => tab::run_tab_command(&args[2..])?,
        "notification" => notification::run_notification_command(&args[2..])?,
        "attention" => attention::run_attention_command(&args[2..])?,
        "browser" => browser::run_browser_command(&args[2..])?,
        "agent" => agent::run_agent_command(&args[2..])?,
        "terminal" => run_terminal_command(&args[2..])?,
        "pane" => pane::run_pane_command(&args[2..])?,
        "plugin" => plugin::run_plugin_command(&args[2..])?,
        "wait" => run_wait_command(&args[2..])?,
        "integration" => integration::run_integration_command(&args[2..])?,
        "session" => session::run_session_command(&args[2..])?,
        _ => return Ok(CommandOutcome::NotCli),
    };

    Ok(CommandOutcome::Handled(exit_code))
}

fn run_channel_command(args: &[String]) -> std::io::Result<i32> {
    match args.first().map(|arg| arg.as_str()) {
        Some("set") => channel_set(&args[1..]),
        Some("show") if args.len() == 1 => {
            let config = crate::config::Config::load().config;
            println!("{}", config.update.channel.as_str());
            Ok(0)
        }
        Some("help" | "--help" | "-h") => {
            print_channel_help();
            Ok(0)
        }
        _ => {
            print_channel_help();
            Ok(2)
        }
    }
}

fn channel_set(args: &[String]) -> std::io::Result<i32> {
    let Some(channel) = parse_channel_set_arg(args) else {
        eprintln!("usage: axis channel set <stable|preview>");
        return Ok(2);
    };

    if let Some(reason) = channel_set_rejection(
        channel,
        crate::update::preview_channel_rejection_for_current_install(),
    ) {
        eprintln!("{reason}.");
        return Ok(1);
    }

    let path = crate::config::config_path();
    let content = if path.exists() {
        std::fs::read_to_string(&path)?
    } else {
        String::new()
    };
    if let Err(err) = content.parse::<toml::Value>() {
        eprintln!(
            "config file at {} is invalid TOML: {err}. Fix it before changing the update channel.",
            path.display()
        );
        return Ok(1);
    }

    let updated = crate::config::upsert_section_value(
        &content,
        "update",
        "channel",
        &format!("\"{channel}\""),
    );
    if let Err(err) = updated.parse::<toml::Value>() {
        eprintln!(
            "changing the update channel would make {} invalid TOML: {err}; leaving config unchanged",
            path.display()
        );
        return Ok(1);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, updated)?;
    println!(
        "Axis update channel set to {channel} in {}.",
        path.display()
    );

    match channel_set_install_action(
        crate::update::package_manager_channel_update_guidance_for_current_install(),
    ) {
        ChannelSetInstallAction::PrintGuidance(guidance) => {
            println!("{guidance}");
            return Ok(0);
        }
        ChannelSetInstallAction::RunSelfUpdate => {}
    }

    if let Err(err) = crate::update::self_update(crate::update::SelfUpdateOptions) {
        eprintln!("update failed: {err}");
        eprintln!("Run `axis update` to retry.");
        return Ok(1);
    }

    Ok(0)
}

fn parse_channel_set_arg(args: &[String]) -> Option<&str> {
    let channel = args.first().map(|arg| arg.as_str())?;
    if args.len() == 1 && matches!(channel, "stable" | "preview") {
        Some(channel)
    } else {
        None
    }
}

fn channel_set_rejection(
    channel: &str,
    install_rejection: Option<&'static str>,
) -> Option<&'static str> {
    if cfg!(windows) && channel == "stable" {
        return Some(
            "stable channel is not available on Windows yet; Windows builds are preview-only",
        );
    }

    if channel == "preview" {
        return install_rejection;
    }

    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChannelSetInstallAction {
    RunSelfUpdate,
    PrintGuidance(&'static str),
}

fn channel_set_install_action(
    package_manager_guidance: Option<&'static str>,
) -> ChannelSetInstallAction {
    match package_manager_guidance {
        Some(guidance) => ChannelSetInstallAction::PrintGuidance(guidance),
        None => ChannelSetInstallAction::RunSelfUpdate,
    }
}

fn print_channel_help() {
    eprintln!("axis channel commands:");
    eprintln!("  axis channel show                  print the configured update channel");
    eprintln!("  axis channel set <stable|preview>  choose the update channel");
}

fn run_config_command(args: &[String]) -> std::io::Result<i32> {
    let Some(subcommand) = args.first().map(|arg| arg.as_str()) else {
        print_config_help();
        return Ok(2);
    };

    match subcommand {
        "reset-keys" => config_reset_keys(&args[1..]),
        "help" | "--help" | "-h" => {
            print_config_help();
            Ok(0)
        }
        _ => {
            print_config_help();
            Ok(2)
        }
    }
}

fn config_reset_keys(args: &[String]) -> std::io::Result<i32> {
    if !args.is_empty() {
        eprintln!("usage: axis config reset-keys");
        return Ok(2);
    }

    let path = crate::config::config_path();
    if !path.exists() {
        println!(
            "No config file found at {}. Built-in v2 keybindings already apply.",
            path.display()
        );
        return Ok(0);
    }

    let content = std::fs::read_to_string(&path)?;
    let parsed = match content.parse::<toml::Value>() {
        Ok(value) => value,
        Err(err) => {
            eprintln!(
                "config file at {} is invalid TOML: {err}. Fix it manually or move it aside to use defaults.",
                path.display()
            );
            return Ok(1);
        }
    };
    let Some(table) = parsed.as_table() else {
        eprintln!(
            "config file at {} is invalid TOML: top-level config must be a table.",
            path.display()
        );
        return Ok(1);
    };

    if !table.contains_key("keys") {
        println!(
            "No [keys] config found in {}. Built-in v2 keybindings already apply.",
            path.display()
        );
        return Ok(0);
    }

    let (updated, removed) = crate::config::remove_keybinding_config_sections(&content);
    if !removed {
        eprintln!(
            "could not safely remove keybinding config from {} without rewriting comments; edit the file manually or remove the top-level keys setting.",
            path.display()
        );
        return Ok(1);
    }
    if let Err(err) = updated.parse::<toml::Value>() {
        eprintln!(
            "removing keybinding config would make {} invalid TOML: {err}; leaving config unchanged",
            path.display()
        );
        return Ok(1);
    }

    let backup_path = key_config_backup_path(&path);
    std::fs::copy(&path, &backup_path)?;
    std::fs::write(&path, updated)?;

    println!("Created backup: {}", backup_path.display());
    println!(
        "Removed [keys], [keys.indexed], and [[keys.command]] from {}.",
        path.display()
    );
    println!("Built-in v2 keybindings will apply after Axis restarts or reloads config.");
    println!("If a Axis server is running, run `axis server reload-config` to apply this now.");
    println!(
        "To restore: cp {} {}",
        backup_path.display(),
        path.display()
    );
    Ok(0)
}

fn key_config_backup_path(path: &std::path::Path) -> std::path::PathBuf {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("config.toml");
    path.with_file_name(format!("{file_name}.bak-keybind-v2-{timestamp}"))
}

fn run_terminal_command(args: &[String]) -> std::io::Result<i32> {
    let Some(subcommand) = args.first().map(|arg| arg.as_str()) else {
        print_terminal_help();
        return Ok(2);
    };

    match subcommand {
        "attach" => terminal_attach(&args[1..]),
        "session" => terminal_session(&args[1..]),
        "title" => terminal_title(&args[1..]),
        "help" | "--help" | "-h" => {
            print_terminal_help();
            Ok(0)
        }
        _ => {
            print_terminal_help();
            Ok(2)
        }
    }
}

fn run_wait_command(args: &[String]) -> std::io::Result<i32> {
    let Some(subcommand) = args.first().map(|arg| arg.as_str()) else {
        print_wait_help();
        return Ok(2);
    };

    match subcommand {
        "output" => wait_output(&args[1..]),
        "agent-status" => wait_agent_status(&args[1..]),
        "help" | "--help" | "-h" => {
            print_wait_help();
            Ok(0)
        }
        _ => {
            print_wait_help();
            Ok(2)
        }
    }
}

fn terminal_attach(args: &[String]) -> std::io::Result<i32> {
    let (terminal_id, takeover) = match parse_attach_target(
        args,
        "usage: axis terminal attach <terminal_id> [--takeover]",
    ) {
        Ok(parsed) => parsed,
        Err(code) => return Ok(code),
    };
    crate::client::run_terminal_attach(terminal_id, takeover)?;
    Ok(0)
}

fn terminal_session(args: &[String]) -> std::io::Result<i32> {
    match args.first().map(|arg| arg.as_str()) {
        Some("control") => terminal_session_control(&args[1..]),
        Some("observe") => terminal_session_observe(&args[1..]),
        Some("help" | "--help" | "-h") => {
            eprintln!("{TERMINAL_SESSION_CONTROL_USAGE}");
            eprintln!("{TERMINAL_SESSION_OBSERVE_USAGE}");
            Ok(0)
        }
        _ => {
            eprintln!("{TERMINAL_SESSION_CONTROL_USAGE}");
            eprintln!("{TERMINAL_SESSION_OBSERVE_USAGE}");
            Ok(2)
        }
    }
}

fn terminal_session_control(args: &[String]) -> std::io::Result<i32> {
    let options = match parse_terminal_session_options(
        args,
        TERMINAL_SESSION_CONTROL_USAGE,
        "control",
        true,
    )? {
        Ok(options) => options,
        Err(code) => return Ok(code),
    };

    crate::client::run_terminal_session_control(
        options.target,
        options.takeover,
        options.cols,
        options.rows,
    )?;
    Ok(0)
}

fn terminal_session_observe(args: &[String]) -> std::io::Result<i32> {
    let options = match parse_terminal_session_options(
        args,
        TERMINAL_SESSION_OBSERVE_USAGE,
        "observe",
        false,
    )? {
        Ok(options) => options,
        Err(code) => return Ok(code),
    };

    crate::client::run_terminal_session_observe(options.target, options.cols, options.rows)?;
    Ok(0)
}

struct TerminalSessionOptions {
    target: String,
    cols: u16,
    rows: u16,
    takeover: bool,
}

fn parse_terminal_session_options(
    args: &[String],
    usage: &str,
    command: &str,
    allow_takeover: bool,
) -> std::io::Result<Result<TerminalSessionOptions, i32>> {
    if matches!(
        args.first().map(|arg| arg.as_str()),
        Some("help" | "--help" | "-h")
    ) {
        eprintln!("{usage}");
        return Ok(Err(0));
    }
    let Some(target) = args.first() else {
        eprintln!("{usage}");
        return Ok(Err(2));
    };

    let mut cols = 120;
    let mut rows = 40;
    let mut takeover = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--takeover" if allow_takeover => {
                takeover = true;
                i += 1;
            }
            "--cols" => {
                let Some(value) = args.get(i + 1) else {
                    eprintln!("{usage}");
                    return Ok(Err(2));
                };
                cols = parse_terminal_dimension(value, "--cols")?;
                i += 2;
            }
            "--rows" => {
                let Some(value) = args.get(i + 1) else {
                    eprintln!("{usage}");
                    return Ok(Err(2));
                };
                rows = parse_terminal_dimension(value, "--rows")?;
                i += 2;
            }
            "help" | "--help" | "-h" => {
                eprintln!("{usage}");
                return Ok(Err(0));
            }
            other => {
                eprintln!("unknown terminal session {command} option: {other}");
                eprintln!("{usage}");
                return Ok(Err(2));
            }
        }
    }

    Ok(Ok(TerminalSessionOptions {
        target: target.clone(),
        cols,
        rows,
        takeover,
    }))
}

fn parse_terminal_dimension(raw: &str, flag: &str) -> std::io::Result<u16> {
    let parsed = raw.parse::<u16>().map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{flag} must be an integer between 1 and {}", u16::MAX),
        )
    })?;
    if parsed == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{flag} must be greater than 0"),
        ));
    }
    Ok(parsed)
}

fn terminal_title(args: &[String]) -> std::io::Result<i32> {
    match args.first().map(|arg| arg.as_str()) {
        Some("set") => {
            if args.len() != 2 {
                eprintln!("usage: axis terminal title set <title>");
                return Ok(2);
            }
            let Some(authority) = current_pane_authority()? else {
                eprintln!("axis terminal title must run inside an Axis pane");
                return Ok(1);
            };
            print_api_operation_with_authority(
                OperationCode::OperationClientWindowTitleSet,
                api_operation_arguments::Value::ClientWindowTitleSet(
                    crate::protocol::axis_link_v1::generated::ApiRequestClientWindowTitleSetParams {
                        title: Some(args[1].clone()),
                    },
                ),
                Some(authority),
            )
        }
        Some("clear") => {
            if args.len() != 1 {
                eprintln!("usage: axis terminal title clear");
                return Ok(2);
            }
            let Some(authority) = current_pane_authority()? else {
                eprintln!("axis terminal title must run inside an Axis pane");
                return Ok(1);
            };
            print_api_operation_with_authority(
                OperationCode::OperationClientWindowTitleClear,
                api_operation_arguments::Value::ClientWindowTitleClear(Default::default()),
                Some(authority),
            )
        }
        Some("help" | "--help" | "-h") => {
            eprintln!("usage: axis terminal title set <title>");
            eprintln!("       axis terminal title clear");
            Ok(0)
        }
        _ => {
            eprintln!("usage: axis terminal title set <title>");
            eprintln!("       axis terminal title clear");
            Ok(2)
        }
    }
}

pub(super) fn parse_attach_target(args: &[String], usage: &str) -> Result<(String, bool), i32> {
    let Some(target) = args.first() else {
        eprintln!("{usage}");
        return Err(2);
    };
    let mut takeover = false;
    for arg in &args[1..] {
        match arg.as_str() {
            "--takeover" => takeover = true,
            "help" | "--help" | "-h" => {
                eprintln!("{usage}");
                return Err(0);
            }
            other => {
                eprintln!("unknown option: {other}");
                return Err(2);
            }
        }
    }
    Ok((target.clone(), takeover))
}

fn wait_output(args: &[String]) -> std::io::Result<i32> {
    let Some(raw_pane_id) = args.first() else {
        eprintln!("usage: axis wait output <pane_id> --match <text> [--source visible|recent|recent-unwrapped] [--lines N] [--timeout MS] [--regex]");
        return Ok(2);
    };

    let pane_id = normalize_pane_id(raw_pane_id);
    let mut source = ReadSource::Recent;
    let mut lines = None;
    let mut timeout_ms = None;
    let mut strip_ansi = true;
    let mut regex = false;
    let mut match_value = None;

    let mut index = 1;
    while index < args.len() {
        match args[index].as_str() {
            "--match" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("missing value for --match");
                    return Ok(2);
                };
                match_value = Some(value.clone());
                index += 2;
            }
            "--source" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("missing value for --source");
                    return Ok(2);
                };
                source = parse_read_source(value)?;
                index += 2;
            }
            "--lines" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("missing value for --lines");
                    return Ok(2);
                };
                lines = Some(parse_u32_flag("--lines", value)?);
                index += 2;
            }
            "--timeout" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("missing value for --timeout");
                    return Ok(2);
                };
                timeout_ms = Some(parse_u64_flag("--timeout", value)?);
                index += 2;
            }
            "--regex" => {
                regex = true;
                index += 1;
            }
            "--raw" => {
                strip_ansi = false;
                index += 1;
            }
            other => {
                eprintln!("unknown option: {other}");
                return Ok(2);
            }
        }
    }

    let Some(match_value) = match_value else {
        eprintln!("missing required --match");
        return Ok(2);
    };

    let matcher = if regex {
        crate::protocol::axis_link_v1::generated::api_request_output_match::Value::Regex(
            crate::protocol::axis_link_v1::generated::ApiRequestOutputMatchRegex {
                value: Some(match_value),
            },
        )
    } else {
        crate::protocol::axis_link_v1::generated::api_request_output_match::Value::Substring(
            crate::protocol::axis_link_v1::generated::ApiRequestOutputMatchSubstring {
                value: Some(match_value),
            },
        )
    };
    let params = crate::protocol::axis_link_v1::generated::ApiRequestPaneWaitForOutputParams {
        pane_id: Some(pane_id),
        source: Some(match source {
            ReadSource::Visible => {
                crate::protocol::axis_link_v1::generated::ApiRequestReadSource::Visible as i32
            }
            ReadSource::Recent => {
                crate::protocol::axis_link_v1::generated::ApiRequestReadSource::Recent as i32
            }
            ReadSource::RecentUnwrapped => {
                crate::protocol::axis_link_v1::generated::ApiRequestReadSource::RecentUnwrapped
                    as i32
            }
            ReadSource::Detection => {
                crate::protocol::axis_link_v1::generated::ApiRequestReadSource::Detection as i32
            }
        }),
        lines,
        timeout_ms,
        strip_ansi: Some(strip_ansi),
        r#match: Some(
            crate::protocol::axis_link_v1::generated::ApiRequestOutputMatch {
                value: Some(matcher),
            },
        ),
    };
    let deadline = Instant::now()
        + Duration::from_millis(
            timeout_ms.unwrap_or(crate::api::client::DEFAULT_API_IO_TIMEOUT.as_millis() as u64),
        );
    loop {
        match send_operation(
            OperationCode::OperationPaneWaitForOutput,
            api_operation_arguments(api_operation_arguments::Value::PaneWaitForOutput(
                params.clone(),
            )),
        ) {
            Ok(result) => {
                let json = match result.value.as_ref() {
                    Some(operation_result::Value::Api(value)) => serde_json::to_string(value),
                    _ => serde_json::to_string(&result),
                }
                .map_err(std::io::Error::other)?;
                println!("{json}");
                return Ok(0);
            }
            Err(ApiClientError::Remote(error))
                if error.code
                    == crate::protocol::axis_link_v1::generated::ErrorCode::DeadlineExceeded
                        as i32
                    && Instant::now() < deadline =>
            {
                std::thread::sleep(
                    Duration::from_millis(25)
                        .min(deadline.saturating_duration_since(Instant::now())),
                );
            }
            Err(error) => {
                eprintln!(
                    "{}",
                    serde_json::json!({ "error": { "code": null, "message": error.to_string() } })
                );
                return Ok(1);
            }
        }
    }
}

fn wait_agent_status(args: &[String]) -> std::io::Result<i32> {
    let Some(raw_pane_id) = args.first() else {
        eprintln!("usage: axis wait agent-status <pane_id> --status <idle|working|blocked|done|unknown> [--timeout MS]");
        return Ok(2);
    };

    let pane_id = normalize_pane_id(raw_pane_id);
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
                desired_status = Some(parse_agent_status(value)?);
                index += 2;
            }
            "--timeout" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!("missing value for --timeout");
                    return Ok(2);
                };
                timeout_ms = Some(parse_u64_flag("--timeout", value)?);
                index += 2;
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

    wait_for_agent_status_change(pane_id, agent_status, timeout_ms)
}

fn wait_for_agent_status_change(
    pane_id: String,
    agent_status: AgentStatus,
    timeout_ms: Option<u64>,
) -> std::io::Result<i32> {
    let pane = resolve_pane(&pane_id).map_err(api_client_error_to_io)?;
    if pane_agent_status_satisfied(agent_status, pane.agent_status) {
        println!(
            "{}",
            serde_json::to_string(&pane).map_err(std::io::Error::other)?
        );
        return Ok(0);
    }
    wait_for_domain_predicate(
        Domain::Panes,
        pane.revision.unwrap_or_default(),
        timeout_ms,
        "timed out waiting for agent status",
        || {
            let pane = resolve_pane(&pane_id).map_err(api_client_error_to_io)?;
            pane_agent_status_satisfied(agent_status, pane.agent_status)
                .then(|| serde_json::to_string(&pane).map_err(std::io::Error::other))
                .transpose()
        },
    )
}

fn resolve_pane(
    pane_id: &str,
) -> Result<crate::protocol::axis_link_v1::generated::ApiResultPaneInfo, ApiClientError> {
    let result = send_operation(
        OperationCode::OperationPaneGet,
        api_operation_arguments(api_operation_arguments::Value::PaneGet(
            ApiRequestPaneTarget {
                pane_id: Some(pane_id.to_owned()),
            },
        )),
    )?;
    let Some(operation_result::Value::Api(api)) = result.value else {
        return Err(ApiClientError::Protocol(
            "pane get returned a non-API result",
        ));
    };
    let Some(crate::protocol::axis_link_v1::generated::api_operation_result::Value::PaneInfo(
        result,
    )) = api.value
    else {
        return Err(ApiClientError::Protocol(
            "pane get returned an unexpected API result",
        ));
    };
    result.pane.ok_or(ApiClientError::Protocol(
        "pane get response did not include pane",
    ))
}

fn pane_agent_status_satisfied(desired: AgentStatus, current: Option<i32>) -> bool {
    let Some(current) = current.and_then(|value| ApiResultAgentStatus::try_from(value).ok()) else {
        return false;
    };
    matches!(
        (desired, current),
        (AgentStatus::Idle, ApiResultAgentStatus::Idle)
            | (AgentStatus::Working, ApiResultAgentStatus::Working)
            | (AgentStatus::Blocked, ApiResultAgentStatus::Blocked)
            | (AgentStatus::Done, ApiResultAgentStatus::Done)
            | (AgentStatus::Unknown, ApiResultAgentStatus::Unknown)
    )
}

#[derive(Debug, PartialEq, Eq)]
enum WaitUpdateAction {
    Print,
    Ignore,
    Resync,
}

fn wait_update_action(
    update: &SubscriptionUpdate,
    domain: Domain,
    revision: u64,
) -> WaitUpdateAction {
    match update {
        SubscriptionUpdate::Snapshot(value) if value.domain == domain as i32 => {
            WaitUpdateAction::Print
        }
        SubscriptionUpdate::Delta(value) if value.domain == domain as i32 => {
            if revision.checked_add(1) == Some(value.revision) {
                WaitUpdateAction::Print
            } else {
                WaitUpdateAction::Resync
            }
        }
        SubscriptionUpdate::ResyncRequired(value) if value.domain == domain as i32 => {
            WaitUpdateAction::Resync
        }
        _ => WaitUpdateAction::Ignore,
    }
}

pub(super) fn wait_for_domain_predicate(
    domain: Domain,
    after_revision: u64,
    timeout_ms: Option<u64>,
    timeout_message: &str,
    mut predicate: impl FnMut() -> std::io::Result<Option<String>>,
) -> std::io::Result<i32> {
    let timeout = Duration::from_millis(timeout_ms.unwrap_or(15_000));
    let deadline = Instant::now() + timeout;
    let mut client = ApiClient::connect().map_err(api_client_error_to_io)?;
    let snapshot = client
        .subscribe(domain, after_revision, timeout)
        .map_err(api_client_error_to_io)?;
    let mut revision = snapshot.revision;
    if let Some(value) = predicate()? {
        println!("{value}");
        return Ok(0);
    }
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            eprintln!("{timeout_message}");
            return Ok(1);
        }
        let update = match client.next_update(remaining) {
            Ok(update) => update,
            Err(error) if wait_connection_can_reconnect(&error) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    eprintln!("{timeout_message}");
                    return Ok(1);
                }
                client = ApiClient::connect().map_err(api_client_error_to_io)?;
                revision = client
                    .subscribe(domain, revision, remaining)
                    .map_err(api_client_error_to_io)?
                    .revision;
                if let Some(value) = predicate()? {
                    println!("{value}");
                    return Ok(0);
                }
                continue;
            }
            Err(error) => return Err(api_client_error_to_io(error)),
        };
        match wait_update_action(&update, domain, revision) {
            WaitUpdateAction::Ignore => continue,
            WaitUpdateAction::Resync => {
                revision = client
                    .resync(domain, remaining)
                    .map_err(api_client_error_to_io)?
                    .revision;
            }
            WaitUpdateAction::Print => {
                revision = match &update {
                    SubscriptionUpdate::Snapshot(value) => value.revision,
                    SubscriptionUpdate::Delta(value) => value.revision,
                    SubscriptionUpdate::ResyncRequired(_) => revision,
                };
            }
        }
        if let Some(value) = predicate()? {
            println!("{value}");
            return Ok(0);
        }
    }
}

fn wait_connection_can_reconnect(error: &ApiClientError) -> bool {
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

pub(super) fn api_operation_arguments(value: api_operation_arguments::Value) -> OperationArguments {
    api_operation_arguments_with_authority(value, None)
}

pub(super) fn api_operation_arguments_with_authority(
    value: api_operation_arguments::Value,
    authority: Option<ApiOperationAuthority>,
) -> OperationArguments {
    OperationArguments {
        value: Some(operation_arguments::Value::Api(ApiOperationArguments {
            value: Some(value),
            authority,
        })),
    }
}

pub(super) fn pane_authority(pane_id: &str) -> std::io::Result<ApiOperationAuthority> {
    let mut client = ApiClient::connect().map_err(api_client_error_to_io)?;
    pane_authority_with_client(&mut client, pane_id)
}

fn current_pane_authority() -> std::io::Result<Option<ApiOperationAuthority>> {
    let pane_id = match std::env::var(crate::integration::AXIS_PANE_ID_ENV_VAR) {
        Ok(value) if !value.trim().is_empty() => value,
        _ => return Ok(None),
    };
    pane_authority(&pane_id).map(Some)
}

fn pane_authority_with_client(
    client: &mut ApiClient,
    pane_id: &str,
) -> std::io::Result<ApiOperationAuthority> {
    let snapshot = client
        .subscribe(Domain::Panes, 0, crate::api::client::DEFAULT_API_IO_TIMEOUT)
        .map_err(api_client_error_to_io)?;
    let Some(snapshot::Value::Panes(catalog)) = snapshot.value else {
        return Err(std::io::Error::other(
            "pane snapshot returned an unexpected domain",
        ));
    };
    let pane = catalog
        .panes
        .into_iter()
        .find(|pane| pane.pane_id == pane_id)
        .ok_or_else(|| std::io::Error::other(format!("pane not found: {pane_id}")))?;
    Ok(ApiOperationAuthority {
        workspace_id: Some(pane.workspace_id),
        pane_id: Some(pane.pane_id),
        ownership_generation: Some(pane.ownership_generation),
        ..Default::default()
    })
}

pub(super) fn send_operation(
    operation: OperationCode,
    arguments: OperationArguments,
) -> Result<OperationResult, ApiClientError> {
    ApiClient::connect()?.request(
        operation,
        arguments,
        crate::api::client::DEFAULT_API_IO_TIMEOUT,
    )
}

#[cfg(test)]
fn api_result(
    result: &OperationResult,
) -> std::io::Result<&crate::protocol::axis_link_v1::generated::ApiOperationResult> {
    match result.value.as_ref() {
        Some(operation_result::Value::Api(value)) => Ok(value),
        _ => Err(std::io::Error::other("operation returned a non-API result")),
    }
}

pub(super) fn print_operation(
    operation: OperationCode,
    arguments: OperationArguments,
) -> std::io::Result<i32> {
    let mut client = ApiClient::connect().map_err(api_client_error_to_io)?;
    print_operation_with_client(&mut client, operation, arguments)
}

fn print_operation_with_client(
    client: &mut ApiClient,
    operation: OperationCode,
    arguments: OperationArguments,
) -> std::io::Result<i32> {
    let agent_start_name = match arguments.value.as_ref() {
        Some(operation_arguments::Value::Api(api)) => match api.value.as_ref() {
            Some(api_operation_arguments::Value::AgentStart(params)) => params.name.clone(),
            _ => None,
        },
        _ => None,
    };
    match client.request(
        operation,
        arguments,
        crate::api::client::DEFAULT_API_IO_TIMEOUT,
    ) {
        Ok(result) => {
            let json = match result.value.as_ref() {
                Some(operation_result::Value::Api(value)) => serde_json::to_string(value),
                _ => serde_json::to_string(&result),
            }
            .map_err(std::io::Error::other)?;
            println!("{json}");
            Ok(0)
        }
        Err(err) => {
            let (code, message) = match (&operation, &err) {
                (OperationCode::OperationWorktreeRemove, ApiClientError::Remote(error))
                    if error.code
                        == crate::protocol::axis_link_v1::generated::ErrorCode::FailedPrecondition
                            as i32 =>
                {
                    (Some("dirty_worktree_requires_force"), err.to_string())
                }
                (OperationCode::OperationAgentStart, ApiClientError::Remote(error))
                    if error.code
                        == crate::protocol::axis_link_v1::generated::ErrorCode::Conflict as i32 =>
                {
                    (
                        Some("agent_name_conflict"),
                        format!(
                            "agent {} already exists",
                            agent_start_name.as_deref().unwrap_or("with that name")
                        ),
                    )
                }
                _ => (None, err.to_string()),
            };
            eprintln!(
                "{}",
                serde_json::json!({ "error": { "code": code, "message": message } })
            );
            Ok(1)
        }
    }
}

pub(super) fn print_api_operation(
    operation: OperationCode,
    value: api_operation_arguments::Value,
) -> std::io::Result<i32> {
    print_operation(operation, api_operation_arguments(value))
}

fn print_api_operation_with_authority(
    operation: OperationCode,
    value: api_operation_arguments::Value,
    authority: Option<ApiOperationAuthority>,
) -> std::io::Result<i32> {
    print_operation(
        operation,
        api_operation_arguments_with_authority(value, authority),
    )
}

pub(super) fn print_authorized_api_operation(
    operation: OperationCode,
    value: api_operation_arguments::Value,
    pane_id: &str,
) -> std::io::Result<i32> {
    let mut client = ApiClient::connect().map_err(api_client_error_to_io)?;
    let mut authority = pane_authority_with_client(&mut client, pane_id)?;
    // Pane-targeted operations bind only pane identity and ownership generation.
    // Workspace identity is projected context, not part of their ratified authority fields.
    authority.workspace_id = None;
    print_operation_with_client(
        &mut client,
        operation,
        api_operation_arguments_with_authority(value, Some(authority)),
    )
}

pub(super) fn print_typed_operation(operation: OperationCode) -> std::io::Result<i32> {
    let arguments = OperationArguments {
        value: Some(operation_arguments::Value::Empty(Default::default())),
    };
    match send_operation(operation, arguments) {
        Ok(result) => {
            println!(
                "{}",
                serde_json::to_string(&result).map_err(std::io::Error::other)?
            );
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

pub(super) fn api_client_error_to_io(err: ApiClientError) -> std::io::Error {
    match err {
        ApiClientError::Io(err) => err,
        err => std::io::Error::other(err),
    }
}

pub(super) fn normalize_workspace_id(value: &str) -> String {
    value.to_string()
}

pub(super) fn normalize_tab_id(value: &str) -> String {
    value.to_string()
}

pub(super) fn normalize_pane_id(value: &str) -> String {
    value.to_string()
}

pub(super) fn parse_split_direction(value: &str) -> std::io::Result<SplitDirection> {
    match value {
        "right" => Ok(SplitDirection::Right),
        "down" => Ok(SplitDirection::Down),
        _ => Err(std::io::Error::other(format!(
            "invalid split direction: {value}"
        ))),
    }
}

pub(super) fn parse_read_source(value: &str) -> std::io::Result<ReadSource> {
    match value {
        "visible" => Ok(ReadSource::Visible),
        "recent" => Ok(ReadSource::Recent),
        "recent-unwrapped" | "recent_unwrapped" => Ok(ReadSource::RecentUnwrapped),
        "detection" => Ok(ReadSource::Detection),
        _ => Err(std::io::Error::other(format!(
            "invalid read source: {value}"
        ))),
    }
}

pub(super) fn parse_read_format(value: &str) -> std::io::Result<ReadFormat> {
    match value {
        "text" => Ok(ReadFormat::Text),
        "ansi" => Ok(ReadFormat::Ansi),
        _ => Err(std::io::Error::other(format!(
            "invalid read format: {value}"
        ))),
    }
}

fn parse_agent_status(value: &str) -> std::io::Result<AgentStatus> {
    match value {
        "idle" => Ok(AgentStatus::Idle),
        "working" => Ok(AgentStatus::Working),
        "blocked" => Ok(AgentStatus::Blocked),
        "done" => Ok(AgentStatus::Done),
        "unknown" => Ok(AgentStatus::Unknown),
        _ => Err(std::io::Error::other(format!(
            "invalid agent status: {value} (expected idle, working, blocked, done, or unknown)"
        ))),
    }
}

pub(super) fn parse_pane_agent_state(value: &str) -> std::io::Result<PaneAgentState> {
    match value {
        "idle" => Ok(PaneAgentState::Idle),
        "working" => Ok(PaneAgentState::Working),
        "blocked" => Ok(PaneAgentState::Blocked),
        "unknown" => Ok(PaneAgentState::Unknown),
        _ => Err(std::io::Error::other(format!(
            "invalid pane agent state: {value} (expected idle, working, blocked, or unknown)"
        ))),
    }
}

pub(super) fn parse_u32_flag(flag: &str, value: &str) -> std::io::Result<u32> {
    value
        .parse::<u32>()
        .map_err(|_| std::io::Error::other(format!("invalid value for {flag}: {value}")))
}

pub(super) fn parse_u64_flag(flag: &str, value: &str) -> std::io::Result<u64> {
    value
        .parse::<u64>()
        .map_err(|_| std::io::Error::other(format!("invalid value for {flag}: {value}")))
}

fn print_config_help() {
    eprintln!("axis config commands:");
    eprintln!("  axis config reset-keys  back up config.toml and remove custom keybindings");
}

fn print_terminal_help() {
    eprintln!("axis terminal commands:");
    eprintln!("  axis terminal attach <terminal_id> [--takeover]");
    eprintln!("  axis terminal session control <target> [--takeover] [--cols N] [--rows N]");
    eprintln!("  axis terminal session observe <target> [--cols N] [--rows N]");
    eprintln!("  axis terminal title set <title>");
    eprintln!("  axis terminal title clear");
    eprintln!("  detach from direct attach with ctrl+b q; send literal ctrl+b with ctrl+b ctrl+b");
}

fn print_wait_help() {
    eprintln!("axis wait commands:");
    eprintln!("  axis wait output <pane_id> --match <text> [--source visible|recent|recent-unwrapped] [--lines N] [--timeout MS] [--regex] [--raw]");
    eprintln!(
        "  axis wait agent-status <pane_id> --status <idle|working|blocked|done|unknown> [--timeout MS]"
    );
}

fn _print_json<T: Serialize>(value: &T) {
    println!("{}", serde_json::to_string(value).unwrap());
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_channel_set_argument() {
        assert_eq!(
            super::parse_channel_set_arg(&["preview".to_string()]),
            Some("preview")
        );
        assert_eq!(
            super::parse_channel_set_arg(&["stable".to_string()]),
            Some("stable")
        );
        assert_eq!(super::parse_channel_set_arg(&["nightly".to_string()]), None);
        assert_eq!(
            super::parse_channel_set_arg(&["preview".to_string(), "stable".to_string()]),
            None
        );
    }

    #[test]
    fn channel_set_rejects_package_managed_preview_before_config_write() {
        assert_eq!(
            super::channel_set_rejection("preview", Some("no preview")),
            Some("no preview")
        );
        assert_eq!(
            super::channel_set_rejection("stable", Some("no preview")),
            if cfg!(windows) {
                Some(
                    "stable channel is not available on Windows yet; Windows builds are preview-only",
                )
            } else {
                None
            }
        );
        assert_eq!(super::channel_set_rejection("preview", None), None);
    }

    #[test]
    fn channel_set_rejects_stable_only_on_windows() {
        assert_eq!(
            super::channel_set_rejection("stable", None),
            if cfg!(windows) {
                Some(
                    "stable channel is not available on Windows yet; Windows builds are preview-only",
                )
            } else {
                None
            }
        );
    }

    #[test]
    fn channel_set_skips_self_update_for_package_manager_guidance() {
        assert_eq!(
            super::channel_set_install_action(Some("use package manager")),
            super::ChannelSetInstallAction::PrintGuidance("use package manager")
        );
        assert_eq!(
            super::channel_set_install_action(None),
            super::ChannelSetInstallAction::RunSelfUpdate
        );
    }

    #[test]
    fn global_connection_route_is_removed_for_link_clients_and_preserved_for_session_cli() {
        assert_eq!(
            super::extract_connection_args(&[
                "axis".into(),
                "--connection".into(),
                "mesh".into(),
                "workspace".into(),
                "list".into(),
            ]),
            Ok((
                vec!["axis".into(), "workspace".into(), "list".into()],
                Some("mesh".into())
            ))
        );
        assert_eq!(
            super::extract_connection_args(&[
                "axis".into(),
                "session".into(),
                "list".into(),
                "--connection=mesh".into(),
            ]),
            Ok((
                vec![
                    "axis".into(),
                    "session".into(),
                    "list".into(),
                    "--connection".into(),
                    "mesh".into(),
                ],
                Some("mesh".into())
            ))
        );
        let (session, route) = super::extract_connection_args(&[
            "axis".into(),
            "--connection".into(),
            "mesh".into(),
            "session".into(),
            "inspect".into(),
            "work".into(),
        ])
        .unwrap();
        assert_eq!(route.as_deref(), Some("mesh"));
        assert_eq!(
            session
                .iter()
                .filter(|argument| argument.as_str() == "--connection")
                .count(),
            1
        );
        assert!(super::extract_connection_args(&[
            "axis".into(),
            "--connection".into(),
            "one".into(),
            "workspace".into(),
            "list".into(),
            "--connection=two".into(),
        ])
        .is_err());
    }

    #[test]
    fn parse_env_assignment_accepts_empty_values() {
        assert_eq!(
            super::parse_env_assignment("AXIS_ROLE=").unwrap(),
            ("AXIS_ROLE".to_string(), String::new())
        );
    }

    #[test]
    fn parse_env_assignment_requires_key_value_separator() {
        assert_eq!(
            super::parse_env_assignment("AXIS_ROLE").unwrap_err(),
            "env must use KEY=VALUE"
        );
    }

    #[test]
    fn top_level_agent_wait_rechecks_exact_status() {
        use crate::api::schema::AgentStatus;
        use crate::protocol::axis_link_v1::generated::ApiResultAgentStatus;

        assert!(super::pane_agent_status_satisfied(
            AgentStatus::Done,
            Some(ApiResultAgentStatus::Done as i32),
        ));
        assert!(!super::pane_agent_status_satisfied(
            AgentStatus::Idle,
            Some(ApiResultAgentStatus::Done as i32),
        ));
        assert!(!super::pane_agent_status_satisfied(
            AgentStatus::Working,
            None
        ));
    }

    #[test]
    fn wait_reconnects_only_after_transport_closure() {
        assert!(super::wait_connection_can_reconnect(
            &crate::api::client::ApiClientError::Closed
        ));
        assert!(super::wait_connection_can_reconnect(
            &crate::api::client::ApiClientError::Io(std::io::Error::from(
                std::io::ErrorKind::ConnectionReset
            ))
        ));
        assert!(!super::wait_connection_can_reconnect(
            &crate::api::client::ApiClientError::DeadlineExceeded
        ));
    }

    #[test]
    fn wait_gap_requires_domain_resync() {
        use crate::api::client::SubscriptionUpdate;
        use crate::protocol::axis_link_v1::generated::{Delta, Domain};

        let update = SubscriptionUpdate::Delta(Delta {
            domain: Domain::Panes as i32,
            revision: 5,
            ..Default::default()
        });
        assert_eq!(
            super::wait_update_action(&update, Domain::Panes, 3),
            super::WaitUpdateAction::Resync
        );
        assert_eq!(
            super::wait_update_action(&update, Domain::Panes, 4),
            super::WaitUpdateAction::Print
        );
    }

    #[test]
    fn typed_api_arguments_preserve_exact_authority() {
        use crate::protocol::axis_link_v1::generated::{
            api_operation_arguments, operation_arguments, ApiOperationAuthority,
            ApiRequestEmptyParams,
        };

        let arguments = super::api_operation_arguments_with_authority(
            api_operation_arguments::Value::SessionSnapshot(ApiRequestEmptyParams {}),
            Some(ApiOperationAuthority {
                pane_id: Some("pane-7".into()),
                ownership_generation: Some(42),
                ..Default::default()
            }),
        );
        let Some(operation_arguments::Value::Api(api)) = arguments.value else {
            panic!("expected typed API arguments");
        };
        let authority = api.authority.expect("authority");
        assert_eq!(authority.pane_id.as_deref(), Some("pane-7"));
        assert_eq!(authority.ownership_generation, Some(42));
    }

    #[test]
    fn operation_result_mismatch_is_rejected() {
        use crate::protocol::axis_link_v1::generated::{
            operation_result, EmptyResult, OperationResult, ResultCode,
        };

        let result = OperationResult {
            code: ResultCode::ResultOk as i32,
            value: Some(operation_result::Value::Empty(EmptyResult {})),
        };
        assert_eq!(
            super::api_result(&result).unwrap_err().to_string(),
            "operation returned a non-API result"
        );
    }
}
