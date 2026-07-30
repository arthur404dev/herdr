#![cfg(not(windows))]

use std::process::Command;

#[test]
fn removed_fleet_update_helper_is_rejected() {
    let output = Command::new(env!("CARGO_BIN_EXE_axis"))
        .arg("fleet-update-helper")
        .output()
        .unwrap();

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown command"));
}
