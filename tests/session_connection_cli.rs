#![cfg(unix)]

use std::fs;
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
        .env_remove("AXIS_ENV")
        .env_remove("AXIS_SOCKET_PATH")
        .output()
        .unwrap()
}

fn error_code(output: &Output) -> String {
    serde_json::from_slice::<serde_json::Value>(&output.stderr).unwrap()["error"]["code"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn destructive_confirmation_and_unsafe_names_fail_before_session_access() {
    let temp = Temp::new();
    for args in [
        &["reset", "host/work", "--json"][..],
        &["delete", "host/work", "--json"],
        &["delete", "work", "--json"],
    ] {
        let output = run(&temp, args);
        assert_eq!(output.status.code(), Some(1));
        assert_eq!(error_code(&output), "confirmation_required");
    }

    let unsafe_name = run(&temp, &["inspect", "../outside", "--json"]);
    assert!(!unsafe_name.status.success());
    assert!(unsafe_name.stdout.is_empty());
    assert!(!temp.0.join("outside").exists());
}
