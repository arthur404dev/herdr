//! Process ownership characterization and canonical-launcher fitness tests.
//!
//! Automated startup graph:
//! - default launch: `main` -> `autodetect::auto_detect_launch` ->
//!   `spawn_server_daemon` -> canonical managed launcher;
//! - local or remote `session.create`: `host_control::HostControl` ->
//!   `session::create_session` -> canonical managed launcher;
//! - remote lazy attach: `remote::run_remote_client_bridge` ->
//!   `ensure_remote_server_running` -> `spawn_server_daemon`;
//! - live handoff: `headless::perform_live_handoff` ->
//!   `handoff::spawn_handoff_import` -> canonical managed handoff launcher;
//! - explicit `axis [--session N] server`: `main` -> `headless::run_server`
//!   in the foreground unless private managed ownership attestation is present.
//!
//! The remote lazy-attach path exercises the canonical launcher in this task.
//! A separate ignored probe must be run from a disposable real logind
//! `session-*.scope`; a transient user service is not a logind session. That
//! probe records exact placement, while terminating
//! the real login scope remains an external disposable-login step because the
//! probe cannot survive its own scope teardown to report the result.

#![cfg(target_os = "linux")]

mod support;

use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Debug, PartialEq, Eq)]
struct ProcessIdentity {
    pid: u32,
    ppid: u32,
    sid: u32,
    pgid: u32,
    cgroup: String,
}

fn process_identity(pid: u32) -> ProcessIdentity {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    let fields: Vec<_> = stat[stat.rfind(')').unwrap() + 2..]
        .split_whitespace()
        .collect();
    ProcessIdentity {
        pid,
        ppid: fields[1].parse().unwrap(),
        pgid: fields[2].parse().unwrap(),
        sid: fields[3].parse().unwrap(),
        cgroup: fs::read_to_string(format!("/proc/{pid}/cgroup"))
            .unwrap()
            .trim()
            .to_string(),
    }
}

fn process_exists(pid: u32) -> bool {
    unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
}

fn peer_pid(stream: &UnixStream) -> u32 {
    let mut credentials: libc::ucred = unsafe { std::mem::zeroed() };
    let mut length = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let result = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            &mut credentials as *mut libc::ucred as *mut libc::c_void,
            &mut length,
        )
    };
    assert_eq!(
        result,
        0,
        "SO_PEERCRED failed: {}",
        io::Error::last_os_error()
    );
    credentials.pid.try_into().unwrap()
}

fn logind_session_scope(cgroup: &str) -> Option<&str> {
    let user_slice = format!("user-{}.slice", unsafe { libc::geteuid() });
    cgroup.lines().find_map(|line| {
        let (_, path) = line.split_once("::")?;
        let mut parts = path.trim_start_matches('/').split('/');
        if parts.next() != Some("user.slice") || parts.next() != Some(user_slice.as_str()) {
            return None;
        }
        let scope = parts.next()?;
        (parts.next().is_none() && scope.starts_with("session-") && scope.ends_with(".scope"))
            .then_some(scope)
    })
}

fn wait_for_process_exit(pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !process_exists(pid) {
            return true;
        }
        thread::sleep(Duration::from_millis(25));
    }
    !process_exists(pid)
}

fn request(socket: &Path, value: serde_json::Value) -> serde_json::Value {
    let mut stream = UnixStream::connect(socket).unwrap();
    serde_json::to_writer(&mut stream, &value).unwrap();
    stream.write_all(b"\n").unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

fn wait_for_pane_marker(socket: &Path, pane_id: &str, marker: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let response = request(
            socket,
            serde_json::json!({
                "id": "test:pane:read",
                "method": "pane.read",
                "params": {"pane_id": pane_id, "source": "recent", "lines": 50}
            }),
        );
        if response["result"]["read"]["text"]
            .as_str()
            .is_some_and(|text| text.contains(marker))
        {
            return;
        }
        thread::sleep(Duration::from_millis(25));
    }
    panic!("pane {pane_id} did not retain marker {marker}");
}

fn unique_base(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "axis-launch-{label}-{}-{nanos}",
        std::process::id()
    ))
}

fn app_dir(config_home: &Path) -> PathBuf {
    config_home.join(if cfg!(debug_assertions) {
        "axis-dev"
    } else {
        "axis"
    })
}

fn prepare_test_home(base: &Path) -> (PathBuf, PathBuf) {
    let config_home = base.join("config");
    let runtime_dir = base.join("runtime");
    fs::create_dir_all(app_dir(&config_home)).unwrap();
    fs::create_dir_all(&runtime_dir).unwrap();
    fs::write(
        app_dir(&config_home).join("config.toml"),
        "onboarding = false\n",
    )
    .unwrap();
    support::register_runtime_dir(&runtime_dir);
    (config_home, runtime_dir)
}

fn named_socket(config_home: &Path, session: &str) -> PathBuf {
    app_dir(config_home)
        .join("sessions")
        .join(session)
        .join("axis.sock")
}

fn named_client_socket(config_home: &Path, session: &str) -> PathBuf {
    app_dir(config_home)
        .join("sessions")
        .join(session)
        .join("axis-client.sock")
}

fn user_manager_command(program: &str) -> Command {
    let runtime = format!("/run/user/{}", unsafe { libc::geteuid() });
    let mut command = Command::new(program);
    command.env("XDG_RUNTIME_DIR", &runtime).env(
        "DBUS_SESSION_BUS_ADDRESS",
        format!("unix:path={runtime}/bus"),
    );
    command
}

fn server_pid(runtime_dir: &Path, session: &str) -> u32 {
    let needle = format!("AXIS_SESSION={session}");
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        for pid in support::axis_server_pids_for_runtime_dir(runtime_dir).unwrap() {
            if fs::read(format!("/proc/{pid}/environ")).is_ok_and(|env| {
                env.split(|byte| *byte == 0)
                    .any(|entry| entry == needle.as_bytes())
            }) {
                return pid;
            }
        }
        thread::sleep(Duration::from_millis(25));
    }
    panic!("server PID did not appear for session {session}");
}

struct TransientServiceServer {
    base: PathBuf,
    unit: String,
    session: String,
    helper_pid: u32,
    server_pid: u32,
    api_socket: PathBuf,
    client_socket: PathBuf,
}

struct PendingTransientService {
    base: PathBuf,
    runtime_dir: PathBuf,
    unit: String,
    armed: bool,
}

struct PaneWorkload {
    pid: u32,
    pane_id: String,
    pid_marker: PathBuf,
    output_marker: String,
}

struct HandoffTestCleanup {
    base: PathBuf,
    runtime_dir: PathBuf,
    child: Option<Child>,
}

impl Drop for HandoffTestCleanup {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Ok(pids) = support::axis_server_pids_for_runtime_dir(&self.runtime_dir) {
            for pid in pids {
                unsafe {
                    libc::kill(pid as libc::pid_t, libc::SIGKILL);
                }
                let _ = wait_for_process_exit(pid, Duration::from_secs(2));
            }
        }
        support::unregister_runtime_dir(&self.runtime_dir);
        let _ = fs::remove_dir_all(&self.base);
    }
}

impl Drop for PaneWorkload {
    fn drop(&mut self) {
        unsafe {
            libc::kill(self.pid as libc::pid_t, libc::SIGKILL);
        }
    }
}

impl TransientServiceServer {
    fn kill_helper_group(&self) {
        unsafe {
            libc::kill(-(self.helper_pid as libc::pid_t), libc::SIGKILL);
        }
    }

    fn kill_unit_cgroup(&self) {
        let _ = user_manager_command("systemctl")
            .args([
                "--user",
                "kill",
                "--kill-whom=all",
                "--signal=KILL",
                &self.unit,
            ])
            .status();
    }
}

fn stop_named_session(socket: &Path, session: &str) {
    let Ok(mut stream) = UnixStream::connect(socket) else {
        return;
    };
    let _ = serde_json::to_writer(
        &mut stream,
        &serde_json::json!({
            "id": "test:cleanup",
            "method": "session.stop",
            "params": {"session": session}
        }),
    );
    let _ = stream.write_all(b"\n");
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = BufReader::new(stream).read_line(&mut String::new());
}

fn stop_transient_unit(unit: &str) {
    let _ = user_manager_command("systemctl")
        .args(["--user", "kill", "--kill-whom=all", "--signal=KILL", unit])
        .status();
    let _ = user_manager_command("systemctl")
        .args(["--user", "stop", unit])
        .status();
}

impl Drop for PendingTransientService {
    fn drop(&mut self) {
        if self.armed {
            stop_transient_unit(&self.unit);
            if let Ok(pids) = support::axis_server_pids_for_runtime_dir(&self.runtime_dir) {
                for pid in pids {
                    unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
                    let _ = wait_for_process_exit(pid, Duration::from_secs(2));
                }
            }
            support::unregister_runtime_dir(&self.runtime_dir);
            let _ = fs::remove_dir_all(&self.base);
        }
    }
}

impl Drop for TransientServiceServer {
    fn drop(&mut self) {
        stop_named_session(&self.api_socket, &self.session);
        self.kill_helper_group();
        let _ = wait_for_process_exit(self.helper_pid, Duration::from_secs(2));
        stop_transient_unit(&self.unit);
        unsafe {
            libc::kill(self.server_pid as libc::pid_t, libc::SIGKILL);
        }
        let _ = wait_for_process_exit(self.server_pid, Duration::from_secs(2));
        support::unregister_runtime_dir(&self.base.join("runtime"));
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn spawn_remote_bridge_in_transient_service(label: &str, session: &str) -> TransientServiceServer {
    let base = unique_base(label);
    let (config_home, runtime_dir) = prepare_test_home(&base);
    let socket = named_socket(&config_home, session);
    let unit = format!("axis-launch-{}-{label}.service", std::process::id());
    let shell =
        r#""$1" --session "$2" remote-client-bridge </dev/null || true; exec sleep infinity"#;

    let output = user_manager_command("systemd-run")
        .args(["--user", "--collect", "--quiet"])
        .arg(format!("--unit={unit}"))
        .args([
            "--property=Type=exec",
            "--property=KillMode=process",
            "--property=RemainAfterExit=yes",
        ])
        .arg(format!(
            "--setenv=XDG_CONFIG_HOME={}",
            config_home.display()
        ))
        .arg(format!(
            "--setenv=XDG_RUNTIME_DIR={}",
            runtime_dir.display()
        ))
        .args(["/usr/bin/setsid", "/bin/sh", "-c", shell, "sh"])
        .arg(env!("CARGO_BIN_EXE_axis"))
        .arg(session)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "systemd-run failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let mut pending = PendingTransientService {
        base: base.clone(),
        runtime_dir: runtime_dir.clone(),
        unit: unit.clone(),
        armed: true,
    };
    support::wait_for_socket(&socket, Duration::from_secs(10));
    let server_pid = server_pid(&runtime_dir, session);
    let control_group = String::from_utf8(
        user_manager_command("systemctl")
            .args([
                "--user",
                "show",
                "--property=ControlGroup",
                "--value",
                &unit,
            ])
            .output()
            .unwrap()
            .stdout,
    )
    .unwrap();
    let cgroup_procs = Path::new("/sys/fs/cgroup")
        .join(control_group.trim().trim_start_matches('/'))
        .join("cgroup.procs");
    let helper_pid = fs::read_to_string(cgroup_procs)
        .unwrap()
        .lines()
        .filter_map(|line| line.parse::<u32>().ok())
        .filter(|pid| *pid != server_pid)
        .find(|pid| process_exists(*pid) && process_identity(*pid).sid == *pid)
        .expect("initiating helper session leader should remain in its unit");

    pending.armed = false;
    TransientServiceServer {
        base,
        unit,
        session: session.to_owned(),
        helper_pid,
        server_pid,
        api_socket: socket,
        client_socket: named_client_socket(&config_home, session),
    }
}

fn spawn_pane_workload(server: &TransientServiceServer) -> PaneWorkload {
    let created = request(
        &server.api_socket,
        serde_json::json!({
            "id": "test:workspace:create",
            "method": "workspace.create",
            "params": {"cwd": server.base, "focus": true}
        }),
    );
    let pane_id = created["result"]["root_pane"]["pane_id"]
        .as_str()
        .expect("workspace should create a root pane")
        .to_owned();
    let pid_marker = server.base.join("pane.pid");
    let output_marker = format!("axis-pane-survived-{}", std::process::id());
    let command = format!(
        "printf '{}\\n'; printf '%s\\n' \"$$\" > '{}'",
        output_marker,
        pid_marker.display()
    );
    let sent = request(
        &server.api_socket,
        serde_json::json!({
            "id": "test:pane:run",
            "method": "pane.send_input",
            "params": {"pane_id": pane_id, "text": command, "keys": ["Enter"]}
        }),
    );
    assert!(sent.get("error").is_none(), "pane command failed: {sent}");
    support::wait_for_file(&pid_marker, Duration::from_secs(5));
    let pid = fs::read_to_string(&pid_marker)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    wait_for_pane_marker(&server.api_socket, &pane_id, &output_marker);
    PaneWorkload {
        pid,
        pane_id,
        pid_marker,
        output_marker,
    }
}

#[test]
fn automated_startup_inventory_has_no_detach_bypass() {
    let autodetect = include_str!("../src/server/autodetect.rs");
    let session = include_str!("../src/session.rs");
    let handoff = include_str!("../src/server/handoff.rs");
    let remote = include_str!("../src/remote/unix.rs");

    assert!(autodetect.contains("launch_managed_server_daemon"));
    assert!(session.contains("launch_managed_server_daemon"));
    assert!(handoff.contains("launch_managed_handoff_import_daemon"));
    assert!(remote.contains("crate::server::autodetect::spawn_server_daemon()"));
    assert!(!session.contains("detach_server_daemon_command"));
    assert!(!handoff.contains("detach_server_daemon_command"));
}

#[test]
fn logind_scope_detection_rejects_user_manager_lookalikes() {
    let uid = unsafe { libc::geteuid() };
    let real = format!("0::/user.slice/user-{uid}.slice/session-c123.scope");
    let fake =
        format!("0::/user.slice/user-{uid}.slice/user@{uid}.service/app.slice/session-c123.scope");
    assert_eq!(logind_session_scope(&real), Some("session-c123.scope"));
    assert_eq!(logind_session_scope(&fake), None);
}

#[test]
fn explicit_server_stays_in_foreground_ownership() {
    let base = unique_base("foreground");
    let (config_home, runtime_dir) = prepare_test_home(&base);
    let session = "foreground";
    let socket = named_socket(&config_home, session);
    let parent = process_identity(std::process::id());
    let mut child = Command::new(env!("CARGO_BIN_EXE_axis"))
        .args(["--session", session, "server"])
        .env("XDG_CONFIG_HOME", &config_home)
        .env("XDG_RUNTIME_DIR", &runtime_dir)
        .env_remove("AXIS_SOCKET_PATH")
        .env_remove("AXIS_CLIENT_SOCKET_PATH")
        .env_remove("AXIS_ENV")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    support::wait_for_socket(&socket, Duration::from_secs(10));
    let child_identity = process_identity(child.id());
    eprintln!("foreground parent={parent:?} child={child_identity:?}");

    assert_eq!(child_identity.ppid, parent.pid);
    assert_eq!(child_identity.sid, parent.sid);
    assert_eq!(child_identity.pgid, parent.pgid);
    assert_eq!(child_identity.cgroup, parent.cgroup);

    child.kill().unwrap();
    child.wait().unwrap();
    support::unregister_runtime_dir(&runtime_dir);
    fs::remove_dir_all(base).unwrap();
}

#[test]
#[ignore = "pre-launch characterization: requires a disposable real logind session-*.scope"]
fn automated_server_escapes_real_logind_session_scope() {
    let current = process_identity(std::process::id());
    let scope = logind_session_scope(&current.cgroup).unwrap_or_else(|| {
        panic!(
            "run this probe from a disposable real logind session-*.scope; observed cgroup={}",
            current.cgroup
        )
    });
    let base = unique_base("logind-scope");
    let (config_home, runtime_dir) = prepare_test_home(&base);
    let session = "logind-scope";
    let socket = named_socket(&config_home, session);
    let mut bridge = Command::new(env!("CARGO_BIN_EXE_axis"))
        .args(["--session", session, "remote-client-bridge"])
        .env("XDG_CONFIG_HOME", &config_home)
        .env("XDG_RUNTIME_DIR", &runtime_dir)
        .env_remove("AXIS_SOCKET_PATH")
        .env_remove("AXIS_CLIENT_SOCKET_PATH")
        .env_remove("AXIS_ENV")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    support::wait_for_socket(&socket, Duration::from_secs(10));
    let pid = server_pid(&runtime_dir, session);
    let server = process_identity(pid);
    eprintln!("real logind placement scope={scope} test={current:?} server={server:?}");

    let _ = bridge.kill();
    let _ = bridge.wait();
    unsafe {
        libc::kill(pid as libc::pid_t, libc::SIGKILL);
    }
    let exited = wait_for_process_exit(pid, Duration::from_secs(2));
    support::unregister_runtime_dir(&runtime_dir);
    let _ = fs::remove_dir_all(&base);

    assert!(exited, "probe server cleanup failed for pid={pid}");
    assert_eq!(server.pid, server.sid, "server should be a setsid leader");
    assert_eq!(
        server.pid, server.pgid,
        "server should own its process group"
    );
    assert_ne!(
        server.cgroup, current.cgroup,
        "automated server remained in its initiating real logind scope {scope}"
    );
    assert!(
        logind_session_scope(&server.cgroup).is_none(),
        "automated server remained in logind scope {}",
        server.cgroup
    );
}

#[test]
fn automated_server_survives_helper_group_and_service_teardown() {
    let launched = spawn_remote_bridge_in_transient_service("teardown", "teardown");
    let workload = spawn_pane_workload(&launched);
    let helper = process_identity(launched.helper_pid);
    let before = process_identity(launched.server_pid);
    let pane_before = process_identity(workload.pid);
    eprintln!("before teardown helper={helper:?} server={before:?} pane={pane_before:?}");
    assert_eq!(before.pid, before.sid, "server should be a setsid leader");
    assert_eq!(
        before.pid, before.pgid,
        "server should own its process group"
    );
    assert!(!before.cgroup.contains(&launched.unit));
    assert!(before.cgroup.contains("/axis-server-"));
    assert_eq!(pane_before.cgroup, before.cgroup);

    launched.kill_helper_group();
    support::wait_for_socket(&launched.api_socket, Duration::from_secs(2));
    support::wait_for_socket(&launched.client_socket, Duration::from_secs(2));
    let after_helper = process_identity(launched.server_pid);
    let pane_after_helper = process_identity(workload.pid);
    eprintln!(
        "after helper killpg server={after_helper:?} pane={pane_after_helper:?} marker={}",
        workload.output_marker
    );
    assert_eq!(after_helper, before);
    assert_eq!(pane_after_helper, pane_before);

    launched.kill_unit_cgroup();
    let exited = wait_for_process_exit(launched.server_pid, Duration::from_secs(2));
    let after_service = process_identity(launched.server_pid);
    let pane_after_service = process_identity(workload.pid);
    let marker_pid = fs::read_to_string(&workload.pid_marker).unwrap();
    wait_for_pane_marker(
        &launched.api_socket,
        &workload.pane_id,
        &workload.output_marker,
    );
    eprintln!(
        "after service cgroup stop server={after_service:?} pane={pane_after_service:?} exited={exited} api_socket={} client_socket={} marker_pid={}",
        launched.api_socket.exists(),
        launched.client_socket.exists(),
        marker_pid.trim()
    );
    assert!(
        !exited,
        "durable server died with its initiating transient service"
    );
    assert_eq!(after_service, before);
    assert_eq!(pane_after_service, pane_before);
    assert_eq!(marker_pid.trim(), workload.pid.to_string());
    assert!(UnixStream::connect(&launched.api_socket).is_ok());
    assert!(UnixStream::connect(&launched.client_socket).is_ok());
    let log = fs::read_to_string(
        app_dir(&launched.base.join("config")).join("sessions/teardown/axis-server.log"),
    )
    .unwrap();
    assert!(
        !log.contains("event=\"shutdown_request\""),
        "scope teardown must not request server shutdown: {log}"
    );
}

#[test]
fn named_servers_require_independent_durable_owners() {
    let first = spawn_remote_bridge_in_transient_service("named-a", "named-a");
    let second = spawn_remote_bridge_in_transient_service("named-b", "named-b");
    first.kill_helper_group();
    second.kill_helper_group();

    let first_identity = process_identity(first.server_pid);
    let second_identity = process_identity(second.server_pid);
    eprintln!("named before stop first={first_identity:?} second={second_identity:?}");
    assert_ne!(first_identity.cgroup, second_identity.cgroup);

    first.kill_unit_cgroup();
    let first_exited = wait_for_process_exit(first.server_pid, Duration::from_secs(2));
    let second_alive = process_exists(second.server_pid);
    let second_socket_alive = UnixStream::connect(&second.api_socket).is_ok();
    eprintln!(
        "named after first owner stop first_pid={} exited={first_exited} second_pid={} alive={second_alive} socket_alive={second_socket_alive}",
        first.server_pid, second.server_pid
    );

    assert!(
        second_alive,
        "stopping first owner killed second named server"
    );
    assert!(
        second_socket_alive,
        "stopping first owner broke second named server socket"
    );
    assert!(
        !first_exited,
        "first named server died with its initiating service instead of a durable owner"
    );
}

#[test]
#[ignore = "opt-in real user-systemd live-handoff migration"]
fn legacy_systemd_kill_mode_migrates_without_losing_live_pane() {
    let launched = spawn_remote_bridge_in_transient_service("m", "m");
    let workload = spawn_pane_workload(&launched);
    let old_pid = launched.server_pid;
    let old_identity = process_identity(old_pid);
    let unit = old_identity
        .cgroup
        .lines()
        .find_map(|line| line.rsplit('/').next())
        .filter(|name| name.starts_with("axis-server-") && name.ends_with(".service"))
        .unwrap()
        .to_owned();
    let drop_in_dir = PathBuf::from(format!("/run/user/{}/systemd/user/{unit}.d", unsafe {
        libc::geteuid()
    }));
    fs::create_dir_all(&drop_in_dir).unwrap();
    fs::write(
        drop_in_dir.join("40-axis-test-legacy.conf"),
        "[Service]\nKillMode=control-group\n",
    )
    .unwrap();
    assert!(user_manager_command("systemctl")
        .args(["--user", "daemon-reload"])
        .status()
        .unwrap()
        .success());
    let kill_mode = || {
        String::from_utf8(
            user_manager_command("systemctl")
                .args(["--user", "show", &unit, "--property=KillMode", "--value"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap()
        .trim()
        .to_owned()
    };
    assert_eq!(kill_mode(), "control-group");
    eprintln!(
        "migration before unit={unit} server_pid={old_pid} pane_pid={} kill_mode=control-group",
        workload.pid
    );

    let response = request(
        &launched.api_socket,
        serde_json::json!({"id":"test:migration-handoff","method":"server.live_handoff","params":{}}),
    );
    assert!(
        response.get("error").is_none(),
        "handoff failed: {response}"
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    let replacement_pid = loop {
        let replacement = support::axis_server_pids_for_runtime_dir(&launched.base.join("runtime"))
            .unwrap()
            .into_iter()
            .find(|pid| *pid != old_pid);
        if let Some(pid) = replacement {
            break pid;
        }
        assert!(
            Instant::now() < deadline,
            "replacement server did not appear"
        );
        thread::sleep(Duration::from_millis(25));
    };
    support::wait_for_socket(&launched.api_socket, Duration::from_secs(10));
    assert_eq!(kill_mode(), "process");
    assert!(wait_for_process_exit(old_pid, Duration::from_secs(5)));
    assert!(process_exists(replacement_pid));
    assert!(process_exists(workload.pid));
    eprintln!(
        "migration after unit={unit} predecessor_pid={old_pid} replacement_pid={replacement_pid} pane_pid={} kill_mode={} pane_alive=true",
        workload.pid,
        kill_mode()
    );
    assert_eq!(
        fs::read_to_string(&workload.pid_marker).unwrap().trim(),
        workload.pid.to_string()
    );
    wait_for_pane_marker(
        &launched.api_socket,
        &workload.pane_id,
        &workload.output_marker,
    );

    let stop = Command::new(env!("CARGO_BIN_EXE_axis"))
        .args(["--session", "m", "server", "stop"])
        .env("XDG_CONFIG_HOME", launched.base.join("config"))
        .env("XDG_RUNTIME_DIR", launched.base.join("runtime"))
        .env_remove("AXIS_SOCKET_PATH")
        .env_remove("AXIS_CLIENT_SOCKET_PATH")
        .env_remove("AXIS_ENV")
        .output()
        .unwrap();
    assert!(
        stop.status.success(),
        "stop failed: {}",
        String::from_utf8_lossy(&stop.stderr)
    );
    assert!(wait_for_process_exit(
        replacement_pid,
        Duration::from_secs(5)
    ));
    eprintln!(
        "migration cleanup replacement_pid={replacement_pid} exited=true pane_pid={} pane_alive={}",
        workload.pid,
        process_exists(workload.pid)
    );
    let _ = fs::remove_dir_all(&drop_in_dir);
    let _ = user_manager_command("systemctl")
        .args(["--user", "daemon-reload"])
        .status();
}

#[test]
fn rejected_child_attestation_creates_no_public_socket() {
    let base = unique_base("attestation-failure");
    let (config_home, runtime_dir) = prepare_test_home(&base);
    let session = "attestation-failure";
    let api_socket = named_socket(&config_home, session);
    let client_socket = named_client_socket(&config_home, session);
    let attestation_dir = base.join("attestation");
    fs::create_dir(&attestation_dir).unwrap();

    let output = Command::new("/usr/bin/setsid")
        .arg(env!("CARGO_BIN_EXE_axis"))
        .args(["--session", session, "server"])
        .env("XDG_CONFIG_HOME", &config_home)
        .env("XDG_RUNTIME_DIR", &runtime_dir)
        .env("AXIS_MANAGED_DAEMON_OWNER", "process-session")
        .env(
            "AXIS_MANAGED_DAEMON_ATTESTATION",
            attestation_dir.join("ready"),
        )
        .env_remove("AXIS_SOCKET_PATH")
        .env_remove("AXIS_CLIENT_SOCKET_PATH")
        .env_remove("AXIS_ENV")
        .stdin(Stdio::null())
        .output()
        .unwrap();

    eprintln!(
        "attestation failure status={} stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    assert!(!output.status.success());
    assert!(!api_socket.exists());
    assert!(!client_socket.exists());
    assert!(!attestation_dir.join("ready").exists());

    support::unregister_runtime_dir(&runtime_dir);
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn legacy_handoff_import_bootstraps_managed_owner() {
    let base = unique_base("legacy-handoff");
    let (config_home, runtime_dir) = prepare_test_home(&base);
    let session = "legacy-handoff";
    let api_socket = named_socket(&config_home, session);
    let client_socket = named_client_socket(&config_home, session);
    let handoff_socket = base.join("handoff.sock");
    let listener = UnixListener::bind(&handoff_socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let token = "legacy-private-token";

    let bootstrap = Command::new(env!("CARGO_BIN_EXE_axis"))
        .args(["--session", session, "server", "--handoff-import"])
        .arg(&handoff_socket)
        .arg(token)
        .env("XDG_CONFIG_HOME", &config_home)
        .env("XDG_RUNTIME_DIR", &runtime_dir)
        .env_remove("AXIS_SOCKET_PATH")
        .env_remove("AXIS_CLIENT_SOCKET_PATH")
        .env_remove("AXIS_MANAGED_DAEMON_OWNER")
        .env_remove("AXIS_MANAGED_DAEMON_ATTESTATION")
        .env_remove("AXIS_ENV")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut cleanup = HandoffTestCleanup {
        base: base.clone(),
        runtime_dir: runtime_dir.clone(),
        child: Some(bootstrap),
    };

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(err) if err.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(25));
            }
            Err(err) => panic!("managed handoff importer did not connect: {err}"),
        }
    };
    let importer_pid = peer_pid(&stream);
    let importer = process_identity(importer_pid);
    let mut token_line = String::new();
    BufReader::new(&mut stream)
        .read_line(&mut token_line)
        .unwrap();
    assert_eq!(token_line.trim_end(), token);
    assert_eq!(importer.pid, importer.sid);
    assert_eq!(importer.pid, importer.pgid);
    assert!(
        importer.cgroup.contains("/axis-server-"),
        "legacy handoff importer was not durably managed: {importer:?}"
    );
    assert!(!api_socket.exists());
    assert!(!client_socket.exists());

    let output = cleanup.child.take().unwrap().wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "legacy bootstrap failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    drop(stream);
    assert!(
        wait_for_process_exit(importer_pid, Duration::from_secs(5)),
        "managed importer survived the closed legacy exchange"
    );

    drop(listener);
}

#[test]
fn handoff_import_identity_without_attestation_fails_before_connect() {
    let base = unique_base("handoff-attestation-failure");
    let (config_home, runtime_dir) = prepare_test_home(&base);
    let session = "handoff-attestation-failure";
    let api_socket = named_socket(&config_home, session);
    let client_socket = named_client_socket(&config_home, session);
    let handoff_socket = base.join("handoff.sock");
    let listener = UnixListener::bind(&handoff_socket).unwrap();
    listener.set_nonblocking(true).unwrap();

    let child = Command::new(env!("CARGO_BIN_EXE_axis"))
        .args(["--session", session, "server", "--handoff-import"])
        .arg(&handoff_socket)
        .arg("private-token")
        .arg(base.join("handoff.owner"))
        .env("XDG_CONFIG_HOME", &config_home)
        .env("XDG_RUNTIME_DIR", &runtime_dir)
        .env_remove("AXIS_SOCKET_PATH")
        .env_remove("AXIS_CLIENT_SOCKET_PATH")
        .env_remove("AXIS_MANAGED_DAEMON_OWNER")
        .env_remove("AXIS_MANAGED_DAEMON_ATTESTATION")
        .env_remove("AXIS_ENV")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut cleanup = HandoffTestCleanup {
        base: base.clone(),
        runtime_dir: runtime_dir.clone(),
        child: Some(child),
    };

    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = cleanup.child.as_mut().unwrap().try_wait().unwrap() {
            break status;
        }
        match listener.accept() {
            Ok(_) => panic!("unattested handoff importer connected to the private socket"),
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
            Err(err) => panic!("failed to inspect handoff listener: {err}"),
        }
        assert!(
            Instant::now() < deadline,
            "unattested handoff importer did not exit"
        );
        thread::sleep(Duration::from_millis(10));
    };
    let mut stderr = String::new();
    cleanup
        .child
        .as_mut()
        .unwrap()
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut stderr)
        .unwrap();
    cleanup.child.take();

    assert!(!status.success());
    assert!(
        stderr.contains("handoff import requires managed ownership attestation"),
        "unexpected importer error: {stderr}"
    );
    assert!(!api_socket.exists());
    assert!(!client_socket.exists());

    drop(listener);
}

#[test]
fn delayed_concurrent_managed_starts_do_not_stop_the_winner() {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let base = std::env::temp_dir().join(format!("alc-{}-{nanos}", std::process::id()));
    let (config_home, runtime_dir) = prepare_test_home(&base);
    let session = "concurrent";
    let socket = named_socket(&config_home, session);
    let spawn_bridge = |delay_attestation: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_axis"));
        command
            .args(["--session", session, "remote-client-bridge"])
            .env("XDG_CONFIG_HOME", &config_home)
            .env("XDG_RUNTIME_DIR", &runtime_dir)
            .env_remove("AXIS_SOCKET_PATH")
            .env_remove("AXIS_CLIENT_SOCKET_PATH")
            .env_remove("AXIS_ENV")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        if delay_attestation {
            command.env("AXIS_TEST_MANAGED_ATTESTATION_DELAY", "1");
        }
        command.spawn().unwrap()
    };

    let first = spawn_bridge(true);
    thread::sleep(Duration::from_millis(250));
    let second = spawn_bridge(false);
    support::wait_for_socket(&socket, Duration::from_secs(10));
    let first = first.wait_with_output().unwrap();
    let second = second.wait_with_output().unwrap();
    assert!(
        first.status.success(),
        "first launcher failed: {}",
        String::from_utf8_lossy(&first.stderr)
    );
    assert!(
        second.status.success(),
        "second launcher failed: {}",
        String::from_utf8_lossy(&second.stderr)
    );

    let pid = server_pid(&runtime_dir, session);
    let identity = process_identity(pid);
    let matching = support::axis_server_pids_for_runtime_dir(&runtime_dir)
        .unwrap()
        .into_iter()
        .filter(|candidate| {
            fs::read(format!("/proc/{candidate}/environ")).is_ok_and(|env| {
                env.split(|byte| *byte == 0)
                    .any(|entry| entry == format!("AXIS_SESSION={session}").as_bytes())
            })
        })
        .collect::<Vec<_>>();
    eprintln!("concurrent owner={identity:?} matching_pids={matching:?}");
    assert_eq!(matching, vec![pid]);
    assert!(identity.cgroup.contains("/axis-server-"));

    let stop = Command::new(env!("CARGO_BIN_EXE_axis"))
        .args(["--session", session, "server", "stop"])
        .env("XDG_CONFIG_HOME", &config_home)
        .env("XDG_RUNTIME_DIR", &runtime_dir)
        .env_remove("AXIS_SOCKET_PATH")
        .env_remove("AXIS_CLIENT_SOCKET_PATH")
        .env_remove("AXIS_ENV")
        .output()
        .unwrap();
    assert!(
        stop.status.success(),
        "stop failed: {}",
        String::from_utf8_lossy(&stop.stderr)
    );
    assert!(wait_for_process_exit(pid, Duration::from_secs(2)));
    support::unregister_runtime_dir(&runtime_dir);
    fs::remove_dir_all(base).unwrap();
}
