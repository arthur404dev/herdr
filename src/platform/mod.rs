//! Platform-specific process and filesystem operations.
//!
//! Centralizes OS-dependent behavior behind a clean boundary so core
//! modules don't scatter `#[cfg]` branches through product logic.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneProcess {
    pub pid: u32,
    pub parent_pid: Option<u32>,
    pub executable: String,
    pub depth: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneProcessSnapshot {
    pub supported: bool,
    pub complete: bool,
    pub authoritative: bool,
    pub processes: Vec<PaneProcess>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaneProcessRequest<'a> {
    pub workspace_id: &'a str,
    pub pane_id: &'a str,
    pub shell_pid: u32,
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PaneTcpListener {
    pub id: String,
    pub port: u16,
    pub family: crate::api::schema::TcpListenerFamily,
    pub bind: crate::api::schema::TcpListenerBind,
    pub pid: u32,
    pub(crate) address: std::net::IpAddr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneTcpDialEndpoint {
    pub address: std::net::IpAddr,
    pub port: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaneTcpListenerResolveError {
    Unsupported,
    Incomplete,
    NotFound,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaneTcpListenerSnapshot {
    pub generation: u64,
    pub supported: bool,
    pub complete: bool,
    pub authoritative: bool,
    pub listeners: Vec<PaneTcpListener>,
}

#[cfg(not(target_os = "linux"))]
pub fn resolve_pane_tcp_listener(
    _request: &PaneProcessRequest<'_>,
    _listener_id: &str,
    _listener_limit: usize,
) -> Result<PaneTcpDialEndpoint, PaneTcpListenerResolveError> {
    Err(PaneTcpListenerResolveError::Unsupported)
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn unsupported_pane_tcp_listener_snapshots(
    count: usize,
) -> Vec<PaneTcpListenerSnapshot> {
    (0..count)
        .map(|_| PaneTcpListenerSnapshot {
            generation: 0,
            supported: false,
            complete: false,
            authoritative: false,
            listeners: Vec::new(),
        })
        .collect()
}

pub(crate) fn pane_process_snapshot(
    records: impl IntoIterator<Item = (u32, Option<u32>, String)>,
    shell_pid: u32,
    limit: usize,
    supported: bool,
    mut complete: bool,
    authoritative: bool,
) -> PaneProcessSnapshot {
    let mut records = records
        .into_iter()
        .filter(|(pid, _, _)| *pid != 0)
        .collect::<Vec<_>>();
    records.sort_unstable_by_key(|(pid, _, _)| *pid);
    records.dedup_by_key(|(pid, _, _)| *pid);
    if records.len() > limit {
        complete = false;
        let shell = records
            .iter()
            .find(|(pid, _, _)| *pid == shell_pid)
            .cloned();
        records.truncate(limit);
        if limit > 0 && !records.iter().any(|(pid, _, _)| *pid == shell_pid) {
            if let Some(shell) = shell {
                records[limit - 1] = shell;
                records.sort_unstable_by_key(|(pid, _, _)| *pid);
            }
        }
    }

    let parents = records
        .iter()
        .map(|(pid, parent_pid, _)| (*pid, *parent_pid))
        .collect::<std::collections::HashMap<_, _>>();
    let mut processes = records
        .iter()
        .map(|(pid, parent_pid, executable)| PaneProcess {
            pid: *pid,
            parent_pid: *parent_pid,
            executable: sanitize_executable_name(executable),
            depth: pane_process_depth(*pid, shell_pid, &parents),
        })
        .collect::<Vec<_>>();
    processes = order_pane_processes(processes, shell_pid);

    PaneProcessSnapshot {
        supported,
        complete,
        authoritative,
        processes,
    }
}

fn order_pane_processes(processes: Vec<PaneProcess>, shell_pid: u32) -> Vec<PaneProcess> {
    let mut pending = processes
        .into_iter()
        .map(|process| (process.pid, process))
        .collect::<std::collections::BTreeMap<_, _>>();
    let mut children = std::collections::HashMap::<u32, Vec<u32>>::new();
    for process in pending.values() {
        if let Some(parent_pid) = process.parent_pid {
            children.entry(parent_pid).or_default().push(process.pid);
        }
    }
    for child_pids in children.values_mut() {
        child_pids.sort_unstable_by(|left, right| right.cmp(left));
    }

    let mut ordered = Vec::with_capacity(pending.len());
    let mut roots = vec![shell_pid];
    while !pending.is_empty() {
        let Some(root) = roots
            .pop()
            .or_else(|| pending.first_key_value().map(|(pid, _)| *pid))
        else {
            break;
        };
        let mut stack = vec![root];
        while let Some(pid) = stack.pop() {
            let Some(process) = pending.remove(&pid) else {
                continue;
            };
            ordered.push(process);
            if let Some(child_pids) = children.get(&pid) {
                stack.extend(child_pids.iter().copied());
            }
        }
    }
    ordered
}

fn pane_process_depth(
    pid: u32,
    shell_pid: u32,
    parents: &std::collections::HashMap<u32, Option<u32>>,
) -> Option<usize> {
    let mut current = pid;
    for depth in 0..=parents.len() {
        if current == shell_pid {
            return Some(depth);
        }
        current = parents.get(&current).copied().flatten()?;
    }
    None
}

fn sanitize_executable_name(value: &str) -> String {
    let basename = value.rsplit(['/', '\\']).next().unwrap_or(value).trim();
    let sanitized = basename
        .chars()
        .filter(|ch| !ch.is_control())
        .take(256)
        .collect::<String>();
    if sanitized.is_empty() {
        "unknown".into()
    } else {
        sanitized
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundProcess {
    pub pid: u32,
    pub name: String,
    pub argv0: Option<String>,
    pub argv: Option<Vec<String>>,
    pub cmdline: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundJob {
    pub process_group_id: u32,
    pub processes: Vec<ForegroundProcess>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signal {
    Hangup,
    Terminate,
    Kill,
}

pub(crate) fn detached_custom_command_process(command: &str) -> std::process::Command {
    detached_custom_command_process_platform(command)
}

pub(crate) fn pane_custom_command_pty_builder(command: &str) -> portable_pty::CommandBuilder {
    pane_custom_command_pty_builder_platform(command)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlatformCapabilities {
    pub(crate) live_handoff: bool,
    pub(crate) remote_attach: bool,
    pub(crate) direct_terminal_attach: bool,
}

pub(crate) const fn capabilities() -> PlatformCapabilities {
    PlatformCapabilities {
        live_handoff: cfg!(unix),
        remote_attach: cfg!(unix),
        direct_terminal_attach: cfg!(unix),
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn detach_server_daemon_command(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;

    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn current_process_is_detached_server_daemon() -> bool {
    unsafe { libc::getsid(0) == libc::getpid() }
}

#[cfg(unix)]
pub(crate) fn isolate_command_process_group(command: &mut std::process::Command) {
    use std::os::unix::process::CommandExt;

    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

#[cfg(windows)]
pub(crate) fn isolate_command_process_group(_command: &mut std::process::Command) {}

#[cfg(unix)]
pub(crate) fn kill_command_process_group(child: &mut std::process::Child) {
    let pid = child.id() as libc::pid_t;
    unsafe {
        libc::kill(-pid, libc::SIGKILL);
    }
    let _ = child.kill();
}

#[cfg(windows)]
pub(crate) fn kill_command_process_group(child: &mut std::process::Child) {
    let _ = child.kill();
}

#[cfg(unix)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardCommand {
    pub program: &'static str,
    pub args: &'static [&'static str],
}

#[derive(Debug, Clone, PartialEq, Eq)]
// Windows does not wire clipboard-image bridging into semantic input yet.
#[cfg_attr(windows, allow(dead_code))]
pub struct ClipboardImage {
    pub bytes: Vec<u8>,
    pub extension: &'static str,
}

#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LimitedRead {
    Empty,
    Complete(Vec<u8>),
    Oversized,
}

#[cfg(unix)]
pub(crate) fn read_limited_reader(
    mut reader: impl std::io::Read,
    max_bytes: usize,
) -> std::io::Result<LimitedRead> {
    let mut bytes = Vec::new();
    let mut buffer = [0_u8; 8192];

    while bytes.len() < max_bytes {
        let remaining = max_bytes - bytes.len();
        let read_len = remaining.min(buffer.len());
        let bytes_read = match reader.read(&mut buffer[..read_len]) {
            Ok(bytes_read) => bytes_read,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };
        if bytes_read == 0 {
            return if bytes.is_empty() {
                Ok(LimitedRead::Empty)
            } else {
                Ok(LimitedRead::Complete(bytes))
            };
        }
        bytes.extend_from_slice(&buffer[..bytes_read]);
    }

    let mut sentinel = [0_u8; 1];
    loop {
        return match reader.read(&mut sentinel) {
            Ok(0) if bytes.is_empty() => Ok(LimitedRead::Empty),
            Ok(0) => Ok(LimitedRead::Complete(bytes)),
            Ok(_) => Ok(LimitedRead::Oversized),
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => Err(err),
        };
    }
}

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
pub use linux::*;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::*;

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
mod fallback;
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub use fallback::*;

#[cfg(not(target_os = "linux"))]
pub fn process_agent_hint(_pid: u32) -> Option<crate::detect::Agent> {
    None
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn prepare_pane(
    _cmd: &mut portable_pty::CommandBuilder,
    _workspace_id: &str,
    _pane_id: &str,
) {
}

#[cfg(not(target_os = "linux"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceResourceUsage {
    pub supported: bool,
    pub measurement: bool,
    pub enforcement: bool,
    pub stop: bool,
    pub reason: Option<String>,
    pub placement_error: Option<String>,
    pub cgroup: Option<String>,
    pub cpu_usec: Option<u64>,
    pub memory_bytes: Option<u64>,
    pub process_count: Option<u64>,
    pub pane_count: usize,
    pub sample_truncated: bool,
    pub pinned: bool,
}

#[cfg(not(target_os = "linux"))]
pub fn workspace_resources(_workspace_id: &str) -> WorkspaceResourceUsage {
    WorkspaceResourceUsage {
        supported: false,
        measurement: false,
        enforcement: false,
        stop: false,
        reason: Some(
            "workspace resource governance is only available on Linux cgroup v2 hosts".into(),
        ),
        placement_error: None,
        cgroup: None,
        cpu_usec: None,
        memory_bytes: None,
        process_count: None,
        pane_count: 0,
        sample_truncated: false,
        pinned: false,
    }
}
#[cfg(not(target_os = "linux"))]
pub fn stop_workspace(_workspace_id: &str) -> Result<(), String> {
    Err("workspace resource governance is unsupported".into())
}
#[cfg(not(target_os = "linux"))]
pub fn set_workspace_pinned(_workspace_id: &str, _value: bool) {}
#[cfg(not(target_os = "linux"))]
pub fn configure_workspace_resources(_policy: crate::config::ResourcePolicyConfig) {}
#[cfg(all(test, not(target_os = "linux")))]
pub(crate) struct ResourcePolicyTestGuard;
#[cfg(all(test, not(target_os = "linux")))]
impl ResourcePolicyTestGuard {
    pub(crate) fn set(_policy: crate::config::ResourcePolicyConfig) -> Self {
        Self
    }
}
#[cfg(not(target_os = "linux"))]
pub fn workspace_lifecycle_enabled() -> bool {
    false
}
#[cfg(not(target_os = "linux"))]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResourceOwnership {
    pub owned: bool,
    pub unit: Option<String>,
    pub root: Option<std::path::PathBuf>,
}
#[cfg(not(target_os = "linux"))]
pub fn restore_workspace_resource_state(
    _workspace_id: &str,
    _pinned: bool,
    _ownership: ResourceOwnership,
) {
}
#[cfg(not(target_os = "linux"))]
pub fn workspace_resource_state(_workspace_id: &str) -> (bool, ResourceOwnership) {
    (false, ResourceOwnership::default())
}
#[cfg(not(target_os = "linux"))]
pub fn reconcile_workspace_resources(_live_workspace_ids: &[String]) -> Result<(), String> {
    Ok(())
}

#[cfg(not(target_os = "macos"))]
#[derive(Debug)]
pub(crate) struct InputSourceRestore;

#[cfg(not(target_os = "macos"))]
pub(crate) fn switch_to_ascii_input_source() -> Option<InputSourceRestore> {
    None
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn pump_input_source_runloop() {}

/// Switches the host keyboard input source while prefix mode is active.
///
/// `App` drives this through a trait so the prefix-mode transitions can be
/// tested with a fake, without touching the real macOS APIs or leaking a
/// platform-specific restore type into `App`.
pub(crate) trait PrefixInputSource {
    /// Switch to an ASCII-capable input source for prefix commands. No-op if
    /// the current source is already ASCII-capable, the platform is
    /// unsupported, or the switch fails. Calling it again before `restore`
    /// keeps the source saved by the first call.
    fn switch_to_ascii(&mut self);

    /// Restore whatever `switch_to_ascii` saved. No-op if nothing was switched.
    fn restore(&mut self);
}

/// Production [`PrefixInputSource`] backed by the per-platform API.
#[derive(Default)]
pub(crate) struct RealPrefixInputSource {
    restore: Option<InputSourceRestore>,
}

impl PrefixInputSource for RealPrefixInputSource {
    fn switch_to_ascii(&mut self) {
        if self.restore.is_none() {
            // Drain pending input-source-change notifications so the read below is fresh (see
            // `pump_input_source_runloop`); a no-op on non-macOS.
            pump_input_source_runloop();
            self.restore = switch_to_ascii_input_source();
        }
    }

    fn restore(&mut self) {
        let _ = self.restore.take();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn pane_process_snapshot_is_bounded_deterministic_and_keeps_orphans() {
        let snapshot = pane_process_snapshot(
            [
                (30, Some(20), "/usr/bin/node\n".into()),
                (10, Some(1), "shell".into()),
                (40, Some(999), "orphan".into()),
                (20, Some(10), "agent".into()),
            ],
            10,
            3,
            true,
            true,
            false,
        );

        assert_eq!(
            snapshot.processes,
            vec![
                PaneProcess {
                    pid: 10,
                    parent_pid: Some(1),
                    executable: "shell".into(),
                    depth: Some(0),
                },
                PaneProcess {
                    pid: 20,
                    parent_pid: Some(10),
                    executable: "agent".into(),
                    depth: Some(1),
                },
                PaneProcess {
                    pid: 30,
                    parent_pid: Some(20),
                    executable: "node".into(),
                    depth: Some(2),
                },
            ]
        );
        assert!(!snapshot.complete);
        assert!(!snapshot.authoritative);
    }

    #[test]
    fn pane_process_snapshot_sanitizes_names_without_dropping_missing_parents() {
        let snapshot = pane_process_snapshot(
            [
                (7, None, "C:\\Tools\\agent.exe\0secret".into()),
                (8, Some(999), "\n\t".into()),
            ],
            7,
            8,
            true,
            true,
            true,
        );

        assert_eq!(snapshot.processes[0].executable, "agent.exesecret");
        assert_eq!(snapshot.processes[0].depth, Some(0));
        assert_eq!(snapshot.processes[1].executable, "unknown");
        assert_eq!(snapshot.processes[1].depth, None);
        assert!(snapshot.complete && snapshot.authoritative);
    }

    #[test]
    fn detached_custom_command_preserves_unix_login_shell_flag() {
        let cmd = detached_custom_command_process("echo hello");
        assert_eq!(cmd.get_program(), std::ffi::OsStr::new("/bin/sh"));
        assert_eq!(
            cmd.get_args().collect::<Vec<_>>(),
            [
                std::ffi::OsStr::new("-lc"),
                std::ffi::OsStr::new("echo hello")
            ]
        );
    }

    #[test]
    fn pane_custom_command_builder_preserves_unix_shell_flag() {
        let expected: Vec<std::ffi::OsString> =
            vec!["/bin/sh".into(), "-c".into(), "echo hello".into()];
        assert_eq!(
            pane_custom_command_pty_builder("echo hello").get_argv(),
            &expected
        );
    }

    #[test]
    fn read_limited_reader_returns_complete_data_under_limit() {
        let input = std::io::Cursor::new(b"image".to_vec());
        assert_eq!(
            read_limited_reader(input, 16).expect("limited read"),
            LimitedRead::Complete(b"image".to_vec())
        );
    }

    #[test]
    fn read_limited_reader_returns_empty_for_empty_input() {
        let input = std::io::Cursor::new(Vec::<u8>::new());
        assert_eq!(
            read_limited_reader(input, 16).expect("limited read"),
            LimitedRead::Empty
        );
    }

    #[test]
    fn read_limited_reader_accepts_data_exactly_at_limit() {
        let input = std::io::Cursor::new(b"four".to_vec());
        assert_eq!(
            read_limited_reader(input, 4).expect("limited read"),
            LimitedRead::Complete(b"four".to_vec())
        );
    }

    #[test]
    fn read_limited_reader_rejects_data_over_limit() {
        let input = std::io::Cursor::new(b"oversized".to_vec());
        assert_eq!(
            read_limited_reader(input, 4).expect("limited read"),
            LimitedRead::Oversized
        );
    }

    #[test]
    fn read_limited_reader_retries_interrupted_reads() {
        struct InterruptedOnce {
            interrupted: bool,
            inner: std::io::Cursor<Vec<u8>>,
        }

        impl std::io::Read for InterruptedOnce {
            fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
                if !self.interrupted {
                    self.interrupted = true;
                    return Err(std::io::ErrorKind::Interrupted.into());
                }
                self.inner.read(buffer)
            }
        }

        let input = InterruptedOnce {
            interrupted: false,
            inner: std::io::Cursor::new(b"image".to_vec()),
        };
        assert_eq!(
            read_limited_reader(input, 16).expect("limited read"),
            LimitedRead::Complete(b"image".to_vec())
        );
    }
}
