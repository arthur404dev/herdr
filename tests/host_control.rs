use std::io::Write;
use std::process::{Command, Stdio};

fn exchange(root: &std::path::Path, request: &str) -> serde_json::Value {
    for dir in ["home", "config", "state", "runtime"] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    let mut child = Command::new(env!("CARGO_BIN_EXE_axis"))
        .arg("host-control")
        .env("HOME", root.join("home"))
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_RUNTIME_DIR", root.join("runtime"))
        .env_remove("AXIS_CONFIG_PATH")
        .env_remove("AXIS_ENV")
        .env_remove("AXIS_PANE_ID")
        .env_remove("AXIS_TAB_ID")
        .env_remove("AXIS_WORKSPACE_ID")
        .env_remove("AXIS_STARTUP_CWD")
        .env_remove("AXIS_SOCKET_PATH")
        .env_remove("AXIS_CLIENT_SOCKET_PATH")
        .env_remove("AXIS_SESSION")
        .env_remove("AXIS_SESSION_CONTEXT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(request.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    assert_eq!(
        output.stdout.iter().filter(|byte| **byte == b'\n').count(),
        1
    );
    serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "invalid host-control JSON ({error}): {}",
            String::from_utf8_lossy(&output.stdout)
        )
    })
}

fn request(id: &str, method: &str, params: serde_json::Value) -> String {
    format!(
        "{}\n",
        serde_json::json!({"version": 1, "id": id, "method": method, "params": params})
    )
}

#[test]
fn host_control_errors_are_stdout_only() {
    let root = std::env::temp_dir().join(format!("axis-host-control-error-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let response = exchange(&root, "not-json\n");
    assert_eq!(response["error"]["code"], "malformed_request");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn host_control_stop_targets_only_selected_named_session() {
    let root = std::env::temp_dir().join(format!(
        "axis-host-control-isolation-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();

    for (id, session) in [("1", "first"), ("2", "second")] {
        let created = exchange(
            &root,
            &request(
                id,
                "session.create",
                serde_json::json!({"session": session}),
            ),
        );
        assert_eq!(created["result"]["session"]["running"], true, "{created}");
    }

    let stopped = exchange(
        &root,
        &request("3", "session.stop", serde_json::json!({"session": "first"})),
    );
    assert_eq!(
        stopped["result"]["session"]["session"], "first",
        "{stopped}"
    );
    let first = exchange(
        &root,
        &request(
            "4",
            "session.inspect",
            serde_json::json!({"session": "first"}),
        ),
    );
    let second = exchange(
        &root,
        &request(
            "5",
            "session.inspect",
            serde_json::json!({"session": "second"}),
        ),
    );
    assert_eq!(first["result"]["session"]["running"], false, "{first}");
    assert_eq!(second["result"]["session"]["running"], true, "{second}");

    let _ = exchange(
        &root,
        &request(
            "6",
            "session.stop",
            serde_json::json!({"session": "second"}),
        ),
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn host_control_subprocess_covers_session_lifecycle_and_idempotency() {
    let root = std::env::temp_dir().join(format!(
        "axis-host-control-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let session = "protocol-test";

    let status = exchange(&root, &request("1", "host.status", serde_json::json!({})));
    assert_eq!(status["id"], "1");
    assert_eq!(status["result"]["type"], "host_status");
    assert_eq!(
        status["result"]["capabilities"]["host"],
        serde_json::json!(["inspect"])
    );
    assert_eq!(
        status["result"]["capabilities"]["session"],
        serde_json::json!(["inspect", "focus", "stop", "reset", "catalog"])
    );

    let created = exchange(
        &root,
        &request(
            "2",
            "session.create",
            serde_json::json!({"session": session}),
        ),
    );
    assert_eq!(created["result"]["type"], "session_created");
    assert_eq!(created["result"]["session"]["running"], true);

    let conflict = exchange(
        &root,
        &request(
            "3",
            "session.create",
            serde_json::json!({"session": session}),
        ),
    );
    assert_eq!(conflict["error"]["code"], "conflict");

    for (id, method, result_type) in [
        ("4", "session.list", "session_list"),
        ("5", "session.inspect", "session_inspected"),
    ] {
        let params = if method == "session.list" {
            serde_json::json!({})
        } else {
            serde_json::json!({"session": session})
        };
        assert_eq!(
            exchange(&root, &request(id, method, params))["result"]["type"],
            result_type
        );
    }

    let in_use = exchange(
        &root,
        &request(
            "6",
            "session.delete",
            serde_json::json!({"session": session}),
        ),
    );
    assert_eq!(in_use["error"]["code"], "in_use");

    let reset = exchange(
        &root,
        &request(
            "7",
            "session.reset",
            serde_json::json!({"session": session}),
        ),
    );
    assert_eq!(reset["result"]["type"], "session_reset");
    assert_eq!(reset["result"]["already_stopped"], false);
    let session_dir = root
        .join(if cfg!(debug_assertions) {
            "axis-dev"
        } else {
            "axis"
        })
        .join("sessions")
        .join(session);
    assert!(!session_dir.join("session.json").exists());
    assert!(!session_dir.join("session-history.json").exists());

    let stopped_again = exchange(
        &root,
        &request("8", "session.stop", serde_json::json!({"session": session})),
    );
    assert_eq!(stopped_again["result"]["already_stopped"], true);
    let reset_again = exchange(
        &root,
        &request(
            "9",
            "session.reset",
            serde_json::json!({"session": session}),
        ),
    );
    assert_eq!(reset_again["result"]["already_stopped"], true);

    let deleted = exchange(
        &root,
        &request(
            "10",
            "session.delete",
            serde_json::json!({"session": session}),
        ),
    );
    assert_eq!(deleted["result"]["already_absent"], false);
    let deleted_again = exchange(
        &root,
        &request(
            "11",
            "session.delete",
            serde_json::json!({"session": session}),
        ),
    );
    assert_eq!(deleted_again["result"]["already_absent"], true);

    let missing = exchange(
        &root,
        &request(
            "12",
            "session.inspect",
            serde_json::json!({"session": session}),
        ),
    );
    assert_eq!(missing["error"]["code"], "not_found");
    std::fs::remove_dir_all(root).unwrap();
}
