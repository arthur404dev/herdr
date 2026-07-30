use std::process::Command;

#[test]
fn removed_host_control_command_is_rejected() {
    let output = Command::new(env!("CARGO_BIN_EXE_axis"))
        .arg("host-control")
        .env_remove("AXIS_SOCKET_PATH")
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown command: host-control"));
}
