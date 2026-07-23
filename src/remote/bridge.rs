use super::host::*;
use super::transport::{Bridge, GatewayForward};
use super::unix::*;
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Mutex,
};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[derive(Clone)]
pub(super) enum BridgeTransport {
    OpenSsh {
        target: String,
        options: Option<ManagedSshOptions>,
        #[cfg(test)]
        program: PathBuf,
    },
    NetBird {
        target: String,
        #[cfg(test)]
        program: PathBuf,
    },
}

#[derive(Default)]
struct BridgeState {
    stopping: bool,
    active_socket: Option<UnixStream>,
    active_pgid: Option<libc::pid_t>,
}

pub(super) struct StdioBridge {
    local_socket: PathBuf,
    should_stop: Arc<AtomicBool>,
    state: Arc<Mutex<BridgeState>>,
    thread: Option<JoinHandle<()>>,
}

impl Bridge for StdioBridge {}

impl StdioBridge {
    pub(super) fn start(
        transport: BridgeTransport,
        remote_axis: String,
        local_socket: PathBuf,
        session_name: String,
        gateway: Option<GatewayForward>,
        require_running: bool,
    ) -> io::Result<Self> {
        let _ = std::fs::remove_file(&local_socket);
        let listener = UnixListener::bind(&local_socket)?;
        crate::ipc::restrict_socket_permissions(&local_socket, BRIDGE_SOCKET_PERMISSION_MODE)?;
        listener.set_nonblocking(true)?;

        let should_stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(BridgeState::default()));
        let thread_stop = Arc::clone(&should_stop);
        let thread_state = Arc::clone(&state);
        let thread = thread::spawn(move || {
            while !thread_stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _addr)) => {
                        if let Err(err) = stream.set_nonblocking(false) {
                            eprintln!("axis: remote bridge failed to prepare client socket: {err}");
                            continue;
                        }
                        let mut state = thread_state.lock().unwrap_or_else(|e| e.into_inner());
                        if state.stopping {
                            break;
                        }
                        state.active_socket = stream.try_clone().ok();
                        drop(state);

                        if let Err(err) = bridge_connection(
                            stream,
                            &transport,
                            &remote_axis,
                            &session_name,
                            gateway,
                            require_running,
                            &thread_state,
                        ) {
                            if !thread_stop.load(Ordering::Acquire) {
                                eprintln!("axis: remote bridge failed: {err}");
                            }
                        }
                        thread_state
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .active_socket = None;
                    }
                    Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(BRIDGE_ACCEPT_POLL);
                    }
                    Err(err) => {
                        eprintln!("axis: remote bridge listener failed: {err}");
                        break;
                    }
                }
            }
        });

        Ok(Self {
            local_socket,
            should_stop,
            state,
            thread: Some(thread),
        })
    }
}

impl Drop for StdioBridge {
    fn drop(&mut self) {
        self.should_stop.store(true, Ordering::Release);
        let _ = std::fs::remove_file(&self.local_socket);

        let (socket, pgid) = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.stopping = true;
            (state.active_socket.take(), state.active_pgid)
        };
        if let Some(stream) = socket {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        if let Some(pgid) = pgid {
            signal_bridge_group(pgid, libc::SIGTERM);
            thread::sleep(BRIDGE_TERMINATE_GRACE);
            signal_bridge_group(pgid, libc::SIGKILL);
        }
        if let Some(thread) = self.thread.take() {
            let deadline = std::time::Instant::now() + BRIDGE_TERMINATE_GRACE;
            while !thread.is_finished() && std::time::Instant::now() < deadline {
                thread::sleep(Duration::from_millis(1));
            }
            if thread.is_finished() {
                let _ = thread.join();
            }
        }
    }
}

fn signal_bridge_group(pgid: libc::pid_t, signal: libc::c_int) {
    unsafe {
        libc::kill(-pgid, signal);
    }
}

/// Creates a fresh user-only (`0700`) directory for the generated ssh config
/// and control socket, returning its path.
///
/// Using a private directory created with fail-if-exists semantics — rather
/// than a predictable file in the world-writable temp dir — stops a local user
/// from pre-planting a symlink or world-writable file that axis would write
/// and `ssh -F` would then read.
pub(super) fn private_ssh_config_dir() -> io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;

    let mut bases = vec![std::env::temp_dir()];
    let short_tmp = PathBuf::from("/tmp");
    if bases.first() != Some(&short_tmp) {
        bases.push(short_tmp);
    }

    let mut last_error = None;
    for base in bases {
        for attempt in 0..100 {
            let dir = base.join(format!("axis-ssh-{}-{attempt}", std::process::id()));
            if !fits_unix_socket_path(&dir.join(SSH_CONTROL_SOCKET_NAME)) {
                continue;
            }
            match fs::DirBuilder::new().mode(0o700).create(&dir) {
                Ok(()) => return Ok(dir),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    last_error = Some(err);
                    break;
                }
            }
        }
    }

    Err(last_error.unwrap_or_else(|| {
        io::Error::new(
            io::ErrorKind::AlreadyExists,
            "failed to create private axis ssh config directory",
        )
    }))
}

/// Quotes a path for an ssh_config `Include` so a path containing spaces (or
/// glob metacharacters) is treated as one literal token instead of being split
/// or expanded by ssh — otherwise the user's config might not be Included and
/// axis's fallback would wrongly take effect.
pub(super) fn ssh_config_quote(path: &str) -> io::Result<String> {
    if path.contains(['\n', '\r', '\0', '*', '?', '[', ']', '%']) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "ssh config path contains an unsupported control character",
        ));
    }
    Ok(format!(
        "\"{}\"",
        path.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

/// Builds a temporary ssh config for remote attach commands without overriding
/// the user's own settings, returning its path.
///
/// The file `Include`s the user's real ssh config first, so ssh's
/// first-value-wins rule keeps any `ServerAlive*` the user set there (including
/// an explicit `0` to disable it). Axis's keepalive values apply only when
/// the user has none.
pub(super) fn write_managed_ssh_config() -> io::Result<ManagedSshConfig> {
    use std::os::unix::fs::OpenOptionsExt;

    let dir = private_ssh_config_dir()?;
    let path = dir.join("config");
    let control_path = dir.join(SSH_CONTROL_SOCKET_NAME);

    let mut contents = String::new();
    if let Some(home) = std::env::var_os("HOME") {
        let user_config = PathBuf::from(home).join(".ssh").join("config");
        if user_config.is_file() {
            let user_config = user_config.to_str().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "ssh config path is not UTF-8")
            })?;
            contents.push_str(&format!("Include {}\n", ssh_config_quote(user_config)?));
        }
    }
    if Path::new("/etc/ssh/ssh_config").is_file() {
        contents.push_str("Include /etc/ssh/ssh_config\n");
    }
    contents.push_str("Host *\n");
    contents.push_str("  ServerAliveInterval 15\n");
    contents.push_str("  ServerAliveCountMax 4\n");

    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(BRIDGE_SOCKET_PERMISSION_MODE)
        .open(&path)?;
    file.write_all(contents.as_bytes())?;
    Ok(ManagedSshConfig {
        options: ManagedSshOptions {
            config_path: path,
            control_path,
        },
    })
}

pub(super) fn bridge_command_process(
    transport: &BridgeTransport,
    remote_axis: &str,
    session_name: &str,
    gateway: Option<GatewayForward>,
    require_running: bool,
) -> Command {
    let mut command = match transport {
        BridgeTransport::OpenSsh {
            target,
            options,
            #[cfg(test)]
            program,
        } => {
            #[cfg(not(test))]
            let mut command = Command::new("ssh");
            #[cfg(test)]
            let mut command = Command::new(program);
            apply_managed_ssh_options(&mut command, options.as_ref());
            if let Some(gateway) = gateway {
                command
                    .arg("-o")
                    .arg("ExitOnForwardFailure=no")
                    .arg("-L")
                    .arg(gateway.descriptor());
            }
            command.arg("-T").arg(target);
            command
        }
        BridgeTransport::NetBird {
            target,
            #[cfg(test)]
            program,
        } => {
            #[cfg(not(test))]
            let mut command = Command::new("netbird");
            #[cfg(test)]
            let mut command = Command::new(program);
            command.arg("ssh");
            if let Some(gateway) = gateway {
                command.arg("-L").arg(gateway.descriptor());
            }
            command.arg(target);
            command
        }
    };
    command.arg(bridge_command(remote_axis, session_name, require_running));
    command
}

fn bridge_connection(
    stream: UnixStream,
    transport: &BridgeTransport,
    remote_axis: &str,
    session_name: &str,
    gateway: Option<GatewayForward>,
    require_running: bool,
    bridge_state: &Mutex<BridgeState>,
) -> io::Result<()> {
    let mut child_gateway = gateway;
    loop {
        let Some(mut child) = spawn_bridge_child(
            transport,
            remote_axis,
            session_name,
            child_gateway,
            require_running,
            bridge_state,
        )?
        else {
            return Ok(());
        };
        let pipes = (child.stdin.take(), child.stdout.take());
        let (Some(mut child_stdin), Some(mut child_stdout)) = pipes else {
            clear_bridge_child(bridge_state, child.id() as libc::pid_t);
            terminate_child(child);
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "ssh bridge pipe missing",
            ));
        };
        let (mut stream_to_child, mut child_to_stream) = (stream.try_clone()?, stream.try_clone()?);
        stream_to_child.set_read_timeout(Some(BRIDGE_ACCEPT_POLL))?;
        let exchanged = Arc::new(AtomicU64::new(0));
        let upload_exchanged = Arc::clone(&exchanged);
        let download_exchanged = Arc::clone(&exchanged);
        let child_exited = Arc::new(AtomicBool::new(false));
        let upload_exited = Arc::clone(&child_exited);
        let upload = thread::spawn(move || {
            let _ = copy_flush_until_exit(
                &mut stream_to_child,
                &mut child_stdin,
                &upload_exited,
                &upload_exchanged,
            );
        });
        let download = thread::spawn(move || {
            let _ =
                copy_flush_counted(&mut child_stdout, &mut child_to_stream, &download_exchanged);
        });

        let status = child.wait();
        child_exited.store(true, Ordering::Release);
        let pgid = child.id() as libc::pid_t;
        signal_bridge_group(pgid, libc::SIGKILL);
        let _ = upload.join();
        let _ = download.join();
        clear_bridge_child(bridge_state, pgid);
        let status = status?;

        if child_gateway.is_some() && !status.success() && exchanged.load(Ordering::Acquire) == 0 {
            child_gateway = None;
            continue;
        }

        let _ = stream.shutdown(std::net::Shutdown::Both);
        return if status.success() {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                format!("ssh bridge exited with {status}"),
            ))
        };
    }
}

fn copy_flush_until_exit<R: io::Read, W: io::Write>(
    reader: &mut R,
    writer: &mut W,
    exited: &AtomicBool,
    exchanged: &AtomicU64,
) -> io::Result<u64> {
    let mut buffer = [0_u8; 16 * 1024];
    let mut total = 0;
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return Ok(total),
            Ok(bytes) => {
                exchanged.fetch_add(bytes as u64, Ordering::AcqRel);
                writer.write_all(&buffer[..bytes])?;
                writer.flush()?;
                total += bytes as u64;
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) && !exited.load(Ordering::Acquire) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Ok(total)
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

fn copy_flush_counted<R: io::Read, W: io::Write>(
    reader: &mut R,
    writer: &mut W,
    exchanged: &AtomicU64,
) -> io::Result<u64> {
    let mut buffer = [0_u8; 16 * 1024];
    let mut total = 0;
    loop {
        let bytes = reader.read(&mut buffer)?;
        if bytes == 0 {
            return Ok(total);
        }
        exchanged.fetch_add(bytes as u64, Ordering::AcqRel);
        writer.write_all(&buffer[..bytes])?;
        writer.flush()?;
        total += bytes as u64;
    }
}

fn spawn_bridge_child(
    transport: &BridgeTransport,
    remote_axis: &str,
    session_name: &str,
    gateway: Option<GatewayForward>,
    require_running: bool,
    bridge_state: &Mutex<BridgeState>,
) -> io::Result<Option<std::process::Child>> {
    let mut command = bridge_command_process(
        transport,
        remote_axis,
        session_name,
        gateway,
        require_running,
    );
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .process_group(0);
    spawn_bridge_process(command, bridge_state)
}

fn spawn_bridge_process(
    mut command: Command,
    bridge_state: &Mutex<BridgeState>,
) -> io::Result<Option<std::process::Child>> {
    // Serialize spawn and publication with Drop so every started child has one cleanup owner.
    let mut state = bridge_state
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if state.stopping {
        return Ok(None);
    }
    let child = command
        .spawn()
        .map_err(|err| io::Error::new(err.kind(), format!("failed to start ssh bridge: {err}")))?;
    state.active_pgid = Some(child.id() as libc::pid_t);
    Ok(Some(child))
}

fn clear_bridge_child(bridge_state: &Mutex<BridgeState>, pgid: libc::pid_t) {
    let mut state = bridge_state
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if state.active_pgid == Some(pgid) {
        state.active_pgid = None;
    }
}

pub(super) fn copy_flush<R: io::Read, W: io::Write>(
    reader: &mut R,
    writer: &mut W,
) -> io::Result<u64> {
    let mut buffer = [0_u8; 16 * 1024];
    let mut total = 0;

    loop {
        let bytes_read = match reader.read(&mut buffer) {
            Ok(0) => return Ok(total),
            Ok(bytes_read) => bytes_read,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        };

        writer.write_all(&buffer[..bytes_read])?;
        writer.flush()?;
        total += bytes_read as u64;
    }
}

pub(crate) fn run_client_at(
    local_socket: &Path,
    keybindings: RemoteKeybindings,
    connection: &str,
    session: &str,
    gateway: Option<std::net::SocketAddr>,
    release_attachment: impl FnOnce(),
) -> io::Result<()> {
    let marker = local_socket.with_extension("handoff-ready");
    let _ = std::fs::remove_file(&marker);
    let result = run_client_process_with_handoff_marker(
        local_socket,
        "",
        keybindings,
        Some((connection, session)),
        gateway,
        Some((&marker, release_attachment)),
    );
    let _ = std::fs::remove_file(marker);
    result
}

pub(super) fn run_client_process(
    local_socket: &Path,
    reattach_command: &str,
    keybindings: RemoteKeybindings,
    context: Option<(&str, &str)>,
    gateway: Option<std::net::SocketAddr>,
) -> io::Result<()> {
    run_client_process_with_handoff_marker(
        local_socket,
        reattach_command,
        keybindings,
        context,
        gateway,
        None::<(&Path, fn())>,
    )
}

fn run_client_process_with_handoff_marker(
    local_socket: &Path,
    reattach_command: &str,
    keybindings: RemoteKeybindings,
    context: Option<(&str, &str)>,
    gateway: Option<std::net::SocketAddr>,
    handoff: Option<(&Path, impl FnOnce())>,
) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let mut command = Command::new(exe);
    command
        .arg("client")
        .env(
            crate::server::socket_paths::CLIENT_SOCKET_PATH_ENV_VAR,
            local_socket,
        )
        .env("AXIS_RENDER_ENCODING", "terminal-ansi")
        .env(REATTACH_COMMAND_ENV_VAR, reattach_command)
        .env(REMOTE_KEYBINDINGS_ENV_VAR, keybindings.as_str())
        .env_remove(crate::api::SOCKET_PATH_ENV_VAR)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    if let Some((connection, session)) = context {
        command
            .env(crate::remote::CONNECTION_CONTEXT_ENV_VAR, connection)
            .env(crate::remote::SESSION_CONTEXT_ENV_VAR, session);
    }
    if let Some(gateway) = gateway {
        command.env(crate::remote::PORT_GATEWAY_ENV_VAR, gateway.to_string());
    } else {
        command.env_remove(crate::remote::PORT_GATEWAY_ENV_VAR);
    }
    let marker = handoff.as_ref().map(|(marker, _)| (*marker).to_path_buf());
    if let Some(marker) = &marker {
        command.env(crate::remote::HANDOFF_READY_MARKER_ENV_VAR, marker);
    }
    let mut child = command.spawn()?;
    let mut release_attachment = handoff.map(|(_, release)| release);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if marker.as_deref().is_some_and(Path::exists) {
            if let Some(release) = release_attachment.take() {
                release();
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };

    if status.success() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            format!("remote client exited with {status}"),
        ))
    }
}

pub(super) fn local_forward_socket_path(target: &str, session_name: &str) -> PathBuf {
    static NEXT_ATTACHMENT: AtomicU64 = AtomicU64::new(1);
    let pid = std::process::id();
    let attachment = NEXT_ATTACHMENT.fetch_add(1, Ordering::Relaxed);
    let target_clean = sanitize_path_component(target);
    let session_clean = sanitize_path_component(session_name);

    let tmpdir = std::env::temp_dir();
    let readable = tmpdir.join(format!(
        "axis-remote-{pid}-{attachment}-{target_clean}-{session_clean}.sock"
    ));
    if fits_unix_socket_path(&readable) {
        return readable;
    }

    // macOS' per-user TMPDIR (~49 chars under /var/folders/...) can push the
    // readable name past sun_path's 104-byte ceiling. Fall back to a hashed
    // short name in TMPDIR, then to /tmp as a last resort when TMPDIR itself
    // is longer than the budget. The hash covers the full unsanitized
    // target/session so uniqueness does not depend on the prefix truncation;
    // the prefix is kept only for debuggability.
    let target_prefix: String = target_clean.chars().take(8).collect();
    let hash = short_socket_hash(target, session_name);
    let short_name = format!("axis-r-{pid}-{attachment}-{target_prefix}-{hash}.sock");
    let short_in_tmp = tmpdir.join(&short_name);
    if fits_unix_socket_path(&short_in_tmp) {
        return short_in_tmp;
    }
    PathBuf::from("/tmp").join(short_name)
}

pub(super) fn fits_unix_socket_path(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    // sun_path is byte-limited: 104 bytes on macOS, 108 on Linux. Reserve
    // 1 byte for the trailing NUL and use the smaller cap for portability.
    const MAX: usize = 103;
    path.as_os_str().as_bytes().len() <= MAX
}

pub(super) fn short_socket_hash(target: &str, session: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    target.hash(&mut hasher);
    0u8.hash(&mut hasher);
    session.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

pub(super) fn sanitize_path_component(input: &str) -> String {
    let sanitized: String = input
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
                ch
            } else {
                '-'
            }
        })
        .collect();

    sanitized.trim_matches('-').chars().take(32).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;
    use std::sync::mpsc;

    fn stubborn_command() -> Command {
        let mut command = Command::new("sh");
        command
            .arg("-c")
            .arg("trap '' TERM; while :; do :; done")
            .process_group(0);
        command
    }

    #[test]
    fn drop_prevents_late_child_publication_and_closes_socket() {
        let should_stop = Arc::new(AtomicBool::new(false));
        let (bridge_socket, mut peer_socket) = UnixStream::pair().unwrap();
        let state = Arc::new(Mutex::new(BridgeState {
            active_socket: Some(bridge_socket),
            ..BridgeState::default()
        }));
        let (pid_tx, pid_rx) = mpsc::sync_channel(1);
        let (done_tx, done_rx) = mpsc::sync_channel(1);
        let thread_state = Arc::clone(&state);
        let worker = thread::spawn(move || {
            let mut child = spawn_bridge_process(stubborn_command(), &thread_state)
                .unwrap()
                .unwrap();
            let pid = child.id() as libc::pid_t;
            pid_tx.send(pid).unwrap();
            child.wait().unwrap();
            clear_bridge_child(&thread_state, pid);
            assert!(spawn_bridge_process(stubborn_command(), &thread_state)
                .unwrap()
                .is_none());
            done_tx.send(()).unwrap();
        });
        let bridge = StdioBridge {
            local_socket: std::env::temp_dir().join("axis-late-bridge-test.sock"),
            should_stop,
            state: Arc::clone(&state),
            thread: Some(worker),
        };
        let pid = pid_rx.recv().unwrap();

        drop(bridge);

        done_rx
            .try_recv()
            .expect("drop must wait for the bridge worker to reap its child");
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        peer_socket.set_nonblocking(true).unwrap();
        let mut byte = [0];
        assert!(matches!(peer_socket.read(&mut byte), Ok(0)));
        let state = state.lock().unwrap();
        assert!(state.stopping);
        assert_eq!(state.active_pgid, None);
        assert!(state.active_socket.is_none());
    }

    #[test]
    fn netbird_forward_rejection_retries_the_same_bridge_without_forwarding() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "axis-netbird-forward-fallback-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let program = dir.join("netbird");
        let log = dir.join("calls");
        fs::write(
            &program,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncase \" $* \" in *' -L '*) sleep 0.2; exit 7;; esac\ncat\n",
                log.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let transport = BridgeTransport::NetBird {
            target: "peer".into(),
            program,
        };
        let state = Arc::new(Mutex::new(BridgeState::default()));
        let (stream, mut peer) = UnixStream::pair().unwrap();
        let worker_state = Arc::clone(&state);
        let worker = thread::spawn(move || {
            bridge_connection(
                stream,
                &transport,
                "axis",
                "work",
                Some(GatewayForward {
                    local_port: 41_001,
                    remote_port: 42_002,
                }),
                false,
                &worker_state,
            )
        });
        thread::sleep(Duration::from_millis(300));
        peer.write_all(b"ping").unwrap();
        let mut bytes = [0; 4];
        peer.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"ping");
        peer.shutdown(std::net::Shutdown::Both).unwrap();
        worker.join().unwrap().unwrap();

        let calls = fs::read_to_string(&log).unwrap();
        let calls = calls.lines().collect::<Vec<_>>();
        assert_eq!(calls.len(), 2);
        assert!(calls[0].contains(" -L "));
        assert!(!calls[1].contains(" -L "));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn openssh_forward_rejection_retries_without_forwarding_before_protocol_bytes() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "axis-openssh-forward-fallback-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let program = dir.join("ssh");
        let log = dir.join("calls");
        fs::write(
            &program,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncase \" $* \" in *' -L '*) sleep 0.2; exit 7;; esac\ncat\n",
                log.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let transport = BridgeTransport::OpenSsh {
            target: "peer".into(),
            options: None,
            program,
        };
        let unbound = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let local_port = unbound.local_addr().unwrap().port();
        drop(unbound);
        let state = Arc::new(Mutex::new(BridgeState::default()));
        let (stream, mut peer) = UnixStream::pair().unwrap();
        let worker_state = Arc::clone(&state);
        let worker = thread::spawn(move || {
            bridge_connection(
                stream,
                &transport,
                "axis",
                "work",
                Some(GatewayForward {
                    local_port,
                    remote_port: 42_002,
                }),
                false,
                &worker_state,
            )
        });
        thread::sleep(Duration::from_millis(300));
        assert!(std::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, local_port)).is_err());
        peer.write_all(b"ping").unwrap();
        let mut bytes = [0; 4];
        peer.read_exact(&mut bytes).unwrap();
        assert_eq!(&bytes, b"ping");
        peer.shutdown(std::net::Shutdown::Both).unwrap();
        worker.join().unwrap().unwrap();

        let calls = fs::read_to_string(&log).unwrap();
        let calls = calls.lines().collect::<Vec<_>>();
        assert_eq!(calls.len(), 2);
        assert!(calls[0].contains(" -L "));
        assert!(!calls[1].contains(" -L "));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn netbird_forward_rejection_does_not_retry_after_protocol_data() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "axis-netbird-forward-no-retry-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let program = dir.join("netbird");
        let log = dir.join("calls");
        fs::write(
            &program,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nread line\nexit 7\n",
                log.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let transport = BridgeTransport::NetBird {
            target: "peer".into(),
            program,
        };
        let state = Arc::new(Mutex::new(BridgeState::default()));
        let (stream, mut peer) = UnixStream::pair().unwrap();
        let worker_state = Arc::clone(&state);
        let worker = thread::spawn(move || {
            bridge_connection(
                stream,
                &transport,
                "axis",
                "work",
                Some(GatewayForward {
                    local_port: 41_001,
                    remote_port: 42_002,
                }),
                false,
                &worker_state,
            )
        });
        peer.write_all(b"hello\n").unwrap();
        assert_eq!(
            worker.join().unwrap().unwrap_err().kind(),
            io::ErrorKind::ConnectionAborted
        );
        assert_eq!(fs::read_to_string(&log).unwrap().lines().count(), 1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn drop_detaches_a_stalled_worker_after_the_fixed_deadline() {
        let should_stop = Arc::new(AtomicBool::new(false));
        let release = Arc::new(AtomicBool::new(false));
        let worker_release = Arc::clone(&release);
        let worker = thread::spawn(move || {
            while !worker_release.load(Ordering::Acquire) {
                thread::yield_now();
            }
        });
        let bridge = StdioBridge {
            local_socket: std::env::temp_dir().join("axis-stalled-bridge-test.sock"),
            should_stop,
            state: Arc::new(Mutex::new(BridgeState::default())),
            thread: Some(worker),
        };

        let started = std::time::Instant::now();
        drop(bridge);
        assert!(started.elapsed() < Duration::from_secs(1));
        release.store(true, Ordering::Release);
    }
}
