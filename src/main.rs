use std::io;

use crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture,
};
#[cfg(not(windows))]
use crossterm::event::{PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags};
use crossterm::execute;

pub(crate) const AXIS_ENV_VAR: &str = "AXIS_ENV";
pub(crate) const AXIS_ENV_VALUE: &str = "1";
const NESTED_AXIS_MESSAGES: [&str; 6] = [
    "inception detected. we need to go deeper... said no one ever.",
    "recursion is a pathway to many abilities some consider to be... unnatural.",
    "you were so preoccupied with whether you could, you didn't stop to think if you should. — dr. malcolm",
    "recursive axising is disabled. somewhere, a call stack breathes a sigh of relief.",
    "recursive descent denied. there is, in fact, such a thing as too much axis.",
    "recursion detected. base case not found. aborting.",
];

#[cfg(not(windows))]
fn push_keyboard_enhancement_flags() -> io::Result<()> {
    execute!(
        io::stdout(),
        PushKeyboardEnhancementFlags(crate::input::ime_compatible_keyboard_enhancement_flags())
    )
}

#[cfg(windows)]
fn push_keyboard_enhancement_flags() -> io::Result<()> {
    Ok(())
}

#[cfg(not(windows))]
fn pop_keyboard_enhancement_flags() -> io::Result<()> {
    execute!(io::stdout(), PopKeyboardEnhancementFlags)
}

#[cfg(windows)]
fn pop_keyboard_enhancement_flags() -> io::Result<()> {
    Ok(())
}

fn set_host_color_scheme_reports(enabled: bool) -> io::Result<()> {
    use std::io::Write;

    let sequence = if enabled {
        crate::terminal_theme::HOST_COLOR_SCHEME_REPORT_ENABLE_SEQUENCE
    } else {
        crate::terminal_theme::HOST_COLOR_SCHEME_REPORT_DISABLE_SEQUENCE
    };
    io::stdout().write_all(sequence.as_bytes())?;
    io::stdout().flush()
}

mod agent_resume;
mod api;
mod app;
mod attention;
mod bootstrap;
mod browser_url;
mod build_info;
mod cli;
mod client;
mod config;
mod connection;
mod control_plane;
pub mod control_plane_read;
mod detect;
mod events;
mod ghostty;
mod handoff_runtime;
mod host_query;
mod input;
mod integration;
mod ipc;
mod kitty_graphics;
mod layout;
mod logging;
mod pane;
mod persist;
mod platform;
mod plugin_command;
mod plugin_paths;
mod product_announcements;
pub mod protocol;
mod pty;
mod raw_input;
mod release_notes;
mod remote;
#[cfg(all(test, unix))]
mod remote_boundary_tests {
    use crate::remote::{BridgeRequest, TransportCapabilities, TransportError, TransportErrorKind};

    #[test]
    fn transport_types_are_usable_from_a_sibling_module() {
        let request = BridgeRequest {
            axis: "axis".into(),
            session: "default".into(),
            local_socket: "axis.sock".into(),
        };
        let capabilities = TransportCapabilities {
            long_lived_bridge: true,
            managed_keepalive: false,
            bootstrap: true,
            live_handoff: true,
        };
        let error = TransportError::new(TransportErrorKind::Unavailable, "unavailable");

        assert_eq!(request.axis, "axis");
        assert_eq!(request.session, "default");
        assert_eq!(request.local_socket, std::path::PathBuf::from("axis.sock"));
        assert!(capabilities.long_lived_bridge);
        assert!(!capabilities.managed_keepalive);
        assert_eq!(error.kind, TransportErrorKind::Unavailable);
    }
}
mod render_prof;
mod selection;
mod server;
mod session;
mod sound;
mod terminal;
mod terminal_modes;
mod terminal_notify;
mod terminal_theme;
mod ui;
mod update;
mod workspace;
mod workspace_discovery;
mod workspace_lifecycle;
mod worktree;

fn init_logging() {
    crate::logging::init_file_logging("axis.log");
}

const DEFAULT_CONFIG: &str = r##"# axis configuration
# Place this file at ~/.config/axis/config.toml

# Show first-run notification setup on startup.
# Missing also shows onboarding; set false after you've chosen.
# onboarding = true

[theme]
# Built-in themes: catppuccin, terminal, tokyo-night, dracula, nord,
#                  gruvbox, one-dark, solarized, kanagawa, rose-pine,
#                  vesper
# name = "catppuccin"

# Follow host terminal light/dark appearance and switch Axis UI themes.
# Existing manual behavior is unchanged unless this is true.
# auto_switch = false
# dark_name = "catppuccin"
# light_name = "catppuccin-latte"

# Override individual color tokens on top of the base theme.
# Accepts: hex (#rrggbb), named colors, rgb(r,g,b), or panel_bg = "reset"
# [theme.custom]
# panel_bg = "reset"
# accent = "#f5c2e7"
# red = "#ff6188"
# green = "#a6e3a1"

[terminal]
# Executable used for new interactive panes.
# Empty means $SHELL, then /bin/sh.
# default_shell = ""

# Startup mode for new interactive pane shells: "auto", "login", or "non_login".
# "auto" uses login shells on macOS and keeps the current behavior elsewhere.
# shell_mode = "auto"

# CWD policy for new panes, tabs, and workspaces when no explicit --cwd is provided.
# Use "follow" to inherit the source pane/workspace, "home" for $HOME,
# "current" for Axis's process directory, or a fixed path such as "~/Projects".
# new_cwd = "follow"

[update]
# Update channel used by background version checks and `axis update`.
# Use "stable" for normal releases or "preview" for opt-in preview builds.
# channel = "stable"

# Check axis.dev for new Axis versions in the background.
# version_check = true

# Check axis.dev for remote agent-detection manifest updates in the background.
# manifest_check = true

[keys]
# Prefix key to enter prefix mode (default: "ctrl+b")
# Examples: "ctrl+b", "f12", "esc", "-"
# Action bindings use explicit syntax: "prefix+n" requires the prefix;
# "ctrl+alt+n" is a direct terminal-mode shortcut.
# Accepted key syntax: plain keys, ctrl/shift/alt/cmd/super modifiers, and special keys like enter/tab/esc/left/right/up/down.
# Named punctuation such as minus, comma, ampersand, plus, and backtick is also accepted.
# Most reliable direct bindings are ctrl+letter, function keys, and explicit modified chords.
# alt+..., cmd/super, and punctuation-with-modifiers may depend on your terminal/tmux setup.
# prefix = "ctrl+b"

# Prefix-mode actions
# help = "prefix+?"
# settings = "prefix+shift+s"
# detach = "prefix+q"
# reload_config = "prefix+shift+r"
# open_notification_target = "prefix+o"
# workspace_picker = "prefix+w"
# goto = "prefix+g"
# new_workspace = "prefix+shift+n"
# new_worktree = "prefix+shift+g"
# open_worktree = ""    # optional, unset by default
# remove_worktree = ""  # optional, unset by default; opens confirmation
# rename_workspace = "prefix+shift+w"
# close_workspace = "prefix+shift+d"
# previous_workspace = "" # optional, unset by default
# next_workspace = ""     # optional, unset by default
# previous_agent = ""     # optional, unset by default
# next_agent = ""         # optional, unset by default
# focus_agent = ""        # optional indexed binding, e.g. "prefix+alt+1..9"
# remote_image_paste = "ctrl+v" # only active in axis --remote; empty disables raw-key image paste
# new_tab = "prefix+c"
# rename_tab = "prefix+shift+t"
# previous_tab = "prefix+shift+left"
# next_tab = "prefix+n"
# switch_tab = "prefix+1..9"
# switch_workspace = ""   # optional indexed binding, e.g. "prefix+shift+1..9"
# close_tab = "prefix+shift+x"
# rename_pane = "prefix+shift+p"
# edit_scrollback = "prefix+e"
# focus_pane_left = "prefix+h"
# focus_pane_down = "prefix+j"
# focus_pane_up = "prefix+k"
# focus_pane_right = "prefix+l"
# cycle_pane_next = "prefix+tab"
# cycle_pane_previous = "prefix+shift+tab"
# last_pane = ""          # optional, unset by default; bind e.g. "prefix+tab" for global back-and-forth
# split_vertical = "prefix+v"
# split_horizontal = "prefix+minus"
# close_pane = "prefix+x"
# zoom = "prefix+z"       # legacy alias: fullscreen
# resize_mode = "prefix+r"
# toggle_sidebar = "prefix+b"

# Navigate-mode movement. These local shortcuts win while navigate mode is open.
# They are independent from focus_pane_*. Do not include prefix+, esc, enter, tab, or 1..9 here.
# navigate_workspace_up = "up"
# navigate_workspace_down = "down"
# navigate_pane_left = "h"      # left arrow always focuses the pane to the left
# navigate_pane_down = "j"
# navigate_pane_up = "k"
# navigate_pane_right = "l"     # right arrow always focuses the pane to the right

# Custom commands use the same binding syntax.
# type = "shell" runs detached in the background.
# type = "pane" opens a temporary pane and closes it when the command exits.
# On Windows, command strings run through cmd.exe /d /c.
# [[keys.command]]
# key = "prefix+alt+g"
# type = "pane"
# command = "lazygit"

# Open the command palette with an exact initial query. Values accept one key or a list.
# [keys.command_palette]
# "" = "prefix+f"
# ":" = "prefix+s"

# Legacy indexed shortcut config is still parsed for compatibility.
# Prefer switch_tab, switch_workspace, and focus_agent for new configs.
# [keys.indexed]
# tabs = ""       # e.g. "ctrl" makes ctrl+1..9 switch tabs directly
# workspaces = "" # e.g. "ctrl+shift" makes ctrl+shift+1..9 switch workspaces directly
# agents = ""     # e.g. "alt" makes alt+1..9 focus agent rows directly

# [worktrees]
# directory = "~/.axis/worktrees"

[ui]
preset = "workbench"

# Sidebar width (auto-scaled based on workspace names, this sets the default)
# sidebar_width = 26

# Minimum sidebar width when expanded (columns)
# sidebar_min_width = 18

# Maximum sidebar width when expanded (columns)
# sidebar_max_width = 36

# Collapsed sidebar presentation: "compact" keeps the narrow status rail, "hidden" uses zero width.
# sidebar_collapsed_mode = "compact"

# Terminal width at or below which Axis uses the mobile single-column layout.
# Increase this for foldables, tablets, or wide phone terminals.
# mobile_width_threshold = 64

# Capture mouse input for Axis's mouse UI.
# Set false to let the terminal handle normal clicks, such as Cmd-clicking URLs.
# Pane apps like lazygit and btop can still receive mouse when they request it.
# mouse_capture = true

# Host cursor policy: "auto", "native", or "drawn".
# "auto" draws Axis's own cursor on native Windows builds and WSL to avoid ConPTY cursor flicker, and uses the native terminal cursor elsewhere.
# "native" always uses the outer terminal cursor. "drawn" always draws Axis's cursor as terminal cell content.
# host_cursor = "auto"

# Optional modifier that forwards right-click hold/drag gestures to pane apps instead of opening Axis's pane menu.
# Empty/off disables this. Shift is intentionally unsupported because terminals commonly reserve Shift+mouse.
# right_click_passthrough_modifier = ""

# Force a full redraw when the outer terminal regains focus.
# Set false to reduce visible flashing when switching back to Axis.
# Trade-off: rare host terminal surface corruption may persist until the next full redraw.
# redraw_on_focus_gained = true

# Pane scrollback lines to scroll per mouse wheel notch.
# mouse_scroll_lines = 3

# Ask for confirmation before closing a workspace
# confirm_close = true

# Ask for a tab name before creating a new tab.
# Set false to create tabs immediately with generated names.
# prompt_new_tab_name = true

# Draw borders around split panes.
# pane_borders = true

# Keep split panes visually separated instead of sharing divider borders.
# pane_gaps = true

# Show detected/reported agent labels in split pane borders when no manual pane name is set.
# show_agent_labels_on_pane_borders = false

# Hide the tab row when a workspace has exactly one tab.
# New tabs can still be created with the configured keybinding.
# hide_tab_bar_when_single_tab = false

# Legacy alias for ui.components.attention.sort.
# "workspaces" is accepted as an alias for "spaces".
# agent_panel_sort = "priority"

# Accent color for highlights, borders, and navigation UI.
# Accepts: hex (#89b4fa), named colors (cyan, blue, magenta), or rgb(r,g,b)
# accent = "cyan"

# Group priority for the All command-palette search. Every group must appear exactly once.
# [ui.command_palette]
# search_order = ["workspaces", "live_activity", "sessions", "connections", "commands", "axis"]

[ui.top_bar]
enabled = true
components = ["tabs"]

[ui.bottom_bar]
enabled = true
components = ["pane_status"]

[ui.left_sidebar]
enabled = true
components = ["workspaces", "attention"]
sizing = "adaptive"
primary_max_percent = 50

[ui.right_sidebar]
# Right sidebar rendering is scaffolded but has no content yet.
enabled = false
components = []

[ui.components.workspaces]
title = "workspaces"
# detailed shows the git branch below each workspace; compact uses one row.
density = "detailed"

[ui.components.attention]
title = "attention"
# detailed shows source and wrapped message on separate lines; compact uses source | message.
density = "compact"
sort = "priority"

# Optional combined workspace and attention view. Enable with
# [ui.left_sidebar] components = ["explorer"]
[ui.components.explorer]
title = "EXPLORER"

# Background notification popup delivery
[ui.toast]
# off = disable pop-up notifications
# axis = show in-app toasts
# terminal = ask the outer terminal to show a desktop notification
# system = ask the OS notification service directly
# delivery = "off"
# delay_seconds = 1

[ui.toast.axis]
# position = "bottom-right"

[ui.toast.clipboard]
# enabled = true
# position = "bottom-center"

# Play sounds when agents change state in background workspaces
[ui.sound]
# enabled = true
# Optional custom mp3 sound files. Relative paths are resolved from this config file's directory.
# path = "sounds/notification.mp3"   # one mp3 file for all sound notifications
# done_path = "sounds/done.mp3"      # overrides only finished notifications
# request_path = "sounds/request.mp3" # overrides only needs-attention notifications

# Per-agent overrides: default | on | off
# By default, droid is muted.
# [ui.sound.agents]
# droid = "off"

[session]
# Restore saved workspaces, tabs, panes, layout, and focus when a stopped Axis
# session starts again. Set false to start fresh after every server stop.
# restore_on_start = true
# Resume supported AI-agent panes into their native conversation sessions after
# a Axis server restart. Requires official integrations that report session refs.
# resume_agents_on_restore = true

# Durable host-local sessions are always shown in prefix+s, even while stopped.
# [sessions.tao]
# root = "~/Workspace/work/tao"
#
# Optional per-session replacement for [discovery.workspaces].
# [sessions.tao.workspaces]
# roots = [".", "./tools"]
# max_depth = 3

[discovery.sessions]
# Immediate children of these host-local roots become prefix+s candidates.
roots = []
max_depth = 1

[discovery.workspaces]
# Relative roots resolve inside the active session root and may not escape it.
roots = ["."]
max_depth = 4

[remote]
# Whether axis manages the ssh config used for `axis --remote`.
# When true (default), axis runs remote ssh through a generated config that
# includes your ~/.ssh/config first and adds ServerAliveInterval/
# ServerAliveCountMax as fallbacks (so any keepalive values you set yourself
# still win) to survive idle network/NAT timeouts. Axis also uses a private
# per-attach OpenSSH control socket to reuse the first authenticated connection.
# Set false to run plain ssh against your ssh config unchanged — this does not
# force keepalive or multiplexing off, it only stops axis from adding its own.
# manage_ssh_config = true

# Development builds require this remote connection for no-argument launch.
# [development]
# default_connection = "dev"
# default_session = "default"

# Named connection catalog. No hosts are configured by default.
# [connections.local]
# type = "local"
# default_session = "default"
#
# [connections.dev]
# type = "remote"
# transport = "openssh" # or "netbird"
# target = "user@example-host"
# default_session = "default"

# Optional aggregate limits for each Axis-owned workspace process group.
# Supported on Linux with delegated systemd user cgroup v2; disabled elsewhere.
[resources]
# enabled = false
# memory_high = 1073741824 # bytes
# memory_max = 2147483648  # bytes; must be >= memory_high
# cpu_quota = 200          # percent, 1..10000
# tasks_max = 512
# idle_timeout = 86400 # seconds before warning
# grace = 3600         # warning seconds before collection
# pinning = false      # pin all workspaces against automatic collection

[experimental]
# Allow launching axis from inside a axis-managed pane.
# allow_nested = false
# Experimental local Kitty graphics rendering for attached clients.
# Requires a Kitty graphics-compatible outer terminal.
# kitty_graphics = false
# Save recent pane screen history across full server restarts.
pane_history = false
# While prefix mode is active, temporarily switch the macOS host input
# source to an ASCII-capable keyboard layout so prefix commands register
# even when a CJK IME is active, then restore the previous input source
# when prefix mode exits. macOS only; best-effort. Default: false.
# switch_ascii_input_source_in_prefix = false
# Expose the focused pane's cursor to the outer terminal so macOS input
# methods keep tracking the candidate window when TUIs paint their own
# cursor (Claude Code, pi, codex). Trade-off: extra cursor visible for
# apps that hide it without painting a replacement (vim normal mode, etc.).
# reveal_hidden_cursor_for_cjk_ime = false
# Optional allow-list: only reveal for focused panes whose detected agent
# matches one of these names. Empty means apply to any focused pane.
# If the list contains no valid names, the reveal does not apply.
# Accepted: pi, claude, codex, gemini, cursor, devin, cline, opencode,
# copilot, kimi, kiro, droid, amp, grok, hermes, kilo, qodercli, qoder.
# cjk_ime_agents = []
# Cursor shape rendered when reveal_hidden_cursor_for_cjk_ime is true.
# Values: block, steady_block (default), underline, steady_underline, bar, steady_bar.
# cjk_ime_cursor_shape = "steady_block"

[advanced]
# Maximum scrollback buffer size in bytes retained per pane terminal.
# Matches Ghostty's default scrollback-limit behavior.
# scrollback_limit_bytes = 10000000
"##;

fn should_block_nested(config: &config::Config) -> bool {
    should_block_nested_for_env(config, std::env::var(AXIS_ENV_VAR).ok().as_deref())
}

fn should_block_nested_for_env(config: &config::Config, axis_env: Option<&str>) -> bool {
    !config.experimental.allow_nested && axis_env == Some(AXIS_ENV_VALUE)
}

fn random_nested_message() -> &'static str {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos() as usize)
        .unwrap_or(0);
    let index = (nanos ^ (std::process::id() as usize)) % NESTED_AXIS_MESSAGES.len();
    NESTED_AXIS_MESSAGES[index]
}

fn exit_if_nested_disabled(config: &config::Config) {
    if should_block_nested(config) {
        eprintln!("\x1b[1merror:\x1b[0m nested axis is disabled by default.");
        eprintln!("see configuration if you want to enable it.");
        eprintln!();
        eprintln!("\x1b[2m\"{}\"\x1b[0m", random_nested_message());
        std::process::exit(1);
    }
}

fn has_invalid_development_config(invalid_sections: &[String], development_mode: bool) -> bool {
    development_mode
        && invalid_sections
            .iter()
            .any(|section| section == "development")
}

fn development_default_connection(
    config: &config::Config,
    no_arguments: bool,
    development_mode: bool,
    socket_override: bool,
) -> Result<Option<(&str, Option<&str>)>, &'static str> {
    if !no_arguments || !development_mode || socket_override {
        return Ok(None);
    }

    let connection = config
        .development
        .default_connection
        .as_deref()
        .ok_or("development.default_connection must name a configured remote connection")?;
    if !matches!(
        config.connections.get(connection),
        Some(control_plane::ConnectionConfig::Remote { .. })
    ) {
        return Err("development.default_connection must name a configured remote connection");
    }

    Ok(Some((
        connection,
        config.development.default_session.as_deref(),
    )))
}

fn main() -> io::Result<()> {
    let raw_os_args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let raw_args = raw_os_args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    let raw_no_arguments = raw_args.len() == 1;
    if let Some(code) = bootstrap::maybe_run(&raw_args)? {
        std::process::exit(code);
    }
    let args = match session::configure_from_args(&raw_args) {
        Ok(args) => args,
        Err(err) => {
            eprintln!("error: {err}");
            eprintln!("run 'axis --help' for usage");
            std::process::exit(2);
        }
    };
    bootstrap::parse_owned_marker(&args)?;
    bootstrap::launch_active_if_needed(&raw_os_args)?;
    if let Some(code) = cli::maybe_run_browser_opener(&raw_args)? {
        std::process::exit(code);
    }
    let (args, remote_launch) = match remote::extract_remote_args(&args) {
        Ok(parsed) => parsed,
        Err(err) => {
            eprintln!("error: {err}");
            eprintln!("run 'axis --help' for usage");
            std::process::exit(2);
        }
    };
    let (args, configured_connection) = match cli::extract_connection_args(&args) {
        Ok(parsed) => parsed,
        Err(err) => {
            eprintln!("error: {err}");
            eprintln!("run 'axis --help' for usage");
            std::process::exit(2);
        }
    };
    if remote_launch.is_some() && configured_connection.is_some() {
        eprintln!("error: --connection cannot be combined with --remote");
        eprintln!("run 'axis --help' for usage");
        std::process::exit(2);
    }
    let configured_route = configured_connection
        .as_ref()
        .map(|connection| api::client::ApiRoute {
            connection: connection.clone(),
            session: session::active_name(),
        });

    if remote_launch.is_some()
        && args.get(1).is_some()
        && !args.iter().any(|a| {
            matches!(
                a.as_str(),
                "--help" | "-h" | "--version" | "-V" | "--default-config"
            )
        })
    {
        eprintln!("error: --remote can only be used with the default launch command");
        eprintln!("run 'axis --help' for usage");
        std::process::exit(2);
    }

    let cli_outcome = {
        let _route = api::client::install_route(configured_route);
        cli::maybe_run(&args)?
    };
    if let cli::CommandOutcome::Handled(code) = cli_outcome {
        std::process::exit(code);
    }

    // Subcommands and flags (no TUI, no logging needed)
    if args.get(1).map(|s| s.as_str()) == Some("remote-client-bridge") {
        return remote::run_remote_client_bridge(&args[2..]);
    }

    if args.get(1).map(|s| s.as_str()) == Some("server") {
        return server::headless::run_server();
    }

    // Hidden client mode: connect to an existing server's Axis Link endpoint.
    if args.get(1).map(|s| s.as_str()) == Some("client") {
        let loaded_config = config::Config::load();
        exit_if_nested_disabled(&loaded_config.config);
        return client::run_client(client::ClientLaunchContext::capture()?);
    }

    if args.get(1).map(|s| s.as_str()) == Some("update") {
        let options = match update::parse_self_update_args(&args[2..]) {
            Ok(options) => options,
            Err(err) if err.starts_with("usage:") => {
                eprintln!("{err}");
                std::process::exit(0);
            }
            Err(err) => {
                eprintln!("{err}");
                eprintln!("{}", update::UPDATE_USAGE);
                std::process::exit(2);
            }
        };
        match update::self_update(options) {
            Ok(_) => return Ok(()),
            Err(e) => {
                if e.starts_with("self-update is disabled") {
                    eprintln!("{e}");
                } else {
                    eprintln!("update failed: {e}");
                }
                std::process::exit(1);
            }
        }
    }

    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("axis — terminal workspace manager for AI coding agents");
        println!();
        println!("Usage: axis [options]");
        println!("       axis --connection <name> --session <name> <command>");
        println!("       axis --session <name> [options]");
        println!("       axis --remote <ssh-target> [--session <name>]");
        println!("       axis session attach <name>");
        println!("       axis completion zsh");
        println!("       axis update");
        println!("       axis channel set <stable|preview>");
        println!("       axis server stop");
        println!("       axis server reload-config");
        println!("       axis api <subcommand> ...");
        println!("       axis completion <shell>");
        println!("       axis config <subcommand> ...");
        println!("       axis connection <subcommand> ...");
        println!("       axis link <subcommand> ...");
        println!("       axis channel <subcommand> ...");
        println!("       axis workspace <subcommand> ...");
        println!("       axis worktree <subcommand> ...");
        println!("       axis tab <subcommand> ...");
        println!("       axis notification <subcommand> ...");
        println!("       axis attention <subcommand> ...");
        println!("       axis browser open <url>");
        println!("       axis agent <subcommand> ...");
        println!("       axis pane <subcommand> ...");
        println!("       axis wait <subcommand> ...");
        println!("       axis session <subcommand> ...");
        println!("       axis integration <subcommand> ...");
        println!();
        println!("Common commands:");
        for (command, description) in [
            ("axis", "Launch or attach to the persistent session"),
            (
                "axis status [server|client]",
                "Show local client and running server status",
            ),
            ("axis update", "Download and install the latest version"),
            ("axis completion zsh", "Generate shell completions for zsh"),
            (
                "axis server stop",
                "Stop the running server through Axis Link",
            ),
            (
                "axis channel set <stable|preview>",
                "Choose the stable or preview update channel",
            ),
            (
                "axis server reload-config",
                "Reload config.toml in the running server",
            ),
            (
                "axis config reset-keys",
                "Back up config.toml and remove custom keybindings",
            ),
            (
                "axis connection <subcommand>",
                "List, check, and attach to configured hosts",
            ),
            (
                "axis link <subcommand>",
                "Inspect the selected Axis Link connection",
            ),
            (
                "axis channel <subcommand>",
                "Manage the stable or preview update channel",
            ),
            (
                "axis api <subcommand>",
                "Inspect Axis Link metadata and live runtime state",
            ),
            (
                "axis workspace <subcommand>",
                "Workspace helpers over Axis Link",
            ),
            (
                "axis worktree <subcommand>",
                "Git worktree helpers over Axis Link",
            ),
            ("axis tab <subcommand>", "Tab helpers over Axis Link"),
            (
                "axis notification <subcommand>",
                "Notification helpers over Axis Link",
            ),
            (
                "axis attention <subcommand>",
                "Manage explicit runtime attention items",
            ),
            (
                "axis agent <subcommand>",
                "Agent/terminal helpers over Axis Link",
            ),
            (
                "axis pane <subcommand>",
                "Pane control helpers over Axis Link",
            ),
            (
                "axis wait <subcommand>",
                "Blocking wait helpers over Axis Link",
            ),
            (
                "axis session <subcommand>",
                "Manage named persistent sessions",
            ),
            (
                "axis integration <subcommand>",
                "Manage built-in agent integrations",
            ),
        ] {
            println!("  {command:<32} {description}");
        }
        println!();
        println!("Advanced commands:");
        println!("  {:<32} Run as headless server", "axis server");
        println!();
        println!("Options:");
        println!("  --no-session        Run monolithically (no server/client, escape hatch)");
        println!("  --connection <name> Use a configured local or remote connection");
        println!("  --session <name>    Use or create a named persistent session");
        println!("  --remote <target>   Attach through SSH to a remote Axis server");
        println!("  --remote-keybindings <local|server>");
        println!("                      Keybindings for --remote app attach (default: local)");
        println!("  --handoff           Opt into live handoff for remote attach");
        println!("  --no-port-map-loopback");
        println!("                      Disable remote loopback port mapping");
        println!("  --default-config    Print default configuration and exit");
        println!("  --version, -V       Print version and exit");
        println!("  --help, -h          Show this help");
        println!();
        println!("Config: {}", config::config_path().display());
        println!("Logs:   {}", logging::help_log_paths_summary());
        println!("Env:    AXIS_CONFIG_PATH overrides config file path");
        println!("Home:   https://axis.dev");
        return Ok(());
    }

    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("axis {}", crate::build_info::version());
        return Ok(());
    }

    if args.iter().any(|a| a == "--default-config") {
        print!("{DEFAULT_CONFIG}");
        return Ok(());
    }

    // Reject unknown flags
    let known_flags = [
        "--no-session",
        "--session",
        "--remote",
        "--remote-keybindings",
        "--no-port-map-loopback",
        "--version",
        "-V",
        "--default-config",
        "--help",
        "-h",
    ];
    for arg in &args[1..] {
        let arg_name = arg.split_once('=').map(|(name, _)| name).unwrap_or(arg);
        if arg.starts_with('-') && !known_flags.contains(&arg_name) {
            eprintln!("unknown option: {arg}");
            eprintln!("run 'axis --help' for usage");
            std::process::exit(1);
        }
        if !arg.starts_with('-')
            && ![
                "server",
                "client",
                "remote-client-bridge",
                "update",
                "status",
                "config",
                "connection",
                "channel",
                "workspace",
                "worktree",
                "pane",
                "wait",
                "session",
                "integration",
            ]
            .contains(&arg.as_str())
        {
            eprintln!("unknown command: {arg}");
            eprintln!("run 'axis --help' for usage");
            std::process::exit(1);
        }
    }

    if let Some(remote_launch) = remote_launch {
        let remote_target = remote_launch.target.clone();
        if let Err(err) = remote::run_remote(remote_launch) {
            eprintln!("error: {err}");
            remote::print_remote_error_hint(&err, &remote_target);
            std::process::exit(1);
        }
        return Ok(());
    }

    let loaded_config = config::Config::load();
    exit_if_nested_disabled(&loaded_config.config);
    let development_mode = config::is_development_mode();
    if has_invalid_development_config(&loaded_config.invalid_sections, development_mode) {
        eprintln!("axis-dev: invalid [development] config");
        std::process::exit(1);
    }

    if args.len() == 1 {
        if let Some(connection) = configured_connection.as_deref() {
            let service = match connection::ConnectionService::from_config(&loaded_config.config) {
                Ok(service) => service,
                Err(error) => {
                    eprintln!("axis: {}", error.message);
                    std::process::exit(1);
                }
            };
            if let Err(error) = service.attach(connection, session::active_name().as_deref()) {
                eprintln!("axis: {}", error.message);
                std::process::exit(1);
            }
            return Ok(());
        }
    }

    match development_default_connection(
        &loaded_config.config,
        raw_no_arguments,
        development_mode,
        std::env::var_os(api::SOCKET_PATH_ENV_VAR).is_some(),
    ) {
        Ok(Some((connection, session))) => {
            let service = match connection::ConnectionService::from_config(&loaded_config.config) {
                Ok(service) => service,
                Err(error) => {
                    eprintln!("axis-dev: {}", error.message);
                    std::process::exit(1);
                }
            };
            if let Err(error) = service.attach(connection, session) {
                eprintln!("axis-dev: {}", error.message);
                std::process::exit(1);
            }
            return Ok(());
        }
        Ok(None) => {}
        Err(error) => {
            eprintln!("axis-dev: {error}");
            std::process::exit(1);
        }
    }

    let no_session = args.iter().any(|a| a == "--no-session");

    // Auto-detect launch: when --no-session is NOT set, use server/client mode.
    // Check if a server is running, spawn one if needed, then attach as client.
    if !no_session {
        if let Err(err) = server::autodetect::auto_detect_launch() {
            eprintln!("axis: {err}");
            std::process::exit(1);
        }
        return Ok(());
    }

    // --- Monolithic mode (--no-session escape hatch) ---
    // This is the pre-mission single-process behavior.

    init_logging();

    // Monolithic mode has no public command endpoint. Automation is served only by the
    // canonical Axis Link endpoint in server mode.
    let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
    let event_hub = api::EventHub::default();

    let modify_other_keys_mode = crate::input::host_modify_other_keys_mode();

    let original_hook = std::panic::take_hook();
    let panic_resets_modify_other_keys = modify_other_keys_mode.is_some();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!("PANIC: {info}");
        if panic_resets_modify_other_keys {
            let _ = std::io::Write::write_all(&mut io::stdout(), b"\x1b[>4;0m");
        }
        if crate::kitty_graphics::is_enabled() {
            let _ = crate::kitty_graphics::clear_all_host_graphics();
        }
        let _ = execute!(
            io::stdout(),
            DisableFocusChange,
            DisableBracketedPaste,
            DisableMouseCapture
        );
        let _ = crate::terminal_modes::clear_host_mouse_reporting(&mut io::stdout());
        let _ = set_host_color_scheme_reports(false);
        let _ = pop_keyboard_enhancement_flags();
        ratatui::restore();
        original_hook(info);
    }));

    let config = &loaded_config.config;
    let config_diagnostic = config::config_diagnostic_summary(&loaded_config.diagnostics);
    logging::startup("app");

    // Background update check (non-blocking, best-effort)
    // Only checks for newer versions and notifies the TUI.
    // Skipped in --no-session mode (testing).

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("failed to create tokio runtime");

    let result = rt.block_on(async {
        let mut terminal = ratatui::init();
        crate::terminal_modes::clear_host_mouse_reporting(&mut io::stdout())?;
        if config.ui.mouse_capture {
            execute!(io::stdout(), EnableMouseCapture)?;
        } else {
            execute!(io::stdout(), DisableMouseCapture)?;
        }
        execute!(io::stdout(), EnableBracketedPaste, EnableFocusChange)?;
        set_host_color_scheme_reports(true)?;
        push_keyboard_enhancement_flags()?;

        // Some hosts do not honor Kitty keyboard enhancement pushes for
        // Shift+Enter. Enable xterm modifyOtherKeys only on hosts where we
        // know it is needed and parseable, so modified Enter stays distinct.
        if let Some(mode) = modify_other_keys_mode {
            use std::io::Write;
            std::io::stdout().write_all(mode.set_sequence())?;
            std::io::stdout().flush()?;
        }

        let mut app = app::App::new(
            config,
            true, // no_session — monolithic mode never saves/restores sessions
            config_diagnostic,
            api_rx,
            event_hub,
        );
        let result = app.run(&mut terminal).await;

        // Reset modifyOtherKeys if we enabled it.
        if modify_other_keys_mode.is_some() {
            use std::io::Write;
            std::io::stdout().write_all(b"\x1b[>4;0m")?;
            std::io::stdout().flush()?;
        }

        if crate::kitty_graphics::is_enabled() {
            crate::kitty_graphics::clear_all_host_graphics()?;
        }
        pop_keyboard_enhancement_flags()?;
        execute!(
            io::stdout(),
            DisableFocusChange,
            DisableBracketedPaste,
            DisableMouseCapture
        )?;
        crate::terminal_modes::clear_host_mouse_reporting(&mut io::stdout())?;
        set_host_color_scheme_reports(false)?;
        ratatui::restore();

        // Drop app (and all workspaces/panes) before runtime shuts down
        drop(app);

        result
    });

    // Shut down runtime immediately — kills lingering PTY reader/writer tasks
    rt.shutdown_timeout(std::time::Duration::from_millis(100));

    logging::shutdown("app");
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axis_dev_no_arguments_selects_configured_remote_connection() {
        let config: config::Config = toml::from_str(
            "[development]\ndefault_connection = \"dev\"\ndefault_session = \"work\"\n\
             [connections.dev]\ntype = \"remote\"\ntransport = \"openssh\"\ntarget = \"dev.example\"\n",
        )
        .unwrap();

        assert_eq!(
            development_default_connection(&config, true, true, false),
            Ok(Some(("dev", Some("work"))))
        );
    }

    #[test]
    fn axis_dev_no_arguments_rejects_absent_local_or_unknown_default_connection() {
        for content in [
            "",
            "[development]\ndefault_connection = \"local\"\n[connections.local]\ntype = \"local\"\n",
            "[development]\ndefault_connection = \"missing\"\n",
        ] {
            let config: config::Config = toml::from_str(content).unwrap();
            assert_eq!(
                development_default_connection(&config, true, true, false),
                Err("development.default_connection must name a configured remote connection")
            );
        }
    }

    #[test]
    fn axis_dev_raw_options_do_not_select_development_defaults() {
        let config: config::Config = toml::from_str(
            "[development]\ndefault_connection = \"dev\"\n\
             [connections.dev]\ntype = \"remote\"\ntransport = \"openssh\"\ntarget = \"dev.example\"\n",
        )
        .unwrap();

        for raw_args in [
            vec!["axis-dev", "--remote", "host"],
            vec!["axis-dev", "--session", "name"],
        ] {
            assert_eq!(
                development_default_connection(&config, raw_args.len() == 1, true, false),
                Ok(None)
            );
        }
    }

    #[test]
    fn axis_dev_invalid_development_config_rejects_socket_override() {
        let _guard = config::test_config_env_lock().lock().unwrap();
        let path = std::env::temp_dir().join(format!(
            "axis-dev-invalid-development-socket-{}.toml",
            std::process::id()
        ));
        std::fs::write(&path, "[development]\ndefault_conection = \"dev\"\n").unwrap();
        std::env::set_var(config::CONFIG_PATH_ENV_VAR, &path);
        std::env::set_var(api::SOCKET_PATH_ENV_VAR, "socket-override");

        let loaded_config = config::Config::load();

        std::env::remove_var(api::SOCKET_PATH_ENV_VAR);
        std::env::remove_var(config::CONFIG_PATH_ENV_VAR);
        let _ = std::fs::remove_file(path);
        assert!(has_invalid_development_config(
            &loaded_config.invalid_sections,
            true
        ));
        assert_eq!(
            development_default_connection(&loaded_config.config, true, true, true),
            Ok(None)
        );
    }

    #[test]
    fn axis_dev_stable_and_socket_override_keep_existing_launch_behavior() {
        let config = config::Config::default();

        assert_eq!(
            development_default_connection(&config, false, true, false),
            Ok(None)
        );
        assert_eq!(
            development_default_connection(&config, true, false, false),
            Ok(None)
        );
        assert_eq!(
            development_default_connection(&config, true, true, true),
            Ok(None)
        );
    }

    #[test]
    fn axis_dev_build_script_publishes_axis_dev_artifact() {
        let script = include_str!("../scripts/dev-build.sh");
        assert!(script.contains("$output_dir/axis-dev"));
        assert!(!script.contains("$output_dir/axis\""));
    }

    #[test]
    fn default_config_prints_full_resolved_workbench_shape() {
        let parsed: config::Config = toml::from_str(DEFAULT_CONFIG).unwrap();

        assert!(DEFAULT_CONFIG.contains("preset = \"workbench\""));
        assert!(DEFAULT_CONFIG.contains("components = [\"workspaces\", \"attention\"]"));
        assert!(DEFAULT_CONFIG.contains("sizing = \"adaptive\""));
        assert!(DEFAULT_CONFIG.contains("primary_max_percent = 50"));
        assert!(DEFAULT_CONFIG.contains("[ui.components.workspaces]"));
        assert!(DEFAULT_CONFIG.contains("[ui.components.attention]"));
        assert!(DEFAULT_CONFIG.contains("# [keys.command_palette]"));
        assert!(DEFAULT_CONFIG.contains("# \"\" = \"prefix+f\""));
        assert!(DEFAULT_CONFIG.contains("# \":\" = \"prefix+s\""));
        assert!(DEFAULT_CONFIG.contains("# previous_tab = \"prefix+shift+left\""));
        let default = config::Config::default();
        assert_eq!(parsed.ui.preset, config::UiPreset::Workbench);
        assert_eq!(parsed.ui.top_bar, default.ui.top_bar);
        assert_eq!(parsed.ui.bottom_bar, default.ui.bottom_bar);
        assert_eq!(parsed.ui.left_sidebar, default.ui.left_sidebar);
        assert_eq!(parsed.ui.right_sidebar, default.ui.right_sidebar);
        assert_eq!(parsed.ui.components, default.ui.components);
    }

    #[test]
    fn default_config_keeps_nested_palette_and_later_ui_scalars_separate() {
        let enabled = DEFAULT_CONFIG
            .replace("# [ui.command_palette]", "[ui.command_palette]")
            .replace(
                "# search_order = [\"workspaces\", \"live_activity\", \"sessions\", \"connections\", \"commands\", \"axis\"]",
                "search_order = [\"axis\", \"commands\", \"connections\", \"sessions\", \"live_activity\", \"workspaces\"]",
            )
            .replace("# mouse_capture = true", "mouse_capture = false");
        let parsed: config::Config = toml::from_str(&enabled).unwrap();

        assert_eq!(
            parsed.ui.command_palette.search_order[0],
            config::CommandPaletteSearchGroup::Axis
        );
        assert!(!parsed.ui.mouse_capture);
    }

    #[test]
    fn nested_axis_blocks_when_env_is_set() {
        let config = config::Config::default();
        assert!(should_block_nested_for_env(&config, Some(AXIS_ENV_VALUE)));
    }

    #[test]
    fn nested_axis_does_not_block_when_allowed() {
        let config: config::Config =
            toml::from_str("[experimental]\nallow_nested = true\n").unwrap();
        assert!(!should_block_nested_for_env(&config, Some(AXIS_ENV_VALUE)));
    }

    #[test]
    fn nested_axis_does_not_block_without_env() {
        let config = config::Config::default();
        assert!(!should_block_nested_for_env(&config, None));
    }

    #[test]
    fn random_nested_message_comes_from_known_set() {
        let message = random_nested_message();
        assert!(NESTED_AXIS_MESSAGES.contains(&message));
    }

    #[test]
    fn nested_message_strings_no_longer_repeat_axis_prefix() {
        assert!(NESTED_AXIS_MESSAGES
            .iter()
            .all(|message| !message.starts_with("axis:")));
    }
}
