#![cfg(not(windows))]

use std::io::Write as _;
use std::process::{Command, Stdio};

fn run_helper(axis: &std::path::Path, input: &[u8]) -> std::process::Output {
    let mut child = Command::new(axis)
        .arg("fleet-update-helper")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn staged_real_axis_is_executable_before_cleanup() {
    let axis = std::path::PathBuf::from(env!("CARGO_BIN_EXE_axis"));
    let payload = std::fs::read(&axis).unwrap();
    let operation_id = format!("stage-test-{}", std::process::id());
    let stage = axis
        .parent()
        .unwrap()
        .join(format!(".axis-fleet-stage-{operation_id}"));
    let _ = std::fs::remove_file(&stage);

    let mut request = format!(
        "{{\"operation\":\"stage\",\"operation_id\":\"{operation_id}\",\"payload_bytes\":{}}}\n",
        payload.len()
    )
    .into_bytes();
    request.extend_from_slice(&payload);
    let output = run_helper(&axis, &request);
    assert!(
        output.status.success(),
        "stage failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let identity: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(identity["version"], env!("CARGO_PKG_VERSION"));
    assert!(identity["protocol"].as_u64().is_some());
    assert!(stage.exists());

    let cleanup = format!("{{\"operation\":\"cleanup\",\"operation_id\":\"{operation_id}\"}}\n");
    let output = run_helper(&axis, cleanup.as_bytes());
    assert!(output.status.success());
    assert!(!stage.exists());
}
