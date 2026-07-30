//! Integration tests for auto-detect launch behavior.

#![cfg(not(target_os = "macos"))]

mod support;

use std::fs;
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use serde_json::Value;
use support::{
    cleanup_test_base, register_runtime_dir, register_spawned_axis_pid, unregister_spawned_axis_pid,
};

fn unique_test_dir() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    PathBuf::from(format!(
        "/tmp/axis-autodetect-test-{}-{nanos}",
        std::process::id()
    ))
}

struct SpawnedAxis {
    _master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
}

impl Drop for SpawnedAxis {
    fn drop(&mut self) {
        let pid = self.child.process_id();
        let _ = self.child.kill();
        if let Some(pid) = pid {
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                let mut status = 0;
                let result =
                    unsafe { libc::waitpid(pid as libc::pid_t, &mut status, libc::WNOHANG) };
                if result == pid as libc::pid_t || result == -1 {
                    break;
                }
                thread::sleep(Duration::from_millis(20));
            }
            unregister_spawned_axis_pid(Some(pid));
        }
    }
}

fn cleanup_spawned_axis(spawned: SpawnedAxis, base: PathBuf) {
    drop(spawned);
    cleanup_test_base(&base);
}

fn test_lock() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn prepare(config_home: &Path, runtime_dir: &Path) {
    fs::create_dir_all(config_home.join("axis-dev")).unwrap();
    fs::create_dir_all(runtime_dir).unwrap();
    register_runtime_dir(runtime_dir);
    fs::write(
        config_home.join("axis-dev/config.toml"),
        "onboarding = false\n",
    )
    .unwrap();
}

fn spawn_axis(
    config_home: &Path,
    runtime_dir: &Path,
    socket: Option<&Path>,
    args: &[&str],
) -> SpawnedAxis {
    prepare(config_home, runtime_dir);
    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
    let mut command = CommandBuilder::new(env!("CARGO_BIN_EXE_axis"));
    for arg in args {
        command.arg(arg);
    }
    command.env("XDG_CONFIG_HOME", config_home);
    command.env("XDG_RUNTIME_DIR", runtime_dir);
    command.env("SHELL", "/bin/sh");
    command.env_remove("AXIS_ENV");
    command.env_remove("AXIS_SESSION");
    if let Some(socket) = socket {
        command.env("AXIS_SOCKET_PATH", socket);
    } else {
        command.env_remove("AXIS_SOCKET_PATH");
    }
    let child = pair.slave.spawn_command(command).unwrap();
    register_spawned_axis_pid(child.process_id());
    drop(pair.slave);
    SpawnedAxis {
        _master: pair.master,
        child,
    }
}

fn run_cli(socket: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_axis"))
        .args(args)
        .env("AXIS_SOCKET_PATH", socket)
        .env_remove("AXIS_SESSION")
        .output()
        .unwrap()
}

fn cli_json(socket: &Path, args: &[&str]) -> Value {
    let output = run_cli(socket, args);
    assert!(
        output.status.success(),
        "axis {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "axis {} returned invalid ProtoJSON: {error}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stdout)
        )
    })
}

fn wait_for_link(socket: &Path, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        let output = run_cli(socket, &["link", "inspect"]);
        if output.status.success()
            && serde_json::from_slice::<Value>(&output.stdout)
                .is_ok_and(|value| value["linkInspection"].is_object())
        {
            return;
        }
        thread::sleep(Duration::from_millis(25));
    }
    panic!("Link endpoint did not become ready at {}", socket.display());
}

fn wait_for_log_contains(path: &Path, needle: &str, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if fs::read_to_string(path).is_ok_and(|content| content.contains(needle)) {
            return;
        }
        thread::sleep(Duration::from_millis(25));
    }
    panic!(
        "log {} did not contain {:?}. content:\n{}",
        path.display(),
        needle,
        fs::read_to_string(path).unwrap_or_default()
    );
}

fn process_exists(pid: u32) -> bool {
    let result = unsafe { libc::kill(pid as i32, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

fn workspace_count(socket: &Path) -> usize {
    cli_json(socket, &["workspace", "list"])["workspaceList"]["workspaces"]
        .as_array()
        .map_or(0, Vec::len)
}

fn sockets_in(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_socket()))
        .map(|entry| entry.path())
        .collect()
}

#[test]
fn auto_detect_no_server_spawns_server_and_attaches() {
    let _lock = test_lock();
    let base = unique_test_dir();
    let config = base.join("config");
    let runtime = base.join("runtime");
    let socket = runtime.join("axis.sock");
    assert!(!socket.exists());

    let axis = spawn_axis(&config, &runtime, Some(&socket), &[]);
    wait_for_link(&socket, Duration::from_secs(10));
    assert!(socket.exists());
    assert!(process_exists(axis.child.process_id().unwrap()));

    cleanup_spawned_axis(axis, base);
}

#[test]
fn auto_detect_server_running_attaches_directly() {
    let _lock = test_lock();
    let base = unique_test_dir();
    let config = base.join("config");
    let runtime = base.join("runtime");
    let socket = runtime.join("axis.sock");
    let server = spawn_axis(&config, &runtime, Some(&socket), &["server"]);
    wait_for_link(&socket, Duration::from_secs(10));
    let server_pid = server.child.process_id().unwrap();

    let client = spawn_axis(&config, &runtime, Some(&socket), &[]);
    thread::sleep(Duration::from_millis(500));
    assert!(process_exists(client.child.process_id().unwrap()));
    assert!(process_exists(server_pid));
    assert!(cli_json(&socket, &["link", "inspect"])["linkInspection"].is_object());

    cleanup_spawned_axis(client, PathBuf::from("/nonexistent"));
    cleanup_spawned_axis(server, base);
}

#[test]
fn auto_detect_socket_path_consistency() {
    let _lock = test_lock();
    let base = unique_test_dir();
    let config = base.join("config");
    let runtime = base.join("runtime");
    let socket = runtime.join("custom-axis.sock");
    let axis = spawn_axis(&config, &runtime, Some(&socket), &[]);

    wait_for_link(&socket, Duration::from_secs(10));
    assert!(socket.exists());
    assert_eq!(sockets_in(&runtime), vec![socket.clone()]);

    cleanup_spawned_axis(axis, base);
}

#[test]
fn no_session_flag_runs_in_process_without_runtime_socket() {
    let _lock = test_lock();
    let base = unique_test_dir();
    let config = base.join("config");
    let runtime = base.join("runtime");
    let socket = runtime.join("axis.sock");
    let axis = spawn_axis(&config, &runtime, Some(&socket), &["--no-session"]);
    let log = config.join("axis-dev/axis.log");

    wait_for_log_contains(
        &log,
        "event=\"app.startup\" subsystem=\"app\"",
        Duration::from_secs(10),
    );
    assert!(process_exists(axis.child.process_id().unwrap()));
    assert!(
        !socket.exists(),
        "--no-session must not create a Link socket"
    );
    assert!(sockets_in(&runtime).is_empty());

    cleanup_spawned_axis(axis, base);
}

#[test]
fn cli_subcommands_return_ratified_protojson_variants() {
    let _lock = test_lock();
    let base = unique_test_dir();
    let config = base.join("config");
    let runtime = base.join("runtime");
    let socket = runtime.join("axis.sock");
    let server = spawn_axis(&config, &runtime, Some(&socket), &["server"]);
    wait_for_link(&socket, Duration::from_secs(10));

    let workspaces = cli_json(&socket, &["workspace", "list"]);
    assert!(workspaces["workspaceList"].is_object(), "{workspaces}");
    assert!(workspaces.get("result").is_none(), "{workspaces}");
    let panes = cli_json(&socket, &["pane", "list"]);
    assert!(panes["paneList"].is_object(), "{panes}");
    assert!(panes.get("result").is_none(), "{panes}");

    cleanup_spawned_axis(server, base);
}

#[test]
fn auto_detect_server_persists_and_reattaches() {
    let _lock = test_lock();
    let base = unique_test_dir();
    let config = base.join("config");
    let runtime = base.join("runtime");
    let socket = runtime.join("axis.sock");
    let client1 = spawn_axis(&config, &runtime, Some(&socket), &[]);
    wait_for_link(&socket, Duration::from_secs(10));
    let before = workspace_count(&socket);
    drop(client1);

    wait_for_link(&socket, Duration::from_secs(10));
    assert_eq!(workspace_count(&socket), before);
    let client2 = spawn_axis(&config, &runtime, Some(&socket), &[]);
    thread::sleep(Duration::from_millis(500));
    assert!(process_exists(client2.child.process_id().unwrap()));
    assert_eq!(workspace_count(&socket), before);

    cleanup_spawned_axis(client2, PathBuf::from("/nonexistent"));
    cleanup_test_base(&base);
}

#[test]
fn auto_detect_default_socket_path_from_config_dir() {
    let _lock = test_lock();
    let base = unique_test_dir();
    let config = base.join("config");
    let runtime = base.join("runtime");
    let socket = config.join("axis-dev/axis.sock");
    let server = spawn_axis(&config, &runtime, None, &["server"]);

    wait_for_link(&socket, Duration::from_secs(10));
    assert!(socket.exists());
    assert!(sockets_in(&runtime).is_empty());

    cleanup_spawned_axis(server, base);
}

#[test]
fn auto_detect_writes_client_and_server_logs_to_separate_files() {
    let _lock = test_lock();
    let base = unique_test_dir();
    let config = base.join("config");
    let runtime = base.join("runtime");
    let socket = runtime.join("axis.sock");
    let spawned = spawn_axis(&config, &runtime, Some(&socket), &[]);
    wait_for_link(&socket, Duration::from_secs(10));

    wait_for_log_contains(
        &config.join("axis-dev/axis-client.log"),
        "event=\"app.startup\" subsystem=\"client\"",
        Duration::from_secs(10),
    );
    wait_for_log_contains(
        &config.join("axis-dev/axis-server.log"),
        "event=\"app.startup\" subsystem=\"server\"",
        Duration::from_secs(10),
    );
    assert!(!fs::read_to_string(config.join("axis-dev/axis.log"))
        .unwrap_or_default()
        .contains("subsystem=\"client\""));

    cleanup_spawned_axis(spawned, base);
}

#[test]
fn no_session_writes_startup_logs_to_monolith_file() {
    let _lock = test_lock();
    let base = unique_test_dir();
    let config = base.join("config");
    let runtime = base.join("runtime");
    let socket = runtime.join("axis.sock");
    let spawned = spawn_axis(&config, &runtime, Some(&socket), &["--no-session"]);

    wait_for_log_contains(
        &config.join("axis-dev/axis.log"),
        "event=\"app.startup\" subsystem=\"app\"",
        Duration::from_secs(10),
    );
    assert!(!socket.exists());

    cleanup_spawned_axis(spawned, base);
}

#[test]
fn auto_detect_respects_nested_guard_before_auto_attach() {
    let _lock = test_lock();
    let base = unique_test_dir();
    let config = base.join("config");
    let runtime = base.join("runtime");
    let socket = runtime.join("axis.sock");
    let server = spawn_axis(&config, &runtime, Some(&socket), &["server"]);
    wait_for_link(&socket, Duration::from_secs(10));
    let before = workspace_count(&socket);

    let output = Command::new(env!("CARGO_BIN_EXE_axis"))
        .env("XDG_CONFIG_HOME", &config)
        .env("XDG_RUNTIME_DIR", &runtime)
        .env("AXIS_SOCKET_PATH", &socket)
        .env("AXIS_ENV", "1")
        .env_remove("AXIS_SESSION")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("nested axis is disabled by default"));
    assert_eq!(workspace_count(&socket), before);

    cleanup_spawned_axis(server, base);
}
