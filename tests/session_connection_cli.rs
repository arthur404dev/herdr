#![cfg(unix)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "axis-session-connection-{}-{nonce}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

const CONFIG: &str = r#"
[remote]
manage_ssh_config = false
[connections.host]
type = "remote"
transport = "openssh"
target = "example"
[connections.mesh]
type = "remote"
transport = "netbird"
target = "mesh.example"
"#;

fn run(temp: &Temp, args: &[&str]) -> Output {
    let config = temp.0.join("config.toml");
    fs::write(&config, CONFIG).unwrap();
    Command::new(env!("CARGO_BIN_EXE_axis"))
        .arg("session")
        .args(args)
        .env("AXIS_CONFIG_PATH", config)
        .env("XDG_CONFIG_HOME", &temp.0)
        .env(
            "PATH",
            format!(
                "{}:{}",
                temp.0.display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        )
        .env_remove("AXIS_ENV")
        .output()
        .unwrap()
}

fn helper(temp: &Temp, program: &str) {
    let path = temp.0.join(program);
    fs::write(&path, r##"#!/bin/sh
read request
case "$request" in
  *session.list*) result='{"type":"session_list","sessions":[{"reference":{"connection":"local","session":"work"},"running":true}]}' ;;
  *session.inspect*) result='{"type":"session_inspected","session":{"reference":{"connection":"local","session":"work"},"running":true}}' ;;
  *session.stop*) result='{"type":"session_stopped","session":{"connection":"local","session":"work"},"already_stopped":false}' ;;
  *session.reset*) result='{"type":"session_reset","session":{"connection":"local","session":"work"},"already_stopped":false}' ;;
  *session.delete*) result='{"type":"session_deleted","session":{"connection":"local","session":"work"},"already_absent":false}' ;;
  *) result='{"type":"session_created","session":{"reference":{"connection":"local","session":"work"},"running":true}}' ;;
esac
printf '{"version":1,"id":"session-cli","result":%s}\n' "$result"
"##).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
}

#[test]
fn remote_lifecycle_uses_canonical_refs_and_typed_json() {
    let temp = Temp::new();
    helper(&temp, "ssh");
    for (args, expected_type) in [
        (
            vec!["list", "--connection", "host", "--json"],
            "session_list",
        ),
        (vec!["create", "host/work", "--json"], "session_created"),
        (
            vec!["inspect", "work", "--connection", "host", "--json"],
            "session_inspected",
        ),
        (vec!["stop", "host/work", "--json"], "session_stopped"),
        (
            vec!["reset", "host/work", "--force", "--json"],
            "session_reset",
        ),
        (
            vec!["delete", "host/work", "--force", "--json"],
            "session_deleted",
        ),
    ] {
        let output = run(&temp, &args);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        if expected_type == "session_list" {
            assert_eq!(value["sessions"][0]["reference"]["connection"], "host");
        } else {
            assert_eq!(value["type"], expected_type);
            assert!(String::from_utf8_lossy(&output.stdout).contains("\"connection\":\"host\""));
        }
    }
}

#[test]
fn delete_confirmation_path_safety_and_netbird_list_are_bounded() {
    let temp = Temp::new();
    helper(&temp, "ssh");
    helper(&temp, "netbird");
    let reset_confirmation = run(&temp, &["reset", "host/work", "--json"]);
    assert_eq!(reset_confirmation.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&reset_confirmation.stderr).unwrap()["error"]
            ["code"],
        "confirmation_required"
    );

    let confirmation = run(&temp, &["delete", "host/work", "--json"]);
    assert_eq!(confirmation.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&confirmation.stderr).unwrap()["error"]["code"],
        "confirmation_required"
    );

    let local_confirmation = run(&temp, &["delete", "work", "--json"]);
    assert_eq!(local_confirmation.status.code(), Some(1));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&local_confirmation.stderr).unwrap()["error"]
            ["code"],
        "confirmation_required"
    );

    let unsafe_name = run(&temp, &["inspect", "../outside", "--json"]);
    assert!(!unsafe_name.status.success());
    assert!(!temp.0.join("outside").exists());

    let mesh = run(&temp, &["list", "--connection", "mesh", "--json"]);
    assert!(
        mesh.status.success(),
        "{}",
        String::from_utf8_lossy(&mesh.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&mesh.stdout).unwrap()["sessions"][0]
            ["reference"]["connection"],
        "mesh"
    );
}
