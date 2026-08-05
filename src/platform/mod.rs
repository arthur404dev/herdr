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
    #[cfg(not(target_os = "linux"))]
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

/// Axis-owned listener evidence used by the neutral Link port catalog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortCatalogListener {
    pub listener_id: [u8; 32],
    pub port: u16,
    pub family: crate::api::schema::TcpListenerFamily,
    pub bind: crate::api::schema::TcpListenerBind,
    pub address: std::net::IpAddr,
    pub pid: u32,
    pub process_start_time: u64,
    pub socket_inode: u64,
    pub network_namespace_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortCatalogSnapshot {
    pub supported: bool,
    pub complete: bool,
    pub authoritative: bool,
    pub listeners: Vec<PortCatalogListener>,
}

#[cfg(not(target_os = "linux"))]
pub fn port_catalog_snapshot(_server_lineage: &[u8; 16]) -> PortCatalogSnapshot {
    PortCatalogSnapshot {
        supported: false,
        complete: false,
        authoritative: false,
        listeners: Vec::new(),
    }
}

#[cfg(not(target_os = "linux"))]
pub fn resolve_port_catalog_listener(
    _server_lineage: &[u8; 16],
    _expected: &PortCatalogListener,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ServerShutdownSignal {
    pub(crate) number: Option<i32>,
    pub(crate) name: &'static str,
    pub(crate) sender_pid: Option<u32>,
    pub(crate) sender_uid: Option<u32>,
}

pub(crate) fn detached_custom_command_process(command: &str) -> std::process::Command {
    detached_custom_command_process_platform(command)
}

pub(crate) fn exec_exact(
    retained: std::fs::File,
    executable: &std::path::Path,
    args: &[std::ffi::OsString],
) -> std::io::Error {
    exec_staged_client_platform(retained, executable, args)
}

pub(crate) fn pane_custom_command_pty_builder(command: &str) -> portable_pty::CommandBuilder {
    pane_custom_command_pty_builder_platform(command)
}

// Retained for the isolated legacy remote/client compatibility module until its later migration.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PlatformCapabilities {
    pub(crate) live_handoff: bool,
    pub(crate) remote_attach: bool,
    pub(crate) direct_terminal_attach: bool,
}

// Retained for the isolated legacy remote/client compatibility module until its later migration.
#[allow(dead_code)]
pub(crate) const fn capabilities() -> PlatformCapabilities {
    PlatformCapabilities {
        live_handoff: cfg!(unix),
        remote_attach: cfg!(unix),
        direct_terminal_attach: cfg!(unix),
    }
}

const MANAGED_DAEMON_OWNER_ENV_VAR: &str = "AXIS_MANAGED_DAEMON_OWNER";
const MANAGED_DAEMON_ATTESTATION_ENV_VAR: &str = "AXIS_MANAGED_DAEMON_ATTESTATION";
const MANAGED_DAEMON_ATTESTATION_CONTENT: &[u8] = b"axis-managed-daemon-v1\n";
const MANAGED_DAEMON_ATTESTATION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

static MANAGED_DAEMON_ATTESTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
static NEXT_MANAGED_DAEMON_ATTESTATION: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManagedDaemonOwner {
    SystemdUserService { unit: String },
    ProcessSession,
    WindowsDetached,
}

impl ManagedDaemonOwner {
    fn encode(&self) -> String {
        match self {
            Self::SystemdUserService { unit } => format!("systemd:{unit}"),
            Self::ProcessSession => "process-session".into(),
            Self::WindowsDetached => "windows-detached".into(),
        }
    }

    fn decode(value: &str) -> std::io::Result<Self> {
        if let Some(unit) = value.strip_prefix("systemd:") {
            if !unit.is_empty() {
                return Ok(Self::SystemdUserService {
                    unit: unit.to_owned(),
                });
            }
        }
        match value {
            "process-session" => Ok(Self::ProcessSession),
            "windows-detached" => Ok(Self::WindowsDetached),
            _ => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid managed daemon ownership attestation",
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagedDaemonLaunchDisposition {
    Started,
    AlreadyRunning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManagedDaemonLaunch {
    pub pid: u32,
    pub owner: ManagedDaemonOwner,
    pub disposition: ManagedDaemonLaunchDisposition,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ManagedDaemonReadiness {
    Socket,
    #[cfg(unix)]
    OwnershipOnly,
}

pub fn launch_managed_server_daemon(
    command: std::process::Command,
    socket_path: &std::path::Path,
) -> std::io::Result<ManagedDaemonLaunch> {
    launch_managed_server_daemon_platform(command, socket_path, ManagedDaemonReadiness::Socket)
}

#[cfg(unix)]
pub(crate) fn terminate_managed_daemon(launch: &ManagedDaemonLaunch) -> std::io::Result<()> {
    if launch.disposition != ManagedDaemonLaunchDisposition::Started || launch.pid == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "refusing to terminate a daemon not started by this launcher",
        ));
    }
    match &launch.owner {
        ManagedDaemonOwner::SystemdUserService { unit } => {
            let status = std::process::Command::new("systemctl")
                .args(["--user", "stop", unit])
                .status()?;
            if status.success() {
                Ok(())
            } else {
                Err(std::io::Error::other("failed to stop managed systemd unit"))
            }
        }
        #[cfg(unix)]
        ManagedDaemonOwner::ProcessSession => {
            if unsafe { libc::kill(launch.pid as i32, libc::SIGTERM) } == 0 {
                Ok(())
            } else {
                Err(std::io::Error::last_os_error())
            }
        }
        _ => Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "managed daemon termination is unsupported on this platform",
        )),
    }
}

#[cfg(unix)]
pub fn validate_live_handoff_safety(has_live_panes: bool) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        linux::validate_live_handoff_safety_platform(has_live_panes)
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        let _ = has_live_panes;
        Ok(())
    }
}

#[cfg(unix)]
pub fn launch_managed_handoff_import_daemon(
    command: std::process::Command,
    ownership_identity: &std::path::Path,
) -> std::io::Result<ManagedDaemonLaunch> {
    launch_managed_server_daemon_platform(
        command,
        ownership_identity,
        ManagedDaemonReadiness::OwnershipOnly,
    )
}

pub fn attest_managed_server_child(
    socket_path: &std::path::Path,
) -> std::io::Result<Option<ManagedDaemonOwner>> {
    let owner = std::env::var_os(MANAGED_DAEMON_OWNER_ENV_VAR);
    let attestation = std::env::var_os(MANAGED_DAEMON_ATTESTATION_ENV_VAR);
    std::env::remove_var(MANAGED_DAEMON_OWNER_ENV_VAR);
    std::env::remove_var(MANAGED_DAEMON_ATTESTATION_ENV_VAR);

    let (owner, attestation) = match (owner, attestation) {
        (None, None) => return Ok(None),
        (Some(owner), Some(attestation)) => (owner, attestation),
        _ => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "incomplete managed daemon ownership attestation",
            ));
        }
    };
    let owner = owner
        .to_str()
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "managed daemon ownership attestation is not UTF-8",
            )
        })
        .and_then(ManagedDaemonOwner::decode)?;
    attest_managed_server_child_platform(&owner, socket_path)?;

    let attestation = std::path::PathBuf::from(attestation);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&attestation)?;
    std::io::Write::write_all(&mut file, MANAGED_DAEMON_ATTESTATION_CONTENT)?;
    let cleanup = attestation.clone();
    let _ = std::thread::Builder::new()
        .name("axis-launch-attestation-cleanup".into())
        .spawn(move || {
            std::thread::sleep(
                MANAGED_DAEMON_ATTESTATION_TIMEOUT + std::time::Duration::from_secs(1),
            );
            let _ = std::fs::remove_file(&cleanup);
            if let Some(parent) = cleanup.parent() {
                let _ = std::fs::remove_dir(parent);
            }
        });
    MANAGED_DAEMON_ATTESTED.store(true, std::sync::atomic::Ordering::Release);
    Ok(Some(owner))
}

pub(super) struct ManagedDaemonAttestation {
    directory: std::path::PathBuf,
    path: std::path::PathBuf,
}

impl ManagedDaemonAttestation {
    pub(super) fn create() -> std::io::Result<Self> {
        let base = std::env::temp_dir();
        for _ in 0..16 {
            let sequence =
                NEXT_MANAGED_DAEMON_ATTESTATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let directory = base.join(format!(
                "axis-launch-{}-{sequence}-{nanos}",
                std::process::id()
            ));
            match std::fs::create_dir(&directory) {
                Ok(()) => {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt as _;
                        std::fs::set_permissions(
                            &directory,
                            std::fs::Permissions::from_mode(0o700),
                        )?;
                    }
                    return Ok(Self {
                        path: directory.join("ready"),
                        directory,
                    });
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => return Err(err),
            }
        }
        Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "could not allocate managed daemon attestation directory",
        ))
    }

    pub(super) fn configure(
        &self,
        command: &mut std::process::Command,
        owner: &ManagedDaemonOwner,
    ) {
        command
            .env(MANAGED_DAEMON_OWNER_ENV_VAR, owner.encode())
            .env(MANAGED_DAEMON_ATTESTATION_ENV_VAR, &self.path);
    }

    pub(super) fn consume_ready(&self) -> std::io::Result<bool> {
        match std::fs::read(&self.path) {
            Ok(content) if content == MANAGED_DAEMON_ATTESTATION_CONTENT => {
                std::fs::remove_file(&self.path)?;
                Ok(true)
            }
            Ok(_) => Ok(false),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(err),
        }
    }
}

impl Drop for ManagedDaemonAttestation {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.directory);
    }
}

pub(super) fn wait_for_managed_daemon_attestation(
    attestation: &ManagedDaemonAttestation,
    mut child: Option<&mut std::process::Child>,
) -> std::io::Result<()> {
    let deadline = std::time::Instant::now() + MANAGED_DAEMON_ATTESTATION_TIMEOUT;
    loop {
        if attestation.consume_ready()? {
            return Ok(());
        }
        if let Some(child) = child.as_deref_mut() {
            if let Some(status) = child.try_wait()? {
                return Err(std::io::Error::other(format!(
                    "managed daemon exited before ownership attestation ({status})"
                )));
            }
        }
        if std::time::Instant::now() >= deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "managed daemon did not attest ownership within 5s",
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

#[cfg(any(target_os = "macos", windows))]
pub(super) fn wait_for_managed_daemon_socket(socket_path: &std::path::Path) -> std::io::Result<()> {
    let deadline = std::time::Instant::now() + MANAGED_DAEMON_ATTESTATION_TIMEOUT;
    while std::time::Instant::now() < deadline {
        if crate::ipc::connect_local_stream(socket_path).is_ok() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::TimedOut,
        format!(
            "existing managed daemon did not open {} within 5s",
            socket_path.display()
        ),
    ))
}

pub(super) fn normalized_socket_path(
    socket_path: &std::path::Path,
) -> std::io::Result<std::path::PathBuf> {
    normalized_socket_path_from(socket_path, &std::env::current_dir()?)
}

fn normalized_socket_path_from(
    socket_path: &std::path::Path,
    current_dir: &std::path::Path,
) -> std::io::Result<std::path::PathBuf> {
    let path = if socket_path.is_absolute() {
        socket_path.to_path_buf()
    } else {
        current_dir.join(socket_path)
    };
    Ok(path
        .components()
        .fold(std::path::PathBuf::new(), |mut normalized, component| {
            match component {
                std::path::Component::CurDir => {}
                std::path::Component::ParentDir => {
                    normalized.pop();
                }
                _ => normalized.push(component.as_os_str()),
            }
            normalized
        }))
}

pub(super) struct ManagedDaemonLaunchGuard {
    // The OS releases this advisory lock even when the launcher crashes.
    _file: std::fs::File,
}

impl ManagedDaemonLaunchGuard {
    pub(super) fn acquire(socket_path: &std::path::Path) -> std::io::Result<Option<Self>> {
        Self::acquire_with_timeout(socket_path, MANAGED_DAEMON_ATTESTATION_TIMEOUT)
    }

    fn acquire_with_timeout(
        socket_path: &std::path::Path,
        timeout: std::time::Duration,
    ) -> std::io::Result<Option<Self>> {
        if crate::ipc::connect_local_stream(socket_path).is_ok() {
            return Ok(None);
        }

        let socket_path = normalized_socket_path(socket_path)?;
        if let Some(parent) = socket_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut lock_name = socket_path.as_os_str().to_os_string();
        lock_name.push(".launch");
        let path = std::path::PathBuf::from(lock_name);
        let deadline = std::time::Instant::now() + timeout;

        loop {
            if crate::ipc::connect_local_stream(&socket_path).is_ok() {
                return Ok(None);
            }

            if std::fs::symlink_metadata(&path)
                .is_ok_and(|metadata| !metadata.file_type().is_file())
            {
                return Err(std::io::Error::other(format!(
                    "managed daemon launch lock {} is not a regular file; remove it manually after confirming no Axis launcher is using it",
                    path.display()
                )));
            }

            let mut file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(&path)?;

            match file.try_lock() {
                Ok(()) => {
                    file.set_len(0)?;
                    std::io::Write::write_all(
                        &mut file,
                        format!("{}\n", std::process::id()).as_bytes(),
                    )?;
                    return Ok(Some(Self { _file: file }));
                }
                Err(std::fs::TryLockError::WouldBlock) => {}
                Err(std::fs::TryLockError::Error(err)) => return Err(err),
            }

            if std::time::Instant::now() >= deadline {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    format!(
                        "managed daemon launcher still owns {} after 5s",
                        path.display()
                    ),
                ));
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }
}

pub(super) fn already_running_managed_daemon(owner: ManagedDaemonOwner) -> ManagedDaemonLaunch {
    ManagedDaemonLaunch {
        pid: 0,
        owner,
        disposition: ManagedDaemonLaunchDisposition::AlreadyRunning,
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(super) fn managed_daemon_child_attested() -> bool {
    MANAGED_DAEMON_ATTESTED.load(std::sync::atomic::Ordering::Acquire)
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
// Retained for the later JSON API migration; the Link endpoint attests before startup directly.
#[allow(dead_code)]
pub fn current_process_is_detached_server_daemon() -> bool {
    managed_daemon_child_attested()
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

#[cfg(test)]
mod launch_guard_tests {
    use super::*;

    const HELPER_MODE: &str = "AXIS_TEST_LAUNCH_GUARD_MODE";
    const HELPER_SOCKET: &str = "AXIS_TEST_LAUNCH_GUARD_SOCKET";
    const HELPER_READY: &str = "AXIS_TEST_LAUNCH_GUARD_READY";

    fn unique_paths(label: &str) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
        let base = std::env::temp_dir().join(format!(
            "axis-launch-guard-{label}-{}-{}",
            std::process::id(),
            NEXT_MANAGED_DAEMON_ATTESTATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir(&base).unwrap();
        let socket = base.join("axis.sock");
        let ready = base.join("ready");
        (base, socket, ready)
    }

    fn lock_path(socket: &std::path::Path) -> std::path::PathBuf {
        let mut path = socket.as_os_str().to_os_string();
        path.push(".launch");
        path.into()
    }

    fn spawn_helper(
        test_name: &str,
        mode: &str,
        socket: &std::path::Path,
        ready: &std::path::Path,
    ) -> std::process::Child {
        std::process::Command::new(std::env::current_exe().unwrap())
            .arg(test_name)
            .arg("--exact")
            .env(HELPER_MODE, mode)
            .env(HELPER_SOCKET, socket)
            .env(HELPER_READY, ready)
            .spawn()
            .unwrap()
    }

    fn wait_for_ready(ready: &std::path::Path) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !ready.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(ready.exists(), "helper did not acquire launch guard");
    }

    #[test]
    fn managed_daemon_launch_guard_recovers_after_owner_crash() {
        const TEST_NAME: &str =
            "platform::launch_guard_tests::managed_daemon_launch_guard_recovers_after_owner_crash";
        if std::env::var(HELPER_MODE).as_deref() == Ok("crash") {
            let socket = std::path::PathBuf::from(std::env::var_os(HELPER_SOCKET).unwrap());
            let _guard = ManagedDaemonLaunchGuard::acquire(&socket)
                .unwrap()
                .expect("helper owns launch guard");
            std::fs::write(std::env::var_os(HELPER_READY).unwrap(), b"ready").unwrap();
            std::process::exit(0);
        }

        let (base, socket, ready) = unique_paths("crash");
        let mut child = spawn_helper(TEST_NAME, "crash", &socket, &ready);
        wait_for_ready(&ready);
        assert!(child.wait().unwrap().success());
        assert!(lock_path(&socket).is_file());

        let guard = ManagedDaemonLaunchGuard::acquire_with_timeout(
            &socket,
            std::time::Duration::from_millis(250),
        )
        .unwrap()
        .expect("orphaned launch lock should be reclaimed");
        assert_eq!(
            std::fs::read_to_string(lock_path(&socket)).unwrap(),
            format!("{}\n", std::process::id())
        );
        drop(guard);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn managed_daemon_launch_guard_does_not_reclaim_delayed_live_owner() {
        const TEST_NAME: &str = "platform::launch_guard_tests::managed_daemon_launch_guard_does_not_reclaim_delayed_live_owner";
        if std::env::var(HELPER_MODE).as_deref() == Ok("delay") {
            let socket = std::path::PathBuf::from(std::env::var_os(HELPER_SOCKET).unwrap());
            let _guard = ManagedDaemonLaunchGuard::acquire(&socket)
                .unwrap()
                .expect("helper owns launch guard");
            std::fs::write(std::env::var_os(HELPER_READY).unwrap(), b"ready").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(400));
            return;
        }

        let (base, socket, ready) = unique_paths("live");
        let mut child = spawn_helper(TEST_NAME, "delay", &socket, &ready);
        wait_for_ready(&ready);
        let owner = std::fs::read_to_string(lock_path(&socket)).unwrap();

        let err = ManagedDaemonLaunchGuard::acquire_with_timeout(
            &socket,
            std::time::Duration::from_millis(100),
        )
        .err()
        .expect("live owner should keep the launch lock");
        assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
        assert!(child.try_wait().unwrap().is_none());
        assert_eq!(std::fs::read_to_string(lock_path(&socket)).unwrap(), owner);
        assert!(child.wait().unwrap().success());

        let guard = ManagedDaemonLaunchGuard::acquire_with_timeout(
            &socket,
            std::time::Duration::from_millis(250),
        )
        .unwrap()
        .expect("released owner lock should be reclaimable");
        drop(guard);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn managed_daemon_launch_guard_preserves_directory_and_fails_closed() {
        let (base, socket, _ready) = unique_paths("directory");
        std::fs::create_dir(lock_path(&socket)).unwrap();

        let err = ManagedDaemonLaunchGuard::acquire_with_timeout(
            &socket,
            std::time::Duration::from_millis(50),
        )
        .err()
        .expect("directory lock path should fail closed");
        assert!(err.to_string().contains("remove it manually"));
        assert!(lock_path(&socket).is_dir());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn managed_daemon_launch_guard_rewrites_malformed_orphan_metadata() {
        let (base, socket, _ready) = unique_paths("malformed");
        std::fs::write(lock_path(&socket), b"partial").unwrap();

        let guard = ManagedDaemonLaunchGuard::acquire_with_timeout(
            &socket,
            std::time::Duration::from_millis(50),
        )
        .unwrap()
        .expect("malformed orphan metadata should not block acquisition");
        assert_eq!(
            std::fs::read_to_string(lock_path(&socket)).unwrap(),
            format!("{}\n", std::process::id())
        );
        drop(guard);
        std::fs::remove_dir_all(base).unwrap();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn relative_socket_identity_is_anchored_to_the_launch_cwd() {
        let relative = std::path::Path::new("runtime/axis.sock");
        assert_ne!(
            normalized_socket_path_from(relative, std::path::Path::new("/tmp/first")).unwrap(),
            normalized_socket_path_from(relative, std::path::Path::new("/tmp/second")).unwrap()
        );
    }

    #[test]
    fn attestation_marker_survives_delayed_parent_observation() {
        let attestation = ManagedDaemonAttestation::create().unwrap();
        std::fs::write(&attestation.path, MANAGED_DAEMON_ATTESTATION_CONTENT).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1100));

        assert!(attestation.consume_ready().unwrap());
        assert!(!attestation.path.exists());
    }

    #[test]
    fn managed_daemon_launch_guard_waits_for_unix_process_socket() {
        const HELPER_SOCKET: &str = "AXIS_TEST_MANAGED_GUARD_SOCKET";
        const HELPER_READY: &str = "AXIS_TEST_MANAGED_GUARD_READY";
        if let (Some(socket), Some(ready)) = (
            std::env::var_os(HELPER_SOCKET),
            std::env::var_os(HELPER_READY),
        ) {
            let socket = std::path::PathBuf::from(socket);
            let _guard = ManagedDaemonLaunchGuard::acquire(&socket)
                .unwrap()
                .expect("helper owns launch guard");
            std::fs::write(ready, b"ready").unwrap();
            std::thread::sleep(std::time::Duration::from_millis(300));
            let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(300));
            return;
        }

        let base = std::env::temp_dir().join(format!(
            "axis-launch-guard-{}-{}",
            std::process::id(),
            NEXT_MANAGED_DAEMON_ATTESTATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir(&base).unwrap();
        let socket = base.join("axis.sock");
        let ready = base.join("ready");
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("managed_daemon_launch_guard_waits_for_unix_process_socket")
            .arg("--nocapture")
            .env(HELPER_SOCKET, &socket)
            .env(HELPER_READY, &ready)
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !ready.exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(ready.exists(), "helper did not acquire launch guard");
        assert!(ManagedDaemonLaunchGuard::acquire(&socket)
            .unwrap()
            .is_none());
        assert!(child.wait().unwrap().success());
        std::fs::remove_dir_all(base).unwrap();
    }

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
