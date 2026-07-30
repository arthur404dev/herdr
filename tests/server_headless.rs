//! Integration tests for headless server mode through the canonical Axis Link socket.

mod support;

use std::fs;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use support::{
    cleanup_test_base, register_runtime_dir, register_spawned_axis_pid, unregister_spawned_axis_pid,
};

fn unique_test_dir() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    PathBuf::from(format!(
        "/tmp/axis-server-test-{}-{nanos}",
        std::process::id()
    ))
}

struct SpawnedAxis {
    _master: Option<Box<dyn MasterPty + Send>>,
    child: Box<dyn Child + Send + Sync>,
}

impl SpawnedAxis {
    fn close_master(&mut self) {
        drop(self._master.take());
    }
}

impl Drop for SpawnedAxis {
    fn drop(&mut self) {
        let pid = self.child.process_id();
        let _ = self.child.kill();
        self.close_master();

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

fn link_command(socket: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_axis"))
        .args(args)
        .env("AXIS_SOCKET_PATH", socket)
        .env_remove("AXIS_ENV")
        .output()
        .unwrap()
}

fn wait_for_link(socket: &Path, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        let output = link_command(socket, &["link", "inspect"]);
        if output.status.success()
            && serde_json::from_slice::<serde_json::Value>(&output.stdout)
                .is_ok_and(|value| value["linkInspection"].is_object())
        {
            return;
        }
        thread::sleep(Duration::from_millis(25));
    }
    panic!("Link endpoint did not become ready at {}", socket.display());
}

fn spawn_server(config_home: &Path, runtime_dir: &Path, link_socket: &Path) -> SpawnedAxis {
    fs::create_dir_all(config_home.join("axis")).unwrap();
    fs::create_dir_all(runtime_dir).unwrap();
    register_runtime_dir(runtime_dir);
    fs::write(config_home.join("axis/config.toml"), "onboarding = false\n").unwrap();

    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();

    let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_axis"));
    cmd.arg("server");
    cmd.env("XDG_CONFIG_HOME", config_home);
    cmd.env("XDG_RUNTIME_DIR", runtime_dir);
    cmd.env("AXIS_SOCKET_PATH", link_socket);
    cmd.env("SHELL", "/bin/sh");
    cmd.env_remove("AXIS_ENV");

    let child = pair.slave.spawn_command(cmd).unwrap();
    register_spawned_axis_pid(child.process_id());
    drop(pair.slave);

    SpawnedAxis {
        _master: Some(pair.master),
        child,
    }
}

#[test]
fn server_creates_canonical_link_socket() {
    let _lock = test_lock();
    let base = unique_test_dir();
    let config_home = base.join("config");
    let runtime_dir = base.join("runtime");
    let link_socket = runtime_dir.join("axis.sock");
    let spawned = spawn_server(&config_home, &runtime_dir, &link_socket);

    wait_for_link(&link_socket, Duration::from_secs(10));
    assert!(fs::metadata(&link_socket).unwrap().file_type().is_socket());
    assert_eq!(
        fs::read_dir(&runtime_dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_socket()))
            .count(),
        1,
        "server should expose only the canonical Link socket"
    );

    cleanup_spawned_axis(spawned, base);
}

#[test]
fn server_starts_without_terminal() {
    let _lock = test_lock();
    let base = unique_test_dir();
    let config_home = base.join("config");
    let runtime_dir = base.join("runtime");
    let link_socket = runtime_dir.join("axis.sock");
    let spawned = spawn_server(&config_home, &runtime_dir, &link_socket);

    wait_for_link(&link_socket, Duration::from_secs(10));
    if let Some(pid) = spawned.child.process_id() {
        assert_eq!(unsafe { libc::kill(pid as libc::pid_t, 0) }, 0);
    }

    cleanup_spawned_axis(spawned, base);
}

#[test]
fn server_link_responds_to_typed_inspect() {
    let _lock = test_lock();
    let base = unique_test_dir();
    let config_home = base.join("config");
    let runtime_dir = base.join("runtime");
    let link_socket = runtime_dir.join("axis.sock");
    let spawned = spawn_server(&config_home, &runtime_dir, &link_socket);

    wait_for_link(&link_socket, Duration::from_secs(10));
    let output = link_command(&link_socket, &["link", "inspect"]);
    assert!(output.status.success());
    assert!(
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()["linkInspection"]
            .is_object()
    );

    cleanup_spawned_axis(spawned, base);
}

#[test]
fn server_removes_link_socket_on_exit() {
    let _lock = test_lock();
    let base = unique_test_dir();
    let config_home = base.join("config");
    let runtime_dir = base.join("runtime");
    let link_socket = runtime_dir.join("axis.sock");
    let mut spawned = spawn_server(&config_home, &runtime_dir, &link_socket);
    wait_for_link(&link_socket, Duration::from_secs(10));

    let _ = spawned.child.kill();
    spawned.close_master();
    let _ = spawned.child.wait();
    thread::sleep(Duration::from_millis(300));
    if link_socket.exists() {
        assert!(UnixStream::connect(&link_socket).is_err());
    }

    drop(spawned);
    cleanup_test_base(&base);
}

#[test]
fn server_cleans_up_stale_link_socket() {
    let _lock = test_lock();
    let base = unique_test_dir();
    let config_home = base.join("config");
    let runtime_dir = base.join("runtime");
    let link_socket = runtime_dir.join("axis.sock");

    fs::create_dir_all(&runtime_dir).unwrap();
    register_runtime_dir(&runtime_dir);
    drop(UnixListener::bind(&link_socket).unwrap());

    let spawned = spawn_server(&config_home, &runtime_dir, &link_socket);
    wait_for_link(&link_socket, Duration::from_secs(10));

    cleanup_spawned_axis(spawned, base);
}

#[test]
fn duplicate_server_start_fails_gracefully() {
    let _lock = test_lock();
    let base = unique_test_dir();
    let config_home = base.join("config");
    let runtime_dir = base.join("runtime");
    let link_socket = runtime_dir.join("axis.sock");
    let spawned = spawn_server(&config_home, &runtime_dir, &link_socket);
    wait_for_link(&link_socket, Duration::from_secs(10));

    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
    let mut cmd = CommandBuilder::new(env!("CARGO_BIN_EXE_axis"));
    cmd.arg("server");
    cmd.env("XDG_CONFIG_HOME", &config_home);
    cmd.env("XDG_RUNTIME_DIR", &runtime_dir);
    cmd.env("AXIS_SOCKET_PATH", &link_socket);
    cmd.env("SHELL", "/bin/sh");
    cmd.env_remove("AXIS_ENV");

    let mut duplicate = pair.slave.spawn_command(cmd).unwrap();
    register_spawned_axis_pid(duplicate.process_id());
    drop(pair.slave);
    let status = duplicate.wait().unwrap();
    unregister_spawned_axis_pid(duplicate.process_id());
    assert!(!status.success());

    cleanup_spawned_axis(spawned, base);
}
