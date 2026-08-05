//! Auto-detect launch behavior for the `axis` command.
//!
//! When the user runs `axis` with no subcommand:
//! 1. Check if a server is already listening on the canonical Axis Link endpoint
//! 2. If no server → spawn one as a background daemon → wait for Link readiness (up to 15s)
//! 3. Attach as a thin client to the server
//!
//! The `--no-session` flag bypasses server/client entirely and runs monolithically
//! (escape hatch for users who want the traditional single-process behavior).

use std::io;
use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use tracing::info;

/// Maximum time to wait for the server's Axis Link endpoint to become ready
/// after spawning the server process.
const SERVER_READY_TIMEOUT: Duration = Duration::from_secs(15);

/// Poll interval when waiting for the server socket to appear.
const SOCKET_POLL_INTERVAL: Duration = Duration::from_millis(50);

const LINK_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// Private daemon-start hint used to seed a fresh headless server from the
/// directory where the user ran `axis`.
pub(crate) const STARTUP_CWD_ENV_VAR: &str = "AXIS_STARTUP_CWD";

// ---------------------------------------------------------------------------
// Server detection
// ---------------------------------------------------------------------------

/// Checks whether an Axis server is accepting the canonical Link handshake.
///
/// This works by attempting to connect to the Link endpoint. If the connection
/// succeeds, a server is running. If the socket file doesn't exist or the
/// connection is refused, no server is running. Stale sockets (from a crashed
/// server) are detected because connect returns `ConnectionRefused`
/// when nobody is listening.
#[allow(dead_code)] // Public API for external use and testing
pub fn is_server_listening() -> bool {
    is_server_listening_at(&crate::api::link_socket_path())
}

/// Checks whether a axis server is listening at a specific socket path.
fn is_server_listening_at(socket_path: &Path) -> bool {
    link_endpoint_accepts_hello(socket_path).unwrap_or(false)
}

pub(crate) fn link_endpoint_accepts_hello(socket_path: &Path) -> io::Result<bool> {
    link_endpoint_matches_product(socket_path, None)
}

pub(crate) fn link_endpoint_matches_product(
    socket_path: &Path,
    expected: Option<&crate::protocol::axis_link_v1::generated::UpdateManifest>,
) -> io::Result<bool> {
    use crate::protocol::axis_link_v1::client_runtime::ClientLinkRuntime;
    use crate::protocol::axis_link_v1::generated::{PresentationEncoding, Role};

    let mut connection =
        match crate::protocol::axis_link_v1::carrier::LocalConnection::connect_at(socket_path) {
            Ok(connection) => connection,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::ConnectionRefused
                        | io::ErrorKind::NotFound
                        | io::ErrorKind::TimedOut
                        | io::ErrorKind::WouldBlock
                ) =>
            {
                return Ok(false);
            }
            Err(error) => return Err(error),
        };
    connection.set_read_timeout(Some(LINK_PROBE_TIMEOUT))?;
    let id = crate::protocol::axis_link_v1::new_identity()?;
    let mut runtime = ClientLinkRuntime::new(
        id,
        id,
        Role::Automation,
        vec![PresentationEncoding::AnsiBytes],
    )
    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
    if let Err(error) = connection.write_envelope(&runtime.hello_envelope(None)) {
        if matches!(
            error.kind(),
            io::ErrorKind::BrokenPipe
                | io::ErrorKind::ConnectionAborted
                | io::ErrorKind::ConnectionReset
                | io::ErrorKind::UnexpectedEof
        ) {
            return Ok(false);
        }
        return Err(error);
    }
    let mut hello = false;
    let mut baseline = false;
    for _ in 0..8 {
        let envelope = match connection.read_envelope() {
            Ok(Some(envelope)) => envelope,
            Ok(None) => return Ok(false),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::BrokenPipe
                        | io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::ConnectionReset
                        | io::ErrorKind::UnexpectedEof
                ) =>
            {
                return Ok(false);
            }
            Err(error) => return Err(error),
        };
        if let Some(crate::protocol::axis_link_v1::generated::envelope::Body::ServerHello(value)) =
            &envelope.body
        {
            if let Some(expected) = expected {
                let Some(product) = value.product.as_ref() else {
                    return Ok(false);
                };
                let channel = crate::protocol::axis_link_v1::generated::UpdateChannel::try_from(
                    expected.channel,
                )
                .ok()
                .map(|value| match value {
                    crate::protocol::axis_link_v1::generated::UpdateChannel::Stable => "stable",
                    crate::protocol::axis_link_v1::generated::UpdateChannel::Preview => "preview",
                    _ => "",
                });
                if product.version != expected.version
                    || product.build_id != expected.build_id
                    || product.target_triple != expected.target_triple
                    || Some(product.channel.as_str()) != channel
                    || product.protocol_major_min != expected.protocol_major_min
                    || product.protocol_major_max != expected.protocol_major_max
                    || product.protocol_minor_max != expected.protocol_minor_max
                {
                    return Ok(false);
                }
            }
            hello = true;
        }
        baseline |= matches!(
            &envelope.body,
            Some(crate::protocol::axis_link_v1::generated::envelope::Body::PresentationBaseline(_))
        );
        runtime
            .accept_server_envelope(envelope)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
        while let Some(envelope) = runtime.take_stream_outbound() {
            connection.write_envelope(&envelope)?;
        }
        if hello && baseline {
            return Ok(true);
        }
    }
    Ok(false)
}

// ---------------------------------------------------------------------------
// Server spawning
// ---------------------------------------------------------------------------

/// Launches the axis server through the platform-owned durable daemon boundary.
///
/// Stdin/stdout/stderr are redirected to null. The child must attest its
/// platform ownership before it can bind sockets or restore session state.
pub fn spawn_server_daemon() -> io::Result<crate::platform::ManagedDaemonLaunch> {
    let exe = std::env::current_exe().map_err(|err| {
        io::Error::new(
            err.kind(),
            format!("failed to determine axis executable path: {err}"),
        )
    })?;

    info!(exe = %exe.display(), "spawning server daemon");

    let command = build_server_daemon_command(exe);
    let launched =
        crate::platform::launch_managed_server_daemon(command, &crate::api::link_socket_path())
            .map_err(|err| {
                io::Error::new(
                    err.kind(),
                    format!("failed to launch managed axis server: {err}"),
                )
            })?;

    info!(
        pid = launched.pid,
        owner = ?launched.owner,
        disposition = ?launched.disposition,
        "server daemon launch completed"
    );
    Ok(launched)
}

pub(crate) fn spawn_server_daemon_from_verified_path_with_marker(
    retained_executable: std::fs::File,
    executable: PathBuf,
    marker: Option<&str>,
) -> io::Result<crate::platform::ManagedDaemonLaunch> {
    if !executable.is_absolute() || !retained_executable.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "unverified server executable",
        ));
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let expected_digest = {
        use sha2::Digest as _;
        use std::io::Seek as _;
        let mut retained_executable = &retained_executable;
        retained_executable.rewind()?;
        let mut hash = sha2::Sha256::new();
        std::io::copy(&mut retained_executable, &mut hash)?;
        hash.finalize().to_vec()
    };
    let mut command = build_server_daemon_command(executable);
    if let Some(marker) = marker {
        if !marker.starts_with("--axis-bootstrap-owned=") {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid bootstrap marker",
            ));
        }
        command.arg(marker);
    }
    let launched =
        crate::platform::launch_managed_server_daemon(command, &crate::api::link_socket_path())?;
    if launched.disposition != crate::platform::ManagedDaemonLaunchDisposition::Started {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "another managed server won the bootstrap launch",
        ));
    }
    #[cfg(target_os = "linux")]
    let running_path = PathBuf::from(format!("/proc/{}/exe", launched.pid));
    #[cfg(target_os = "macos")]
    let running_path = {
        let mut bytes = vec![0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let length = unsafe {
            libc::proc_pidpath(
                launched.pid as i32,
                bytes.as_mut_ptr().cast(),
                bytes.len() as u32,
            )
        };
        if length <= 0 {
            let error = io::Error::last_os_error();
            let _ = crate::platform::terminate_managed_daemon(&launched);
            return Err(error);
        }
        bytes.truncate(length as usize);
        PathBuf::from(std::ffi::OsString::from(String::from_utf8(bytes).map_err(
            |_| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "managed executable path is not UTF-8",
                )
            },
        )?))
    };
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use sha2::Digest as _;
        let mut running = match std::fs::File::open(running_path) {
            Ok(file) => file,
            Err(error) => {
                let _ = crate::platform::terminate_managed_daemon(&launched);
                return Err(error);
            }
        };
        let mut hash = sha2::Sha256::new();
        if std::io::copy(&mut running, &mut hash).is_err()
            || hash.finalize().as_slice() != expected_digest
        {
            let _ = crate::platform::terminate_managed_daemon(&launched);
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "managed server executable digest mismatch",
            ));
        }
    }
    drop(retained_executable);
    Ok(launched)
}

fn build_server_daemon_command(exe: PathBuf) -> Command {
    let mut command = Command::new(&exe);
    if crate::session::explicit_session_requested() || crate::session::active_name().is_some() {
        command.arg("--session").arg(
            crate::session::active_name()
                .unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.to_owned()),
        );
    }
    command
        .arg("server")
        // Redirect stdio to /dev/null
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());

    match std::env::current_dir() {
        Ok(cwd) => {
            command.env(STARTUP_CWD_ENV_VAR, cwd);
        }
        Err(_) => {
            command.env_remove(STARTUP_CWD_ENV_VAR);
        }
    }

    if crate::session::explicit_session_requested() {
        command.env_remove(crate::api::SOCKET_PATH_ENV_VAR);
    }

    command
}

// ---------------------------------------------------------------------------
// Socket readiness
// ---------------------------------------------------------------------------

/// Waits for the server's client socket to become ready for connections.
///
/// Polls the socket path at regular intervals until a connection succeeds
/// or the timeout elapses. Returns an error if the server doesn't become
/// ready within the timeout.
pub fn wait_for_server_socket(socket_path: &Path, timeout: Duration) -> io::Result<()> {
    let deadline = std::time::Instant::now() + timeout;

    while std::time::Instant::now() < deadline {
        if is_server_listening_at(socket_path) {
            info!(path = %socket_path.display(), "server socket ready");
            return Ok(());
        }
        std::thread::sleep(SOCKET_POLL_INTERVAL);
    }

    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        format!(
            "server did not become ready within {}s (socket: {}). The background server may still be starting; try `axis` again, or check {}",
            timeout.as_secs(),
            socket_path.display(),
            crate::session::data_dir().join("axis-server.log").display()
        ),
    ))
}

// ---------------------------------------------------------------------------
// Auto-detect launch
// ---------------------------------------------------------------------------

/// Performs auto-detect launch: check for server, spawn if needed, then
/// attach as a thin client.
///
/// This is the entry point called from `main.rs` when the user runs `axis`
/// without `--no-session` and without a subcommand.
///
/// Flow:
/// 1. Check if a server is listening on the client socket
/// 2. If no server → spawn server daemon → wait for socket readiness
/// 3. Run the thin client (which connects to the server)
pub fn ensure_server_ready() -> io::Result<()> {
    let socket_path = crate::api::link_socket_path();
    info!(path = %socket_path.display(), "Axis Link auto-detect launch starting");

    if is_server_listening_at(&socket_path) {
        info!("server already running, attaching as client");
    } else {
        info!("no server running, spawning server daemon");
        spawn_server_daemon()?;
        wait_for_server_socket(&socket_path, SERVER_READY_TIMEOUT)?;
        info!("server ready, attaching as client");
    }
    Ok(())
}

pub fn auto_detect_launch() -> io::Result<()> {
    let launch = crate::client::ClientLaunchContext::capture()?;
    ensure_server_ready()?;
    crate::client::run_client(launch)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::os::unix::net::UnixListener;
    use std::sync::{atomic::AtomicBool, Arc, Mutex, OnceLock};

    fn env_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }

    fn unique_test_dir(name: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::path::PathBuf::from(format!("/tmp/ha-{name}-{}-{nanos}", std::process::id()))
    }

    fn running_product_manifest() -> crate::protocol::axis_link_v1::generated::UpdateManifest {
        use crate::protocol::axis_link_v1::generated::{UpdateChannel, UpdateManifest};

        UpdateManifest {
            version: crate::build_info::version(),
            build_id: crate::build_info::build_id()
                .unwrap_or(crate::build_info::BASE_VERSION)
                .into(),
            channel: match crate::build_info::channel() {
                "preview" => UpdateChannel::Preview as i32,
                _ => UpdateChannel::Stable as i32,
            },
            target_triple: crate::build_info::TARGET_TRIPLE.into(),
            protocol_major_min: crate::protocol::axis_link_v1::generated::PROTOCOL_MAJOR,
            protocol_major_max: crate::protocol::axis_link_v1::generated::PROTOCOL_MAJOR,
            protocol_minor_max: 0,
            ..Default::default()
        }
    }

    fn wait_for_probe_socket(path: &Path) {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !path.exists() {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn spawn_link_probe_server(
        path: PathBuf,
        delay: Duration,
    ) -> std::thread::JoinHandle<io::Result<()>> {
        std::thread::spawn(move || {
            std::thread::sleep(delay);
            let endpoint = crate::protocol::axis_link_v1::carrier::LocalEndpoint::bind_at(path)?;
            endpoint.set_nonblocking_accept()?;
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            let connection = loop {
                match endpoint.accept() {
                    Ok(connection) => break connection,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        if std::time::Instant::now() >= deadline {
                            return Err(io::Error::new(
                                io::ErrorKind::TimedOut,
                                "test Link probe was not received",
                            ));
                        }
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => return Err(error),
                }
            };
            connection.set_read_timeout(Some(Duration::from_secs(2)))?;
            let runtime = crate::server::client_transport::new_shared_runtime(format!(
                "probe-test-{}",
                std::process::id()
            ))?;
            let (events, mut event_rx) = tokio::sync::mpsc::channel(8);
            let owner = std::thread::spawn(move || {
                let Some(crate::server::client_transport::ServerEvent::AutomationConnected {
                    ack,
                    ..
                }) = event_rx.blocking_recv()
                else {
                    panic!("expected Automation owner registration")
                };
                ack.send(()).unwrap();
            });
            let result = crate::server::client_transport::handle_client_handshake(
                connection,
                1,
                runtime,
                &events,
                &Arc::new(AtomicBool::new(false)),
            );
            owner.join().unwrap();
            result
        })
    }

    #[test]
    fn is_server_listening_returns_false_for_nonexistent_path() {
        let dir = unique_test_dir("nonexistent");
        let path = dir.join("s.sock");
        assert!(!is_server_listening_at(&path));
    }

    #[test]
    fn server_daemon_command_clears_socket_overrides_for_explicit_session() {
        let _guard = env_lock().lock().unwrap();
        std::env::set_var(crate::api::SOCKET_PATH_ENV_VAR, "/tmp/inherited.sock");
        std::env::remove_var(crate::session::SESSION_ENV_VAR);
        crate::session::clear_explicit_session_for_test();
        let args = vec![
            "axis".to_string(),
            "--session".to_string(),
            "work".to_string(),
        ];
        crate::session::configure_from_args(&args).unwrap();

        let command = build_server_daemon_command(PathBuf::from("/tmp/axis-test"));
        assert_eq!(
            command
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            ["--session", "work", "server"]
        );
        let envs: Vec<_> = command.get_envs().collect();

        assert!(envs.iter().any(|(key, value)| {
            *key == OsStr::new(crate::api::SOCKET_PATH_ENV_VAR) && value.is_none()
        }));
        std::env::remove_var(crate::api::SOCKET_PATH_ENV_VAR);
        std::env::remove_var(crate::session::SESSION_ENV_VAR);
        crate::session::clear_explicit_session_for_test();
    }

    #[test]
    fn default_socket_override_does_not_gain_a_session_argument() {
        let _guard = env_lock().lock().unwrap();
        std::env::remove_var(crate::session::SESSION_ENV_VAR);
        crate::session::clear_explicit_session_for_test();
        std::env::set_var(crate::api::SOCKET_PATH_ENV_VAR, "/tmp/custom-axis.sock");

        let command = build_server_daemon_command(PathBuf::from("/tmp/axis-test"));

        assert_eq!(
            command
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            ["server"]
        );
        std::env::remove_var(crate::api::SOCKET_PATH_ENV_VAR);
    }

    #[test]
    fn server_daemon_command_passes_current_dir_as_startup_cwd() {
        let expected = std::env::current_dir().unwrap();
        let command = build_server_daemon_command(PathBuf::from("/tmp/axis-test"));
        let envs: Vec<_> = command.get_envs().collect();

        assert!(envs.iter().any(|(key, value)| {
            *key == OsStr::new(STARTUP_CWD_ENV_VAR) && value == &Some(expected.as_os_str())
        }));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn server_daemon_detach_changes_process_session_but_not_cgroup() {
        let parent_cgroup = std::fs::read_to_string("/proc/self/cgroup").unwrap();
        let mut command = Command::new("sh");
        command.arg("-c").arg(
            r#"pid=$$
sid=$(ps -o sid= -p $$ | tr -d ' ')
pgid=$(ps -o pgid= -p $$ | tr -d ' ')
printf '%s\n%s\n%s\n' "$pid" "$sid" "$pgid"
cat /proc/self/cgroup
"#,
        );
        crate::platform::detach_server_daemon_command(&mut command);

        let output = command.output().unwrap();
        assert!(output.status.success());
        let stdout = String::from_utf8(output.stdout).unwrap();
        let mut lines = stdout.lines();
        let pid = lines.next().unwrap();
        let sid = lines.next().unwrap();
        let pgid = lines.next().unwrap();
        let child_cgroup = lines.collect::<Vec<_>>().join("\n") + "\n";
        eprintln!(
            "detached child pid={pid} sid={sid} pgid={pgid} cgroup={}",
            child_cgroup.trim()
        );

        assert_eq!(sid, pid, "detached child should be its own session leader");
        assert_eq!(pgid, pid, "detached child should own its process group");
        assert_eq!(
            child_cgroup, parent_cgroup,
            "setsid must not be mistaken for cgroup detachment"
        );
    }

    #[test]
    fn is_server_listening_rejects_non_link_listener() {
        let dir = unique_test_dir("live");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.sock");

        let _listener = UnixListener::bind(&path).unwrap();
        assert!(!is_server_listening_at(&path));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn product_probe_accepts_exact_candidate() {
        let dir = unique_test_dir("exact-product");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.sock");
        let server = spawn_link_probe_server(path.clone(), Duration::ZERO);
        wait_for_probe_socket(&path);

        assert!(link_endpoint_matches_product(&path, Some(&running_product_manifest())).unwrap());

        server.join().unwrap().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn product_probe_rejects_competing_stale_server() {
        let dir = unique_test_dir("stale-product");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.sock");
        let server = spawn_link_probe_server(path.clone(), Duration::ZERO);
        wait_for_probe_socket(&path);
        let mut expected = running_product_manifest();
        expected.version.push_str("-candidate");
        expected.build_id.push_str("-candidate");

        assert!(!link_endpoint_matches_product(&path, Some(&expected)).unwrap());

        let _ = server.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn is_server_listening_returns_false_for_stale_socket() {
        let dir = unique_test_dir("stale");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.sock");

        // Create a socket and immediately drop the listener.
        // This leaves a stale socket file with nobody listening.
        {
            let _listener = UnixListener::bind(&path).unwrap();
        }

        // The socket file exists but nobody is listening.
        assert!(!is_server_listening_at(&path));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn is_server_listening_returns_false_when_listener_dropped() {
        let dir = unique_test_dir("dropped");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.sock");

        // Bind and immediately drop the listener.
        drop(UnixListener::bind(&path).unwrap());

        // Socket is stale — should return false.
        assert!(!is_server_listening_at(&path));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn wait_for_server_socket_succeeds_immediately() {
        let dir = unique_test_dir("wait-ok");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.sock");

        let server = spawn_link_probe_server(path.clone(), Duration::ZERO);
        let result = wait_for_server_socket(&path, Duration::from_secs(1));
        assert!(result.is_ok());
        server.join().unwrap().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn wait_for_server_socket_times_out() {
        let dir = unique_test_dir("wait-timeout");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.sock");

        // No listener — should time out.
        let result = wait_for_server_socket(&path, Duration::from_millis(50));
        assert!(result.is_err());
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn wait_for_server_socket_succeeds_after_delay() {
        let dir = unique_test_dir("wait-delay");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.sock");

        let server = spawn_link_probe_server(path.clone(), Duration::from_millis(50));
        let result = wait_for_server_socket(&path, Duration::from_secs(2));
        assert!(result.is_ok());
        server.join().unwrap().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }
}
