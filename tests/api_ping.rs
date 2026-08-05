mod support;

use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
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
    PathBuf::from(format!("/tmp/axis-link-api-{}-{nanos}", std::process::id()))
}

struct TestAxis {
    binary: PathBuf,
    socket: PathBuf,
    config_home: PathBuf,
    runtime_dir: PathBuf,
    _master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
}

impl Drop for TestAxis {
    fn drop(&mut self) {
        let pid = self.child.process_id();
        let _ = self.child.kill();
        unregister_spawned_axis_pid(pid);
    }
}

impl TestAxis {
    fn command(&self, args: &[&str]) -> Output {
        Command::new(&self.binary)
            .args(args)
            .env("AXIS_SOCKET_PATH", &self.socket)
            .env("XDG_CONFIG_HOME", &self.config_home)
            .env("XDG_RUNTIME_DIR", &self.runtime_dir)
            .output()
            .unwrap()
    }

    fn json(&self, args: &[&str]) -> serde_json::Value {
        let output = self.command(args);
        assert!(
            output.status.success(),
            "axis {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "axis {} returned invalid JSON: {error}: {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stdout)
            )
        })
    }

    fn ok(&self, args: &[&str]) {
        let value = self.json(args);
        assert_eq!(value, serde_json::json!({ "ok": {} }));
    }
}

fn spawn_axis(base: &Path, path_override: Option<&str>, shell: &str) -> TestAxis {
    let config_home = base.join("config");
    let runtime_dir = base.join("runtime");
    let socket = runtime_dir.join("axis.link.sock");
    let binary = base.join("axis");
    fs::create_dir_all(config_home.join("axis-dev")).unwrap();
    fs::create_dir_all(&runtime_dir).unwrap();
    fs::write(
        config_home.join("axis-dev/config.toml"),
        "onboarding = false\n",
    )
    .unwrap();
    fs::copy(env!("CARGO_BIN_EXE_axis"), &binary).unwrap();
    register_runtime_dir(&runtime_dir);

    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .unwrap();
    let mut command = CommandBuilder::new(&binary);
    command.arg("server");
    command.env("XDG_CONFIG_HOME", &config_home);
    command.env("XDG_RUNTIME_DIR", &runtime_dir);
    command.env("AXIS_SOCKET_PATH", &socket);
    command.env_remove("AXIS_ENV");
    command.env("SHELL", shell);
    if let Some(path) = path_override {
        command.env("PATH", path);
    }
    let child = pair.slave.spawn_command(command).unwrap();
    register_spawned_axis_pid(child.process_id());
    let axis = TestAxis {
        binary,
        socket,
        config_home,
        runtime_dir,
        _master: pair.master,
        child,
    };

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let output = axis.command(&["link", "inspect"]);
        if output.status.success()
            && serde_json::from_slice::<serde_json::Value>(&output.stdout).is_ok()
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "copied axis binary never became Link-ready: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        thread::sleep(Duration::from_millis(25));
    }
    axis
}

fn cleanup(axis: TestAxis, base: PathBuf) {
    drop(axis);
    cleanup_test_base(&base);
}

fn wait_json(
    axis: &TestAxis,
    args: &[&str],
    timeout: Duration,
    predicate: impl Fn(&serde_json::Value) -> bool,
) -> serde_json::Value {
    let deadline = Instant::now() + timeout;
    loop {
        let value = axis.json(args);
        if predicate(&value) {
            return value;
        }
        assert!(
            Instant::now() < deadline,
            "axis {} did not reach expected state: {value}",
            args.join(" ")
        );
        thread::sleep(Duration::from_millis(50));
    }
}

fn create_workspace(axis: &TestAxis, base: &Path) -> (String, String, String) {
    let value = axis.json(&[
        "workspace",
        "create",
        "--cwd",
        base.to_str().unwrap(),
        "--focus",
    ]);
    let created = value["workspaceCreated"]
        .as_object()
        .expect("workspaceCreated result");
    (
        created["workspace"]["workspaceId"]
            .as_str()
            .unwrap()
            .to_owned(),
        created["tab"]["tabId"].as_str().unwrap().to_owned(),
        created["rootPane"]["paneId"].as_str().unwrap().to_owned(),
    )
}

#[test]
fn link_api_call_parity_link_automation_subscription_parity_rejects_raw_json_and_has_no_json_api_socket(
) {
    let base = unique_test_dir();
    let mut axis = spawn_axis(&base, None, "/bin/sh");
    let mut stream = UnixStream::connect(&axis.socket).unwrap();
    stream
        .write_all(b"{\"id\":\"legacy\",\"method\":\"ping\",\"params\":{}}\n")
        .unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    let mut response = [0; 256];
    let read = stream.read(&mut response);
    match read {
        Ok(0) => {}
        Ok(bytes) => panic!("canonical Link accepted {bytes} bytes of newline JSON"),
        Err(error) => assert!(
            !matches!(error.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock),
            "canonical Link stalled while rejecting newline JSON: {error}"
        ),
    };
    assert!(axis.json(&["link", "status", "--json"])["linkInspection"].is_object());
    assert!(axis.json(&["link", "peers", "--json"])["linkPeers"].is_object());
    assert!(axis.json(&["link", "doctor", "--json"])["linkDoctor"].is_object());

    drop(stream);
    axis.child.kill().unwrap();
    axis.child.wait().unwrap();
    assert!(
        !axis.command(&["workspace", "list"]).status.success(),
        "request command must fail after the Link server stops"
    );
    cleanup(axis, base);
}

#[test]
fn canonical_link_transport_inventory() {
    let status = Command::new("python3")
        .args(["scripts/communication_inventory.py", "--check"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .status()
        .expect("run canonical Link transport inventory");
    assert!(
        status.success(),
        "canonical Link transport inventory failed"
    );
    let status = Command::new("python3")
        .args(["-m", "unittest", "scripts.test_communication_inventory.CommunicationInventoryTests.test_recurrence_guards_reject_wire_framing_endpoint_and_gateway_regressions"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .status()
        .expect("run canonical Link transport inventory recurrence tests");
    assert!(
        status.success(),
        "canonical Link transport inventory recurrence tests failed"
    );
}

#[cfg(not(target_os = "macos"))]
#[test]
fn link_automation_subscription_parity_waits_and_cancels_over_link() {
    let base = unique_test_dir();
    let axis = spawn_axis(&base, None, "/bin/sh");
    let (_, _, pane) = create_workspace(&axis, &base);
    axis.ok(&["pane", "run", &pane, "printf 'link-wait\n'"]);
    assert!(axis
        .command(&[
            "wait",
            "output",
            &pane,
            "--match",
            "link-wait",
            "--timeout",
            "1000",
        ])
        .status
        .success());
    assert_eq!(
        axis.command(&[
            "wait",
            "output",
            &pane,
            "--match",
            "never-arrives",
            "--timeout",
            "25",
        ])
        .status
        .code(),
        Some(1)
    );
    assert!(axis.json(&["plugin", "list", "--json"])["pluginList"].is_object());
    assert!(serde_json::from_slice::<serde_json::Value>(
        &axis.command(&["api", "schema", "--json"]).stdout
    )
    .unwrap()
    .is_object());
    cleanup(axis, base);
}

#[cfg(not(target_os = "macos"))]
#[test]
fn link_api_call_parity_workspace_tab_and_pane_lifecycle_and_output() {
    let base = unique_test_dir();
    let axis = spawn_axis(&base, None, "/bin/sh");
    let (workspace, first_tab, pane) = create_workspace(&axis, &base);
    assert!(axis.json(&["workspace", "list"])["workspaceList"].is_object());
    assert!(axis.json(&["api", "snapshot"])["sessionSnapshot"].is_object());
    let missing = axis.command(&["workspace", "get", "workspace_missing"]);
    assert!(!missing.status.success());
    let missing: serde_json::Value = serde_json::from_slice(&missing.stderr).unwrap();
    let error = missing["error"].as_object().expect("remote error object");
    assert!(error["code"].is_null());
    let message = error["message"].as_str().expect("remote error message");
    assert!(!message.is_empty());
    assert!(message.starts_with("Axis Link error"));
    axis.ok(&["pane", "run", &pane, "printf 'alpha beta gamma\\n'"]);
    let waited = axis.command(&["pane", "read", &pane, "--source", "recent", "--lines", "40"]);
    assert!(waited.status.success());
    wait_json(
        &axis,
        &["pane", "get", &pane],
        Duration::from_secs(2),
        |v| v["paneInfo"]["pane"]["paneId"] == pane,
    );
    let output = axis.command(&["pane", "read", &pane, "--source", "recent", "--lines", "40"]);
    assert!(String::from_utf8_lossy(&output.stdout).contains("gamma"));

    let second = axis.json(&["tab", "create", "--workspace", &workspace, "--no-focus"]);
    assert!(second["tabCreated"].is_object());
    let second_tab = second["tabCreated"]["tab"]["tabId"]
        .as_str()
        .unwrap()
        .to_owned();
    let first = axis.json(&["tab", "get", &first_tab]);
    assert_eq!(first["tabInfo"]["tab"]["focused"], true);
    axis.json(&["tab", "rename", &second_tab, "logs"]);
    let renamed = axis.json(&["tab", "get", &second_tab]);
    assert_eq!(renamed["tabInfo"]["tab"]["label"], "logs");
    let split = axis.json(&["pane", "split", &pane, "--direction", "right", "--focus"]);
    let split_pane = split["paneInfo"]["pane"]["paneId"]
        .as_str()
        .unwrap()
        .to_owned();
    axis.ok(&["pane", "close", &split_pane]);
    assert!({
        let panes = axis.json(&["pane", "list", "--workspace", &workspace]);
        !panes["paneList"]["panes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["paneId"] == split_pane)
    });
    axis.ok(&["tab", "close", &second_tab]);
    axis.json(&["workspace", "rename", &workspace, "renamed"]);
    let renamed = axis.json(&["workspace", "get", &workspace]);
    assert_eq!(renamed["workspaceInfo"]["workspace"]["label"], "renamed");
    axis.ok(&["workspace", "close", &workspace]);
    let workspaces = axis.json(&["workspace", "list"]);
    assert!(workspaces["workspaceList"]["workspaces"]
        .as_array()
        .is_none_or(|workspaces| !workspaces.iter().any(|w| w["workspaceId"] == workspace)));
    cleanup(axis, base);
}

#[cfg(target_os = "linux")]
#[test]
fn link_api_call_parity_reports_pane_and_foreground_cwd() {
    let base = unique_test_dir();
    let foreground = base.join("foreground");
    let marker = base.join("ready");
    fs::create_dir_all(&foreground).unwrap();
    let axis = spawn_axis(&base, None, "/bin/bash");
    let (_, _, pane) = create_workspace(&axis, &base);
    axis.ok(&[
        "pane",
        "run",
        &pane,
        &format!(
            "cd {} && touch {} && sleep 10",
            foreground.display(),
            marker.display()
        ),
    ]);
    let deadline = Instant::now() + Duration::from_secs(3);
    while !marker.exists() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(25));
    }
    let value = wait_json(
        &axis,
        &["pane", "get", &pane],
        Duration::from_secs(3),
        |v| v["paneInfo"]["pane"]["foregroundCwd"] == foreground.display().to_string(),
    );
    assert_eq!(
        value["paneInfo"]["pane"]["cwd"],
        foreground.display().to_string()
    );
    cleanup(axis, base);
}

#[cfg(not(target_os = "macos"))]
#[test]
fn link_api_call_parity_agent_detection_status_named_terminal_and_send() {
    let base = unique_test_dir();
    let bin = base.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let fake_pi = bin.join("pi");
    fs::write(&fake_pi, "#!/bin/sh\nprintf 'Working...\\n'\nsleep 5\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&fake_pi, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!(
        "{}:{}",
        bin.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let axis = spawn_axis(&base, Some(&path), "/bin/sh");
    let (_, _, pane) = create_workspace(&axis, &base);
    assert!(axis.json(&["agent", "list"])["agentList"].is_object());
    axis.ok(&["pane", "run", &pane, "pi"]);
    let detected = wait_json(
        &axis,
        &["pane", "get", &pane],
        Duration::from_secs(5),
        |v| v["paneInfo"]["pane"]["agent"] == "pi",
    );
    assert!(matches!(
        detected["paneInfo"]["pane"]["agentStatus"].as_str(),
        Some("API_RESULT_AGENT_STATUS_WORKING" | "API_RESULT_AGENT_STATUS_IDLE")
    ));

    let started = axis.json(&[
        "agent",
        "start",
        "main",
        "--cwd",
        base.to_str().unwrap(),
        "--",
        "/bin/sh",
        "-c",
        "printf named-terminal; sleep 3",
    ]);
    let terminal = started["agentStarted"]["agent"]["terminalId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(terminal.starts_with("term_"));
    let agent = axis.json(&["agent", "get", "main"]);
    assert_eq!(agent["agentInfo"]["agent"]["terminalId"], terminal);
    axis.ok(&["agent", "send", "main", "echo agent-send-ok\\n"]);
    let read = axis.command(&[
        "agent", "read", "main", "--source", "recent", "--lines", "40",
    ]);
    assert!(read.status.success());
    cleanup(axis, base);
}

#[test]
fn link_api_call_parity_agent_authority_metadata_ttl_and_release() {
    let base = unique_test_dir();
    let axis = spawn_axis(&base, None, "/bin/sh");
    let (_, _, pane) = create_workspace(&axis, &base);
    axis.ok(&[
        "pane",
        "report-agent",
        &pane,
        "--source",
        "axis:test",
        "--agent",
        "probe",
        "--state",
        "working",
        "--message",
        "thinking",
    ]);
    let reported = axis.json(&["pane", "get", &pane]);
    assert_eq!(reported["paneInfo"]["pane"]["agent"], "probe");
    assert_eq!(
        reported["paneInfo"]["pane"]["agentStatus"],
        "API_RESULT_AGENT_STATUS_WORKING"
    );

    axis.ok(&[
        "pane",
        "report-metadata",
        &pane,
        "--source",
        "user:test",
        "--agent",
        "probe",
        "--applies-to-source",
        "axis:test",
        "--title",
        "Refactor auth",
        "--display-agent",
        "Probe",
        "--custom-status",
        "middleware",
        "--state-label",
        "working=deep in the mines",
        "--ttl-ms",
        "150",
    ]);
    let decorated = axis.json(&["pane", "get", &pane]);
    assert_eq!(decorated["paneInfo"]["pane"]["title"], "Refactor auth");
    assert_eq!(decorated["paneInfo"]["pane"]["customStatus"], "middleware");
    let expired = wait_json(
        &axis,
        &["pane", "get", &pane],
        Duration::from_secs(3),
        |v| v["paneInfo"]["pane"].get("title").is_none(),
    );
    assert!(expired["paneInfo"]["pane"].get("customStatus").is_none());

    axis.ok(&[
        "pane",
        "release-agent",
        &pane,
        "--source",
        "axis:test",
        "--agent",
        "probe",
    ]);
    let released = wait_json(
        &axis,
        &["pane", "get", &pane],
        Duration::from_secs(2),
        |v| v["paneInfo"]["pane"].get("agent").is_none(),
    );
    assert_eq!(
        released["paneInfo"]["pane"]["agentStatus"],
        "API_RESULT_AGENT_STATUS_UNKNOWN"
    );
    cleanup(axis, base);
}
