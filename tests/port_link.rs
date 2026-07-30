mod support;

use std::fs;
use std::net::{Ipv4Addr, TcpListener};
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use support::{
    cleanup_test_base, register_runtime_dir, register_spawned_axis_pid, wait_for_socket,
};

static SERIAL: Mutex<()> = Mutex::new(());

struct Server {
    child: Child,
    base: PathBuf,
    socket: PathBuf,
}

impl Server {
    fn start(name: &str) -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock before epoch")
            .as_nanos();
        let base = PathBuf::from(format!(
            "/tmp/axis-port-link-{name}-{}-{nonce}",
            std::process::id()
        ));
        let config = base.join("config");
        let runtime = base.join("runtime");
        let socket = runtime.join("axis.link.sock");
        fs::create_dir_all(config.join("axis-dev")).expect("create config");
        fs::create_dir_all(&runtime).expect("create runtime");
        fs::write(config.join("axis-dev/config.toml"), "onboarding = false\n")
            .expect("write config");
        register_runtime_dir(&runtime);
        let child = Command::new(env!("CARGO_BIN_EXE_axis"))
            .arg("server")
            .env("XDG_CONFIG_HOME", &config)
            .env("XDG_RUNTIME_DIR", &runtime)
            .env("AXIS_SOCKET_PATH", &socket)
            .env_remove("AXIS_ENV")
            .env("SHELL", "/bin/sh")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn axis server");
        register_spawned_axis_pid(Some(child.id()));
        wait_for_socket(&socket, Duration::from_secs(10));
        Self {
            child,
            base,
            socket,
        }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_axis"))
            .args(args)
            .env("AXIS_SOCKET_PATH", &self.socket)
            .env("XDG_CONFIG_HOME", self.base.join("config"))
            .env("XDG_RUNTIME_DIR", self.base.join("runtime"))
            .output()
            .expect("run axis CLI")
    }

    fn json(&self, args: &[&str]) -> serde_json::Value {
        let output = self.run(args);
        assert!(
            output.status.success(),
            "axis {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
            panic!(
                "axis {} emitted invalid JSON ({error}): {}",
                args.join(" "),
                String::from_utf8_lossy(&output.stdout)
            )
        })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        cleanup_test_base(&self.base);
    }
}

fn listener_id(catalog: &serde_json::Value, port: u16) -> String {
    let listeners = catalog
        .pointer("/portCatalog/listeners")
        .or_else(|| catalog.pointer("/value/portCatalog/listeners"))
        .and_then(serde_json::Value::as_array)
        .unwrap_or_else(|| panic!("missing port catalog listeners: {catalog}"));
    let listener = listeners
        .iter()
        .find(|listener| listener["port"].as_u64() == Some(u64::from(port)))
        .unwrap_or_else(|| panic!("port {port} absent from catalog: {catalog}"));
    listener["listenerId"]
        .as_str()
        .unwrap_or_else(|| panic!("listener id absent: {listener}"))
        .to_owned()
}

#[test]
fn canonical_link_explicit_loopback_publish_list_and_unpublish() {
    let _serial = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let server = Server::start("publish");
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind ephemeral loopback");
    let port = listener.local_addr().expect("listener address").port();

    server.json(&["port", "publish", &port.to_string()]);
    let catalog = server.json(&["port", "list"]);
    let id = listener_id(&catalog, port);
    let mappings = server.json(&["port", "mappings"]);
    assert!(
        mappings.to_string().contains(&port.to_string()),
        "published port missing from mappings: {mappings}"
    );

    server.json(&["port", "unpublish", &id]);
    let removed = server.json(&["port", "list"]);
    assert!(
        !removed.to_string().contains(&format!("\"port\":{port}")),
        "unpublished listener remained: {removed}"
    );
}

#[test]
fn canonical_link_reused_endpoint_rejects_stale_listener_identity() {
    let _serial = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let server = Server::start("stale-listener");
    let initial = server.json(&["port", "list"]);
    assert!(
        initial
            .pointer("/portCatalog/listeners")
            .or_else(|| initial.pointer("/value/portCatalog/listeners"))
            .is_none_or(|listeners| listeners.as_array().is_some_and(Vec::is_empty)),
        "initial catalog was not empty: {initial}"
    );
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind ephemeral loopback");
    let port = listener.local_addr().expect("listener address").port();

    server.json(&["port", "publish", &port.to_string()]);
    let stale = listener_id(&server.json(&["port", "list"]), port);
    server.json(&["port", "unpublish", &stale]);
    server.json(&["port", "publish", &port.to_string()]);
    let current = listener_id(&server.json(&["port", "list"]), port);
    assert_ne!(stale, current, "listener identity was reused");

    let rejected = server.run(&["port", "unpublish", &stale]);
    assert!(
        !rejected.status.success(),
        "stale listener identity removed a reused endpoint"
    );
    assert_eq!(
        listener_id(&server.json(&["port", "list"]), port),
        current,
        "stale listener operation changed current catalog state"
    );
}

#[test]
fn canonical_link_publish_rejects_wildcard_and_lan_binds() {
    let _serial = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let server = Server::start("bind-policy");
    for address in ["0.0.0.0", "::", "192.0.2.1", "2001:db8::1"] {
        let output = server.run(&["port", "publish", "43210", address]);
        assert!(
            !output.status.success(),
            "unsafe bind {address} unexpectedly succeeded: {}",
            String::from_utf8_lossy(&output.stdout)
        );
    }
    assert_eq!(
        server
            .json(&["port", "list"])
            .to_string()
            .matches("43210")
            .count(),
        0
    );
}

#[test]
fn canonical_link_server_shutdown_releases_all_explicit_publications() {
    let _serial = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let mut server = Server::start("shutdown");
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind ephemeral loopback");
    let port = listener.local_addr().expect("listener address").port();
    server.json(&["port", "publish", &port.to_string()]);
    let first = listener_id(&server.json(&["port", "list"]), port);

    server.child.kill().expect("stop server");
    server.child.wait().expect("join server");
    let replacement = Server::start("shutdown-replacement");
    let catalog = replacement.json(&["port", "list"]);
    assert!(
        !catalog.to_string().contains(&first),
        "stale listener id survived server lineage change: {catalog}"
    );
}
