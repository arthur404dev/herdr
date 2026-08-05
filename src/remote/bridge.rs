use super::host::*;
use super::transport::Bridge;
use super::unix::*;
use std::collections::BTreeMap;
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

use tracing::info;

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
    active: BTreeMap<u64, ActiveBridge>,
}

struct ActiveBridge {
    socket: UnixStream,
    pgid: Option<libc::pid_t>,
}

const MAX_ACTIVE_BRIDGE_GENERATIONS: usize = 2;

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
            let mut workers: Vec<JoinHandle<()>> = Vec::new();
            let mut next_generation = 0_u64;
            while !thread_stop.load(Ordering::Acquire) {
                reap_finished_workers(&mut workers);
                match listener.accept() {
                    Ok((stream, _addr)) => {
                        if let Err(err) = stream.set_nonblocking(false) {
                            eprintln!("axis: remote bridge failed to prepare client socket: {err}");
                            continue;
                        }
                        let Ok(socket) = stream.try_clone() else {
                            continue;
                        };

                        next_generation = next_generation.wrapping_add(1);
                        let generation = next_generation;
                        info!(generation, "Axis Link remote bridge generation accepted");
                        let retired = {
                            let mut state = thread_state.lock().unwrap_or_else(|e| e.into_inner());
                            if state.stopping {
                                break;
                            }
                            state
                                .active
                                .insert(generation, ActiveBridge { socket, pgid: None });
                            (state.active.len() > MAX_ACTIVE_BRIDGE_GENERATIONS)
                                .then(|| state.active.pop_first().unwrap())
                        };
                        if let Some(retired) = retired {
                            stop_bridges(BTreeMap::from([retired]));
                        }

                        let worker_stop = Arc::clone(&thread_stop);
                        let worker_state = Arc::clone(&thread_state);
                        let worker_transport = transport.clone();
                        let worker_axis = remote_axis.clone();
                        let worker_session = session_name.clone();
                        workers.push(thread::spawn(move || {
                            if let Err(err) = bridge_connection(
                                stream,
                                &worker_transport,
                                &worker_axis,
                                &worker_session,
                                generation,
                                &worker_state,
                            ) {
                                if !worker_stop.load(Ordering::Acquire) {
                                    info!(generation, error_kind = ?err.kind(), "Axis Link remote bridge failed");
                                }
                            }
                            worker_state
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .active
                                .remove(&generation);
                            info!(generation, "Axis Link remote bridge generation cleanup");
                        }));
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
            for worker in workers {
                let _ = worker.join();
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

        let active = {
            let mut state = self.state.lock().unwrap_or_else(|error| error.into_inner());
            state.stopping = true;
            std::mem::take(&mut state.active)
        };
        stop_bridges(active);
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

fn reap_finished_workers(workers: &mut Vec<JoinHandle<()>>) {
    *workers = std::mem::take(workers)
        .into_iter()
        .filter_map(|worker| {
            if worker.is_finished() {
                let _ = worker.join();
                None
            } else {
                Some(worker)
            }
        })
        .collect();
}

fn stop_bridges(active: BTreeMap<u64, ActiveBridge>) {
    let pgids: Vec<_> = active
        .into_values()
        .filter_map(|bridge| {
            let _ = bridge.socket.shutdown(std::net::Shutdown::Both);
            bridge.pgid
        })
        .collect();
    for &pgid in &pgids {
        signal_bridge_group(pgid, libc::SIGTERM);
    }
    if !pgids.is_empty() {
        thread::sleep(BRIDGE_TERMINATE_GRACE);
        for pgid in pgids {
            signal_bridge_group(pgid, libc::SIGKILL);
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
            command.arg("ssh").arg(target);
            command
        }
    };
    command.arg(bridge_command(remote_axis, session_name));
    command
}

fn bridge_connection(
    stream: UnixStream,
    transport: &BridgeTransport,
    remote_axis: &str,
    session_name: &str,
    generation: u64,
    bridge_state: &Mutex<BridgeState>,
) -> io::Result<()> {
    let Some(mut child) = spawn_bridge_child(
        transport,
        remote_axis,
        session_name,
        generation,
        bridge_state,
    )?
    else {
        return Ok(());
    };
    let pgid = child.id() as libc::pid_t;
    let stderr_diagnostics = child
        .stderr
        .take()
        .map(|stderr| thread::spawn(move || relay_bridge_diagnostics(stderr, generation)));
    let pipes = (child.stdin.take(), child.stdout.take());
    let (Some(mut child_stdin), Some(mut child_stdout)) = pipes else {
        clear_bridge_child(bridge_state, generation, child.id() as libc::pid_t);
        terminate_child(child);
        return Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "ssh bridge pipe missing",
        ));
    };
    let (mut stream_to_child, mut child_to_stream) = (stream.try_clone()?, stream.try_clone()?);
    stream_to_child.set_read_timeout(Some(BRIDGE_ACCEPT_POLL))?;
    let child_exited = Arc::new(AtomicBool::new(false));
    let upload_exited = Arc::clone(&child_exited);
    let upload = thread::spawn(move || {
        match copy_flush_until_exit(&mut stream_to_child, &mut child_stdin, &upload_exited) {
            Ok(bytes) => info!(
                generation,
                direction = "upload",
                bytes,
                "Axis Link remote bridge pump complete"
            ),
            Err(error) => {
                info!(generation, direction = "upload", error_kind = ?error.kind(), "Axis Link remote bridge pump complete")
            }
        }
        let deadline = std::time::Instant::now() + BRIDGE_TERMINATE_GRACE;
        while !upload_exited.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(1));
        }
        if !upload_exited.load(Ordering::Acquire) {
            signal_bridge_group(pgid, libc::SIGTERM);
            let deadline = std::time::Instant::now() + BRIDGE_TERMINATE_GRACE;
            while !upload_exited.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
                thread::sleep(Duration::from_millis(1));
            }
            if !upload_exited.load(Ordering::Acquire) {
                signal_bridge_group(pgid, libc::SIGKILL);
            }
        }
    });
    let download = thread::spawn(move || {
        match copy_flush_counted(&mut child_stdout, &mut child_to_stream) {
            Ok(bytes) => info!(
                generation,
                direction = "download",
                bytes,
                "Axis Link remote bridge pump complete"
            ),
            Err(error) => {
                info!(generation, direction = "download", error_kind = ?error.kind(), "Axis Link remote bridge pump complete")
            }
        }
    });

    let status = child.wait();
    child_exited.store(true, Ordering::Release);
    signal_bridge_group(pgid, libc::SIGKILL);
    let _ = upload.join();
    let _ = download.join();
    let _ = stderr_diagnostics.map(|reader| reader.join());
    clear_bridge_child(bridge_state, generation, pgid);
    let status = match status {
        Ok(status) => {
            info!(
                generation,
                exit_category = bridge_exit_category(&status),
                "Axis Link remote bridge child exited"
            );
            status
        }
        Err(error) => {
            info!(generation, error_kind = ?error.kind(), "Axis Link remote bridge child wait failed");
            return Err(error);
        }
    };

    let _ = stream.shutdown(std::net::Shutdown::Both);
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::ConnectionAborted,
            format!("ssh bridge exited with {status}"),
        ))
    }
}

fn copy_flush_until_exit<R: io::Read, W: io::Write>(
    reader: &mut R,
    writer: &mut W,
    exited: &AtomicBool,
) -> io::Result<u64> {
    let mut buffer = [0_u8; 16 * 1024];
    let mut total = 0;
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return Ok(total),
            Ok(bytes) => {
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
) -> io::Result<u64> {
    let mut buffer = [0_u8; 16 * 1024];
    let mut total = 0;
    loop {
        let bytes = reader.read(&mut buffer)?;
        if bytes == 0 {
            return Ok(total);
        }
        writer.write_all(&buffer[..bytes])?;
        writer.flush()?;
        total += bytes as u64;
    }
}

fn spawn_bridge_child(
    transport: &BridgeTransport,
    remote_axis: &str,
    session_name: &str,
    generation: u64,
    bridge_state: &Mutex<BridgeState>,
) -> io::Result<Option<std::process::Child>> {
    let mut command = bridge_command_process(transport, remote_axis, session_name);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    spawn_bridge_process(command, generation, bridge_state)
}

fn spawn_bridge_process(
    mut command: Command,
    generation: u64,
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
    let Some(active) = state.active.get_mut(&generation) else {
        signal_bridge_group(child.id() as libc::pid_t, libc::SIGKILL);
        return Ok(None);
    };
    active.pgid = Some(child.id() as libc::pid_t);
    info!(
        generation,
        "Axis Link remote bridge child process group ready"
    );
    Ok(Some(child))
}

fn clear_bridge_child(bridge_state: &Mutex<BridgeState>, generation: u64, pgid: libc::pid_t) {
    let mut state = bridge_state
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if state
        .active
        .get(&generation)
        .is_some_and(|active| active.pgid == Some(pgid))
    {
        state.active.get_mut(&generation).unwrap().pgid = None;
    }
}

fn bridge_exit_category(status: &std::process::ExitStatus) -> &'static str {
    if status.success() {
        "success"
    } else if status.code().is_some() {
        "code"
    } else {
        "signal"
    }
}

const MAX_BRIDGE_STDERR_BYTES: usize = 4096;
const MAX_BRIDGE_STDERR_LINE_BYTES: usize = 192;
const REMOTE_BRIDGE_MARKER_PREFIX: &str = "axis-link-remote-client-bridge";

fn relay_bridge_diagnostics(mut stderr: impl io::Read, generation: u64) -> usize {
    let mut buffer = [0_u8; 256];
    let mut line = Vec::with_capacity(MAX_BRIDGE_STDERR_LINE_BYTES);
    let mut captured = 0;
    let mut markers = 0;
    let mut discard_line = false;
    loop {
        let read = match stderr.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                info!(generation, error_kind = ?error.kind(), "Axis Link remote bridge stderr read failed");
                break;
            }
        };
        for byte in &buffer[..read] {
            if *byte == b'\n' {
                if !discard_line {
                    if let Some(marker) = remote_bridge_marker(&line) {
                        markers += 1;
                        info!(
                            generation,
                            helper_stage = marker,
                            "Axis Link remote bridge helper stage"
                        );
                    }
                }
                line.clear();
                discard_line = false;
            } else if captured < MAX_BRIDGE_STDERR_BYTES {
                captured += 1;
                if line.len() < MAX_BRIDGE_STDERR_LINE_BYTES {
                    line.push(*byte);
                } else {
                    discard_line = true;
                }
            } else {
                discard_line = true;
            }
        }
    }
    markers
}

fn remote_bridge_marker(line: &[u8]) -> Option<&str> {
    let line = std::str::from_utf8(line).ok()?;
    let mut fields = line.split_ascii_whitespace();
    if fields.next()? != REMOTE_BRIDGE_MARKER_PREFIX {
        return None;
    }
    let stage = fields.next()?.strip_prefix("stage=")?;
    if !matches!(
        stage,
        "endpoint_connect_start"
            | "endpoint_connect_success"
            | "endpoint_connect_failure"
            | "upload_pump_start"
            | "upload_pump_end"
            | "download_pump_start"
            | "download_pump_end"
    ) {
        return None;
    }
    let mut bytes = false;
    let mut error_kind = false;
    for field in fields {
        let (key, value) = field.split_once('=')?;
        match key {
            "bytes"
                if !bytes
                    && !value.is_empty()
                    && value.bytes().all(|byte| byte.is_ascii_digit()) =>
            {
                bytes = true;
            }
            "error_kind"
                if !error_kind
                    && !value.is_empty()
                    && value.bytes().all(|byte| byte.is_ascii_alphanumeric()) =>
            {
                error_kind = true;
            }
            _ => return None,
        }
    }
    Some(line)
}

pub(crate) fn run_client_at(
    local_socket: &Path,
    keybindings: RemoteKeybindings,
    connection: &str,
    session: &str,
    release_attachment: impl FnOnce(),
) -> io::Result<()> {
    let marker = local_socket.with_extension("handoff-ready");
    let _ = std::fs::remove_file(&marker);
    let result = run_client_process_with_handoff_marker(
        local_socket,
        "",
        keybindings,
        Some((connection, session)),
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
) -> io::Result<()> {
    run_client_process_with_handoff_marker(
        local_socket,
        reattach_command,
        keybindings,
        context,
        None::<(&Path, fn())>,
    )
}

fn run_client_process_with_handoff_marker(
    local_socket: &Path,
    reattach_command: &str,
    keybindings: RemoteKeybindings,
    context: Option<(&str, &str)>,
    handoff: Option<(&Path, impl FnOnce())>,
) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let mut command = Command::new(exe);
    command
        .arg("client")
        .env(crate::api::SOCKET_PATH_ENV_VAR, local_socket)
        .env("AXIS_RENDER_ENCODING", "terminal-ansi")
        .env(REATTACH_COMMAND_ENV_VAR, reattach_command)
        .env(REMOTE_KEYBINDINGS_ENV_VAR, keybindings.as_str())
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    if let Some((connection, session)) = context {
        command
            .env(crate::remote::CONNECTION_CONTEXT_ENV_VAR, connection)
            .env(crate::remote::SESSION_CONTEXT_ENV_VAR, session);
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
    fn bridge_stderr_capture_is_bounded_and_redacts_untrusted_lines() {
        let valid = b"axis-link-remote-client-bridge stage=upload_pump_end bytes=3\n";
        assert_eq!(relay_bridge_diagnostics(std::io::Cursor::new(valid), 1), 1);

        let mut untrusted = vec![b'x'; MAX_BRIDGE_STDERR_BYTES];
        untrusted.extend_from_slice(
            b"\naxis-link-remote-client-bridge stage=download_pump_end bytes=3\n",
        );
        assert_eq!(
            relay_bridge_diagnostics(std::io::Cursor::new(untrusted), 1),
            0
        );
        assert!(remote_bridge_marker(
            b"axis-link-remote-client-bridge stage=upload_pump_end payload=secret"
        )
        .is_none());
    }

    #[test]
    fn drop_prevents_late_child_publication_and_closes_socket() {
        let should_stop = Arc::new(AtomicBool::new(false));
        let (bridge_socket, mut peer_socket) = UnixStream::pair().unwrap();
        let state = Arc::new(Mutex::new(BridgeState {
            active: BTreeMap::from([(
                1,
                ActiveBridge {
                    socket: bridge_socket,
                    pgid: None,
                },
            )]),
            ..BridgeState::default()
        }));
        let (pid_tx, pid_rx) = mpsc::sync_channel(1);
        let (done_tx, done_rx) = mpsc::sync_channel(1);
        let thread_state = Arc::clone(&state);
        let worker = thread::spawn(move || {
            let mut child = spawn_bridge_process(stubborn_command(), 1, &thread_state)
                .unwrap()
                .unwrap();
            let pid = child.id() as libc::pid_t;
            pid_tx.send(pid).unwrap();
            child.wait().unwrap();
            clear_bridge_child(&thread_state, 1, pid);
            assert!(spawn_bridge_process(stubborn_command(), 2, &thread_state)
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
        assert!(state.active.is_empty());
    }

    #[test]
    fn launcher_bridges_preserve_link_bytes_and_reap_on_disconnect() {
        use std::os::unix::fs::PermissionsExt;

        for name in ["ssh", "netbird"] {
            let dir = std::env::temp_dir()
                .join(format!("axis-{name}-link-carrier-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let program = dir.join(name);
            let pid_file = dir.join("child.pid");
            let argv_file = dir.join("argv");
            fs::write(
                &program,
                format!(
                    "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\necho $$ > '{}'\nexec cat\n",
                    argv_file.display(),
                    pid_file.display()
                ),
            )
            .unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
            let socket = dir.join("axis-link.sock");
            let transport = if name == "ssh" {
                BridgeTransport::OpenSsh {
                    target: "peer".into(),
                    options: None,
                    program,
                }
            } else {
                BridgeTransport::NetBird {
                    target: "peer".into(),
                    program,
                }
            };
            let bridge =
                StdioBridge::start(transport, "axis".into(), socket.clone(), "work".into())
                    .unwrap();
            let mut client = UnixStream::connect(&socket).unwrap();
            let link_bytes = b"\x00\x00\x00\x03one\x00\x00\x00\x03two\x00\x00\x00\x05three";
            for fragment in [&link_bytes[..2], &link_bytes[2..11], &link_bytes[11..]] {
                client.write_all(fragment).unwrap();
            }
            client.shutdown(std::net::Shutdown::Write).unwrap();
            let mut received = Vec::new();
            client.read_to_end(&mut received).unwrap();
            assert_eq!(received, link_bytes);
            let argv = fs::read_to_string(&argv_file).unwrap();
            let bridge_command = "exec axis --session work remote-client-bridge";
            if name == "ssh" {
                assert_eq!(
                    argv.lines().collect::<Vec<_>>(),
                    ["-T", "peer", bridge_command]
                );
            } else {
                assert_eq!(
                    argv.lines().collect::<Vec<_>>(),
                    ["ssh", "peer", bridge_command]
                );
            }

            let pid: libc::pid_t = fs::read_to_string(&pid_file)
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            for _ in 0..50 {
                if unsafe { libc::kill(pid, 0) } == -1 {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
            drop(bridge);
            assert!(!socket.exists());
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn launcher_replaces_only_the_oldest_carrier_at_capacity() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "axis-bridge-reconnect-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let program = dir.join("ssh");
        let pid_file = dir.join("children.pid");
        fs::write(
            &program,
            format!(
                "#!/bin/sh\necho $$ >> '{}'\nexec python3 -c '\nimport os\nimport signal\nwhile True:\n    data = os.read(0, 16384)\n    if not data:\n        signal.pause()\n    os.write(1, data)\n'\n",
                pid_file.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
        let socket = dir.join("bridge.sock");
        let bridge = StdioBridge::start(
            BridgeTransport::OpenSsh {
                target: "peer".into(),
                options: None,
                program,
            },
            "axis".into(),
            socket.clone(),
            "work".into(),
        )
        .unwrap();
        let child_count = || {
            fs::read_to_string(&pid_file)
                .map(|pids| pids.lines().count())
                .unwrap_or(0)
        };

        let mut carriers = Vec::with_capacity(MAX_ACTIVE_BRIDGE_GENERATIONS);
        for expected in 1..=MAX_ACTIVE_BRIDGE_GENERATIONS {
            let mut carrier = UnixStream::connect(&socket).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(1);
            while child_count() < expected {
                assert!(
                    std::time::Instant::now() < deadline,
                    "carrier {expected} did not start"
                );
                thread::sleep(Duration::from_millis(1));
            }
            carrier.write_all(b"active").unwrap();
            let mut received = [0; 6];
            carrier.read_exact(&mut received).unwrap();
            assert_eq!(&received, b"active");
            carriers.push(carrier);
        }
        assert_eq!(child_count(), MAX_ACTIVE_BRIDGE_GENERATIONS);
        let old_pgid = fs::read_to_string(&pid_file)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .parse()
            .unwrap();

        for carrier in &mut carriers {
            carrier.write_all(b"still-open").unwrap();
            let mut received = [0; 10];
            carrier.read_exact(&mut received).unwrap();
            assert_eq!(&received, b"still-open");
        }

        let mut replacement = UnixStream::connect(&socket).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while child_count() < MAX_ACTIVE_BRIDGE_GENERATIONS + 1
            || unsafe { libc::kill(old_pgid, 0) } != -1
        {
            assert!(
                std::time::Instant::now() < deadline,
                "third carrier did not replace the oldest carrier"
            );
            thread::sleep(Duration::from_millis(1));
        }
        let state = bridge
            .state
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        assert!(!state.active.contains_key(&1));
        assert!(state.active.contains_key(&2));
        assert!(state.active.contains_key(&3));
        drop(state);

        carriers[1].write_all(b"second-still-open").unwrap();
        let mut received = [0; 17];
        carriers[1].read_exact(&mut received).unwrap();
        assert_eq!(&received, b"second-still-open");

        replacement
            .set_read_timeout(Some(Duration::from_secs(1)))
            .unwrap();
        thread::sleep(Duration::from_millis(5_100));
        replacement.write_all(b"post-reconnect").unwrap();
        let mut received = [0; 14];
        replacement.read_exact(&mut received).unwrap();
        assert_eq!(&received, b"post-reconnect");

        drop(carriers);
        drop(replacement);
        drop(bridge);
        assert!(!socket.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires Linux user/network namespaces and a built Axis binary"]
    fn live_production_port_relay() {
        use sha2::Digest as _;
        use std::os::unix::fs::PermissionsExt;
        use std::process::Child;
        use std::time::{SystemTime, UNIX_EPOCH};

        let axis = PathBuf::from(std::env::var("AXIS_LIVE_BIN").expect("AXIS_LIVE_BIN"));
        let evidence =
            PathBuf::from(std::env::var("AXIS_LIVE_EVIDENCE").expect("AXIS_LIVE_EVIDENCE"));
        let base = std::env::temp_dir().join(format!(
            "axis-live-port-relay-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        struct Cleanup {
            server: Option<Child>,
            base: PathBuf,
        }
        impl Cleanup {
            fn stop_server(&mut self) {
                if let Some(mut child) = self.server.take() {
                    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
                    let _ = child.wait();
                }
            }
        }
        impl Drop for Cleanup {
            fn drop(&mut self) {
                self.stop_server();
                let _ = fs::remove_dir_all(&self.base);
            }
        }
        let mut cleanup = Cleanup {
            server: None,
            base: base.clone(),
        };
        fs::create_dir_all(base.join("config/axis-dev")).unwrap();
        fs::create_dir_all(base.join("runtime")).unwrap();
        fs::write(
            base.join("config/axis-dev/config.toml"),
            "onboarding = false\n",
        )
        .unwrap();
        let socket = base.join("runtime/server.sock");
        let forward = base.join("runtime/forward.sock");
        let body = "axis-link-canonical-port-relay-evidence-v1";
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();

        fn axis_command(axis: &Path, base: &Path, socket: &Path) -> Command {
            let mut command = Command::new(axis);
            command
                .env("XDG_CONFIG_HOME", base.join("config"))
                .env("XDG_RUNTIME_DIR", base.join("runtime"))
                .env("AXIS_SOCKET_PATH", socket)
                .env_remove("AXIS_ENV")
                .env_remove("AXIS_CONNECTION_CONTEXT")
                .env_remove("AXIS_SESSION_CONTEXT")
                .env("AXIS_LOG", "axis=debug")
                .env("SHELL", "/bin/sh");
            command
        }
        fn wait_for(path: &Path) {
            for _ in 0..300 {
                if path.exists() {
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
            panic!("timed out waiting for {}", path.display());
        }
        let server_log = fs::File::create(base.join("server.log")).unwrap();
        cleanup.server = Some(
            axis_command(&axis, &base, &socket)
                .arg("server")
                .stdout(server_log.try_clone().unwrap())
                .stderr(server_log)
                .spawn()
                .unwrap(),
        );
        wait_for(&socket);

        let panes = axis_command(&axis, &base, &socket)
            .args(["pane", "list"])
            .output()
            .unwrap();
        assert!(panes.status.success(), "pane list failed");
        fn pane_id(value: &serde_json::Value) -> Option<&str> {
            match value {
                serde_json::Value::Object(map) => map
                    .get("paneId")
                    .and_then(serde_json::Value::as_str)
                    .or_else(|| map.values().find_map(pane_id)),
                serde_json::Value::Array(values) => values.iter().find_map(pane_id),
                _ => None,
            }
        }
        let panes: serde_json::Value = serde_json::from_slice(&panes.stdout).unwrap();
        let pane = pane_id(&panes).expect("server has no pane");
        let origin = base.join("origin.py");
        fs::write(
            &origin,
            "import http.server,sys\np,l,b=int(sys.argv[1]),sys.argv[2],sys.argv[3].encode()\nclass H(http.server.BaseHTTPRequestHandler):\n def do_GET(s):\n  open(l,'a').write('GET '+s.path+'\\n');s.send_response(200);s.send_header('Content-Length',str(len(b)));s.send_header('Connection','close');s.end_headers();s.wfile.write(b)\n def log_message(s,*a):pass\nhttp.server.ThreadingHTTPServer(('127.0.0.1',p),H).serve_forever()\n",
        )
        .unwrap();
        let origin_log = base.join("origin.log");
        let origin_command = format!(
            "exec python3 '{}' {} '{}' '{}'",
            origin.display(),
            port,
            origin_log.display(),
            body
        );
        let status = axis_command(&axis, &base, &socket)
            .args(["pane", "run", pane, &origin_command])
            .status()
            .unwrap();
        assert!(status.success(), "origin pane launch failed");
        let status = axis_command(&axis, &base, &socket)
            .args(["port", "publish", &port.to_string()])
            .status()
            .unwrap();
        assert!(status.success(), "port publish failed");
        let catalog = axis_command(&axis, &base, &socket)
            .args(["port", "list"])
            .output()
            .unwrap();
        assert!(catalog.status.success(), "port list failed");

        let fake_ssh = base.join("ssh");
        fs::write(
            &fake_ssh,
            "#!/bin/sh\nexec \"$AXIS_LIVE_BIN\" remote-client-bridge\n",
        )
        .unwrap();
        fs::set_permissions(&fake_ssh, fs::Permissions::from_mode(0o700)).unwrap();
        std::env::set_var("AXIS_SOCKET_PATH", &socket);
        let bridge = StdioBridge::start(
            BridgeTransport::OpenSsh {
                target: "test-peer".into(),
                options: None,
                program: fake_ssh,
            },
            axis.display().to_string(),
            forward.clone(),
            "default".into(),
        )
        .unwrap();
        wait_for(&forward);

        let nested = format!(
            "set -e; ip link set lo up; mkdir -p '{0}/client-config/axis-dev' '{0}/client-runtime'; printf 'onboarding = false\\n' >'{0}/client-config/axis-dev/config.toml'; fifo='{0}/stdin'; mkfifo \"$fifo\"; exec 9<>\"$fifo\"; env -u AXIS_ENV XDG_CONFIG_HOME='{0}/client-config' XDG_RUNTIME_DIR='{0}/client-runtime' AXIS_SOCKET_PATH='{1}' AXIS_CONNECTION_CONTEXT=remote AXIS_SESSION_CONTEXT=default AXIS_RENDER_ENCODING=terminal-ansi AXIS_REMOTE_KEYBINDINGS=server AXIS_REATTACH_COMMAND='' AXIS_LOG=axis=debug TERM=xterm-256color SHELL=/bin/sh script -qefc '\"{2}\" client' /dev/null <\"$fifo\" >'{0}/client.log' 2>&1 & c=$!; trap 'kill $c 2>/dev/null || true; wait $c 2>/dev/null || true' EXIT; curl -fsS --max-time 15 --retry 100 --retry-connrefused --retry-delay 0 --retry-max-time 15 http://127.0.0.1:{3}/evidence >'{0}/body'; sleep 2; kill $c; wait $c 2>/dev/null || true; trap - EXIT; i=0; until python3 -c 'import socket,sys; s=socket.socket(); s.bind((\"127.0.0.1\",int(sys.argv[1])))' {3}; do i=$((i+1)); [ $i -lt 100 ] || exit 1; sleep 0.05; done; printf clean >'{0}/mapping-clean'",
            base.display(), forward.display(), axis.display(), port
        );
        let status = Command::new("unshare")
            .args(["-n", "sh", "-c", &nested])
            .status()
            .unwrap();
        if !status.success() {
            for (name, path) in [
                ("body", base.join("body")),
                ("mapping-clean", base.join("mapping-clean")),
                ("client.log", base.join("client.log")),
                ("server.log", base.join("server.log")),
                ("origin.log", base.join("origin.log")),
                (
                    "axis-server.log",
                    base.join("config/axis-dev/sessions/personal/axis-server.log"),
                ),
                (
                    "default-axis-server.log",
                    base.join("config/axis-dev/sessions/default/axis-server.log"),
                ),
                (
                    "client-axis-client.log",
                    base.join("client-config/axis-dev/sessions/default/axis-client.log"),
                ),
                (
                    "personal-client-axis-client.log",
                    base.join("client-config/axis-dev/sessions/personal/axis-client.log"),
                ),
            ] {
                if let Ok(contents) = fs::read_to_string(&path) {
                    eprintln!("--- {name} ---\n{contents}");
                }
            }
            panic!("isolated FullApp relay failed");
        }
        let received = fs::read(base.join("body")).unwrap();
        assert_eq!(received, body.as_bytes(), "relayed body mismatch");
        assert!(fs::read_to_string(&origin_log)
            .unwrap()
            .contains("GET /evidence"));
        assert_eq!(
            fs::read_to_string(base.join("mapping-clean")).unwrap(),
            "clean",
            "loopback mapping did not release before the client namespace exited"
        );
        let server_trace =
            fs::read_to_string(base.join("config/axis-dev/sessions/personal/axis-server.log"))
                .unwrap();
        let client_trace = fs::read_to_string(
            base.join("client-config/axis-dev/sessions/personal/axis-client.log"),
        )
        .unwrap();
        for marker in [
            "port relay received stream open",
            "port relay applied remote half-close",
            "port relay sent local half-close",
        ] {
            assert!(
                server_trace.contains(marker),
                "missing server trace: {marker}"
            );
        }
        for marker in [
            "client loopback accepted local connection",
            "client loopback sent sender half-close",
            "client loopback applied receiver half-close",
        ] {
            assert!(
                client_trace.contains(marker),
                "missing client trace: {marker}"
            );
        }

        drop(bridge);
        assert!(!forward.exists(), "bridge mapping socket survived stop");
        cleanup.stop_server();
        let sha = sha2::Sha256::digest(&received);
        let line = format!(
            "PASS body={} sha256={:x} origin=GET_/evidence PortLoopback=bound PORT_CONNECT=observed StreamData=request+response dual-half-close=clean mapping-cleanup=clean\n",
            body, sha
        );
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(evidence)
            .unwrap();
        file.write_all(line.as_bytes()).unwrap();
        print!("{line}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires Linux clipboard tools, script PTY, and a built Axis binary"]
    fn live_production_clipboard_effects() {
        use base64::Engine as _;
        use sha2::Digest as _;
        use std::os::unix::fs::PermissionsExt;
        use std::process::Child;
        use std::time::{SystemTime, UNIX_EPOCH};

        let axis = PathBuf::from(std::env::var("AXIS_LIVE_BIN").expect("AXIS_LIVE_BIN"));
        let evidence =
            PathBuf::from(std::env::var("AXIS_LIVE_EVIDENCE").expect("AXIS_LIVE_EVIDENCE"));
        let base = std::env::temp_dir().join(format!(
            "axis-live-clipboard-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        struct Cleanup {
            children: Vec<Child>,
            base: PathBuf,
        }
        impl Drop for Cleanup {
            fn drop(&mut self) {
                for child in &mut self.children {
                    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
                    let _ = child.wait();
                }
                if std::thread::panicking() {
                    for path in [
                        self.base.join("server.log"),
                        self.base.join("client.log"),
                        self.base
                            .join("config/axis-dev/sessions/personal/axis-server.log"),
                        self.base
                            .join("client-config/axis-dev/sessions/personal/axis-client.log"),
                    ] {
                        if let Ok(log) = fs::read_to_string(path) {
                            eprintln!(
                                "--- task9 bounded log ---\n{}",
                                log.lines()
                                    .rev()
                                    .take(80)
                                    .collect::<Vec<_>>()
                                    .into_iter()
                                    .rev()
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            );
                        }
                    }
                }
                let _ = fs::remove_dir_all(&self.base);
            }
        }
        let mut cleanup = Cleanup {
            children: Vec::new(),
            base: base.clone(),
        };
        for path in [
            base.join("config/axis-dev"),
            base.join("runtime"),
            base.join("client-config/axis-dev"),
            base.join("client-runtime"),
            base.join("bin"),
        ] {
            fs::create_dir_all(path).unwrap();
        }
        fs::set_permissions(base.join("bin"), fs::Permissions::from_mode(0o700)).unwrap();
        for config in [
            base.join("config/axis-dev/config.toml"),
            base.join("client-config/axis-dev/config.toml"),
        ] {
            fs::write(config, "onboarding = false\n").unwrap();
        }
        let socket = base.join("runtime/server.sock");
        let forward = base.join("runtime/forward.sock");
        let clipboard_capture = base.join("clipboard-text");
        let browser_capture = base.join("browser-url");
        let marker = base.join("pasted-path");
        let text = "axis-link-task9-clipboard-utf8-✓";
        let png = base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=")
            .unwrap();
        fs::write(base.join("fixture.png"), &png).unwrap();
        fs::write(
            base.join("bin/wl-copy"),
            format!("#!/bin/sh\nexec cat >'{}'\n", clipboard_capture.display()),
        )
        .unwrap();
        fs::write(
            base.join("bin/wl-paste"),
            format!(
                "#!/bin/sh\n[ \"$#\" = 2 ] && [ \"$1\" = --type ] && [ \"$2\" = image/png ] || exit 1\nexec cat '{}'\n",
                base.join("fixture.png").display()
            ),
        )
        .unwrap();
        fs::write(
            base.join("bin/xdg-open"),
            format!(
                "#!/bin/sh\n[ \"$#\" = 1 ] || exit 1\nprintf '%s' \"$1\" >'{}'\n",
                browser_capture.display()
            ),
        )
        .unwrap();
        for tool in ["wl-copy", "wl-paste", "xdg-open"] {
            fs::set_permissions(
                base.join("bin").join(tool),
                fs::Permissions::from_mode(0o700),
            )
            .unwrap();
        }

        fn axis_command(axis: &Path, base: &Path, socket: &Path) -> Command {
            let mut command = Command::new(axis);
            command
                .env("XDG_CONFIG_HOME", base.join("config"))
                .env("XDG_RUNTIME_DIR", base.join("runtime"))
                .env("AXIS_SOCKET_PATH", socket)
                .env_remove("AXIS_ENV")
                .env_remove("AXIS_CONNECTION_CONTEXT")
                .env_remove("AXIS_SESSION_CONTEXT")
                .env("AXIS_LOG", "axis=debug")
                .env("SHELL", "/bin/sh");
            command
        }
        fn wait_until(mut ready: impl FnMut() -> bool, what: &str) {
            for _ in 0..300 {
                if ready() {
                    return;
                }
                thread::sleep(Duration::from_millis(50));
            }
            panic!("timed out waiting for {what}");
        }
        fn pane_id(value: &serde_json::Value) -> Option<&str> {
            match value {
                serde_json::Value::Object(map) => map
                    .get("paneId")
                    .and_then(serde_json::Value::as_str)
                    .or_else(|| map.values().find_map(pane_id)),
                serde_json::Value::Array(values) => values.iter().find_map(pane_id),
                _ => None,
            }
        }
        let server_log = fs::File::create(base.join("server.log")).unwrap();
        cleanup.children.push(
            axis_command(&axis, &base, &socket)
                .arg("server")
                .stdout(server_log.try_clone().unwrap())
                .stderr(server_log)
                .spawn()
                .unwrap(),
        );
        wait_until(|| socket.exists(), "server socket");
        let panes = axis_command(&axis, &base, &socket)
            .args(["pane", "list"])
            .output()
            .unwrap();
        assert!(panes.status.success(), "pane list failed");
        let panes: serde_json::Value = serde_json::from_slice(&panes.stdout).unwrap();
        let pane = pane_id(&panes).expect("server has no pane").to_owned();
        thread::sleep(Duration::from_millis(500));

        let fake_ssh = base.join("fake-ssh");
        fs::write(
            &fake_ssh,
            "#!/bin/sh\nexec \"$AXIS_LIVE_BIN\" remote-client-bridge\n",
        )
        .unwrap();
        fs::set_permissions(&fake_ssh, fs::Permissions::from_mode(0o700)).unwrap();
        std::env::set_var("AXIS_SOCKET_PATH", &socket);
        let bridge = StdioBridge::start(
            BridgeTransport::OpenSsh {
                target: "test-peer".into(),
                options: None,
                program: fake_ssh,
            },
            axis.display().to_string(),
            forward.clone(),
            "personal".into(),
        )
        .unwrap();
        wait_until(|| forward.exists(), "forward socket");

        let encoded = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
        let pane_reader = base.join("pane-reader.py");
        let pane_started = base.join("pane-started");
        let emit_clipboard = base.join("emit-clipboard");
        fs::write(
            &pane_reader,
            "import os,select,sys,termios,time,tty\nfd=0; old=termios.tcgetattr(fd); tty.setcbreak(fd); data=b''\ntry:\n while b'axis-link-blobs' not in data or select.select([fd],[],[],.25)[0]: data += os.read(fd,4096)\n open(sys.argv[1],'wb').write(data)\n time.sleep(30)\nfinally: termios.tcsetattr(fd,termios.TCSANOW,old)\n",
        )
        .unwrap();
        let pane_command = format!(
            "printf started >'{0}'; while [ ! -f '{1}' ]; do sleep 0.05; done; printf '\\033]52;c;{2}\\007'; exec python3 '{3}' '{4}'",
            pane_started.display(),
            emit_clipboard.display(),
            encoded,
            pane_reader.display(),
            marker.display()
        );
        let status = axis_command(&axis, &base, &socket)
            .args(["pane", "run", &pane, &pane_command])
            .status()
            .unwrap();
        assert!(status.success(), "clipboard pane command failed");
        wait_until(|| pane_started.exists(), "pane command start");

        let fifo = base.join("stdin");
        let client_log = base.join("client.log");
        let launch = format!(
            "fifo='{0}'; mkfifo \"$fifo\"; exec 9<>\"$fifo\"; exec env -u AXIS_ENV XDG_CONFIG_HOME='{1}' XDG_RUNTIME_DIR='{2}' AXIS_SOCKET_PATH='{3}' AXIS_CONNECTION_CONTEXT=remote AXIS_SESSION_CONTEXT=personal AXIS_RENDER_ENCODING=terminal-ansi AXIS_REMOTE_KEYBINDINGS=server AXIS_REATTACH_COMMAND='' AXIS_LOG=axis=debug TERM=xterm-256color SHELL=/bin/sh WAYLAND_DISPLAY=axis-test PATH='{4}:/usr/bin:/bin' script -qefc '\"{5}\" client' /dev/null <\"$fifo\" >'{6}' 2>&1",
            fifo.display(),
            base.join("client-config").display(),
            base.join("client-runtime").display(),
            forward.display(),
            base.join("bin").display(),
            axis.display(),
            client_log.display()
        );
        cleanup
            .children
            .push(Command::new("sh").arg("-c").arg(launch).spawn().unwrap());
        let server_trace = base.join("config/axis-dev/sessions/personal/axis-server.log");
        wait_until(
            || {
                fs::read_to_string(&server_trace)
                    .is_ok_and(|log| log.contains("Axis Link client connected"))
            },
            "exact FullApp owner",
        );
        thread::sleep(Duration::from_millis(500));
        fs::write(&emit_clipboard, b"emit").unwrap();

        wait_until(|| clipboard_capture.exists(), "ClipboardWriteText effect");
        assert_eq!(fs::read(&clipboard_capture).unwrap(), text.as_bytes());

        fs::OpenOptions::new()
            .write(true)
            .open(&fifo)
            .unwrap()
            .write_all(b"\x1b[200~\x1b[201~")
            .unwrap();
        wait_until(|| marker.exists(), "receiver-local clipboard paste");
        let staged = PathBuf::from(fs::read_to_string(&marker).unwrap());
        let staging_root = base.join("config/axis-dev/sessions/personal/axis-link-blobs");
        assert!(
            staged.starts_with(&staging_root),
            "paste escaped private staging root"
        );
        assert_eq!(staged.parent(), Some(staging_root.as_path()));
        assert_eq!(staged.extension().and_then(std::ffi::OsStr::to_str), Some("png"));
        assert!(!staged
            .file_name()
            .unwrap()
            .to_string_lossy()
            .contains("fixture"));
        let metadata = fs::metadata(&staged).unwrap();
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::read(&staged).unwrap(), png);

        let url = "https://example.com/axis-link-task9";
        let browser = Command::new(&axis)
            .env("XDG_CONFIG_HOME", base.join("config"))
            .env("XDG_RUNTIME_DIR", base.join("runtime"))
            .env("AXIS_SOCKET_PATH", &socket)
            .env("AXIS_PANE_ID", &pane)
            .env_remove("AXIS_ENV")
            .args(["browser", "open", url])
            .output()
            .unwrap();
        assert!(
            browser.status.success(),
            "browser open failed: {}",
            String::from_utf8_lossy(&browser.stderr)
        );
        wait_until(|| browser_capture.exists(), "browser client effect");
        assert_eq!(fs::read_to_string(&browser_capture).unwrap(), url);

        let mut client = cleanup.children.pop().unwrap();
        unsafe { libc::kill(client.id() as libc::pid_t, libc::SIGTERM) };
        let _ = client.wait();
        wait_until(|| !staged.exists(), "disconnect staging cleanup");
        drop(bridge);
        let text_sha = sha2::Sha256::digest(text.as_bytes());
        let png_sha = sha2::Sha256::digest(&png);
        let url_sha = sha2::Sha256::digest(url.as_bytes());
        let line = format!(
            "PASS text-sha256={text_sha:x} png-sha256={png_sha:x} browser-url-sha256={url_sha:x} ClipboardWriteText=correlated CLIPBOARD_BLOB=verified receiver-path=opaque mode=0600 owner=exact disconnect-cleanup=clean\n"
        );
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(evidence)
            .unwrap();
        file.write_all(line.as_bytes()).unwrap();
        print!("{line}");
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
