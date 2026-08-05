#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> Self {
        static NEXT_DIR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "axis-connection-cli-{}-{nonce}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(dir: &TestDir, config: &str, args: &[&str]) -> Output {
    let config_path = dir.path().join("config.toml");
    fs::write(&config_path, config).unwrap();
    Command::new(env!("CARGO_BIN_EXE_axis"))
        .arg("connection")
        .args(args)
        .env("AXIS_CONFIG_PATH", config_path)
        .env(
            "PATH",
            format!(
                "{}:{}",
                dir.path().display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        )
        .env_remove("AXIS_ENV")
        .output()
        .unwrap()
}

fn fake(dir: &TestDir, name: &str, body: &str) {
    let path = dir.path().join(name);
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

const CONFIG: &str = r#"
[remote]
manage_ssh_config = false

[connections.here]
type = "local"
default_session = "main"
[connections.ssh]
type = "remote"
transport = "openssh"
target = "ssh.example"
[connections.mesh]
type = "remote"
transport = "netbird"
target = "mesh.example"
"#;

#[test]
fn empty_config_includes_builtin_local_connection() {
    let dir = TestDir::new();
    let list = run(&dir, "", &["list", "--json"]);
    assert!(list.status.success());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&list.stdout).unwrap()["connections"],
        serde_json::json!([{"name": "local", "kind": "local"}])
    );
}

#[test]
fn connection_list_show_and_errors_have_stable_streams_and_status() {
    let dir = TestDir::new();
    let list = run(&dir, CONFIG, &["list", "--json"]);
    assert!(list.status.success());
    assert!(list.stderr.is_empty());
    let value: serde_json::Value = serde_json::from_slice(&list.stdout).unwrap();
    let connections = value["connections"].as_array().unwrap();
    assert_eq!(connections.len(), 4);
    assert_eq!(connections[0]["name"], "local");

    let show = run(&dir, CONFIG, &["show", "here", "--json"]);
    assert!(show.status.success());
    assert!(show.stderr.is_empty());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&show.stdout).unwrap()["default_session"],
        "main"
    );

    let missing = run(&dir, CONFIG, &["show", "missing", "--json"]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(missing.stdout.is_empty());
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&missing.stderr).unwrap()["error"]["code"],
        "unknown_connection"
    );

    let attach = run(&dir, CONFIG, &["attach"]);
    assert_eq!(attach.status.code(), Some(2));
    assert!(attach.stdout.is_empty());
    assert!(String::from_utf8_lossy(&attach.stderr).contains("usage: axis connection attach"));
}

#[test]
fn connection_add_preserves_config_and_is_immediately_listable() {
    let dir = TestDir::new();
    let added = run(
        &dir,
        "[theme]\nname = \"catppuccin-mocha\"\n",
        &[
            "add",
            "build.host",
            "--transport",
            "netbird",
            "--target",
            "dev@example.mesh",
            "--json",
        ],
    );
    assert!(
        added.status.success(),
        "{}",
        String::from_utf8_lossy(&added.stderr)
    );
    let config = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(config.contains("[theme]"));
    assert!(config.contains("[connections.\"build.host\"]"));
    assert!(config.contains("target = \"dev@example.mesh\""));
    assert!(config.contains("propagate_keybindings = true"));
    assert!(!config.contains("auto_forward_ports"));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&added.stdout).unwrap()["type"],
        "connection_added"
    );

    let list = run(&dir, &config, &["list", "--json"]);
    let value: serde_json::Value = serde_json::from_slice(&list.stdout).unwrap();
    assert!(value["connections"]
        .as_array()
        .unwrap()
        .iter()
        .any(|connection| {
            connection["name"] == "build.host"
                && connection["propagate_keybindings"] == true
                && connection.get("auto_forward_ports").is_none()
        }));

    let server_keys = run(
        &dir,
        &config,
        &[
            "add",
            "server-keys",
            "--transport",
            "openssh",
            "--target",
            "server.example",
            "--keybindings",
            "server",
            "--json",
        ],
    );
    assert!(server_keys.status.success());
    let updated = fs::read_to_string(dir.path().join("config.toml")).unwrap();
    assert!(updated.contains("[connections.\"server-keys\"]"));
    assert!(updated.contains("propagate_keybindings = false"));

    let legacy = run(
        &dir,
        &updated,
        &[
            "add",
            "legacy",
            "--transport",
            "openssh",
            "--target",
            "legacy.example",
            "--auto-forward-ports",
        ],
    );
    assert_eq!(legacy.status.code(), Some(2));
}

#[test]
fn connection_check_reports_local_readiness_and_remote_link_failure() {
    let dir = TestDir::new();
    let local = run(&dir, CONFIG, &["check", "local", "--json"]);
    assert!(local.status.success());
    let value: serde_json::Value = serde_json::from_slice(&local.stdout).unwrap();
    assert_eq!(value["ready"], true);
    assert_eq!(value["axis_version"], env!("CARGO_PKG_VERSION"));

    fake(&dir, "ssh", "exit 1");
    let remote = run(&dir, CONFIG, &["check", "ssh", "--json"]);
    assert_eq!(remote.status.code(), Some(1));
    assert!(remote.stderr.is_empty());
    let value: serde_json::Value = serde_json::from_slice(&remote.stdout).unwrap();
    assert_eq!(value["ready"], false);
    assert_eq!(value["error"]["code"], "unavailable");
}

#[test]
fn named_attach_selects_openssh_and_netbird_without_authentication() {
    let dir = TestDir::new();
    fake(&dir, "ssh", "printf '%s\\n' \"$*\" > \"$0.args\"; exit 1");
    fake(
        &dir,
        "netbird",
        "printf '%s\\n' \"$*\" > \"$0.args\"; exit 1",
    );

    for (name, program, expected) in [
        (
            "ssh",
            "ssh",
            "-T ssh.example axis-dev __bootstrap probe --format axis-bootstrap-v1",
        ),
        (
            "mesh",
            "netbird",
            "ssh mesh.example axis-dev __bootstrap probe --format axis-bootstrap-v1",
        ),
    ] {
        let output = run(&dir, CONFIG, &["attach", name, "--session", "override"]);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("attach_failed"));
        assert_eq!(
            fs::read_to_string(dir.path().join(format!("{program}.args")))
                .unwrap()
                .trim(),
            expected
        );
    }
}

#[test]
fn connection_config_errors_identify_connection_and_field() {
    let dir = TestDir::new();
    let output = run(
        &dir,
        "[connections.prod]\ntype = \"remote\"\ntransport = \"openssh\"\ntarget = \"\"\n",
        &["list", "--json"],
    );
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("connection \\\"prod\\\""));
    assert!(stderr.contains("field target"));
}
