#![cfg(unix)]

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Barrier, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(())).lock().unwrap()
}

fn unique_base(_label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("axs-{}-{nanos}", std::process::id()))
}

fn app_dir(config_home: &Path) -> PathBuf {
    config_home.join(if cfg!(debug_assertions) {
        "axis-dev"
    } else {
        "axis"
    })
}

fn spawn_server(label: &str) -> (PathBuf, PathBuf, PathBuf, Child) {
    let base = unique_base(label);
    let config_home = base.join("config");
    let runtime_dir = base.join("runtime");
    let session = format!("shutdown-{label}");
    let session_dir = app_dir(&config_home).join("sessions").join(&session);
    fs::create_dir_all(app_dir(&config_home)).unwrap();
    fs::create_dir_all(&runtime_dir).unwrap();
    fs::write(
        app_dir(&config_home).join("config.toml"),
        "onboarding = false\n",
    )
    .unwrap();
    let stderr_path = base.join("server.stderr");
    let child = Command::new(env!("CARGO_BIN_EXE_axis"))
        .args(["--session", &session, "server"])
        .env("XDG_CONFIG_HOME", &config_home)
        .env("XDG_RUNTIME_DIR", &runtime_dir)
        .env_remove("AXIS_SOCKET_PATH")
        .env_remove("AXIS_CLIENT_SOCKET_PATH")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(fs::File::create(&stderr_path).unwrap()))
        .spawn()
        .unwrap();
    let socket = session_dir.join("axis.sock");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !socket.exists() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(25));
    }
    assert!(socket.exists(), "server socket did not appear");
    let ping = request(
        &socket,
        serde_json::json!({"id":"test:ready","method":"ping","params":{}}),
    );
    assert!(ping.get("result").is_some(), "{ping}");
    let log_path = session_dir.join("axis-server.log");
    let deadline = Instant::now() + Duration::from_secs(5);
    while !fs::read_to_string(&log_path).is_ok_and(|log| log.contains("event=\"app.startup\""))
        && Instant::now() < deadline
    {
        thread::sleep(Duration::from_millis(25));
    }
    assert!(
        fs::read_to_string(&log_path).is_ok_and(|log| log.contains("event=\"app.startup\"")),
        "server event loop did not start: {}",
        fs::read_to_string(stderr_path).unwrap_or_default()
    );
    (base, socket, log_path, child)
}

fn wait_for_exit(child: &mut Child) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(25));
    }
    if child.try_wait().unwrap().is_none() {
        let _ = child.kill();
        panic!("server did not exit after shutdown request");
    }
}

fn request(socket: &Path, value: serde_json::Value) -> serde_json::Value {
    let mut stream = UnixStream::connect(socket).unwrap();
    serde_json::to_writer(&mut stream, &value).unwrap();
    stream.write_all(b"\n").unwrap();
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).unwrap();
    serde_json::from_str(&line).unwrap()
}

#[test]
fn api_stop_logs_one_bounded_secret_free_shutdown_request() {
    let _lock = test_lock();
    const SECRET: &str = "AXIS_SHUTDOWN_SECRET_SENTINEL_7c19";
    let (base, socket, log_path, mut child) = spawn_server("api");
    let response = request(
        &socket,
        serde_json::json!({
            "id": "test:api-stop",
            "method": "server.stop",
            "params": {"ignored_secret": SECRET}
        }),
    );
    assert!(response.get("result").is_some(), "{response}");
    wait_for_exit(&mut child);

    let log = fs::read_to_string(&log_path).unwrap();
    assert_eq!(log.matches("event=\"shutdown_request\"").count(), 1);
    assert!(log.contains("cause=\"api\" method=\"server.stop\" request_id=\"test:api-stop\""));
    assert!(!log.contains(SECRET));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn unix_shutdown_signals_are_distinct_graceful_and_exactly_once() {
    let _lock = test_lock();
    for (label, signal, name) in [
        ("sigint", libc::SIGINT, "SIGINT"),
        ("sigterm", libc::SIGTERM, "SIGTERM"),
        ("sighup", libc::SIGHUP, "SIGHUP"),
    ] {
        let (base, _socket, log_path, mut child) = spawn_server(label);
        assert_eq!(unsafe { libc::kill(child.id() as libc::pid_t, signal) }, 0);
        wait_for_exit(&mut child);

        let log = fs::read_to_string(&log_path).unwrap();
        assert_eq!(
            log.matches("event=\"shutdown_request\"").count(),
            1,
            "{log}"
        );
        assert!(log.contains("cause=\"signal\""), "{log}");
        assert!(
            log.contains(&format!("signal_number=Some({signal})")),
            "{log}"
        );
        assert!(log.contains(&format!("signal_name=\"{name}\"")), "{log}");
        assert!(
            log.contains(&format!("sender_pid=Some({})", std::process::id())),
            "{log}"
        );
        assert!(
            log.contains(&format!("sender_uid=Some({})", unsafe { libc::geteuid() })),
            "{log}"
        );
        fs::remove_dir_all(base).unwrap();
    }
}

#[test]
fn competing_api_and_signal_requests_log_exactly_one_first_winner() {
    let _lock = test_lock();
    let (base, socket, log_path, child) = spawn_server("race");
    let barrier = Arc::new(Barrier::new(2));
    let api_barrier = barrier.clone();
    let api = thread::spawn(move || {
        api_barrier.wait();
        if let Ok(mut stream) = UnixStream::connect(socket) {
            let _ = stream.write_all(
                b"{\"id\":\"test:race-api\",\"method\":\"server.stop\",\"params\":{}}\n",
            );
        }
    });
    let signal = thread::spawn(move || {
        barrier.wait();
        assert_eq!(
            unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) },
            0
        );
        child
    });
    api.join().unwrap();
    let mut child = signal.join().unwrap();
    wait_for_exit(&mut child);

    let log = fs::read_to_string(&log_path).unwrap();
    assert_eq!(
        log.matches("event=\"shutdown_request\"").count(),
        1,
        "{log}"
    );
    assert!(
        log.contains("cause=\"api\"") || log.contains("cause=\"signal\""),
        "{log}"
    );
    fs::remove_dir_all(base).unwrap();
}
