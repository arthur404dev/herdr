pub(crate) fn replace_file(
    source: &std::path::Path,
    destination: &std::path::Path,
) -> std::io::Result<()> {
    std::fs::rename(source, destination)
}

/// Authority captured from the kernel for an already-accepted Unix transport.
pub struct AxisLinkUnixPeerCredentials {
    uid: u64,
}

pub fn axis_link_unix_peer_credentials(
    fd: std::os::fd::RawFd,
) -> std::io::Result<AxisLinkUnixPeerCredentials> {
    let mut credentials: libc::ucred = unsafe { std::mem::zeroed() };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    if unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credentials as *mut libc::ucred).cast(),
            &mut length,
        )
    } != 0
        || length as usize != std::mem::size_of::<libc::ucred>()
    {
        return Err(std::io::Error::last_os_error());
    }
    Ok(AxisLinkUnixPeerCredentials {
        uid: u64::from(credentials.uid),
    })
}

impl crate::protocol::axis_link_v1::attachment::principal_verifier_seal::Sealed
    for AxisLinkUnixPeerCredentials
{
}

impl crate::protocol::axis_link_v1::attachment::PrincipalVerifier for AxisLinkUnixPeerCredentials {
    fn verify_peer(
        &self,
    ) -> Result<
        crate::protocol::axis_link_v1::attachment::VerifiedPrincipal,
        crate::protocol::axis_link_v1::attachment::LifecycleError,
    > {
        Ok(
            crate::protocol::axis_link_v1::attachment::VerifiedPrincipal::from_unix_peer_uid(
                self.uid,
            ),
        )
    }
}

pub fn axis_link_verify_owner_server(
    stream: &crate::ipc::LocalStream,
) -> std::io::Result<crate::protocol::axis_link_v1::attachment::VerifiedPrincipal> {
    axis_link_verify_owner_peer(stream)
}

pub fn axis_link_verify_owner_peer(
    stream: &crate::ipc::LocalStream,
) -> std::io::Result<crate::protocol::axis_link_v1::attachment::VerifiedPrincipal> {
    use crate::protocol::axis_link_v1::attachment::PrincipalVerifier as _;
    use std::os::fd::{AsFd as _, AsRawFd as _};

    let crate::ipc::LocalStream::UdSocket(socket) = stream;
    let credentials = axis_link_unix_peer_credentials(socket.as_fd().as_raw_fd())?;
    if credentials.uid != u64::from(unsafe { libc::geteuid() }) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "Axis Link peer is not owned by the server user",
        ));
    }
    credentials.verify_peer().map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "invalid Axis Link peer",
        )
    })
}

pub(crate) fn exec_staged_client_platform(
    retained: std::fs::File,
    _executable: &std::path::Path,
    args: &[std::ffi::OsString],
) -> std::io::Error {
    use std::os::{fd::AsRawFd as _, unix::process::CommandExt as _};

    let exact = format!("/proc/self/fd/{}", retained.as_raw_fd());
    let mut command = std::process::Command::new(exact);
    if let Some(argv0) = args.first() {
        command.arg0(argv0);
    }
    command.args(args.iter().skip(1)).exec()
}

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ffi::{OsStr, OsString},
    io::{BufRead, Read, Write},
    os::{
        fd::{FromRawFd, RawFd},
        unix::ffi::OsStrExt as _,
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicI32, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

use sha2::{Digest, Sha256};

use super::{
    already_running_managed_daemon, managed_daemon_child_attested, normalized_socket_path,
    pane_process_snapshot, read_limited_reader, wait_for_managed_daemon_attestation,
    ClipboardCommand, ClipboardImage, ForegroundJob, ForegroundProcess, LimitedRead,
    ManagedDaemonAttestation, ManagedDaemonLaunch, ManagedDaemonLaunchDisposition,
    ManagedDaemonLaunchGuard, ManagedDaemonOwner, ManagedDaemonReadiness, PaneProcessRequest,
    PaneProcessSnapshot, PaneTcpDialEndpoint, PaneTcpListener, PaneTcpListenerResolveError,
    PaneTcpListenerSnapshot, PortCatalogListener, PortCatalogSnapshot, ServerShutdownSignal,
    Signal,
};
use crate::api::schema::{TcpListenerBind, TcpListenerFamily};

#[path = "linux_resources.rs"]
mod resources;
pub(crate) use resources::prepare_pane;
#[cfg(test)]
pub(crate) use resources::ResourcePolicyTestGuard;
pub use resources::{
    configure_workspace_resources, reconcile_workspace_resources, restore_workspace_resource_state,
    set_workspace_pinned, stop_workspace, workspace_lifecycle_enabled, workspace_resource_state,
    workspace_resources, ResourceOwnership,
};

static SERVER_SIGNAL_WRITE_FD: AtomicI32 = AtomicI32::new(-1);

extern "C" fn server_signal_handler(
    signal: libc::c_int,
    info: *mut libc::siginfo_t,
    _context: *mut libc::c_void,
) {
    let errno = unsafe { libc::__errno_location() };
    let saved_errno = unsafe { *errno };
    let fd = SERVER_SIGNAL_WRITE_FD.load(Ordering::Relaxed);
    if fd >= 0 {
        let (pid, uid) = if info.is_null() {
            (0, 0)
        } else {
            // Reading siginfo and writing a small record to a pipe are async-signal-safe.
            unsafe { ((*info).si_pid(), (*info).si_uid()) }
        };
        let record = [signal, pid, uid as libc::c_int];
        unsafe {
            libc::write(fd, record.as_ptr().cast(), std::mem::size_of_val(&record));
        }
    }
    unsafe { *errno = saved_errno };
}

pub(crate) fn install_server_shutdown_handler(
    handler: impl Fn(ServerShutdownSignal) + Send + 'static,
) -> std::io::Result<()> {
    let mut fds = [-1; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let write_flags = unsafe { libc::fcntl(fds[1], libc::F_GETFL) };
    if write_flags < 0
        || unsafe { libc::fcntl(fds[1], libc::F_SETFL, write_flags | libc::O_NONBLOCK) } < 0
    {
        let err = std::io::Error::last_os_error();
        unsafe {
            libc::close(fds[0]);
            libc::close(fds[1]);
        }
        return Err(err);
    }
    if SERVER_SIGNAL_WRITE_FD
        .compare_exchange(-1, fds[1], Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        unsafe {
            libc::close(fds[0]);
            libc::close(fds[1]);
        }
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "server shutdown signal handler already installed",
        ));
    }

    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    action.sa_sigaction = server_signal_handler as *const () as usize;
    action.sa_flags = libc::SA_SIGINFO | libc::SA_RESTART;
    unsafe { libc::sigemptyset(&mut action.sa_mask) };
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        if unsafe { libc::sigaction(signal, &action, std::ptr::null_mut()) } < 0 {
            SERVER_SIGNAL_WRITE_FD.store(-1, Ordering::Release);
            unsafe {
                libc::close(fds[0]);
                libc::close(fds[1]);
            }
            return Err(std::io::Error::last_os_error());
        }
    }

    std::thread::Builder::new()
        .name("axis-server-signals".into())
        .spawn(move || {
            let mut reader = unsafe { std::fs::File::from_raw_fd(fds[0]) };
            loop {
                let mut bytes = [0_u8; std::mem::size_of::<[libc::c_int; 3]>()];
                if reader.read_exact(&mut bytes).is_err() {
                    break;
                }
                let record = unsafe { std::ptr::read_unaligned(bytes.as_ptr().cast::<[i32; 3]>()) };
                let name = match record[0] {
                    libc::SIGINT => "SIGINT",
                    libc::SIGTERM => "SIGTERM",
                    libc::SIGHUP => "SIGHUP",
                    _ => continue,
                };
                handler(ServerShutdownSignal {
                    number: Some(record[0]),
                    name,
                    sender_pid: u32::try_from(record[1]).ok().filter(|pid| *pid != 0),
                    sender_uid: (record[1] != 0).then_some(record[2] as u32),
                });
            }
        })?;
    Ok(())
}

const FOREGROUND_MEMBERS_CACHE_TTL: Duration = Duration::from_millis(250);
const SYSTEMD_HOST_MARKER: &str = "/run/systemd/system";
const SYSTEMD_RUN: &str = "/usr/bin/systemd-run";
const SYSTEMCTL: &str = "/usr/bin/systemctl";
const LOGINCTL: &str = "/usr/bin/loginctl";

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProcGroupMember {
    pid: u32,
    comm: String,
}

type ForegroundMembersByGroup = HashMap<u32, Vec<ProcGroupMember>>;

#[derive(Debug, Clone)]
struct CachedForegroundMembers {
    built_at: Instant,
    by_group: ForegroundMembersByGroup,
}

#[derive(Debug, Default)]
struct ForegroundMembersCache {
    cached: Option<CachedForegroundMembers>,
}

static FOREGROUND_MEMBERS_CACHE: Mutex<ForegroundMembersCache> =
    Mutex::new(ForegroundMembersCache { cached: None });

pub fn raise_server_nofile_limit() {}

pub(crate) fn relaunch_executable() -> std::io::Result<PathBuf> {
    std::env::current_exe()
        .map(|executable| relaunch_executable_from(executable, std::process::id()))
}

fn relaunch_executable_from(executable: PathBuf, pid: u32) -> PathBuf {
    if executable.as_os_str().as_bytes().ends_with(b" (deleted)") {
        PathBuf::from(format!("/proc/{pid}/exe"))
    } else {
        executable
    }
}

pub(super) fn launch_managed_server_daemon_platform(
    mut command: Command,
    socket_path: &Path,
    readiness: ManagedDaemonReadiness,
) -> std::io::Result<ManagedDaemonLaunch> {
    if Path::new(SYSTEMD_HOST_MARKER).is_dir() {
        ensure_persistent_user_manager()?;
        launch_systemd_user_service(&mut command, socket_path, readiness)
    } else {
        launch_process_session(command, socket_path, readiness)
    }
}

fn launch_process_session(
    mut command: Command,
    socket_path: &Path,
    readiness: ManagedDaemonReadiness,
) -> std::io::Result<ManagedDaemonLaunch> {
    let owner = ManagedDaemonOwner::ProcessSession;
    let Some(_guard) = ManagedDaemonLaunchGuard::acquire(socket_path)? else {
        return Ok(already_running_managed_daemon(owner));
    };
    let attestation = ManagedDaemonAttestation::create()?;
    attestation.configure(&mut command, &owner);
    super::detach_server_daemon_command(&mut command);
    let mut child = command.spawn()?;
    let ready = wait_for_managed_daemon_attestation(&attestation, Some(&mut child))
        .and_then(|()| wait_for_managed_daemon_readiness(socket_path, readiness));
    if let Err(err) = ready {
        let _ = child.kill();
        let _ = child.wait();
        return Err(err);
    }
    Ok(ManagedDaemonLaunch {
        pid: child.id(),
        owner,
        disposition: ManagedDaemonLaunchDisposition::Started,
    })
}

fn launch_systemd_user_service(
    command: &mut Command,
    socket_path: &Path,
    readiness: ManagedDaemonReadiness,
) -> std::io::Result<ManagedDaemonLaunch> {
    let unit = managed_server_unit_name(socket_path)?;
    let owner = ManagedDaemonOwner::SystemdUserService { unit: unit.clone() };
    let attestation = ManagedDaemonAttestation::create()?;
    attestation.configure(command, &owner);
    let mut systemd_run = systemd_run_command(command, &unit, SystemdKillMode::Process)?;
    let output = systemd_run.output().map_err(|err| {
        std::io::Error::new(
            err.kind(),
            format!("failed to start durable systemd user service {unit}: {err}"),
        )
    })?;

    let created_unit = output.status.success();
    if !created_unit {
        if readiness == ManagedDaemonReadiness::Socket {
            if let Ok(pid) = systemd_main_pid(&unit) {
                if wait_for_managed_daemon_readiness(socket_path, readiness).is_ok() {
                    return Ok(ManagedDaemonLaunch {
                        pid,
                        owner,
                        disposition: ManagedDaemonLaunchDisposition::AlreadyRunning,
                    });
                }
            }
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(std::io::Error::other(format!(
            "failed to start durable systemd user service {unit}: {}",
            stderr.trim()
        )));
    }

    if let Err(err) = wait_for_systemd_attestation(&attestation, &unit) {
        cleanup_failed_systemd_unit(&unit, created_unit);
        return Err(std::io::Error::new(
            err.kind(),
            format!("systemd user service {unit} failed ownership attestation: {err}"),
        ));
    }

    let pid = match systemd_main_pid(&unit) {
        Ok(pid) => pid,
        Err(err) => {
            cleanup_failed_systemd_unit(&unit, created_unit);
            return Err(err);
        }
    };
    if let Err(err) = wait_for_managed_daemon_readiness(socket_path, readiness) {
        cleanup_failed_systemd_unit(&unit, created_unit);
        return Err(std::io::Error::new(
            err.kind(),
            format!("systemd user service {unit} failed readiness: {err}"),
        ));
    }
    Ok(ManagedDaemonLaunch {
        pid,
        owner,
        disposition: ManagedDaemonLaunchDisposition::Started,
    })
}

fn wait_for_managed_daemon_readiness(
    socket_path: &Path,
    readiness: ManagedDaemonReadiness,
) -> std::io::Result<()> {
    match readiness {
        ManagedDaemonReadiness::Socket => {
            crate::server::autodetect::wait_for_server_socket(socket_path, Duration::from_secs(5))
        }
        ManagedDaemonReadiness::OwnershipOnly => Ok(()),
    }
}

fn managed_server_unit_name(socket_path: &Path) -> std::io::Result<String> {
    let socket_path = normalized_socket_path(socket_path)?;
    let digest = Sha256::digest(socket_path.as_os_str().as_bytes());
    let hash = digest
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    Ok(format!("axis-server-{}-{hash}.service", unsafe {
        libc::geteuid()
    }))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SystemdKillMode {
    Process,
    ControlGroup,
}

impl SystemdKillMode {
    fn property(self) -> &'static str {
        match self {
            Self::Process => "--property=KillMode=process",
            Self::ControlGroup => "--property=KillMode=control-group",
        }
    }
}

fn systemd_run_command(
    command: &Command,
    unit: &str,
    kill_mode: SystemdKillMode,
) -> std::io::Result<Command> {
    let program = command.get_program().to_os_string();
    let args = command
        .get_args()
        .map(OsStr::to_os_string)
        .collect::<Vec<_>>();
    let overrides = command
        .get_envs()
        .map(|(key, value)| (key.to_os_string(), value.map(OsStr::to_os_string)))
        .collect::<Vec<_>>();
    let mut environment = std::env::vars_os().collect::<BTreeMap<_, _>>();
    for (key, value) in &overrides {
        match value {
            Some(value) => {
                environment.insert(key.clone(), value.clone());
            }
            None => {
                environment.remove(key);
            }
        }
    }

    let working_directory = command
        .get_current_dir()
        .map(Path::to_path_buf)
        .map(Ok)
        .unwrap_or_else(std::env::current_dir)?;
    let mut systemd_run = user_manager_command("systemd-run");
    systemd_run
        .args(["--user", "--collect", "--quiet"])
        .arg(format!("--unit={unit}"))
        .args(["--property=Type=exec", "--property=Delegate=yes"])
        .arg(kill_mode.property())
        .args([
            "--property=StandardInput=null",
            "--property=StandardOutput=null",
            "--property=StandardError=null",
        ]);
    let mut working_directory_arg = OsString::from("--working-directory=");
    working_directory_arg.push(working_directory);
    systemd_run.arg(working_directory_arg);

    for (key, value) in &environment {
        let mut argument = OsString::from("--setenv=");
        argument.push(key);
        if key == OsStr::new("XDG_RUNTIME_DIR") {
            argument.push("=");
            argument.push(value);
        }
        systemd_run.arg(argument);
    }
    for (key, value) in &overrides {
        if value.is_none() {
            let mut property = OsString::from("--property=UnsetEnvironment=");
            property.push(key);
            systemd_run.arg(property);
        }
    }
    systemd_run.arg("--").arg(program).args(args);
    for (key, value) in overrides {
        match value {
            Some(value) => systemd_run.env(key, value),
            None => systemd_run.env_remove(key),
        };
    }
    Ok(systemd_run)
}

fn wait_for_systemd_attestation(
    attestation: &ManagedDaemonAttestation,
    unit: &str,
) -> std::io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if attestation.consume_ready()? {
            return Ok(());
        }
        if systemd_main_pid(unit).is_err() {
            return Err(std::io::Error::other(
                "managed daemon exited before ownership attestation",
            ));
        }
        if Instant::now() >= deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "managed daemon did not attest ownership within 5s",
            ));
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn user_manager_command(program: &str) -> Command {
    let program = match program {
        "systemd-run" => SYSTEMD_RUN,
        "systemctl" => SYSTEMCTL,
        "loginctl" => LOGINCTL,
        _ => program,
    };
    let mut command = Command::new(program);
    command.env(
        "XDG_RUNTIME_DIR",
        format!("/run/user/{}", unsafe { libc::geteuid() }),
    );
    command
}

fn ensure_persistent_user_manager() -> std::io::Result<()> {
    let output = user_manager_command("loginctl")
        .args([
            "show-user",
            &unsafe { libc::geteuid() }.to_string(),
            "--property=Linger",
            "--value",
        ])
        .output()
        .map_err(|_| persistent_user_manager_error())?;
    parse_linger_status(output.status.success(), &output.stdout)
}

fn parse_linger_status(command_succeeded: bool, stdout: &[u8]) -> std::io::Result<()> {
    if command_succeeded && String::from_utf8_lossy(stdout).trim() == "yes" {
        Ok(())
    } else {
        Err(persistent_user_manager_error())
    }
}

fn persistent_user_manager_error() -> std::io::Error {
    std::io::Error::other(
        "durable managed servers require a persistent systemd user manager; run `loginctl enable-linger` and retry",
    )
}

fn systemd_main_pid(unit: &str) -> std::io::Result<u32> {
    let output = user_manager_command("systemctl")
        .args(["--user", "show", "--property=MainPID", "--value", unit])
        .output()?;
    if !output.status.success() {
        return Err(std::io::Error::other(format!(
            "failed to inspect systemd user service {unit}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    let pid = String::from_utf8(output.stdout)
        .map_err(std::io::Error::other)?
        .trim()
        .parse::<u32>()
        .map_err(std::io::Error::other)?;
    (pid != 0).then_some(pid).ok_or_else(|| {
        std::io::Error::other(format!("systemd user service {unit} has no main process"))
    })
}

fn cleanup_failed_systemd_unit(unit: &str, created_unit: bool) {
    if !created_unit {
        return;
    }
    let _ = user_manager_command("systemctl")
        .args(["--user", "stop", unit])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let _ = user_manager_command("systemctl")
        .args(["--user", "reset-failed", unit])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

pub(super) fn attest_managed_server_child_platform(
    owner: &ManagedDaemonOwner,
    socket_path: &Path,
) -> std::io::Result<()> {
    if Path::new(SYSTEMD_HOST_MARKER).is_dir() {
        let expected_unit = managed_server_unit_name(socket_path)?;
        let ManagedDaemonOwner::SystemdUserService { unit } = owner else {
            return Err(std::io::Error::other(
                "managed daemon on a systemd host requires dedicated systemd user-service ownership",
            ));
        };
        validate_systemd_unit_name(unit)?;
        if unit != &expected_unit {
            return Err(std::io::Error::other(
                "managed daemon systemd unit does not match its socket identity",
            ));
        }
        ensure_process_session_leader()?;
        let cgroup = std::fs::read_to_string("/proc/self/cgroup")?;
        if !cgroup_attests_systemd_unit(&cgroup, unit) {
            return Err(std::io::Error::other(format!(
                "managed daemon is not owned by dedicated systemd user service {unit}"
            )));
        }
        return Ok(());
    }

    match owner {
        ManagedDaemonOwner::ProcessSession => validate_process_session_leader(),
        ManagedDaemonOwner::SystemdUserService { .. } => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "systemd daemon ownership requested on a non-systemd Linux host",
        )),
        ManagedDaemonOwner::WindowsDetached => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Windows daemon ownership requested on Linux",
        )),
    }
}

pub(super) fn validate_live_handoff_safety_platform(has_live_panes: bool) -> std::io::Result<()> {
    if !has_live_panes {
        return Ok(());
    }
    let cgroup = std::fs::read_to_string("/proc/self/cgroup")?;
    let Some(unit) =
        managed_live_handoff_unit(&cgroup, has_live_panes, managed_daemon_child_attested())
    else {
        return Ok(());
    };
    validate_systemd_unit_name(&unit)?;
    let expected_pid = std::process::id();
    let before = inspect_managed_live_handoff_unit(&unit, expected_pid)?;
    match before.kill_mode {
        SystemdKillMode::Process => Ok(()),
        SystemdKillMode::ControlGroup => {
            let runtime_dir = authoritative_runtime_dir()?;
            migrate_managed_live_handoff_unit(&unit, &runtime_dir, &before, expected_pid)
        }
    }
}

fn authoritative_runtime_dir() -> std::io::Result<PathBuf> {
    use std::os::unix::fs::MetadataExt as _;

    let expected = PathBuf::from(format!("/run/user/{}", unsafe { libc::geteuid() }));
    let candidate = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path == &expected)
        .unwrap_or(expected);
    let metadata = std::fs::symlink_metadata(&candidate)?;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.uid() != unsafe { libc::geteuid() }
    {
        return Err(std::io::Error::other(
            "current systemd user runtime directory is not authoritative",
        ));
    }
    Ok(candidate)
}

fn migrate_managed_live_handoff_unit(
    unit: &str,
    runtime_dir: &Path,
    before: &ManagedUnitProperties,
    expected_pid: u32,
) -> std::io::Result<()> {
    migrate_managed_live_handoff_unit_with(
        unit,
        before,
        || write_managed_live_handoff_drop_in(unit, runtime_dir),
        || {
            reload_managed_live_handoff_unit()
                .map_err(|_| managed_handoff_error(unit, "cannot reload runtime unit policy"))
        },
        || inspect_managed_live_handoff_unit(unit, expected_pid),
        reload_managed_live_handoff_unit,
    )
}

fn reload_managed_live_handoff_unit() -> std::io::Result<()> {
    let output = managed_live_handoff_reload_command().output()?;
    if output.status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!(
            "daemon-reload exited {}",
            output.status
        )))
    }
}

fn migrate_managed_live_handoff_unit_with<W, R, I, C>(
    unit: &str,
    before: &ManagedUnitProperties,
    write: W,
    reload: R,
    inspect: I,
    cleanup_reload: C,
) -> std::io::Result<()>
where
    W: FnOnce() -> std::io::Result<PathBuf>,
    R: FnOnce() -> std::io::Result<()>,
    I: FnOnce() -> std::io::Result<ManagedUnitProperties>,
    C: FnOnce() -> std::io::Result<()>,
{
    let owned_drop_in = write()?;
    let result = reload()
        .and_then(|()| inspect())
        .and_then(|after| verify_managed_live_handoff_migration(unit, before, &after));
    match result {
        Ok(()) => Ok(()),
        Err(original) => Err(cleanup_failed_managed_live_handoff_migration(
            &owned_drop_in,
            original,
            cleanup_reload,
        )),
    }
}

fn cleanup_failed_managed_live_handoff_migration<C>(
    owned_drop_in: &Path,
    original: std::io::Error,
    cleanup_reload: C,
) -> std::io::Error
where
    C: FnOnce() -> std::io::Result<()>,
{
    let mut diagnostics = Vec::new();
    if let Err(err) = std::fs::remove_file(owned_drop_in) {
        diagnostics.push(format!("remove owned drop-in: {err}"));
    } else if let Some(parent) = owned_drop_in.parent() {
        if let Err(err) = std::fs::File::open(parent).and_then(|dir| dir.sync_all()) {
            diagnostics.push(format!("sync drop-in directory: {err}"));
        }
        let _ = std::fs::remove_dir(parent);
    }
    if let Err(err) = cleanup_reload() {
        diagnostics.push(format!("cleanup daemon-reload: {err}"));
    }
    std::io::Error::new(
        original.kind(),
        format!(
            "{original}; migration cleanup diagnostics: {}",
            if diagnostics.is_empty() {
                "none".to_owned()
            } else {
                diagnostics.join("; ")
            }
        ),
    )
}

fn write_managed_live_handoff_drop_in(unit: &str, runtime_dir: &Path) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _, PermissionsExt as _};

    validate_systemd_unit_name(unit)?;
    let runtime = std::fs::canonicalize(runtime_dir)?;
    let metadata = std::fs::symlink_metadata(&runtime)?;
    if !metadata.is_dir()
        || metadata.file_type().is_symlink()
        || metadata.uid() != unsafe { libc::geteuid() }
    {
        return Err(managed_handoff_error(unit, "unsafe runtime directory"));
    }
    let user_dir = runtime.join("systemd/user");
    std::fs::create_dir_all(&user_dir)?;
    if std::fs::canonicalize(&user_dir)?.parent() != Some(runtime.join("systemd").as_path()) {
        return Err(managed_handoff_error(unit, "unsafe systemd runtime path"));
    }
    let drop_in_dir = user_dir.join(format!("{unit}.d"));
    match std::fs::symlink_metadata(&drop_in_dir) {
        Ok(metadata) if !metadata.is_dir() || metadata.file_type().is_symlink() => {
            return Err(managed_handoff_error(unit, "unsafe runtime drop-in path"));
        }
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir(&drop_in_dir)?
        }
        Err(err) => return Err(err),
    }
    let target = drop_in_dir.join("50-axis-kill-mode.conf");
    match std::fs::symlink_metadata(&target) {
        Ok(_) => {
            return Err(managed_handoff_error(
                unit,
                "runtime drop-in already exists",
            ))
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    let temporary = drop_in_dir.join(format!(
        ".50-axis-kill-mode.conf.{}.tmp",
        std::process::id()
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    if let Err(err) = (|| {
        file.write_all(b"[Service]\nKillMode=process\n")?;
        file.sync_all()?;
        std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600))?;
        std::fs::rename(&temporary, &target)?;
        std::fs::File::open(&drop_in_dir)?.sync_all()
    })() {
        let _ = std::fs::remove_file(&temporary);
        return Err(err);
    }
    Ok(target)
}

fn managed_live_handoff_reload_command() -> Command {
    let mut command = user_manager_command("systemctl");
    command.args(["--user", "daemon-reload"]);
    command
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ManagedUnitProperties {
    active_state: String,
    sub_state: String,
    main_pid: u32,
    start_timestamp: String,
    control_group: String,
    delegate: String,
    kill_mode: SystemdKillMode,
}

fn inspect_managed_live_handoff_unit(
    unit: &str,
    expected_pid: u32,
) -> std::io::Result<ManagedUnitProperties> {
    let output = user_manager_command("systemctl")
        .args([
            "--user",
            "show",
            unit,
            "--property=ActiveState",
            "--property=SubState",
            "--property=MainPID",
            "--property=ExecMainStartTimestampMonotonic",
            "--property=ControlGroup",
            "--property=Delegate",
            "--property=KillMode",
        ])
        .output()?;
    if !output.status.success() {
        return Err(managed_handoff_error(unit, "cannot inspect unit policy"));
    }
    parse_managed_live_handoff_properties(
        unit,
        &String::from_utf8_lossy(&output.stdout),
        expected_pid,
    )
}

fn parse_managed_live_handoff_properties(
    unit: &str,
    properties: &str,
    expected_pid: u32,
) -> std::io::Result<ManagedUnitProperties> {
    let mut values = BTreeMap::new();
    for line in properties.lines() {
        let (name, value) = line
            .split_once('=')
            .ok_or_else(|| managed_handoff_error(unit, "malformed unit policy"))?;
        if !matches!(
            name,
            "ActiveState"
                | "SubState"
                | "MainPID"
                | "ExecMainStartTimestampMonotonic"
                | "ControlGroup"
                | "Delegate"
                | "KillMode"
        ) || values.insert(name, value).is_some()
        {
            return Err(managed_handoff_error(
                unit,
                "unexpected or duplicate unit policy field",
            ));
        }
    }
    let required = |name| {
        values
            .get(name)
            .copied()
            .filter(|value| !value.is_empty())
            .ok_or_else(|| managed_handoff_error(unit, &format!("missing {name}")))
    };
    let main_pid = required("MainPID")?
        .parse::<u32>()
        .map_err(|_| managed_handoff_error(unit, "invalid MainPID"))?;
    if required("ActiveState")? != "active"
        || required("SubState")? != "running"
        || main_pid != expected_pid
    {
        return Err(managed_handoff_error(
            unit,
            "unit is not active/running with the current server as MainPID",
        ));
    }
    let delegate = required("Delegate")?.to_owned();
    if delegate != "yes" {
        return Err(managed_handoff_error(unit, "Delegate must be yes"));
    }
    let kill_mode = match required("KillMode")? {
        "process" => SystemdKillMode::Process,
        "control-group" => SystemdKillMode::ControlGroup,
        "mixed" => {
            return Err(managed_handoff_error(
                unit,
                "KillMode=mixed can terminate delegated pane processes",
            ))
        }
        value => {
            return Err(managed_handoff_error(
                unit,
                &format!("unsafe or unknown KillMode={value}"),
            ))
        }
    };
    Ok(ManagedUnitProperties {
        active_state: "active".into(),
        sub_state: "running".into(),
        main_pid,
        start_timestamp: required("ExecMainStartTimestampMonotonic")?.to_owned(),
        control_group: required("ControlGroup")?.to_owned(),
        delegate,
        kill_mode,
    })
}

fn verify_managed_live_handoff_migration(
    unit: &str,
    before: &ManagedUnitProperties,
    after: &ManagedUnitProperties,
) -> std::io::Result<()> {
    if after.kill_mode != SystemdKillMode::Process {
        return Err(managed_handoff_error(
            unit,
            "runtime KillMode migration was not applied",
        ));
    }
    if before.active_state != after.active_state
        || before.sub_state != after.sub_state
        || before.main_pid != after.main_pid
        || before.start_timestamp != after.start_timestamp
        || before.control_group != after.control_group
        || before.delegate != after.delegate
    {
        return Err(managed_handoff_error(
            unit,
            "unit identity changed during runtime migration",
        ));
    }
    Ok(())
}

fn managed_handoff_error(unit: &str, reason: &str) -> std::io::Error {
    std::io::Error::other(format!(
        "cannot safely live hand off managed systemd unit {unit}: {reason}; no handoff was attempted"
    ))
}

fn managed_live_handoff_unit(
    cgroup: &str,
    has_live_panes: bool,
    managed_daemon_attested: bool,
) -> Option<String> {
    (has_live_panes && managed_daemon_attested)
        .then(|| managed_systemd_unit_from_cgroup(cgroup))
        .flatten()
}

fn managed_systemd_unit_from_cgroup(cgroup: &str) -> Option<String> {
    let user_manager = format!("user@{}.service", unsafe { libc::geteuid() });
    cgroup.lines().find_map(|line| {
        let (_, path) = line.split_once("::")?;
        let components = Path::new(path)
            .components()
            .filter_map(|component| component.as_os_str().to_str())
            .collect::<Vec<_>>();
        let unit = (*components.last()?).to_owned();
        (validate_systemd_unit_name(&unit).is_ok()
            && components
                .iter()
                .any(|component| *component == user_manager)
            && !components.iter().any(|component| {
                component.starts_with("session-") && component.ends_with(".scope")
            }))
        .then_some(unit)
    })
}

fn cgroup_attests_systemd_unit(cgroup: &str, unit: &str) -> bool {
    let user_manager = format!("user@{}.service", unsafe { libc::geteuid() });
    cgroup.lines().any(|line| {
        let Some((_, path)) = line.split_once("::") else {
            return false;
        };
        let components = Path::new(path)
            .components()
            .filter_map(|component| component.as_os_str().to_str())
            .collect::<Vec<_>>();
        components.last() == Some(&unit)
            && components
                .iter()
                .any(|component| *component == user_manager)
            && !components
                .iter()
                .any(|component| component.starts_with("session-") && component.ends_with(".scope"))
    })
}

fn validate_systemd_unit_name(unit: &str) -> std::io::Result<()> {
    let valid = unit.starts_with("axis-server-")
        && unit.ends_with(".service")
        && unit.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-' || byte == b'.'
        });
    valid.then_some(()).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "invalid managed daemon systemd unit name",
        )
    })
}

fn ensure_process_session_leader() -> std::io::Result<()> {
    if validate_process_session_leader().is_ok() {
        return Ok(());
    }
    if unsafe { libc::setsid() } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    validate_process_session_leader()
}

fn validate_process_session_leader() -> std::io::Result<()> {
    let pid = unsafe { libc::getpid() };
    let sid = unsafe { libc::getsid(0) };
    let pgid = unsafe { libc::getpgid(0) };
    if pid == sid && pid == pgid {
        Ok(())
    } else {
        Err(std::io::Error::other(format!(
            "managed daemon is not a process session leader (pid={pid} sid={sid} pgid={pgid})"
        )))
    }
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

pub(crate) fn scrollback_editor_argv(path: &std::path::Path) -> std::io::Result<Vec<String>> {
    let quoted_path = shell_quote(&path.display().to_string());
    let command = format!(
        r#"scrollback_file={quoted_path}; eval "${{EDITOR:-vi}} \"\$scrollback_file\""; status=$?; rm -f "$scrollback_file"; exit $status"#
    );
    Ok(vec!["/bin/sh".to_string(), "-c".to_string(), command])
}

fn shell_quote(value: &str) -> String {
    if !value.is_empty()
        && value.chars().all(|ch| {
            ch.is_ascii_alphanumeric()
                || matches!(
                    ch,
                    '@' | '%' | '_' | '+' | '=' | ':' | ',' | '.' | '/' | '-'
                )
        })
    {
        return value.to_string();
    }

    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Collect the foreground terminal job for a given child PID.
pub fn foreground_job(child_pid: u32) -> Option<ForegroundJob> {
    let tpgid = foreground_process_group_id(child_pid)?;
    let members = foreground_process_group_members(tpgid)?;
    let processes = members
        .into_iter()
        .map(|member| {
            let argv = process_argv(member.pid);
            ForegroundProcess {
                pid: member.pid,
                name: member.comm,
                argv0: None,
                cmdline: argv.as_ref().map(|parts| parts.join(" ")),
                argv,
            }
        })
        .collect::<Vec<_>>();

    if processes.is_empty() {
        return None;
    }

    Some(ForegroundJob {
        process_group_id: tpgid,
        processes,
    })
}

fn foreground_process_group_members(process_group_id: u32) -> Option<Vec<ProcGroupMember>> {
    let mut cache = FOREGROUND_MEMBERS_CACHE
        .lock()
        .unwrap_or_else(|err| err.into_inner());
    cache.members(
        process_group_id,
        Instant::now(),
        FOREGROUND_MEMBERS_CACHE_TTL,
        build_foreground_members_by_group,
        live_process_group_member,
    )
}

fn live_process_group_member(process_group_id: u32, pid: u32) -> Option<ProcGroupMember> {
    let (pgrp, comm) = process_pgrp_and_comm(pid)?;
    (pgrp > 0 && pgrp as u32 == process_group_id).then_some(ProcGroupMember { pid, comm })
}

pub fn foreground_group_leader_job(process_group_id: u32) -> Option<ForegroundJob> {
    let (pgrp, name) = process_pgrp_and_comm(process_group_id)?;
    if pgrp as u32 != process_group_id {
        return None;
    }

    let argv = process_argv(process_group_id);
    Some(ForegroundJob {
        process_group_id,
        processes: vec![ForegroundProcess {
            pid: process_group_id,
            name,
            argv0: None,
            cmdline: argv.as_ref().map(|parts| parts.join(" ")),
            argv,
        }],
    })
}

pub fn foreground_process_group_id(child_pid: u32) -> Option<u32> {
    // /proc/<pid>/stat format: "pid (comm) state ppid pgrp session tty_nr tpgid ..."
    // The (comm) field can contain spaces and parens, so we find the last ')' first.
    let stat = std::fs::read_to_string(format!("/proc/{child_pid}/stat")).ok()?;
    let rest = stat.get(stat.rfind(')')? + 2..)?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    // After (comm): state(0) ppid(1) pgrp(2) session(3) tty_nr(4) tpgid(5)
    let tpgid: i32 = fields.get(5)?.parse().ok()?;
    (tpgid > 0).then_some(tpgid as u32)
}

pub fn foreground_process_group_id_for_tty_fd(fd: RawFd) -> Option<u32> {
    let pgid = unsafe { libc::tcgetpgrp(fd) };
    (pgid > 0).then_some(pgid as u32)
}

fn process_pgrp_and_comm(pid: u32) -> Option<(i32, String)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    process_pgrp_and_comm_from_stat(&stat)
}

fn process_pgrp_and_comm_from_stat(stat: &str) -> Option<(i32, String)> {
    let close = stat.rfind(')')?;
    let comm = stat.get(1 + stat.find('(')?..close)?.to_string();
    let rest = stat.get(close + 2..)?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let pgrp: i32 = fields.get(2)?.parse().ok()?;
    Some((pgrp, comm))
}

fn build_foreground_members_by_group() -> ForegroundMembersByGroup {
    let entries = std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let file_name = entry.file_name();
            let pid_str = file_name.to_str()?;
            if !pid_str.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let pid = pid_str.parse::<u32>().ok()?;
            let (pgrp, comm) = process_pgrp_and_comm(pid)?;
            Some(ProcStatEntry { pid, pgrp, comm })
        });
    foreground_members_by_group_from_entries(entries)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProcStatEntry {
    pid: u32,
    pgrp: i32,
    comm: String,
}

fn foreground_members_by_group_from_entries(
    entries: impl IntoIterator<Item = ProcStatEntry>,
) -> ForegroundMembersByGroup {
    let mut by_group = ForegroundMembersByGroup::default();
    for entry in entries {
        if entry.pgrp <= 0 {
            continue;
        }
        by_group
            .entry(entry.pgrp as u32)
            .or_default()
            .push(ProcGroupMember {
                pid: entry.pid,
                comm: entry.comm,
            });
    }
    by_group
}

impl ForegroundMembersCache {
    fn members(
        &mut self,
        process_group_id: u32,
        now: Instant,
        max_age: Duration,
        build: impl FnMut() -> ForegroundMembersByGroup,
        mut validate: impl FnMut(u32, u32) -> Option<ProcGroupMember>,
    ) -> Option<Vec<ProcGroupMember>> {
        if let Some(cached) = &self.cached {
            if now.duration_since(cached.built_at) < max_age {
                if let Some(members) = cached.by_group.get(&process_group_id) {
                    let members = members
                        .iter()
                        .filter_map(|member| validate(process_group_id, member.pid))
                        .collect::<Vec<_>>();
                    if !members.is_empty() {
                        return Some(members);
                    }
                }
                return self.refresh_and_get(process_group_id, now, build);
            }
        }
        self.refresh_and_get(process_group_id, now, build)
    }

    fn refresh_and_get(
        &mut self,
        process_group_id: u32,
        now: Instant,
        build: impl FnOnce() -> ForegroundMembersByGroup,
    ) -> Option<Vec<ProcGroupMember>> {
        self.cached = Some(CachedForegroundMembers {
            built_at: now,
            by_group: build(),
        });
        self.cached
            .as_ref()?
            .by_group
            .get(&process_group_id)
            .cloned()
    }
}

fn process_argv(pid: u32) -> Option<Vec<String>> {
    let bytes = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    if bytes.is_empty() {
        return None;
    }
    let parts: Vec<String> = bytes
        .split(|&b| b == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part).into_owned())
        .collect();
    (!parts.is_empty()).then_some(parts)
}

/// Get the current working directory of a process.
/// Uses /proc/<pid>/cwd symlink.
pub fn process_cwd(pid: u32) -> Option<PathBuf> {
    if pid == 0 {
        return None;
    }
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

/// Read a Axis agent identity hint from a process environment.
pub fn process_agent_hint(pid: u32) -> Option<crate::detect::Agent> {
    if pid == 0 {
        return None;
    }
    let environ = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    parse_agent_env_hint(&environ)
}

fn parse_agent_env_hint(environ: &[u8]) -> Option<crate::detect::Agent> {
    for record in environ.split(|&byte| byte == 0) {
        let Some(value) = record.strip_prefix(b"AXIS_AGENT=") else {
            continue;
        };
        let value = std::str::from_utf8(value).ok()?;
        return crate::detect::parse_agent_label(value);
    }
    None
}

pub const fn tcp_listener_discovery_supported() -> bool {
    true
}

/// Produces the server-owned catalog without making panes part of transport identity.
pub fn port_catalog_snapshot(server_lineage: &[u8; 16]) -> PortCatalogSnapshot {
    use std::os::unix::fs::MetadataExt as _;

    const MAX_PROCESSES: usize = 16_384;
    const MAX_FDS: usize = 65_536;
    let Ok(server_netns) = std::fs::read_link("/proc/self/ns/net") else {
        return incomplete_port_catalog();
    };
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return incomplete_port_catalog();
    };
    let uid = unsafe { libc::geteuid() };
    let mut identities = Vec::new();
    let mut owned = Vec::new();
    let mut scanned_fds = 0;
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        if metadata.uid() != uid {
            continue;
        }
        if identities.len() >= MAX_PROCESSES {
            return incomplete_port_catalog();
        }
        let Some(start_time) = process_start_time(pid) else {
            return incomplete_port_catalog();
        };
        let Ok(process_netns) = std::fs::read_link(format!("/proc/{pid}/ns/net")) else {
            return incomplete_port_catalog();
        };
        if process_netns != server_netns {
            continue;
        }
        let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
            return incomplete_port_catalog();
        };
        identities.push((pid, start_time));
        for fd in fds {
            scanned_fds += 1;
            if scanned_fds > MAX_FDS {
                return incomplete_port_catalog();
            }
            let Ok(fd) = fd else {
                return incomplete_port_catalog();
            };
            let Ok(target) = std::fs::read_link(fd.path()) else {
                return incomplete_port_catalog();
            };
            if let Some(inode) = socket_inode(&target) {
                owned.push((pid, inode));
            }
        }
    }
    owned.sort_unstable_by_key(|(_, inode)| *inode);
    if owned.windows(2).any(|pair| pair[0].1 == pair[1].1) {
        return incomplete_port_catalog();
    }
    let Some(observed) = proc_tcp_listeners() else {
        return incomplete_port_catalog();
    };
    let namespace = server_netns.as_os_str().to_string_lossy().into_owned();
    let mut listeners = Vec::new();
    for (pid, inode) in owned {
        let Some(observation) = observed.get(&inode) else {
            continue;
        };
        let Some(start_time) = identities
            .iter()
            .find_map(|(candidate, start)| (*candidate == pid).then_some(*start))
        else {
            continue;
        };
        let listener_id = catalog_listener_id(
            server_lineage,
            &namespace,
            pid,
            start_time,
            inode,
            observation,
        );
        listeners.push(PortCatalogListener {
            listener_id,
            port: observation.port,
            family: observation.family,
            bind: observation.bind,
            address: observation.address,
            pid,
            process_start_time: start_time,
            socket_inode: inode,
            network_namespace_id: namespace.clone(),
        });
    }
    listeners.sort_unstable_by_key(|listener| listener.listener_id);
    listeners.dedup_by_key(|listener| listener.listener_id);
    PortCatalogSnapshot {
        supported: true,
        complete: true,
        authoritative: true,
        listeners,
    }
}

pub fn resolve_port_catalog_listener(
    server_lineage: &[u8; 16],
    expected: &PortCatalogListener,
) -> Result<PaneTcpDialEndpoint, PaneTcpListenerResolveError> {
    let snapshot = port_catalog_snapshot(server_lineage);
    if !snapshot.complete || !snapshot.authoritative {
        return Err(PaneTcpListenerResolveError::Incomplete);
    }
    let listener = snapshot
        .listeners
        .into_iter()
        .find(|listener| listener.listener_id == expected.listener_id)
        .ok_or(PaneTcpListenerResolveError::NotFound)?;
    if &listener != expected {
        return Err(PaneTcpListenerResolveError::Incomplete);
    }
    Ok(PaneTcpDialEndpoint {
        address: dial_address(listener.address),
        port: listener.port,
    })
}

fn incomplete_port_catalog() -> PortCatalogSnapshot {
    PortCatalogSnapshot {
        supported: true,
        complete: false,
        authoritative: false,
        listeners: Vec::new(),
    }
}

fn catalog_listener_id(
    server_lineage: &[u8; 16],
    network_namespace_id: &str,
    pid: u32,
    process_start_time: u64,
    socket_inode: u64,
    observation: &TcpListenerObservation,
) -> [u8; 32] {
    let mut digest = Sha256::new();
    digest.update(b"tcp");
    digest.update((network_namespace_id.len() as u64).to_be_bytes());
    digest.update(network_namespace_id.as_bytes());
    digest.update(pid.to_be_bytes());
    digest.update(process_start_time.to_be_bytes());
    digest.update(socket_inode.to_be_bytes());
    match observation.address {
        std::net::IpAddr::V4(address) => {
            digest.update([4]);
            digest.update(address.octets());
        }
        std::net::IpAddr::V6(address) => {
            digest.update([6]);
            digest.update(address.octets());
        }
    }
    digest.update(observation.port.to_be_bytes());
    digest.update(server_lineage);
    digest.finalize().into()
}

pub fn pane_tcp_listeners_batch(
    requests: &[PaneProcessRequest<'_>],
    listener_limit: usize,
) -> Vec<PaneTcpListenerSnapshot> {
    let server_netns = std::fs::read_link("/proc/self/ns/net").ok();
    requests
        .iter()
        .map(|request| pane_tcp_listener_snapshot(request, listener_limit, server_netns.as_deref()))
        .collect()
}

fn dial_address(address: std::net::IpAddr) -> std::net::IpAddr {
    if address.is_unspecified() {
        match address {
            std::net::IpAddr::V4(_) => std::net::Ipv4Addr::LOCALHOST.into(),
            std::net::IpAddr::V6(_) => std::net::Ipv6Addr::LOCALHOST.into(),
        }
    } else {
        address
    }
}

fn pane_tcp_listener_snapshot(
    request: &PaneProcessRequest<'_>,
    listener_limit: usize,
    server_netns: Option<&std::path::Path>,
) -> PaneTcpListenerSnapshot {
    let Some(processes) = authoritative_pane_process_snapshot(request) else {
        return PaneTcpListenerSnapshot {
            generation: 0,
            supported: true,
            complete: false,
            authoritative: false,
            listeners: Vec::new(),
        };
    };
    if !processes.complete || !processes.authoritative {
        return PaneTcpListenerSnapshot {
            generation: 0,
            supported: true,
            complete: false,
            authoritative: false,
            listeners: Vec::new(),
        };
    }

    const MAX_FDS: usize = 16_384;
    let Some(server_netns) = server_netns else {
        return PaneTcpListenerSnapshot {
            generation: 0,
            supported: true,
            complete: false,
            authoritative: false,
            listeners: Vec::new(),
        };
    };
    let mut owned_inodes = Vec::new();
    let mut process_identities = Vec::new();
    let mut scanned_fds = 0;
    for process in &processes.processes {
        let Some(start_time) = process_start_time(process.pid) else {
            return PaneTcpListenerSnapshot {
                generation: 0,
                supported: true,
                complete: false,
                authoritative: false,
                listeners: Vec::new(),
            };
        };
        process_identities.push((process.pid, start_time));
        if std::fs::read_link(format!("/proc/{}/ns/net", process.pid))
            .ok()
            .as_deref()
            != Some(server_netns)
        {
            return PaneTcpListenerSnapshot {
                generation: 0,
                supported: true,
                complete: false,
                authoritative: false,
                listeners: Vec::new(),
            };
        }
        let Ok(fds) = std::fs::read_dir(format!("/proc/{}/fd", process.pid)) else {
            return PaneTcpListenerSnapshot {
                generation: 0,
                supported: true,
                complete: false,
                authoritative: false,
                listeners: Vec::new(),
            };
        };
        for fd in fds {
            scanned_fds += 1;
            if scanned_fds > MAX_FDS {
                return PaneTcpListenerSnapshot {
                    generation: 0,
                    supported: true,
                    complete: false,
                    authoritative: false,
                    listeners: Vec::new(),
                };
            }
            let Ok(fd) = fd else {
                return PaneTcpListenerSnapshot {
                    generation: 0,
                    supported: true,
                    complete: false,
                    authoritative: false,
                    listeners: Vec::new(),
                };
            };
            let Ok(target) = std::fs::read_link(fd.path()) else {
                return PaneTcpListenerSnapshot {
                    generation: 0,
                    supported: true,
                    complete: false,
                    authoritative: false,
                    listeners: Vec::new(),
                };
            };
            let Some(inode) = socket_inode(&target) else {
                continue;
            };
            owned_inodes.push((process.pid, inode));
        }
    }
    owned_inodes.sort_unstable();
    let Some(initial_listeners) = proc_tcp_listeners() else {
        return incomplete_tcp_listener_snapshot();
    };
    let Some(cgroup_path) = resources::owned_pane_path(request.workspace_id, request.pane_id)
    else {
        return incomplete_tcp_listener_snapshot();
    };
    let initial_pids = processes
        .processes
        .iter()
        .map(|process| process.pid)
        .collect::<Vec<_>>();
    let Some(listeners) = revalidate_listener_authorization(
        &initial_pids,
        &process_identities,
        &owned_inodes,
        &initial_listeners,
        server_netns,
        request.workspace_id,
        request.pane_id,
        request.shell_pid,
        listener_limit,
        process_start_time,
        |pid| std::fs::read_link(format!("/proc/{pid}/ns/net")).ok(),
        || read_owned_socket_inodes(&initial_pids, MAX_FDS),
        proc_tcp_listeners,
        || cgroup_pid_sample(&cgroup_path, request.shell_pid, request.limit).ok(),
    ) else {
        return incomplete_tcp_listener_snapshot();
    };

    PaneTcpListenerSnapshot {
        generation: 0,
        supported: true,
        complete: true,
        authoritative: true,
        listeners,
    }
}

fn incomplete_tcp_listener_snapshot() -> PaneTcpListenerSnapshot {
    PaneTcpListenerSnapshot {
        generation: 0,
        supported: true,
        complete: false,
        authoritative: false,
        listeners: Vec::new(),
    }
}

fn read_owned_socket_inodes(pids: &[u32], fd_limit: usize) -> Option<Vec<(u32, u64)>> {
    let mut owned = Vec::new();
    let mut scanned = 0;
    for pid in pids {
        for fd in std::fs::read_dir(format!("/proc/{pid}/fd")).ok()? {
            scanned += 1;
            if scanned > fd_limit {
                return None;
            }
            let target = std::fs::read_link(fd.ok()?.path()).ok()?;
            if let Some(inode) = socket_inode(&target) {
                owned.push((*pid, inode));
            }
        }
    }
    owned.sort_unstable();
    Some(owned)
}

// Kept explicit so every trust-boundary sample is visible and independently testable.
#[allow(clippy::too_many_arguments)]
fn revalidate_listener_authorization<Identity, Netns, Fds, Listeners, Cgroup>(
    initial_pids: &[u32],
    identities: &[(u32, u64)],
    initial_owned: &[(u32, u64)],
    initial_listeners: &HashMap<u64, TcpListenerObservation>,
    server_netns: &std::path::Path,
    workspace_id: &str,
    pane_id: &str,
    shell_pid: u32,
    listener_limit: usize,
    mut read_identity: Identity,
    mut read_netns: Netns,
    read_fds: Fds,
    read_listeners: Listeners,
    read_cgroup: Cgroup,
) -> Option<Vec<PaneTcpListener>>
where
    Identity: FnMut(u32) -> Option<u64>,
    Netns: FnMut(u32) -> Option<std::path::PathBuf>,
    Fds: FnOnce() -> Option<Vec<(u32, u64)>>,
    Listeners: FnOnce() -> Option<HashMap<u64, TcpListenerObservation>>,
    Cgroup: FnOnce() -> Option<(Vec<u32>, bool, bool)>,
{
    for (pid, identity) in identities {
        if read_identity(*pid) != Some(*identity)
            || read_netns(*pid).as_deref() != Some(server_netns)
        {
            return None;
        }
    }
    let final_owned = read_fds()?;
    let final_listeners = read_listeners()?;
    let (final_pids, shell_is_member, cgroup_complete) = read_cgroup()?;
    if !shell_is_member
        || !cgroup_complete
        || !final_pids.contains(&shell_pid)
        || !listener_authorization_unchanged(
            initial_pids,
            &final_pids,
            initial_owned,
            &final_owned,
            initial_listeners,
            &final_listeners,
        )
    {
        return None;
    }
    listeners_for_owned_inodes(
        &final_owned,
        &final_listeners,
        identities,
        server_netns,
        workspace_id,
        pane_id,
        listener_limit,
    )
}

fn listener_authorization_unchanged(
    initial_pids: &[u32],
    final_pids: &[u32],
    initial_owned: &[(u32, u64)],
    final_owned: &[(u32, u64)],
    initial_listeners: &HashMap<u64, TcpListenerObservation>,
    final_listeners: &HashMap<u64, TcpListenerObservation>,
) -> bool {
    if initial_pids != final_pids || initial_owned != final_owned {
        return false;
    }
    initial_owned
        .iter()
        .all(|(_, inode)| initial_listeners.get(inode) == final_listeners.get(inode))
}

fn listeners_for_owned_inodes(
    owned_inodes: &[(u32, u64)],
    by_inode: &HashMap<u64, TcpListenerObservation>,
    identities: &[(u32, u64)],
    netns: &std::path::Path,
    workspace_id: &str,
    pane_id: &str,
    limit: usize,
) -> Option<Vec<PaneTcpListener>> {
    let mut listeners = BTreeSet::new();
    for (pid, inode) in owned_inodes {
        let Some(observation) = by_inode.get(inode) else {
            continue;
        };
        let start_time = identities.iter().find_map(|(identity_pid, start_time)| {
            (*identity_pid == *pid).then_some(*start_time)
        })?;
        listeners.insert(PaneTcpListener {
            id: listener_id(
                workspace_id,
                pane_id,
                *pid,
                start_time,
                netns,
                *inode,
                observation,
            ),
            port: observation.port,
            family: observation.family,
            bind: observation.bind,
            pid: *pid,
            address: observation.address,
        });
        if listeners.len() > limit {
            return None;
        }
    }
    Some(listeners.into_iter().collect())
}

fn process_start_time(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let close = stat.rfind(')')?;
    stat.get(close + 2..)?
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()
}

fn socket_inode(path: &std::path::Path) -> Option<u64> {
    let value = path.to_str()?;
    value
        .strip_prefix("socket:[")?
        .strip_suffix(']')?
        .parse()
        .ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TcpListenerObservation {
    address: std::net::IpAddr,
    port: u16,
    family: TcpListenerFamily,
    bind: TcpListenerBind,
}

fn listener_id(
    workspace_id: &str,
    pane_id: &str,
    pid: u32,
    start_time: u64,
    netns: &std::path::Path,
    inode: u64,
    observation: &TcpListenerObservation,
) -> String {
    let mut digest = Sha256::new();
    for part in [
        workspace_id.as_bytes(),
        pane_id.as_bytes(),
        netns.as_os_str().as_encoded_bytes(),
    ] {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part);
    }
    digest.update(pid.to_be_bytes());
    digest.update(start_time.to_be_bytes());
    digest.update(inode.to_be_bytes());
    digest.update(observation.port.to_be_bytes());
    digest.update([match observation.family {
        TcpListenerFamily::Ipv4 => 4,
        TcpListenerFamily::Ipv6 => 6,
    }]);
    match observation.address {
        std::net::IpAddr::V4(address) => digest.update(address.octets()),
        std::net::IpAddr::V6(address) => digest.update(address.octets()),
    }
    format!("l_{:x}", digest.finalize())
}

fn proc_tcp_listeners() -> Option<HashMap<u64, TcpListenerObservation>> {
    const MAX_ROWS: usize = 65_536;
    let mut listeners = HashMap::new();
    let mut rows = 0;
    for (path, family) in [
        ("/proc/net/tcp", TcpListenerFamily::Ipv4),
        ("/proc/net/tcp6", TcpListenerFamily::Ipv6),
    ] {
        let file = std::fs::File::open(path).ok()?;
        for line in std::io::BufReader::new(file).lines().skip(1) {
            rows += 1;
            if rows > MAX_ROWS {
                return None;
            }
            let line = line.ok()?;
            let fields = line.split_whitespace().collect::<Vec<_>>();
            if fields.len() < 10 {
                return None;
            }
            if fields[3] != "0A" {
                continue;
            }
            let (address, port) = fields[1].split_once(':')?;
            let port = u16::from_str_radix(port, 16).ok()?;
            let inode = fields[9].parse().ok()?;
            let bind = tcp_bind_class(address, family)?;
            listeners.insert(
                inode,
                TcpListenerObservation {
                    address: parse_proc_tcp_address(address, family)?,
                    port,
                    family,
                    bind,
                },
            );
        }
    }
    Some(listeners)
}

fn parse_proc_tcp_address(address: &str, family: TcpListenerFamily) -> Option<std::net::IpAddr> {
    match family {
        TcpListenerFamily::Ipv4 => {
            let value = u32::from_str_radix(address, 16).ok()?;
            Some(std::net::Ipv4Addr::from(value.to_le_bytes()).into())
        }
        TcpListenerFamily::Ipv6 => {
            if address.len() != 32 {
                return None;
            }
            let mut octets = [0; 16];
            for (index, chunk) in address.as_bytes().chunks_exact(8).enumerate() {
                let chunk = std::str::from_utf8(chunk).ok()?;
                let value = u32::from_str_radix(chunk, 16).ok()?;
                octets[index * 4..index * 4 + 4].copy_from_slice(&value.to_le_bytes());
            }
            Some(std::net::Ipv6Addr::from(octets).into())
        }
    }
}

fn tcp_bind_class(address: &str, family: TcpListenerFamily) -> Option<TcpListenerBind> {
    let expected_len = match family {
        TcpListenerFamily::Ipv4 => 8,
        TcpListenerFamily::Ipv6 => 32,
    };
    if address.len() != expected_len || !address.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    if address.bytes().all(|byte| byte == b'0') {
        return Some(TcpListenerBind::Wildcard);
    }
    let loopback = match family {
        TcpListenerFamily::Ipv4 => address.eq_ignore_ascii_case("0100007F"),
        TcpListenerFamily::Ipv6 => address.eq_ignore_ascii_case("00000000000000000000000001000000"),
    };
    Some(if loopback {
        TcpListenerBind::Loopback
    } else {
        TcpListenerBind::Other
    })
}

pub fn pane_processes_batch(requests: &[PaneProcessRequest<'_>]) -> Vec<PaneProcessSnapshot> {
    let mut snapshots = requests
        .iter()
        .map(authoritative_pane_process_snapshot)
        .collect::<Vec<_>>();
    if snapshots.iter().all(Option::is_some) {
        return snapshots.into_iter().flatten().collect();
    }

    let proc_snapshot = proc_process_snapshot();
    requests
        .iter()
        .zip(snapshots.drain(..))
        .map(|(request, snapshot)| {
            snapshot.unwrap_or_else(|| session_process_snapshot(request, proc_snapshot.as_ref()))
        })
        .collect()
}

fn authoritative_pane_process_snapshot(
    request: &PaneProcessRequest<'_>,
) -> Option<PaneProcessSnapshot> {
    let path = resources::owned_pane_path(request.workspace_id, request.pane_id)?;
    let (pids, shell_is_member, mut complete) =
        cgroup_pid_sample(&path, request.shell_pid, request.limit).ok()?;
    if !shell_is_member {
        return None;
    }
    let records = pids
        .into_iter()
        .filter_map(|pid| match process_observation(pid) {
            Some((pid, parent_pid, name, _)) => Some((pid, parent_pid, name)),
            None => {
                complete = false;
                None
            }
        })
        .collect::<Vec<_>>();
    Some(pane_process_snapshot(
        records,
        request.shell_pid,
        request.limit,
        true,
        complete,
        true,
    ))
}

fn cgroup_pid_sample(
    path: &std::path::Path,
    shell_pid: u32,
    limit: usize,
) -> std::io::Result<(Vec<u32>, bool, bool)> {
    let file = std::fs::File::open(path.join("cgroup.procs"))?;
    let mut pids = BTreeSet::new();
    let mut shell_is_member = false;
    let mut complete = !std::fs::read_dir(path)?
        .flatten()
        .any(|entry| entry.file_type().is_ok_and(|file_type| file_type.is_dir()));
    for line in std::io::BufReader::new(file).lines() {
        let Some(pid) = line.ok().and_then(|line| line.trim().parse::<u32>().ok()) else {
            complete = false;
            continue;
        };
        shell_is_member |= pid == shell_pid;
        pids.insert(pid);
        if pids.len() > limit {
            complete = false;
            pids.pop_last();
        }
    }
    if limit > 0 && shell_is_member && !pids.contains(&shell_pid) {
        if pids.len() >= limit {
            pids.pop_last();
        }
        pids.insert(shell_pid);
    }
    Ok((pids.into_iter().collect(), shell_is_member, complete))
}

type ProcessObservation = (u32, Option<u32>, String, i32);

fn proc_process_snapshot() -> Option<(Vec<ProcessObservation>, bool)> {
    let entries = std::fs::read_dir("/proc").ok()?;
    let mut records = Vec::new();
    let mut complete = true;
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .filter(|value| value.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|value| value.parse::<u32>().ok())
        else {
            continue;
        };
        match process_observation(pid) {
            Some(record) => records.push(record),
            None => complete = false,
        }
    }
    Some((records, complete))
}

#[cfg(test)]
fn session_process_snapshots(
    requests: &[PaneProcessRequest<'_>],
    snapshot: Option<&(Vec<ProcessObservation>, bool)>,
) -> Vec<PaneProcessSnapshot> {
    requests
        .iter()
        .map(|request| session_process_snapshot(request, snapshot))
        .collect()
}

fn session_process_snapshot(
    request: &PaneProcessRequest<'_>,
    snapshot: Option<&(Vec<ProcessObservation>, bool)>,
) -> PaneProcessSnapshot {
    let Some((observations, complete)) = snapshot else {
        return pane_process_snapshot([], request.shell_pid, request.limit, false, false, false);
    };
    let Some(target_session) = observations
        .iter()
        .find(|record| record.0 == request.shell_pid)
        .map(|record| record.3)
    else {
        return pane_process_snapshot([], request.shell_pid, request.limit, true, false, false);
    };
    let records = observations
        .iter()
        .filter(|record| record.3 == target_session)
        .map(|record| (record.0, record.1, record.2.clone()));
    pane_process_snapshot(
        records,
        request.shell_pid,
        request.limit,
        true,
        *complete,
        false,
    )
}

fn process_observation(pid: u32) -> Option<(u32, Option<u32>, String, i32)> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    process_observation_from_stat(&stat)
}

fn process_observation_from_stat(stat: &str) -> Option<(u32, Option<u32>, String, i32)> {
    let pid = stat.get(..stat.find(' ')?)?.parse().ok()?;
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    let name = stat.get(open + 1..close)?.to_owned();
    let fields = stat
        .get(close + 2..)?
        .split_whitespace()
        .collect::<Vec<_>>();
    let parent_pid = fields.get(1)?.parse::<u32>().ok().filter(|pid| *pid != 0);
    let session = fields.get(3)?.parse().ok()?;
    Some((pid, parent_pid, name, session))
}

pub fn session_processes(child_pid: u32) -> Vec<u32> {
    let Some(session_id) = process_session_id(child_pid) else {
        return Vec::new();
    };

    let mut pids = Vec::new();
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let file_name = entry.file_name();
        let Some(pid_str) = file_name.to_str() else {
            continue;
        };
        if !pid_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }

        let Ok(pid) = pid_str.parse::<u32>() else {
            continue;
        };
        if process_session_id(pid) == Some(session_id) {
            pids.push(pid);
        }
    }
    pids
}

pub fn signal_processes(pids: &[u32], signal: Signal) {
    let sig = match signal {
        Signal::Hangup => libc::SIGHUP,
        Signal::Terminate => libc::SIGTERM,
        Signal::Kill => libc::SIGKILL,
    };

    for &pid in pids {
        if pid == 0 {
            continue;
        }
        unsafe {
            libc::kill(pid as i32, sig);
        }
    }
}

pub fn process_exists(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let result = unsafe { libc::kill(pid as i32, 0) };
    if result == 0 {
        true
    } else {
        std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
}

pub fn write_clipboard(bytes: &[u8]) -> bool {
    for command in clipboard_commands() {
        if run_clipboard_command(&command, bytes) {
            return true;
        }
    }
    false
}

pub fn write_clipboard_image(media_type: &str, bytes: &[u8]) -> bool {
    let extension = match media_type {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/bmp" => "bmp",
        _ => return false,
    };
    if !bytes_match_image_signature(extension, bytes) {
        return false;
    }
    if std::env::var_os("WAYLAND_DISPLAY").is_some()
        && run_clipboard_image_command("wl-copy", &["--type", media_type], bytes)
    {
        return true;
    }
    std::env::var_os("DISPLAY").is_some()
        && run_clipboard_image_command(
            "xclip",
            &["-selection", "clipboard", "-t", media_type, "-i"],
            bytes,
        )
}

pub fn read_clipboard_text() -> Option<String> {
    for command in read_clipboard_text_commands() {
        if let Some(text) = read_clipboard_text_with_command(&command) {
            return Some(text);
        }
    }
    None
}

pub fn open_url(url: &str) -> std::io::Result<()> {
    Command::new("xdg-open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

pub fn read_clipboard_image() -> Option<ClipboardImage> {
    for (mime, extension) in [
        ("image/png", "png"),
        ("image/jpeg", "jpg"),
        ("image/jpg", "jpg"),
        ("image/gif", "gif"),
        ("image/webp", "webp"),
        ("image/bmp", "bmp"),
    ] {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            if let Some(image) =
                read_validated_clipboard_image("wl-paste", &["--type", mime], extension)
            {
                return Some(image);
            }
        }

        if std::env::var_os("DISPLAY").is_some() {
            if let Some(image) = read_validated_clipboard_image(
                "xclip",
                &["-selection", "clipboard", "-t", mime, "-o"],
                extension,
            ) {
                return Some(image);
            }
        }
    }

    None
}

fn read_validated_clipboard_image(
    program: &str,
    args: &[&str],
    extension: &'static str,
) -> Option<ClipboardImage> {
    let bytes = read_clipboard_image_with_command(program, args)?;
    if !bytes_match_image_signature(extension, &bytes) {
        return None;
    }
    Some(ClipboardImage { bytes, extension })
}

fn bytes_match_image_signature(extension: &str, bytes: &[u8]) -> bool {
    match extension {
        "png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "jpg" => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        "gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "webp" => bytes.len() >= 12 && bytes.starts_with(b"RIFF") && bytes[8..12] == *b"WEBP",
        "bmp" => {
            if bytes.len() < 26 || !bytes.starts_with(b"BM") {
                return false;
            }
            let offset = u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]) as usize;
            (26..=bytes.len()).contains(&offset)
        }
        _ => false,
    }
}

/// Show a native desktop notification through libnotify's command-line helper.
pub fn show_desktop_notification(title: &str, body: Option<&str>) -> std::io::Result<bool> {
    show_desktop_notification_with_command(title, body, |program| Command::new(program))
}

fn show_desktop_notification_with_command(
    title: &str,
    body: Option<&str>,
    mut command: impl FnMut(&str) -> Command,
) -> std::io::Result<bool> {
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return Ok(false);
    }

    let mut cmd = command("notify-send");
    cmd.arg("--").arg(title);
    if let Some(body) = body.filter(|body| !body.is_empty()) {
        cmd.arg(body);
    }
    run_notification_command(cmd)
}

fn run_notification_command(mut command: Command) -> std::io::Result<bool> {
    let status = match command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        Ok(status) => status,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err),
    };

    Ok(status.success())
}

fn read_clipboard_image_with_command(program: &str, args: &[&str]) -> Option<Vec<u8>> {
    let mut command = Command::new(program);
    command.args(args);
    read_clipboard_image_with_spawned_command(command)
}

fn read_clipboard_image_with_spawned_command(command: Command) -> Option<Vec<u8>> {
    read_clipboard_image_with_spawned_command_max(
        command,
        crate::protocol::MAX_CLIPBOARD_IMAGE_PAYLOAD,
    )
}

fn read_clipboard_image_with_spawned_command_max(
    mut command: Command,
    max_bytes: usize,
) -> Option<Vec<u8>> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;

    let read = match read_limited_reader(stdout, max_bytes) {
        Ok(read) => read,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
    };

    if read == LimitedRead::Oversized {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    }

    let status = child.wait().ok()?;
    if !status.success() {
        return None;
    }

    match read {
        LimitedRead::Complete(bytes) => Some(bytes),
        LimitedRead::Empty | LimitedRead::Oversized => None,
    }
}

fn clipboard_commands() -> Vec<ClipboardCommand> {
    let mut commands = Vec::new();

    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        commands.push(ClipboardCommand {
            program: "wl-copy",
            args: &["--type", "text/plain;charset=utf-8"],
        });
    }

    if std::env::var_os("DISPLAY").is_some() {
        commands.push(ClipboardCommand {
            program: "xclip",
            args: &["-selection", "clipboard", "-in"],
        });
        commands.push(ClipboardCommand {
            program: "xsel",
            args: &["--clipboard", "--input"],
        });
    }

    commands
}

fn read_clipboard_text_commands() -> Vec<ClipboardCommand> {
    let mut commands = Vec::new();

    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        commands.push(ClipboardCommand {
            program: "wl-paste",
            args: &["--type", "text/plain;charset=utf-8"],
        });
        commands.push(ClipboardCommand {
            program: "wl-paste",
            args: &["--type", "text/plain"],
        });
    }

    if std::env::var_os("DISPLAY").is_some() {
        commands.push(ClipboardCommand {
            program: "xclip",
            args: &["-selection", "clipboard", "-out"],
        });
        commands.push(ClipboardCommand {
            program: "xsel",
            args: &["--clipboard", "--output"],
        });
    }

    commands
}

fn read_clipboard_text_with_command(command: &ClipboardCommand) -> Option<String> {
    const MAX_CLIPBOARD_TEXT_BYTES: usize = 1024 * 1024;

    let mut child = Command::new(command.program)
        .args(command.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let stdout = child.stdout.take()?;
    let read = match read_limited_reader(stdout, MAX_CLIPBOARD_TEXT_BYTES) {
        Ok(LimitedRead::Oversized) => {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        Ok(read) => read,
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
    };

    let status = child.wait().ok()?;
    if !status.success() {
        return None;
    }

    match read {
        LimitedRead::Complete(bytes) => String::from_utf8(bytes).ok(),
        LimitedRead::Empty => None,
        LimitedRead::Oversized => unreachable!("oversized clipboard text is handled before wait"),
    }
}

fn run_clipboard_image_command(program: &str, args: &[&str], bytes: &[u8]) -> bool {
    let mut child = match Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return false,
    };
    let Some(mut stdin) = child.stdin.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return false;
    };
    if stdin.write_all(bytes).is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return false;
    }
    drop(stdin);
    child.wait().is_ok_and(|status| status.success())
}

fn run_clipboard_command(command: &ClipboardCommand, bytes: &[u8]) -> bool {
    let mut child = match Command::new(command.program)
        .args(command.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(_) => return false,
    };

    let Some(mut stdin) = child.stdin.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return false;
    };

    if stdin.write_all(bytes).is_err() {
        let _ = child.kill();
        let _ = child.wait();
        return false;
    }
    drop(stdin);

    child.wait().map(|status| status.success()).unwrap_or(false)
}

fn process_session_id(pid: u32) -> Option<i32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = stat.get(stat.rfind(')')? + 2..)?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    fields.get(3)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn tcp_bind_classes_cover_ipv4_ipv6_and_wildcards() {
        assert_eq!(
            tcp_bind_class("0100007F", TcpListenerFamily::Ipv4),
            Some(TcpListenerBind::Loopback)
        );
        assert_eq!(
            tcp_bind_class("00000000", TcpListenerFamily::Ipv4),
            Some(TcpListenerBind::Wildcard)
        );
        assert_eq!(
            tcp_bind_class("00000000000000000000000001000000", TcpListenerFamily::Ipv6),
            Some(TcpListenerBind::Loopback)
        );
        assert_eq!(
            tcp_bind_class("00000000000000000000000000000000", TcpListenerFamily::Ipv6),
            Some(TcpListenerBind::Wildcard)
        );
        assert_eq!(
            tcp_bind_class("0200007F", TcpListenerFamily::Ipv4),
            Some(TcpListenerBind::Other)
        );
        assert_eq!(
            tcp_bind_class("not-an-address", TcpListenerFamily::Ipv4),
            None
        );
        assert_eq!(
            parse_proc_tcp_address("0100007F", TcpListenerFamily::Ipv4),
            Some(std::net::Ipv4Addr::LOCALHOST.into())
        );
        assert_eq!(
            parse_proc_tcp_address("00000000000000000000000001000000", TcpListenerFamily::Ipv6,),
            Some(std::net::Ipv6Addr::LOCALHOST.into())
        );
    }

    fn observation(port: u16) -> TcpListenerObservation {
        TcpListenerObservation {
            address: std::net::Ipv4Addr::LOCALHOST.into(),
            port,
            family: TcpListenerFamily::Ipv4,
            bind: TcpListenerBind::Loopback,
        }
    }

    #[test]
    fn listener_ownership_excludes_unrelated_inodes_and_fails_closed_at_limit() {
        let by_inode = HashMap::from([(10, observation(8080)), (20, observation(9090))]);
        let args = (
            &[(42, 7)][..],
            std::path::Path::new("net:[1]"),
            "ws",
            "pane",
        );
        let listeners =
            listeners_for_owned_inodes(&[(42, 10)], &by_inode, args.0, args.1, args.2, args.3, 1)
                .unwrap();
        assert_eq!(listeners.len(), 1);
        assert_eq!(listeners[0].port, 8080);
        assert_eq!(listeners[0].pid, 42);
        assert!(listeners_for_owned_inodes(
            &[(42, 10), (42, 20)],
            &by_inode,
            args.0,
            args.1,
            args.2,
            args.3,
            1,
        )
        .is_none());
    }

    #[test]
    fn listener_id_changes_with_every_authorization_identity_component() {
        let base = observation(8080);
        let id = listener_id(
            "ws",
            "pane",
            42,
            7,
            std::path::Path::new("net:[1]"),
            10,
            &base,
        );
        let variants = [
            listener_id(
                "other",
                "pane",
                42,
                7,
                std::path::Path::new("net:[1]"),
                10,
                &base,
            ),
            listener_id(
                "ws",
                "other",
                42,
                7,
                std::path::Path::new("net:[1]"),
                10,
                &base,
            ),
            listener_id(
                "ws",
                "pane",
                43,
                7,
                std::path::Path::new("net:[1]"),
                10,
                &base,
            ),
            listener_id(
                "ws",
                "pane",
                42,
                8,
                std::path::Path::new("net:[1]"),
                10,
                &base,
            ),
            listener_id(
                "ws",
                "pane",
                42,
                7,
                std::path::Path::new("net:[2]"),
                10,
                &base,
            ),
            listener_id(
                "ws",
                "pane",
                42,
                7,
                std::path::Path::new("net:[1]"),
                11,
                &base,
            ),
            listener_id(
                "ws",
                "pane",
                42,
                7,
                std::path::Path::new("net:[1]"),
                10,
                &observation(8081),
            ),
        ];
        let different_address = TcpListenerObservation {
            address: std::net::Ipv4Addr::new(127, 0, 0, 2).into(),
            ..base
        };
        let different_family = TcpListenerObservation {
            address: std::net::Ipv6Addr::LOCALHOST.into(),
            family: TcpListenerFamily::Ipv6,
            ..base
        };
        assert_eq!(id.len(), 66);
        assert!(variants.iter().all(|variant| variant != &id));
        assert_ne!(
            listener_id(
                "ws",
                "pane",
                42,
                7,
                std::path::Path::new("net:[1]"),
                10,
                &different_address
            ),
            id
        );
        assert_ne!(
            listener_id(
                "ws",
                "pane",
                42,
                7,
                std::path::Path::new("net:[1]"),
                10,
                &different_family
            ),
            id
        );
    }

    #[test]
    fn catalog_listener_id_binds_exact_kernel_evidence_and_server_lineage() {
        let observed = observation(8080);
        let base = catalog_listener_id(&[1; 16], "net:[1]", 42, 7, 10, &observed);
        assert_ne!(
            base,
            catalog_listener_id(&[2; 16], "net:[1]", 42, 7, 10, &observed)
        );
        assert_ne!(
            base,
            catalog_listener_id(&[1; 16], "net:[2]", 42, 7, 10, &observed)
        );
        assert_ne!(
            base,
            catalog_listener_id(&[1; 16], "net:[1]", 43, 7, 10, &observed)
        );
        assert_ne!(
            base,
            catalog_listener_id(&[1; 16], "net:[1]", 42, 8, 10, &observed)
        );
        assert_ne!(
            base,
            catalog_listener_id(&[1; 16], "net:[1]", 42, 7, 11, &observed)
        );
        assert_ne!(
            base,
            catalog_listener_id(&[1; 16], "net:[1]", 42, 7, 10, &observation(8081))
        );
    }

    #[test]
    fn staged_listener_authorization_fails_closed_when_any_final_sample_changes() {
        #[derive(Clone)]
        struct Stage {
            identity: u64,
            netns: std::path::PathBuf,
            pids: Vec<u32>,
            cgroup_complete: bool,
            owned: Vec<(u32, u64)>,
            listeners: HashMap<u64, TcpListenerObservation>,
        }

        let netns = std::path::PathBuf::from("net:[1]");
        let listener = observation(8080);
        let initial_listeners = HashMap::from([(10, listener)]);
        let valid = Stage {
            identity: 7,
            netns: netns.clone(),
            pids: vec![42],
            cgroup_complete: true,
            owned: vec![(42, 10)],
            listeners: initial_listeners.clone(),
        };
        let authorize = |stage: Stage| {
            let identity = stage.identity;
            let final_netns = stage.netns;
            let owned = stage.owned;
            let listeners = stage.listeners;
            let pids = stage.pids;
            let complete = stage.cgroup_complete;
            revalidate_listener_authorization(
                &[42],
                &[(42, 7)],
                &[(42, 10)],
                &initial_listeners,
                &netns,
                "ws",
                "pane",
                42,
                1,
                move |_| Some(identity),
                move |_| Some(final_netns.clone()),
                move || Some(owned),
                move || Some(listeners),
                move || Some((pids, true, complete)),
            )
        };

        assert_eq!(authorize(valid.clone()).unwrap()[0].port, 8080);
        assert!(authorize(Stage {
            identity: 8,
            ..valid.clone()
        })
        .is_none());
        assert!(authorize(Stage {
            netns: std::path::PathBuf::from("net:[2]"),
            ..valid.clone()
        })
        .is_none());
        assert!(authorize(Stage {
            cgroup_complete: false,
            ..valid.clone()
        })
        .is_none());
        assert!(authorize(Stage {
            pids: vec![42, 43],
            ..valid.clone()
        })
        .is_none());
        assert!(authorize(Stage {
            owned: vec![(42, 11)],
            ..valid.clone()
        })
        .is_none());
        assert!(authorize(Stage {
            listeners: HashMap::from([(10, observation(8081))]),
            ..valid
        })
        .is_none());
    }

    #[test]
    fn socket_inode_only_accepts_proc_socket_links() {
        assert_eq!(socket_inode(std::path::Path::new("socket:[42]")), Some(42));
        assert_eq!(
            socket_inode(std::path::Path::new("anon_inode:[eventfd]")),
            None
        );
    }
    use std::sync::{Mutex, OnceLock};

    fn env_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    #[test]
    fn server_signal_handler_preserves_errno_when_write_returns_ebadf() {
        let previous_fd = SERVER_SIGNAL_WRITE_FD.swap(libc::c_int::MAX, Ordering::SeqCst);
        let errno = unsafe { libc::__errno_location() };
        let previous_errno = unsafe { *errno };
        unsafe { *errno = libc::EINTR };

        server_signal_handler(libc::SIGTERM, std::ptr::null_mut(), std::ptr::null_mut());

        let actual_errno = unsafe { *errno };
        unsafe { *errno = previous_errno };
        SERVER_SIGNAL_WRITE_FD.store(previous_fd, Ordering::SeqCst);
        assert_eq!(actual_errno, libc::EINTR);
    }

    fn proc_entry(pid: u32, pgrp: i32, comm: &str) -> ProcStatEntry {
        ProcStatEntry {
            pid,
            pgrp,
            comm: comm.to_string(),
        }
    }

    fn foreground_members(groups: &[(u32, &str, i32)]) -> ForegroundMembersByGroup {
        foreground_members_by_group_from_entries(
            groups
                .iter()
                .map(|(pid, comm, pgrp)| proc_entry(*pid, *pgrp, comm)),
        )
    }

    fn validate_from<'a>(
        groups: &'a [(u32, &'a str, i32)],
    ) -> impl FnMut(u32, u32) -> Option<ProcGroupMember> + 'a {
        move |process_group_id, pid| {
            groups.iter().find_map(|(member_pid, comm, pgrp)| {
                (*member_pid == pid && *pgrp > 0 && *pgrp as u32 == process_group_id).then(|| {
                    ProcGroupMember {
                        pid,
                        comm: (*comm).to_string(),
                    }
                })
            })
        }
    }

    fn member_names(by_group: &ForegroundMembersByGroup, process_group_id: u32) -> Vec<String> {
        by_group
            .get(&process_group_id)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .map(|member| member.comm)
            .collect()
    }

    #[test]
    fn managed_server_units_are_deterministic_hashed_and_sanitized() {
        let first = managed_server_unit_name(Path::new("/tmp/sessions/name with spaces/axis.sock"))
            .unwrap();
        let same = managed_server_unit_name(Path::new("/tmp/sessions/name with spaces/axis.sock"))
            .unwrap();
        let second = managed_server_unit_name(Path::new("/tmp/sessions/other/axis.sock")).unwrap();
        let relative = Path::new("runtime/axis.sock");
        let relative_first = managed_server_unit_name(
            &crate::platform::normalized_socket_path_from(relative, Path::new("/tmp/first"))
                .unwrap(),
        )
        .unwrap();
        let relative_second = managed_server_unit_name(
            &crate::platform::normalized_socket_path_from(relative, Path::new("/tmp/second"))
                .unwrap(),
        )
        .unwrap();

        assert_eq!(first, same);
        assert_ne!(first, second);
        assert_ne!(relative_first, relative_second);
        assert!(!first.contains("name with spaces"));
        validate_systemd_unit_name(&first).unwrap();
    }

    #[test]
    fn systemd_cgroup_attestation_requires_exact_user_unit_and_rejects_logind_scope() {
        let uid = unsafe { libc::geteuid() };
        let unit = format!("axis-server-{uid}-deadbeef.service");
        assert!(cgroup_attests_systemd_unit(
            &format!("0::/user.slice/user-{uid}.slice/user@{uid}.service/app.slice/{unit}"),
            &unit
        ));
        assert!(!cgroup_attests_systemd_unit(
            &format!("0::/user.slice/user-{uid}.slice/session-c1.scope/{unit}"),
            &unit
        ));
        assert!(!cgroup_attests_systemd_unit(
            &format!("0::/user.slice/user-{uid}.slice/user@{uid}.service/app.slice/other.service"),
            &unit
        ));
        assert!(!cgroup_attests_systemd_unit(&format!("0::/{unit}"), &unit));
    }

    fn managed_properties(pid: u32, kill_mode: &str) -> String {
        format!("ActiveState=active\nSubState=running\nMainPID={pid}\nExecMainStartTimestampMonotonic=1234\nControlGroup=/user.slice/axis.service\nDelegate=yes\nKillMode={kill_mode}\n")
    }

    #[test]
    fn managed_handoff_policy_classifies_only_process_and_control_group() {
        let unit = "axis-server-1-deadbeef.service";
        for (value, mode) in [
            ("process", SystemdKillMode::Process),
            ("control-group", SystemdKillMode::ControlGroup),
        ] {
            assert_eq!(
                parse_managed_live_handoff_properties(unit, &managed_properties(42, value), 42)
                    .unwrap()
                    .kill_mode,
                mode
            );
        }
        for invalid in ["mixed", "none"] {
            assert!(parse_managed_live_handoff_properties(
                unit,
                &managed_properties(42, invalid),
                42
            )
            .is_err());
        }
        assert!(parse_managed_live_handoff_properties(
            unit,
            &managed_properties(41, "process"),
            42
        )
        .is_err());
        for replacement in ["ActiveState=inactive", "SubState=dead", "Delegate=no"] {
            let properties = managed_properties(42, "process").replace(
                match replacement {
                    "ActiveState=inactive" => "ActiveState=active",
                    "SubState=dead" => "SubState=running",
                    _ => "Delegate=yes",
                },
                replacement,
            );
            assert!(parse_managed_live_handoff_properties(unit, &properties, 42).is_err());
        }
    }

    #[test]
    fn managed_handoff_runtime_drop_in_is_atomic_and_reload_is_exact() {
        let base = std::env::temp_dir().join(format!("axis-handoff-dropin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir(&base).unwrap();
        let unit = "axis-server-1-deadbeef.service";
        write_managed_live_handoff_drop_in(unit, &base).unwrap();
        assert_eq!(
            std::fs::read_to_string(
                base.join("systemd/user")
                    .join(format!("{unit}.d/50-axis-kill-mode.conf"))
            )
            .unwrap(),
            "[Service]\nKillMode=process\n"
        );
        assert!(
            std::fs::read_dir(base.join("systemd/user").join(format!("{unit}.d")))
                .unwrap()
                .all(|entry| !entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".tmp"))
        );
        let command = managed_live_handoff_reload_command();
        assert!(Path::new(command.get_program()).ends_with("systemctl"));
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            ["--user", "daemon-reload"]
        );
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn managed_handoff_drop_in_rejects_unit_injection_and_symlinks() {
        let base = std::env::temp_dir().join(format!("axis-handoff-unsafe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir(&base).unwrap();
        assert!(write_managed_live_handoff_drop_in("../evil.service", &base).is_err());
        std::fs::create_dir_all(base.join("systemd/user")).unwrap();
        std::os::unix::fs::symlink(
            "/tmp",
            base.join("systemd/user/axis-server-1-deadbeef.service.d"),
        )
        .unwrap();
        assert!(
            write_managed_live_handoff_drop_in("axis-server-1-deadbeef.service", &base).is_err()
        );
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn managed_handoff_migration_failures_remove_only_owned_drop_in() {
        use std::cell::Cell;

        let unit = "axis-server-1-deadbeef.service";
        let before = parse_managed_live_handoff_properties(
            unit,
            &managed_properties(42, "control-group"),
            42,
        )
        .unwrap();
        let after =
            parse_managed_live_handoff_properties(unit, &managed_properties(42, "process"), 42)
                .unwrap();

        for stage in ["write", "reload", "reinspect"] {
            let base = std::env::temp_dir().join(format!(
                "axis-handoff-cleanup-{}-{stage}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&base);
            std::fs::create_dir(&base).unwrap();
            let drop_in_dir = base.join("systemd/user").join(format!("{unit}.d"));
            std::fs::create_dir_all(&drop_in_dir).unwrap();
            let unrelated = drop_in_dir.join("90-unrelated.conf");
            std::fs::write(&unrelated, "unrelated").unwrap();
            let cleanup_reloads = Cell::new(0);

            let result = match stage {
                "write" => migrate_managed_live_handoff_unit_with(
                    unit,
                    &before,
                    || Err(std::io::Error::other("injected write failure")),
                    || Ok(()),
                    || Ok(after.clone()),
                    || {
                        cleanup_reloads.set(cleanup_reloads.get() + 1);
                        Ok(())
                    },
                ),
                "reload" => migrate_managed_live_handoff_unit_with(
                    unit,
                    &before,
                    || write_managed_live_handoff_drop_in(unit, &base),
                    || Err(std::io::Error::other("injected reload failure")),
                    || Ok(after.clone()),
                    || {
                        cleanup_reloads.set(cleanup_reloads.get() + 1);
                        Ok(())
                    },
                ),
                _ => migrate_managed_live_handoff_unit_with(
                    unit,
                    &before,
                    || write_managed_live_handoff_drop_in(unit, &base),
                    || Ok(()),
                    || Err(std::io::Error::other("injected reinspection failure")),
                    || {
                        cleanup_reloads.set(cleanup_reloads.get() + 1);
                        Ok(())
                    },
                ),
            };

            let error = result.unwrap_err().to_string();
            assert!(error.contains(&format!("injected {stage}")), "{error}");
            assert_eq!(cleanup_reloads.get(), usize::from(stage != "write"));
            assert_eq!(std::fs::read_to_string(&unrelated).unwrap(), "unrelated");
            assert!(!drop_in_dir.join("50-axis-kill-mode.conf").exists());
            assert!(std::fs::read_dir(&drop_in_dir).unwrap().all(|entry| {
                !entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .ends_with(".tmp")
            }));
            std::fs::remove_dir_all(base).unwrap();
        }
    }

    #[test]
    fn managed_handoff_migration_verifies_identity_invariants() {
        let unit = "axis-server-1-deadbeef.service";
        let before = parse_managed_live_handoff_properties(
            unit,
            &managed_properties(42, "control-group"),
            42,
        )
        .unwrap();
        let after =
            parse_managed_live_handoff_properties(unit, &managed_properties(42, "process"), 42)
                .unwrap();
        verify_managed_live_handoff_migration(unit, &before, &after).unwrap();
        for changed in [
            ManagedUnitProperties {
                main_pid: 43,
                ..after.clone()
            },
            ManagedUnitProperties {
                start_timestamp: "999".into(),
                ..after.clone()
            },
            ManagedUnitProperties {
                control_group: "/changed".into(),
                ..after.clone()
            },
        ] {
            assert!(verify_managed_live_handoff_migration(unit, &before, &changed).is_err());
        }
    }

    #[test]
    fn managed_empty_handoff_is_allowed() {
        let uid = unsafe { libc::geteuid() };
        let unit = format!("axis-server-{uid}-deadbeef.service");
        let cgroup =
            format!("0::/user.slice/user-{uid}.slice/user@{uid}.service/app.slice/{unit}\n");
        assert_eq!(managed_live_handoff_unit(&cgroup, false, true), None);
    }

    #[test]
    fn unmanaged_populated_handoff_is_allowed() {
        let uid = unsafe { libc::geteuid() };
        let unit = format!("axis-server-{uid}-deadbeef.service");
        let cgroup =
            format!("0::/user.slice/user-{uid}.slice/user@{uid}.service/app.slice/{unit}\n");
        assert_eq!(managed_live_handoff_unit(&cgroup, true, false), None);
        assert_eq!(
            managed_live_handoff_unit("0::/user.slice/session-2.scope\n", true, false),
            None
        );
    }

    #[test]
    fn linger_status_parser_requires_yes() {
        assert!(parse_linger_status(true, b"yes\n").is_ok());
        assert!(parse_linger_status(true, b"no\n").is_err());
        assert!(parse_linger_status(true, b"unexpected\n").is_err());
    }

    #[test]
    fn linger_command_failure_is_actionable() {
        let error = parse_linger_status(false, b"yes\n").unwrap_err();
        assert!(error.to_string().contains("loginctl enable-linger"));
    }

    fn managed_candidate_command(
        test_name: &str,
        mode: &str,
        base: &Path,
        socket_path: &Path,
    ) -> Command {
        let config_home = base.join("config");
        let runtime_dir = base.join("runtime");
        std::fs::create_dir_all(config_home.join("axis-dev")).unwrap();
        std::fs::create_dir_all(&runtime_dir).unwrap();
        std::fs::write(
            config_home.join("axis-dev/config.toml"),
            "onboarding = false\n",
        )
        .unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .arg(test_name)
            .arg("--exact")
            .env("AXIS_TEST_MANAGED_POST_ATTESTATION", mode)
            .env(crate::api::SOCKET_PATH_ENV_VAR, socket_path)
            .env("XDG_CONFIG_HOME", config_home)
            .env("XDG_RUNTIME_DIR", runtime_dir)
            .env_remove("AXIS_ENV")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        command
    }

    fn run_managed_process_session_fixture(mode: &str, socket_path: &Path) -> std::io::Result<()> {
        validate_process_session_leader()?;
        if std::env::var_os(super::super::MANAGED_DAEMON_OWNER_ENV_VAR).as_deref()
            != Some(OsStr::new("process-session"))
        {
            return Err(std::io::Error::other(
                "test child is not a managed process-session candidate",
            ));
        }
        let attestation = std::env::var_os(super::super::MANAGED_DAEMON_ATTESTATION_ENV_VAR)
            .ok_or_else(|| std::io::Error::other("test child has no managed attestation path"))?;
        std::env::remove_var(super::super::MANAGED_DAEMON_OWNER_ENV_VAR);
        std::env::remove_var(super::super::MANAGED_DAEMON_ATTESTATION_ENV_VAR);
        let mut attestation = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(attestation)?;
        attestation.write_all(super::super::MANAGED_DAEMON_ATTESTATION_CONTENT)?;

        if mode == "fail-before-bind" {
            return Err(std::io::Error::other(
                "test managed server failure after attestation before Link bind",
            ));
        }
        std::thread::sleep(Duration::from_millis(300));
        let endpoint = crate::protocol::axis_link_v1::carrier::LocalEndpoint::bind_at(
            socket_path.to_path_buf(),
        )?;
        let runtime = crate::server::client_transport::new_shared_runtime(format!(
            "managed-process-session-fixture-{}",
            std::process::id()
        ))?;
        let (events, mut event_rx) = tokio::sync::mpsc::channel(8);
        std::thread::spawn(move || {
            while let Some(event) = event_rx.blocking_recv() {
                if let crate::server::client_transport::ServerEvent::AutomationConnected {
                    ack,
                    ..
                } = event
                {
                    let _ = ack.send(());
                }
            }
        });
        let should_quit = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        for client_id in 1.. {
            crate::server::client_transport::handle_client_handshake(
                endpoint.accept()?,
                client_id,
                runtime.clone(),
                &events,
                &should_quit,
            )?;
        }
        Ok(())
    }

    #[test]
    fn deleted_running_executable_relaunches_through_proc_identity() {
        assert_eq!(
            relaunch_executable_from(PathBuf::from("/tmp/axis-dev (deleted)"), 42),
            PathBuf::from("/proc/42/exe")
        );
        assert_eq!(
            relaunch_executable_from(PathBuf::from("/tmp/axis-dev"), 42),
            PathBuf::from("/tmp/axis-dev")
        );
    }

    #[test]
    fn managed_first_install_candidate_failure_before_bind_fails_launch() {
        const TEST_NAME: &str = "platform::linux::tests::managed_first_install_candidate_failure_before_bind_fails_launch";
        if std::env::var("AXIS_TEST_MANAGED_POST_ATTESTATION").as_deref() == Ok("fail-before-bind")
        {
            assert!(run_managed_process_session_fixture(
                "fail-before-bind",
                &crate::api::link_socket_path()
            )
            .is_err());
            return;
        }

        let base = std::env::temp_dir().join(format!(
            "axis-managed-candidate-failure-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let socket_path = base.join("axis.sock");
        let command = managed_candidate_command(TEST_NAME, "fail-before-bind", &base, &socket_path);

        let result = launch_process_session(command, &socket_path, ManagedDaemonReadiness::Socket);

        assert!(
            result.is_err(),
            "attestation alone must not complete launch"
        );
        assert!(!socket_path.exists());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn managed_daemon_socket_readiness_waits_for_compatible_link() {
        const TEST_NAME: &str =
            "platform::linux::tests::managed_daemon_socket_readiness_waits_for_compatible_link";
        if std::env::var("AXIS_TEST_MANAGED_POST_ATTESTATION").as_deref() == Ok("delay-before-bind")
        {
            run_managed_process_session_fixture(
                "delay-before-bind",
                &crate::api::link_socket_path(),
            )
            .unwrap();
            return;
        }

        let base = std::env::temp_dir().join(format!(
            "axis-managed-candidate-ready-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let socket_path = base.join("axis.sock");
        let command =
            managed_candidate_command(TEST_NAME, "delay-before-bind", &base, &socket_path);
        let started_at = Instant::now();

        let launch =
            launch_process_session(command, &socket_path, ManagedDaemonReadiness::Socket).unwrap();

        assert!(started_at.elapsed() >= Duration::from_millis(250));
        assert!(
            crate::server::autodetect::link_endpoint_accepts_hello(&socket_path).unwrap(),
            "managed launch must return only after compatible typed Link readiness"
        );
        crate::platform::terminate_managed_daemon(&launch).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while socket_path.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(25));
        }
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn failed_managed_daemon_launch_creates_no_socket_and_collects_unit() {
        let socket_path = std::env::temp_dir().join(format!(
            "axis-failed-launch-{}-{}.sock",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let unit = managed_server_unit_name(&socket_path).unwrap();

        let result = launch_managed_server_daemon_platform(
            Command::new("/bin/false"),
            &socket_path,
            ManagedDaemonReadiness::Socket,
        );

        assert!(result.is_err());
        assert!(!socket_path.exists());
        if Path::new(SYSTEMD_HOST_MARKER).is_dir()
            && user_manager_command("systemctl")
                .args(["--user", "is-system-running"])
                .output()
                .is_ok_and(|output| output.status.success())
        {
            let output = user_manager_command("systemctl")
                .args(["--user", "show", "--property=LoadState", "--value", &unit])
                .output()
                .unwrap();
            assert!(
                !output.status.success()
                    || String::from_utf8_lossy(&output.stdout).trim() == "not-found"
            );
        }
    }

    #[test]
    fn systemd_run_copies_environment_by_name_without_argument_values() {
        let mut command = Command::new("/tmp/axis");
        command.arg("server").env("AXIS_TEST_SECRET", "not-in-argv");

        let systemd_run = systemd_run_command(
            &command,
            "axis-server-1000-deadbeef.service",
            SystemdKillMode::Process,
        )
        .unwrap();
        let args = systemd_run
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();

        assert!(args.iter().any(|arg| arg == "--setenv=AXIS_TEST_SECRET"));
        assert!(!args.iter().any(|arg| arg.contains("not-in-argv")));
        assert!(args.iter().any(|arg| arg == "--collect"));
        assert!(args.iter().any(|arg| arg == "--property=Type=exec"));
        assert!(args.iter().any(|arg| arg == "--property=Delegate=yes"));
        assert!(args.iter().any(|arg| arg == "--property=KillMode=process"));
        assert!(!args
            .iter()
            .any(|arg| arg == "--property=KillMode=control-group"));
    }

    #[test]
    fn foreground_members_indexes_by_process_group() {
        let by_group = foreground_members(&[
            (10, "shell", 10),
            (11, "claude", 11),
            (12, "node", 11),
            (13, "ignored", -1),
        ]);

        assert_eq!(member_names(&by_group, 10), vec!["shell"]);
        assert_eq!(member_names(&by_group, 11), vec!["claude", "node"]);
        assert_eq!(by_group.get(&13), None);
    }

    #[test]
    fn foreground_members_cache_reuses_snapshot_inside_ttl() {
        let mut cache = ForegroundMembersCache::default();
        let now = Instant::now();
        let builds = AtomicUsize::new(0);

        let first = cache.members(
            10,
            now,
            FOREGROUND_MEMBERS_CACHE_TTL,
            || {
                builds.fetch_add(1, Ordering::Relaxed);
                foreground_members(&[(10, "shell", 10)])
            },
            validate_from(&[(10, "shell", 10)]),
        );
        let second = cache.members(
            10,
            now + Duration::from_millis(100),
            FOREGROUND_MEMBERS_CACHE_TTL,
            || {
                builds.fetch_add(1, Ordering::Relaxed);
                foreground_members(&[(20, "new", 20)])
            },
            validate_from(&[(10, "shell-live", 10)]),
        );

        assert_eq!(
            first
                .unwrap()
                .into_iter()
                .map(|member| member.comm)
                .collect::<Vec<_>>(),
            vec!["shell"]
        );
        assert_eq!(
            second
                .unwrap()
                .into_iter()
                .map(|member| member.comm)
                .collect::<Vec<_>>(),
            vec!["shell-live"]
        );
        assert_eq!(builds.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn foreground_members_cache_rebuilds_after_ttl() {
        let mut cache = ForegroundMembersCache::default();
        let now = Instant::now();
        let builds = AtomicUsize::new(0);

        let _ = cache.members(
            10,
            now,
            FOREGROUND_MEMBERS_CACHE_TTL,
            || {
                builds.fetch_add(1, Ordering::Relaxed);
                foreground_members(&[(10, "shell", 10)])
            },
            validate_from(&[(10, "shell", 10)]),
        );
        let second = cache.members(
            20,
            now + FOREGROUND_MEMBERS_CACHE_TTL,
            FOREGROUND_MEMBERS_CACHE_TTL,
            || {
                builds.fetch_add(1, Ordering::Relaxed);
                foreground_members(&[(20, "new", 20)])
            },
            validate_from(&[(20, "new", 20)]),
        );

        assert_eq!(builds.load(Ordering::Relaxed), 2);
        assert_eq!(
            second
                .unwrap()
                .into_iter()
                .map(|member| member.comm)
                .collect::<Vec<_>>(),
            vec!["new"]
        );
    }

    #[test]
    fn foreground_members_cache_refreshes_reused_snapshot_on_group_miss() {
        let mut cache = ForegroundMembersCache::default();
        let now = Instant::now();
        let builds = AtomicUsize::new(0);

        let stale = cache.members(
            10,
            now,
            FOREGROUND_MEMBERS_CACHE_TTL,
            || {
                builds.fetch_add(1, Ordering::Relaxed);
                foreground_members(&[(10, "shell", 10)])
            },
            validate_from(&[(10, "shell", 10)]),
        );
        assert_eq!(
            stale
                .unwrap()
                .into_iter()
                .map(|member| member.comm)
                .collect::<Vec<_>>(),
            vec!["shell"]
        );

        let refreshed = cache.members(
            42,
            now + Duration::from_millis(10),
            FOREGROUND_MEMBERS_CACHE_TTL,
            || {
                builds.fetch_add(1, Ordering::Relaxed);
                foreground_members(&[(42, "claude", 42)])
            },
            validate_from(&[(42, "claude", 42)]),
        );

        assert_eq!(builds.load(Ordering::Relaxed), 2);
        assert_eq!(
            refreshed
                .unwrap()
                .into_iter()
                .map(|member| member.comm)
                .collect::<Vec<_>>(),
            vec!["claude"]
        );
    }

    #[test]
    fn foreground_members_cache_refreshes_existing_group_when_cached_members_are_stale() {
        let mut cache = ForegroundMembersCache::default();
        let now = Instant::now();
        let builds = AtomicUsize::new(0);

        let stale = cache.members(
            42,
            now,
            FOREGROUND_MEMBERS_CACHE_TTL,
            || {
                builds.fetch_add(1, Ordering::Relaxed);
                foreground_members(&[(10, "old", 42)])
            },
            validate_from(&[(10, "old", 42)]),
        );
        assert_eq!(
            stale
                .unwrap()
                .into_iter()
                .map(|member| member.comm)
                .collect::<Vec<_>>(),
            vec!["old"]
        );

        let refreshed = cache.members(
            42,
            now + Duration::from_millis(10),
            FOREGROUND_MEMBERS_CACHE_TTL,
            || {
                builds.fetch_add(1, Ordering::Relaxed);
                foreground_members(&[(20, "new", 42)])
            },
            validate_from(&[(10, "old", 7), (20, "new", 42)]),
        );

        assert_eq!(builds.load(Ordering::Relaxed), 2);
        assert_eq!(
            refreshed
                .unwrap()
                .into_iter()
                .map(|member| member.comm)
                .collect::<Vec<_>>(),
            vec!["new"]
        );
    }

    #[test]
    fn pane_process_stat_parsing_keeps_parent_session_and_tricky_name() {
        assert_eq!(
            process_observation_from_stat("123 (name with ) paren) S 42 456 789 0 456"),
            Some((123, Some(42), "name with ) paren".into(), 789))
        );
    }

    #[test]
    fn proc_batch_fixture_preserves_request_order_bounds_and_isolation() {
        let requests = [
            PaneProcessRequest {
                workspace_id: "b",
                pane_id: "2",
                shell_pid: 20,
                limit: 8,
            },
            PaneProcessRequest {
                workspace_id: "a",
                pane_id: "1",
                shell_pid: 10,
                limit: 1,
            },
        ];
        let observations = vec![
            (10, Some(1), "shell-a".into(), 100),
            (11, Some(10), "agent-a".into(), 100),
            (20, Some(1), "shell-b".into(), 200),
            (21, Some(20), "agent-b".into(), 200),
        ];

        let snapshots = session_process_snapshots(&requests, Some(&(observations, true)));

        assert_eq!(
            snapshots
                .iter()
                .map(|snapshot| snapshot
                    .processes
                    .iter()
                    .map(|process| process.pid)
                    .collect::<Vec<_>>())
                .collect::<Vec<_>>(),
            vec![vec![20, 21], vec![10]]
        );
        assert!(snapshots[0].complete);
        assert!(!snapshots[1].complete);
    }

    #[test]
    fn cgroup_pid_fixture_is_sorted_bounded_and_tracks_shell_membership() {
        let root =
            std::env::temp_dir().join(format!("axis-pane-process-cgroup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("cgroup.procs"), "30\n10\n20\n").unwrap();

        let sample = cgroup_pid_sample(&root, 20, 2).unwrap();

        assert_eq!(sample, (vec![10, 20], true, false));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn proc_stat_parsing_keeps_group_leader_inputs_live() {
        assert_eq!(
            process_pgrp_and_comm_from_stat("123 (name with ) paren) S 1 456 789 0 456"),
            Some((456, "name with ) paren".to_string()))
        );
    }

    #[test]
    fn parse_agent_env_hint_accepts_known_agents() {
        assert_eq!(
            parse_agent_env_hint(b"PATH=/bin\0AXIS_AGENT=claude\0TERM=xterm\0"),
            Some(crate::detect::Agent::Claude)
        );
        assert_eq!(
            parse_agent_env_hint(b"AXIS_AGENT=codex"),
            Some(crate::detect::Agent::Codex)
        );
    }

    #[test]
    fn parse_agent_env_hint_ignores_missing_or_unknown_agents() {
        assert_eq!(parse_agent_env_hint(b"PATH=/bin\0TERM=xterm\0"), None);
        assert_eq!(parse_agent_env_hint(b"AXIS_AGENT=not-an-agent\0"), None);
    }

    #[test]
    fn clipboard_commands_prefer_wayland_when_available() {
        let _guard = env_lock().lock().unwrap();
        unsafe {
            std::env::set_var("WAYLAND_DISPLAY", "wayland-0");
            std::env::remove_var("DISPLAY");
        }
        let commands = clipboard_commands();
        assert_eq!(commands.len(), 1);
        assert_eq!(commands[0].program, "wl-copy");
    }

    #[test]
    fn clipboard_commands_include_x11_fallbacks() {
        let _guard = env_lock().lock().unwrap();
        unsafe {
            std::env::remove_var("WAYLAND_DISPLAY");
            std::env::set_var("DISPLAY", ":0");
        }
        let commands = clipboard_commands();
        assert_eq!(commands.len(), 2);
        assert_eq!(commands[0].program, "xclip");
        assert_eq!(commands[1].program, "xsel");
    }

    #[test]
    fn read_clipboard_text_commands_include_session_backends() {
        let _guard = env_lock().lock().unwrap();
        unsafe {
            std::env::set_var("WAYLAND_DISPLAY", "wayland-0");
            std::env::set_var("DISPLAY", ":0");
        }

        let commands = read_clipboard_text_commands();
        assert_eq!(commands[0].program, "wl-paste");
        assert_eq!(commands[1].program, "wl-paste");
        assert_eq!(commands[2].program, "xclip");
        assert_eq!(commands[3].program, "xsel");
    }

    #[test]
    fn read_clipboard_text_with_command_reads_utf8() {
        let command = ClipboardCommand {
            program: "printf",
            args: &["feature/linear-302"],
        };

        assert_eq!(
            read_clipboard_text_with_command(&command).as_deref(),
            Some("feature/linear-302")
        );
    }

    #[test]
    fn read_clipboard_text_with_command_rejects_oversized_output() {
        let command = ClipboardCommand {
            program: "sh",
            args: &["-c", "yes x | head -c 1048578"],
        };

        assert_eq!(read_clipboard_text_with_command(&command), None);
    }

    #[test]
    fn read_clipboard_image_with_spawned_command_reads_under_limit() {
        let mut command = Command::new("sh");
        command.arg("-c").arg("printf image");

        assert_eq!(
            read_clipboard_image_with_spawned_command_max(command, 16),
            Some(b"image".to_vec())
        );
    }

    #[test]
    fn read_clipboard_image_with_spawned_command_rejects_over_limit() {
        let mut command = Command::new("sh");
        command.arg("-c").arg("printf oversized");

        assert_eq!(
            read_clipboard_image_with_spawned_command_max(command, 4),
            None
        );
    }

    #[test]
    fn read_clipboard_image_rejects_xclip_text_served_for_image_target() {
        let _guard = env_lock().lock().unwrap();
        let temp_dir = std::env::temp_dir().join(format!("axis-fake-xclip-{}", std::process::id()));
        std::fs::create_dir_all(&temp_dir).expect("temp dir should be created");
        let fake_xclip = temp_dir.join("xclip");
        std::fs::write(&fake_xclip, "#!/bin/sh\nprintf '# Tasks'\n")
            .expect("fake xclip should be written");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            let mut permissions = std::fs::metadata(&fake_xclip)
                .expect("fake xclip metadata")
                .permissions();
            permissions.set_mode(0o700);
            std::fs::set_permissions(&fake_xclip, permissions)
                .expect("fake xclip should be executable");
        }

        let old_path = std::env::var_os("PATH");
        let test_path = match old_path.as_ref() {
            Some(path) => {
                let mut paths = vec![temp_dir.clone()];
                paths.extend(std::env::split_paths(path));
                std::env::join_paths(paths).expect("test path should be valid")
            }
            None => temp_dir.clone().into_os_string(),
        };

        unsafe {
            std::env::remove_var("WAYLAND_DISPLAY");
            std::env::set_var("DISPLAY", ":0");
            std::env::set_var("PATH", test_path);
        }

        let result = read_clipboard_image();

        unsafe {
            match old_path {
                Some(path) => std::env::set_var("PATH", path),
                None => std::env::remove_var("PATH"),
            }
        }
        let _ = std::fs::remove_file(fake_xclip);
        let _ = std::fs::remove_dir(temp_dir);

        assert_eq!(result, None);
    }

    #[test]
    fn read_clipboard_image_rejects_wayland_xclip_fallback_text_for_image_target() {
        let _guard = env_lock().lock().unwrap();
        let temp_dir =
            std::env::temp_dir().join(format!("axis-fake-wayland-xclip-{}", std::process::id()));
        std::fs::create_dir_all(&temp_dir).expect("temp dir should be created");
        let fake_wl_paste = temp_dir.join("wl-paste");
        let fake_xclip = temp_dir.join("xclip");
        std::fs::write(&fake_wl_paste, "#!/bin/sh\nexit 1\n")
            .expect("fake wl-paste should be written");
        std::fs::write(&fake_xclip, "#!/bin/sh\nprintf '# Tasks'\n")
            .expect("fake xclip should be written");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            for command in [&fake_wl_paste, &fake_xclip] {
                let mut permissions = std::fs::metadata(command)
                    .expect("fake clipboard command metadata")
                    .permissions();
                permissions.set_mode(0o700);
                std::fs::set_permissions(command, permissions)
                    .expect("fake clipboard command should be executable");
            }
        }

        let old_path = std::env::var_os("PATH");
        let test_path = match old_path.as_ref() {
            Some(path) => {
                let mut paths = vec![temp_dir.clone()];
                paths.extend(std::env::split_paths(path));
                std::env::join_paths(paths).expect("test path should be valid")
            }
            None => temp_dir.clone().into_os_string(),
        };

        unsafe {
            std::env::set_var("WAYLAND_DISPLAY", "wayland-0");
            std::env::set_var("DISPLAY", ":0");
            std::env::set_var("PATH", test_path);
        }

        let result = read_clipboard_image();

        unsafe {
            match old_path {
                Some(path) => std::env::set_var("PATH", path),
                None => std::env::remove_var("PATH"),
            }
        }
        let _ = std::fs::remove_file(fake_wl_paste);
        let _ = std::fs::remove_file(fake_xclip);
        let _ = std::fs::remove_dir(temp_dir);

        assert_eq!(result, None);
    }

    #[test]
    fn read_validated_clipboard_image_accepts_real_png_payload() {
        assert_eq!(
            read_validated_clipboard_image(
                "sh",
                &["-c", "printf '\\211PNG\\r\\n\\032\\nrest-of-image'"],
                "png"
            ),
            Some(ClipboardImage {
                bytes: b"\x89PNG\r\n\x1a\nrest-of-image".to_vec(),
                extension: "png",
            })
        );
    }

    #[test]
    fn image_signatures_match_only_their_format() {
        assert!(bytes_match_image_signature("png", b"\x89PNG\r\n\x1a\n..."));
        assert!(bytes_match_image_signature(
            "jpg",
            &[0xFF, 0xD8, 0xFF, 0xE0]
        ));
        assert!(bytes_match_image_signature("gif", b"GIF87a..."));
        assert!(bytes_match_image_signature("gif", b"GIF89a..."));
        assert!(bytes_match_image_signature(
            "webp",
            b"RIFF\x10\x00\x00\x00WEBPVP8 "
        ));

        let mut bmp = vec![0u8; 26];
        bmp[..2].copy_from_slice(b"BM");
        bmp[10] = 26;
        assert!(bytes_match_image_signature("bmp", &bmp));

        assert!(!bytes_match_image_signature("png", b"# Tasks"));
        assert!(!bytes_match_image_signature("jpg", b"plain clipboard text"));
        assert!(!bytes_match_image_signature("gif", b""));
        assert!(!bytes_match_image_signature("webp", b"RIFF but not webp"));
        assert!(!bytes_match_image_signature("bmp", b"\x89PNG\r\n\x1a\n"));
        assert!(!bytes_match_image_signature(
            "bmp",
            b"BM text is not a bitmap"
        ));
        assert!(!bytes_match_image_signature("svg", b"<svg></svg>"));
    }

    #[test]
    fn desktop_notification_separates_option_like_titles() {
        let _guard = env_lock().lock().unwrap();
        unsafe {
            std::env::remove_var("WAYLAND_DISPLAY");
            std::env::set_var("DISPLAY", ":0");
        }

        let path =
            std::env::temp_dir().join(format!("axis-notify-send-args-{}", std::process::id()));
        let script = "printf '%s\\n' \"$@\" > \"$AXIS_NOTIFY_ARGS\"";
        let shown = show_desktop_notification_with_command("-danger", Some("body"), |_| {
            let mut cmd = Command::new("sh");
            cmd.arg("-c")
                .arg(script)
                .arg("notify-send")
                .env("AXIS_NOTIFY_ARGS", &path);
            cmd
        })
        .expect("notification command should run");

        assert!(shown);
        let args = std::fs::read_to_string(&path).expect("args file");
        let _ = std::fs::remove_file(&path);
        assert_eq!(args, "--\n-danger\nbody\n");
    }

    #[test]
    fn scrollback_editor_argv_preserves_unix_editor_shell_semantics() {
        let path = std::path::Path::new("/tmp/axis scrollback.txt");
        let argv = scrollback_editor_argv(path).unwrap();

        assert_eq!(argv[0], "/bin/sh");
        assert_eq!(argv[1], "-c");
        assert!(argv[2].contains("EDITOR:-vi"));
        assert!(argv[2].contains("/tmp/axis scrollback.txt"));
    }
}
