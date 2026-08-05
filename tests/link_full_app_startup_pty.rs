//! Production FullApp startup coverage through a real PTY.

#![cfg(not(target_os = "macos"))]

mod support;

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use serde_json::Value;
use support::{
    cleanup_test_base, register_runtime_dir, register_spawned_axis_pid, unregister_spawned_axis_pid,
};

const COLS: u16 = 187;
const ROWS: u16 = 44;

fn unique_test_dir() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    PathBuf::from(format!(
        "/tmp/axis-link-full-app-startup-{}-{nanos}",
        std::process::id()
    ))
}

struct PtyAxis {
    _master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    output: Arc<Mutex<Vec<u8>>>,
    child: Box<dyn Child + Send + Sync>,
}

impl PtyAxis {
    fn write_all(&mut self, bytes: &[u8]) {
        self.writer.write_all(bytes).unwrap();
        self.writer.flush().unwrap();
    }

    fn output(&self) -> String {
        let output = self
            .output
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        strip_terminal_escapes(&output)
    }
}

fn strip_terminal_escapes(bytes: &[u8]) -> String {
    let mut visible = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != 0x1b {
            visible.push(bytes[index]);
            index += 1;
        } else if bytes.get(index + 1) == Some(&b'[') {
            index += 2;
            while index < bytes.len() && !(0x40..=0x7e).contains(&bytes[index]) {
                index += 1;
            }
            index += usize::from(index < bytes.len());
        } else {
            index += 2;
        }
    }
    String::from_utf8_lossy(&visible).into_owned()
}

impl Drop for PtyAxis {
    fn drop(&mut self) {
        let pid = self.child.process_id();
        let _ = self.child.kill();
        if let Some(pid) = pid {
            unregister_spawned_axis_pid(Some(pid));
        }
    }
}

fn app_dir(config_home: &Path) -> PathBuf {
    config_home.join("axis-dev")
}

fn stable_config_path(config_home: &Path) -> PathBuf {
    config_home.join("axis/config.toml")
}

fn prepare(config_home: &Path, runtime_dir: &Path, config_toml: &str) {
    // axis-dev keeps runtime files isolated but intentionally shares axis/config.toml.
    fs::create_dir_all(app_dir(config_home)).unwrap();
    fs::create_dir_all(config_home.join("axis")).unwrap();
    fs::create_dir_all(runtime_dir).unwrap();
    fs::create_dir_all(runtime_dir.parent().unwrap().join("state")).unwrap();
    register_runtime_dir(runtime_dir);
    fs::write(stable_config_path(config_home), config_toml).unwrap();
}

fn spawn_pty_axis(
    config_home: &Path,
    runtime_dir: &Path,
    socket: &Path,
    args: &[&str],
    size: PtySize,
) -> PtyAxis {
    spawn_pty_axis_with_path(config_home, runtime_dir, socket, args, size, None)
}

fn spawn_pty_axis_with_path(
    config_home: &Path,
    runtime_dir: &Path,
    socket: &Path,
    args: &[&str],
    size: PtySize,
    path: Option<&Path>,
) -> PtyAxis {
    spawn_pty_axis_with_optional_socket(config_home, runtime_dir, Some(socket), args, size, path)
}

fn spawn_pty_axis_with_optional_socket(
    config_home: &Path,
    runtime_dir: &Path,
    socket: Option<&Path>,
    args: &[&str],
    size: PtySize,
    path: Option<&Path>,
) -> PtyAxis {
    spawn_pty_axis_from(
        Path::new(env!("CARGO_BIN_EXE_axis")),
        config_home,
        runtime_dir,
        socket,
        args,
        size,
        path,
    )
}

fn spawn_pty_axis_from(
    executable: &Path,
    config_home: &Path,
    runtime_dir: &Path,
    socket: Option<&Path>,
    args: &[&str],
    size: PtySize,
    path: Option<&Path>,
) -> PtyAxis {
    let pair = native_pty_system().openpty(size).unwrap();
    let mut command = CommandBuilder::new(executable);
    command.args(args);
    command.env("XDG_CONFIG_HOME", config_home);
    command.env("XDG_RUNTIME_DIR", runtime_dir);
    command.env(
        "XDG_STATE_HOME",
        runtime_dir.parent().unwrap().join("state"),
    );
    if let Some(socket) = socket {
        command.env("AXIS_SOCKET_PATH", socket);
    } else {
        command.env_remove("AXIS_SOCKET_PATH");
    }
    command.env("SHELL", "/bin/sh");
    if let Some(path) = path {
        command.env("PATH", format!("{}:/usr/bin:/bin", path.display()));
        command.env("AXIS_TEST_AXIS", env!("CARGO_BIN_EXE_axis"));
    }
    command.env_remove("AXIS_CONFIG_PATH");
    command.env_remove("AXIS_STARTUP_CWD");
    command.env_remove("AXIS_ENV");
    command.env_remove("AXIS_SESSION");
    command.env_remove("AXIS_PANE_ID");
    command.env_remove("AXIS_TAB_ID");
    command.env_remove("AXIS_WORKSPACE_ID");

    let child = pair.slave.spawn_command(command).unwrap();
    register_spawned_axis_pid(child.process_id());
    drop(pair.slave);

    let output = Arc::new(Mutex::new(Vec::new()));
    let reader_output = output.clone();
    let mut reader = pair.master.try_clone_reader().unwrap();
    thread::spawn(move || {
        let mut buffer = [0; 4096];
        while let Ok(read) = reader.read(&mut buffer) {
            if read == 0 {
                break;
            }
            reader_output
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .extend_from_slice(&buffer[..read]);
        }
    });

    PtyAxis {
        writer: pair.master.take_writer().unwrap(),
        _master: pair.master,
        output,
        child,
    }
}

fn run_cli(config_home: &Path, runtime_dir: &Path, socket: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_axis"))
        .args(args)
        .env("XDG_CONFIG_HOME", config_home)
        .env("XDG_RUNTIME_DIR", runtime_dir)
        .env(
            "XDG_STATE_HOME",
            runtime_dir.parent().unwrap().join("state"),
        )
        .env("AXIS_SOCKET_PATH", socket)
        .env_remove("AXIS_CONFIG_PATH")
        .env_remove("AXIS_STARTUP_CWD")
        .env_remove("AXIS_ENV")
        .env_remove("AXIS_SESSION")
        .env_remove("AXIS_PANE_ID")
        .env_remove("AXIS_TAB_ID")
        .env_remove("AXIS_WORKSPACE_ID")
        .output()
        .unwrap()
}

fn cli_json(config_home: &Path, runtime_dir: &Path, socket: &Path, args: &[&str]) -> Value {
    let output = run_cli(config_home, runtime_dir, socket, args);
    assert!(
        output.status.success(),
        "axis {} failed:\n{}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn run_remote_cli(config_home: &Path, runtime_dir: &Path, path: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_axis"))
        .args(args)
        .env("XDG_CONFIG_HOME", config_home)
        .env("XDG_RUNTIME_DIR", runtime_dir)
        .env(
            "XDG_STATE_HOME",
            runtime_dir.parent().unwrap().join("state"),
        )
        .env("PATH", format!("{}:/usr/bin:/bin", path.display()))
        .env("AXIS_TEST_AXIS", env!("CARGO_BIN_EXE_axis"))
        .env_remove("AXIS_SOCKET_PATH")
        .env_remove("AXIS_CONFIG_PATH")
        .env_remove("AXIS_STARTUP_CWD")
        .env_remove("AXIS_ENV")
        .env_remove("AXIS_SESSION")
        .output()
        .unwrap()
}

fn remote_catalog_json(config_home: &Path, runtime_dir: &Path, path: &Path) -> Value {
    let output = run_remote_cli(config_home, runtime_dir, path, &["catalog", "--json"]);
    assert!(
        output.status.success(),
        "remote catalog failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn wait_until(timeout: Duration, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if condition() {
            return;
        }
        thread::sleep(Duration::from_millis(25));
    }
    assert!(
        condition(),
        "condition did not become true within {timeout:?}"
    );
}

fn wait_for_link(config_home: &Path, runtime_dir: &Path, socket: &Path) {
    wait_until(Duration::from_secs(5), || {
        run_cli(config_home, runtime_dir, socket, &["link", "inspect"])
            .status
            .success()
    });
}

fn wait_for_pty(axis: &PtyAxis, needle: &str) {
    wait_for_pty_with_timeout(axis, needle, Duration::from_secs(5));
}

fn wait_for_pty_with_timeout(axis: &PtyAxis, needle: &str, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if axis.output().contains(needle) {
            return;
        }
        thread::sleep(Duration::from_millis(25));
    }
    panic!("PTY did not contain {needle:?}: {}", axis.output());
}

fn wait_for_exit(axis: &mut PtyAxis, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if let Some(status) = axis.child.try_wait().unwrap() {
            assert!(!status.success(), "missing target unexpectedly succeeded");
            return;
        }
        thread::sleep(Duration::from_millis(25));
    }
    panic!("client did not exit within {timeout:?}: {}", axis.output());
}

fn write_fake_netbird(
    path: &Path,
    remote_config: &Path,
    remote_runtime: &Path,
    remote_socket: &Path,
) {
    fs::write(
        path,
        format!(
            "#!/bin/sh\ncase \"$*\" in\n  *'__bootstrap probe --format axis-bootstrap-v1'*)\n    printf 'AXIS_BOOTSTRAP/1 TARGET TARGET_OS_LINUX TARGET_ARCH_X86_64\\nAXIS_BOOTSTRAP/1 STATE PROBE_TARGET\\nAXIS_BOOTSTRAP/1 READY 1 0\\n'\n    ;;\n  *'--session '*' remote-client-bridge'*)\n    session=${{*#*--session }}\n    session=${{session%% *}}\n    exec env AXIS_SOCKET_PATH='{0}/axis-dev/sessions/'\"$session\"'/axis.sock' XDG_CONFIG_HOME='{0}' XDG_RUNTIME_DIR='{1}' XDG_STATE_HOME='{2}' \"$AXIS_TEST_AXIS\" --session \"$session\" remote-client-bridge\n    ;;\n  *'remote-client-bridge'*)\n    exec env AXIS_SOCKET_PATH='{3}' XDG_CONFIG_HOME='{0}' XDG_RUNTIME_DIR='{1}' XDG_STATE_HOME='{2}' \"$AXIS_TEST_AXIS\" remote-client-bridge\n    ;;\n  *) exit 64 ;;\nesac\n",
            remote_config.display(),
            remote_runtime.display(),
            remote_runtime.parent().unwrap().join("state").display(),
            remote_socket.display(),
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }
}

fn pane_read_contains(
    config_home: &Path,
    runtime_dir: &Path,
    socket: &Path,
    pane: &str,
    needle: &str,
) -> bool {
    let output = run_cli(
        config_home,
        runtime_dir,
        socket,
        &["pane", "read", pane, "--source", "recent", "--lines", "80"],
    );
    output.status.success() && String::from_utf8_lossy(&output.stdout).contains(needle)
}

#[test]
fn link_full_app_product_parity_link_full_app_startup_pty() {
    let base = unique_test_dir();
    let config = base.join("config");
    let runtime = base.join("runtime");
    let socket = runtime.join("axis.link.sock");
    let pty_size = PtySize {
        rows: ROWS,
        cols: COLS,
        pixel_width: 0,
        pixel_height: 0,
    };

    // Cold FullApp: the app has no workspace while the onboarding modal is visible.
    prepare(&config, &runtime, "onboarding = true\n");
    let server = spawn_pty_axis(&config, &runtime, &socket, &["server"], pty_size);
    wait_for_link(&config, &runtime, &socket);
    let mut cold = spawn_pty_axis(&config, &runtime, &socket, &[], pty_size);
    wait_for_pty(&cold, "terminal workspace manager for coding agents");
    wait_until(Duration::from_secs(5), || {
        fs::read_to_string(app_dir(&config).join("axis-server.log")).is_ok_and(|log| {
            log.contains("client resize") && log.contains("cols=187") && log.contains("rows=44")
        })
    });
    assert!(
        cli_json(&config, &runtime, &socket, &["workspace", "list"])["workspaceList"]["workspaces"]
            .as_array()
            .is_none_or(Vec::is_empty),
        "cold onboarding must have no terminal pane before Enter"
    );
    cold.write_all(b"\r");
    wait_until(Duration::from_secs(3), || {
        fs::read_to_string(stable_config_path(&config))
            .is_ok_and(|content| content.contains("onboarding = false"))
    });
    assert!(
        cold.output().contains("continue"),
        "cold FullApp did not render onboarding to its PTY: {}",
        cold.output()
    );
    drop(cold);

    // The cold launch's persistent server now gives FullApp a real pane. Its first PTY geometry
    // must be sent without resize.
    wait_for_link(&config, &runtime, &socket);
    let created = cli_json(
        &config,
        &runtime,
        &socket,
        &[
            "workspace",
            "create",
            "--cwd",
            base.to_str().unwrap(),
            "--focus",
        ],
    );
    let pane = created["workspaceCreated"]["rootPane"]["paneId"]
        .as_str()
        .expect("created root pane")
        .to_owned();

    let mut warm = spawn_pty_axis(&config, &runtime, &socket, &[], pty_size);
    wait_until(Duration::from_secs(5), || {
        cli_json(&config, &runtime, &socket, &["link", "peers"])["linkPeers"]["peers"]
            .as_array()
            .is_some_and(|peers| peers.iter().any(|peer| peer["role"] == "ROLE_FULL_APP"))
    });
    wait_until(Duration::from_secs(5), || {
        fs::read_to_string(app_dir(&config).join("axis-server.log")).is_ok_and(|log| {
            log.contains("client resize") && log.contains("cols=187") && log.contains("rows=44")
        })
    });

    let marker = "link-full-app-pty-marker";
    warm.write_all(format!("printf '{marker}\\n'\r").as_bytes());
    wait_until(Duration::from_secs(5), || {
        pane_read_contains(&config, &runtime, &socket, &pane, marker)
    });
    wait_for_pty(&warm, marker);

    // A typed server close must leave the same compiled FullApp client with a visible bounded
    // error instead of an apparently frozen terminal.
    let started = Instant::now();
    let stop = run_cli(&config, &runtime, &socket, &["server", "stop"]);
    assert!(
        stop.status.success(),
        "server stop failed: {}",
        String::from_utf8_lossy(&stop.stderr)
    );
    wait_for_pty_with_timeout(
        &warm,
        "Axis Link closed: server is shutting down",
        Duration::from_secs(5),
    );
    wait_for_exit(&mut warm, Duration::from_secs(2));
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "server close did not surface a bounded Link error"
    );

    drop(warm);
    drop(server);
    cleanup_test_base(&base);
}

#[test]
fn link_remote_catalog_reports_configured_host_sessions_and_workspaces() {
    let base = unique_test_dir();
    let remote_config = base.join("r");
    let remote_runtime = base.join("rr");
    let remote_socket = app_dir(&remote_config).join("axis.sock");
    let client_config = base.join("c");
    let client_runtime = base.join("cr");
    let bin = base.join("bin");
    let pty_size = PtySize {
        rows: ROWS,
        cols: COLS,
        pixel_width: 0,
        pixel_height: 0,
    };

    prepare(&remote_config, &remote_runtime, "onboarding = false\n");
    prepare(
        &client_config,
        &client_runtime,
        "onboarding = false\n\n[connections.dev-prometheus]\ntype = \"remote\"\ntransport = \"netbird\"\ntarget = \"fixed-test-peer\"\n",
    );
    fs::create_dir_all(&bin).unwrap();
    write_fake_netbird(
        &bin.join("netbird"),
        &remote_config,
        &remote_runtime,
        &remote_socket,
    );

    let server = spawn_pty_axis(
        &remote_config,
        &remote_runtime,
        &remote_socket,
        &["server"],
        pty_size,
    );
    wait_for_link(&remote_config, &remote_runtime, &remote_socket);
    let created = cli_json(
        &remote_config,
        &remote_runtime,
        &remote_socket,
        &[
            "workspace",
            "create",
            "--cwd",
            base.to_str().unwrap(),
            "--focus",
        ],
    );
    let workspace_id = created["workspaceCreated"]["workspace"]["workspaceId"]
        .as_str()
        .expect("created workspace id");

    let catalog = remote_catalog_json(&client_config, &client_runtime, &bin);
    assert!(catalog["connections"]
        .as_array()
        .is_some_and(|connections| {
            connections.iter().any(|connection| {
                connection["id"] == "dev-prometheus" && connection["health"] == "fresh"
            })
        }));
    assert!(
        catalog["sessions"].as_array().is_some_and(|sessions| {
            sessions.iter().any(|session| {
                session["id"]["connection"] == "dev-prometheus"
                    && session["id"]["session"] == "default"
                    && session["running"] == true
            })
        }),
        "missing remote session: {catalog}"
    );
    assert!(catalog["workspaces"].as_array().is_some_and(|workspaces| {
        workspaces.iter().any(|workspace| {
            workspace["id"]["connection"] == "dev-prometheus"
                && workspace["id"]["workspace_id"] == workspace_id
                && workspace["freshness"] == "fresh"
        })
    }));
    let inspect = run_remote_cli(
        &client_config,
        &client_runtime,
        &bin,
        &["session", "inspect", "dev-prometheus/default", "--json"],
    );
    assert!(
        inspect.status.success(),
        "remote inspect failed: {}",
        String::from_utf8_lossy(&inspect.stderr)
    );
    let inspect: Value = serde_json::from_slice(&inspect.stdout).unwrap();
    assert_eq!(
        inspect["session"]["reference"]["connection"],
        "dev-prometheus"
    );

    let lifecycle_root = base.join("remote-session-root");
    fs::create_dir_all(&lifecycle_root).unwrap();
    let lifecycle = |args: &[&str]| {
        let output = run_remote_cli(&client_config, &client_runtime, &bin, args);
        assert!(
            output.status.success(),
            "remote session command {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let created = lifecycle(&[
        "session",
        "create",
        "dev-prometheus/task-two",
        "--root",
        lifecycle_root.to_str().unwrap(),
        "--json",
    ]);
    assert!(created["session"]["running"].as_bool().unwrap());
    let listed = lifecycle(&[
        "session",
        "list",
        "--connection",
        "dev-prometheus",
        "--json",
    ]);
    assert!(listed["sessions"].as_array().is_some_and(|sessions| {
        sessions.iter().any(|session| {
            session["reference"]["connection"] == "dev-prometheus"
                && session["reference"]["session"] == "task-two"
        })
    }));
    let reset = lifecycle(&[
        "session",
        "reset",
        "dev-prometheus/task-two",
        "--force",
        "--json",
    ]);
    assert_eq!(reset["type"], "session_reset");
    let started = lifecycle(&["session", "start", "dev-prometheus/task-two", "--json"]);
    assert!(started["session"]["running"].as_bool().unwrap());
    let stopped = lifecycle(&["session", "stop", "dev-prometheus/task-two", "--json"]);
    assert_eq!(stopped["already_stopped"], false);
    let stopped_again = lifecycle(&["session", "stop", "dev-prometheus/task-two", "--json"]);
    assert_eq!(stopped_again["already_stopped"], true);
    let deleted = lifecycle(&[
        "session",
        "delete",
        "dev-prometheus/task-two",
        "--force",
        "--json",
    ]);
    assert_eq!(deleted["already_absent"], false);
    let deleted_again = lifecycle(&[
        "session",
        "delete",
        "dev-prometheus/task-two",
        "--force",
        "--json",
    ]);
    assert_eq!(deleted_again["already_absent"], true);

    let _ = run_cli(
        &remote_config,
        &remote_runtime,
        &remote_socket,
        &["server", "stop"],
    );
    drop(server);
    cleanup_test_base(&base);
}

#[test]
fn link_remote_activation_survives_replaced_server_executable() {
    let base = unique_test_dir();
    let remote_config = base.join("r");
    let remote_runtime = base.join("rr");
    let remote_socket = app_dir(&remote_config).join("axis.sock");
    let client_config = base.join("c");
    let client_runtime = base.join("cr");
    let bin = base.join("bin");
    let server_bin = base.join("server-bin/axis-dev");
    let persisted_root = base.join("persisted-root");
    let discovery_root = base.join("discovery");
    let candidate_root = discovery_root.join("ventures");
    let pty_size = PtySize {
        rows: ROWS,
        cols: COLS,
        pixel_width: 0,
        pixel_height: 0,
    };

    fs::create_dir_all(&persisted_root).unwrap();
    fs::create_dir_all(&candidate_root).unwrap();
    prepare(
        &remote_config,
        &remote_runtime,
        &format!(
            "onboarding = false\n\n[discovery.sessions]\nroots = [{}]\nmax_depth = 1\n",
            toml::Value::String(discovery_root.display().to_string())
        ),
    );
    prepare(
        &client_config,
        &client_runtime,
        "onboarding = false\n\n[connections.dev-prometheus]\ntype = \"remote\"\ntransport = \"netbird\"\ntarget = \"fixed-test-peer\"\n",
    );
    let persisted_dir = app_dir(&remote_config).join("sessions/persisted");
    fs::create_dir_all(&persisted_dir).unwrap();
    fs::write(
        persisted_dir.join("metadata.json"),
        serde_json::to_vec(&serde_json::json!({ "root": persisted_root })).unwrap(),
    )
    .unwrap();
    fs::write(persisted_dir.join("session.json"), "persisted-state").unwrap();
    fs::create_dir_all(server_bin.parent().unwrap()).unwrap();
    fs::copy(env!("CARGO_BIN_EXE_axis"), &server_bin).unwrap();
    fs::create_dir_all(&bin).unwrap();
    write_fake_netbird(
        &bin.join("netbird"),
        &remote_config,
        &remote_runtime,
        &remote_socket,
    );

    let server = spawn_pty_axis_from(
        &server_bin,
        &remote_config,
        &remote_runtime,
        Some(&remote_socket),
        &["server"],
        pty_size,
        None,
    );
    wait_for_link(&remote_config, &remote_runtime, &remote_socket);
    let replacement = server_bin.with_extension("replacement");
    fs::copy(env!("CARGO_BIN_EXE_axis"), &replacement).unwrap();
    fs::rename(&replacement, &server_bin).unwrap();

    let catalog = remote_catalog_json(&client_config, &client_runtime, &bin);
    assert!(catalog["sessions"].as_array().is_some_and(|sessions| {
        sessions.iter().any(|session| {
            session["id"]["session"] == "persisted"
                && session["running"] == false
                && session["root"] == persisted_root.display().to_string()
        })
    }));
    assert!(catalog["session_candidates"]
        .as_array()
        .is_some_and(|candidates| {
            candidates.iter().any(|candidate| {
                candidate["connection"] == "dev-prometheus"
                    && candidate["suggested_name"] == "ventures"
                    && candidate["root"] == candidate_root.display().to_string()
            })
        }));

    let mut client = spawn_pty_axis_with_optional_socket(
        &client_config,
        &client_runtime,
        None,
        &[
            "connection",
            "attach",
            "dev-prometheus",
            "--session",
            "default",
        ],
        pty_size,
        Some(&bin),
    );
    let has_full_app = |session: &str| {
        let session_socket = app_dir(&remote_config)
            .join("sessions")
            .join(session)
            .join("axis.sock");
        let peers = run_cli(
            &remote_config,
            &remote_runtime,
            &session_socket,
            &["link", "peers", "--json"],
        );
        peers.status.success()
            && serde_json::from_slice::<Value>(&peers.stdout).is_ok_and(|value| {
                value["linkPeers"]["peers"]
                    .as_array()
                    .is_some_and(|peers| peers.iter().any(|peer| peer["role"] == "ROLE_FULL_APP"))
            })
    };
    wait_until(Duration::from_secs(10), || {
        cli_json(
            &remote_config,
            &remote_runtime,
            &remote_socket,
            &["link", "peers"],
        )["linkPeers"]["peers"]
            .as_array()
            .is_some_and(|peers| peers.iter().any(|peer| peer["role"] == "ROLE_FULL_APP"))
    });

    client.write_all(b"\x02f");
    wait_for_pty(&client, "Command Palette");
    thread::sleep(Duration::from_millis(100));
    client.write_all(b":persisted");
    wait_for_pty(&client, ":persisted▏");
    wait_for_pty(&client, "dev-prometheus / persisted");
    client.write_all(b"\r");
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline && !has_full_app("persisted") {
        thread::sleep(Duration::from_millis(25));
    }
    assert!(
        has_full_app("persisted"),
        "persisted activation did not reconnect; client output: {}\ncatalog: {}",
        client.output(),
        remote_catalog_json(&client_config, &client_runtime, &bin)
    );
    assert!(
        client.child.try_wait().unwrap().is_none(),
        "first stopped-session activation exited: {}",
        client.output()
    );
    assert_eq!(
        fs::read_to_string(persisted_dir.join("session.json")).unwrap(),
        "persisted-state"
    );

    client.write_all(b"\x02f");
    thread::sleep(Duration::from_millis(100));
    client.write_all(b":ventures");
    wait_for_pty(&client, ":ventures▏");
    wait_for_pty(&client, "candidate");
    client.write_all(b"\r");
    wait_until(Duration::from_secs(15), || has_full_app("ventures"));
    assert!(
        client.child.try_wait().unwrap().is_none(),
        "first discovered-session activation exited: {}",
        client.output()
    );
    let ventures = remote_catalog_json(&client_config, &client_runtime, &bin);
    assert!(ventures["sessions"].as_array().is_some_and(|sessions| {
        sessions.iter().any(|session| {
            session["id"]["session"] == "ventures"
                && session["running"] == true
                && session["root"] == candidate_root.display().to_string()
        })
    }));
    drop(client);

    for session in ["persisted", "ventures"] {
        let _ = run_remote_cli(
            &client_config,
            &client_runtime,
            &bin,
            &[
                "session",
                "stop",
                &format!("dev-prometheus/{session}"),
                "--json",
            ],
        );
    }
    let _ = run_cli(
        &remote_config,
        &remote_runtime,
        &remote_socket,
        &["server", "stop"],
    );
    drop(server);
    cleanup_test_base(&base);
}

#[test]
fn link_full_app_reconnects_through_named_netbird_bridge_after_live_handoff() {
    let base = unique_test_dir();
    let remote_config = base.join("r");
    let remote_runtime = base.join("rr");
    let remote_socket = remote_runtime.join("a.sock");
    let client_config = base.join("c");
    let client_runtime = base.join("cr");
    let bin = base.join("bin");
    let pty_size = PtySize {
        rows: ROWS,
        cols: COLS,
        pixel_width: 0,
        pixel_height: 0,
    };

    prepare(&remote_config, &remote_runtime, "onboarding = false\n");
    prepare(
        &client_config,
        &client_runtime,
        "onboarding = false\n\n[connections.remote]\ntype = \"remote\"\ntransport = \"netbird\"\ntarget = \"fixed-test-peer\"\n",
    );
    fs::create_dir_all(&bin).unwrap();
    write_fake_netbird(
        &bin.join("netbird"),
        &remote_config,
        &remote_runtime,
        &remote_socket,
    );

    let server = spawn_pty_axis(
        &remote_config,
        &remote_runtime,
        &remote_socket,
        &["server"],
        pty_size,
    );
    wait_for_link(&remote_config, &remote_runtime, &remote_socket);
    let old_process_epoch = cli_json(
        &remote_config,
        &remote_runtime,
        &remote_socket,
        &["link", "inspect"],
    )["linkInspection"]["processEpoch"]
        .clone();
    assert!(
        !old_process_epoch.is_null(),
        "missing old server process identity"
    );
    let created = cli_json(
        &remote_config,
        &remote_runtime,
        &remote_socket,
        &[
            "workspace",
            "create",
            "--cwd",
            base.to_str().unwrap(),
            "--focus",
        ],
    );
    let pane = created["workspaceCreated"]["rootPane"]["paneId"]
        .as_str()
        .expect("created root pane")
        .to_owned();
    let mut client = spawn_pty_axis_with_optional_socket(
        &client_config,
        &client_runtime,
        None,
        &["connection", "attach", "remote", "--session", "default"],
        pty_size,
        Some(&bin),
    );
    let joined = (0..200).any(|_| {
        let joined = cli_json(
            &remote_config,
            &remote_runtime,
            &remote_socket,
            &["link", "peers"],
        )["linkPeers"]["peers"]
            .as_array()
            .is_some_and(|peers| peers.iter().any(|peer| peer["role"] == "ROLE_FULL_APP"));
        if !joined {
            thread::sleep(Duration::from_millis(25));
        }
        joined
    });
    assert!(
        joined,
        "remote FullApp did not connect: {}",
        client.output()
    );

    let before = "link-named-netbird-before";
    client.write_all(format!("printf '{before}\\n'\r").as_bytes());
    wait_until(Duration::from_secs(10), || {
        pane_read_contains(
            &remote_config,
            &remote_runtime,
            &remote_socket,
            &pane,
            before,
        )
    });

    let handoff = run_cli(
        &remote_config,
        &remote_runtime,
        &remote_socket,
        &["server", "live-handoff"],
    );
    assert!(
        handoff.status.success(),
        "live handoff failed: {}\nclient: {}",
        String::from_utf8_lossy(&handoff.stderr),
        client.output()
    );
    wait_for_link(&remote_config, &remote_runtime, &remote_socket);
    let replacement_process_epoch = cli_json(
        &remote_config,
        &remote_runtime,
        &remote_socket,
        &["link", "inspect"],
    )["linkInspection"]["processEpoch"]
        .clone();
    assert_ne!(
        replacement_process_epoch, old_process_epoch,
        "live handoff retained the old server identity"
    );
    wait_until(Duration::from_secs(10), || {
        cli_json(
            &remote_config,
            &remote_runtime,
            &remote_socket,
            &["link", "peers"],
        )["linkPeers"]["peers"]
            .as_array()
            .is_some_and(|peers| peers.iter().any(|peer| peer["role"] == "ROLE_FULL_APP"))
    });

    thread::sleep(Duration::from_secs(5));
    assert!(
        client.child.try_wait().unwrap().is_none(),
        "remote FullApp carrier closed after reconnect: {}",
        client.output()
    );
    let replacement_admin = run_cli(
        &remote_config,
        &remote_runtime,
        &remote_socket,
        &["link", "inspect"],
    );
    assert!(
        replacement_admin.status.success(),
        "replacement server admin check failed: {}",
        String::from_utf8_lossy(&replacement_admin.stderr)
    );

    let after = "link-named-netbird-after";
    client.write_all(format!("printf '{after}\\n'\r").as_bytes());
    wait_until(Duration::from_secs(10), || {
        pane_read_contains(
            &remote_config,
            &remote_runtime,
            &remote_socket,
            &pane,
            after,
        )
    });
    wait_for_pty(&client, after);

    let _ = run_cli(
        &remote_config,
        &remote_runtime,
        &remote_socket,
        &["server", "stop"],
    );
    drop(client);
    drop(server);
    cleanup_test_base(&base);
}

#[test]
fn link_full_app_pty_input_survives_live_handoff() {
    let base = unique_test_dir();
    let config = base.join("config");
    let runtime = base.join("runtime");
    let socket = runtime.join("axis.link.sock");
    let pty_size = PtySize {
        rows: ROWS,
        cols: COLS,
        pixel_width: 0,
        pixel_height: 0,
    };

    prepare(&config, &runtime, "onboarding = false\n");
    let server = spawn_pty_axis(&config, &runtime, &socket, &["server"], pty_size);
    wait_for_link(&config, &runtime, &socket);
    let created = cli_json(
        &config,
        &runtime,
        &socket,
        &[
            "workspace",
            "create",
            "--cwd",
            base.to_str().unwrap(),
            "--focus",
        ],
    );
    let pane = created["workspaceCreated"]["rootPane"]["paneId"]
        .as_str()
        .expect("created root pane")
        .to_owned();
    let mut client = spawn_pty_axis(&config, &runtime, &socket, &[], pty_size);
    wait_until(Duration::from_secs(5), || {
        cli_json(&config, &runtime, &socket, &["link", "peers"])["linkPeers"]["peers"]
            .as_array()
            .is_some_and(|peers| peers.iter().any(|peer| peer["role"] == "ROLE_FULL_APP"))
    });

    let old_process_epoch = cli_json(&config, &runtime, &socket, &["link", "inspect"])
        ["linkInspection"]["processEpoch"]
        .clone();
    assert!(
        !old_process_epoch.is_null(),
        "missing old server process identity"
    );

    let before = "link-handoff-before";
    client.write_all(format!("printf '{before}\\n'\r").as_bytes());
    wait_until(Duration::from_secs(5), || {
        pane_read_contains(&config, &runtime, &socket, &pane, before)
    });

    let handoff = run_cli(&config, &runtime, &socket, &["server", "live-handoff"]);
    assert!(
        handoff.status.success(),
        "live handoff failed: {}",
        String::from_utf8_lossy(&handoff.stderr)
    );
    wait_for_link(&config, &runtime, &socket);
    let replacement_process_epoch = cli_json(&config, &runtime, &socket, &["link", "inspect"])
        ["linkInspection"]["processEpoch"]
        .clone();
    assert_ne!(
        replacement_process_epoch, old_process_epoch,
        "live handoff retained the old server identity"
    );
    wait_until(Duration::from_secs(5), || {
        cli_json(&config, &runtime, &socket, &["link", "peers"])["linkPeers"]["peers"]
            .as_array()
            .is_some_and(|peers| peers.iter().any(|peer| peer["role"] == "ROLE_FULL_APP"))
    });

    thread::sleep(Duration::from_secs(5));
    assert!(
        client.child.try_wait().unwrap().is_none(),
        "remote FullApp carrier closed after reconnect: {}",
        client.output()
    );
    assert!(
        cli_json(&config, &runtime, &socket, &["link", "peers"])["linkPeers"]["peers"]
            .as_array()
            .is_some_and(|peers| peers.iter().any(|peer| peer["role"] == "ROLE_FULL_APP")),
        "replacement server lost the remote FullApp carrier"
    );

    let after = "link-handoff-after";
    client.write_all(format!("printf '{after}\\n'\r").as_bytes());
    wait_until(Duration::from_secs(5), || {
        pane_read_contains(&config, &runtime, &socket, &pane, after)
    });
    wait_for_pty(&client, after);

    let _ = run_cli(&config, &runtime, &socket, &["server", "stop"]);
    drop(client);
    drop(server);
    cleanup_test_base(&base);
}
