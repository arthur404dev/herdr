pub(crate) fn exec_staged_client_platform(
    _executable: &std::path::Path,
    _args: &[std::ffi::OsString],
    _marker: &str,
) -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "automatic client restart after a protocol-changing handoff is unsupported on this platform; rerun the original axis command",
    )
}

pub(crate) fn launch_transient_update_platform(
    _args: &[std::ffi::OsString],
) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "fleet update from inside Axis is unsupported on this platform; detach and rerun the command",
    ))
}

#[cfg(test)]
mod update_tests {
    #[test]
    fn transient_fleet_update_is_actionably_unsupported() {
        let error = super::launch_transient_update_platform(&[]).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
        assert!(error.to_string().contains("detach and rerun"));
    }
}

pub(crate) fn replace_file(
    source: &std::path::Path,
    destination: &std::path::Path,
) -> std::io::Result<()> {
    std::fs::rename(source, destination)
}

use std::path::PathBuf;
use std::process::Command;

use super::{
    ClipboardImage, ForegroundJob, ManagedDaemonLaunch, ManagedDaemonOwner, PaneProcessRequest,
    PaneProcessSnapshot, PaneTcpListenerSnapshot, ServerShutdownSignal, Signal,
};

/// Unsupported platform stub.
pub fn raise_server_nofile_limit() {}

pub(crate) fn install_server_shutdown_handler(
    handler: impl Fn(ServerShutdownSignal) + Send + 'static,
) -> std::io::Result<()> {
    ctrlc::set_handler(move || {
        handler(ServerShutdownSignal {
            number: None,
            name: "CTRL_C",
            sender_pid: None,
            sender_uid: None,
        });
    })
    .map_err(std::io::Error::other)
}

pub(super) fn launch_managed_server_daemon_platform(
    _command: Command,
    _socket_path: &std::path::Path,
    _readiness: super::ManagedDaemonReadiness,
) -> std::io::Result<ManagedDaemonLaunch> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "managed server daemons are unsupported on this platform",
    ))
}

pub(super) fn attest_managed_server_child_platform(
    _owner: &ManagedDaemonOwner,
    _socket_path: &std::path::Path,
) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "managed server daemons are unsupported on this platform",
    ))
}

pub(crate) fn should_draw_host_cursor_by_default() -> bool {
    false
}

fn raw_command_argv(command: &str, flag: &str) -> Vec<std::ffi::OsString> {
    vec!["/bin/sh".into(), flag.into(), command.into()]
}

pub(crate) fn detached_custom_command_process_platform(command: &str) -> std::process::Command {
    let argv = raw_command_argv(command, "-lc");
    let mut command = std::process::Command::new(&argv[0]);
    command.args(&argv[1..]);
    command
}

pub(crate) fn pane_custom_command_pty_builder_platform(
    command: &str,
) -> portable_pty::CommandBuilder {
    portable_pty::CommandBuilder::from_argv(raw_command_argv(command, "-c"))
}

/// Unsupported platform stub.
pub(crate) fn scrollback_editor_argv(_path: &std::path::Path) -> std::io::Result<Vec<String>> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "opening scrollback in an editor is not supported on this platform",
    ))
}

/// Unsupported platform stub.
pub fn detach_server_daemon_command(_command: &mut Command) {}

/// Unsupported platform stub.
pub fn current_process_is_detached_server_daemon() -> bool {
    false
}

/// Unsupported platform stub.
pub fn foreground_job(_child_pid: u32) -> Option<ForegroundJob> {
    None
}

/// Unsupported platform stub.
pub fn foreground_group_leader_job(_process_group_id: u32) -> Option<ForegroundJob> {
    None
}

/// Unsupported platform stub.
pub fn foreground_process_group_id(_child_pid: u32) -> Option<u32> {
    None
}

/// Unsupported platform stub.
pub fn process_cwd(_pid: u32) -> Option<PathBuf> {
    None
}

/// Unsupported platform stub.
pub const fn tcp_listener_discovery_supported() -> bool {
    false
}

pub fn pane_tcp_listeners_batch(
    requests: &[PaneProcessRequest<'_>],
    _listener_limit: usize,
) -> Vec<PaneTcpListenerSnapshot> {
    super::unsupported_pane_tcp_listener_snapshots(requests.len())
}

/// Unsupported platform stub.
pub fn pane_processes_batch(requests: &[PaneProcessRequest<'_>]) -> Vec<PaneProcessSnapshot> {
    requests
        .iter()
        .map(|_| PaneProcessSnapshot {
            supported: false,
            complete: false,
            authoritative: false,
            processes: Vec::new(),
        })
        .collect()
}

/// Unsupported platform stub.
pub fn session_processes(_child_pid: u32) -> Vec<u32> {
    Vec::new()
}

/// Unsupported platform stub.
pub fn signal_processes(_pids: &[u32], _signal: Signal) {}

/// Unsupported platform stub.
pub fn process_exists(_pid: u32) -> bool {
    false
}

/// Unsupported platform stub.
pub fn write_clipboard(_bytes: &[u8]) -> bool {
    false
}

/// Unsupported platform stub.
pub fn read_clipboard_text() -> Option<String> {
    None
}

/// Unsupported platform stub.
pub fn open_url(_url: &str) -> std::io::Result<()> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "opening URLs is not supported on this platform",
    ))
}

/// Unsupported platform stub.
// Windows does not wire clipboard-image bridging into semantic input yet.
#[cfg_attr(windows, allow(dead_code))]
pub fn read_clipboard_image() -> Option<ClipboardImage> {
    None
}

/// Unsupported platform stub.
pub fn show_desktop_notification(_title: &str, _body: Option<&str>) -> std::io::Result<bool> {
    Ok(false)
}
