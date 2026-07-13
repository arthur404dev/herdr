use super::host::*;
use super::transport::Bridge;
use super::unix::*;
use std::fs;
use std::io::{self, Write as _};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{
    atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering},
    Arc, Mutex,
};
use std::thread::{self, JoinHandle};

#[derive(Clone)]
pub(super) enum BridgeTransport {
    OpenSsh {
        target: String,
        options: Option<ManagedSshOptions>,
    },
    NetBird {
        target: String,
        #[cfg(test)]
        program: PathBuf,
    },
}

pub(super) struct StdioBridge {
    local_socket: PathBuf,
    should_stop: Arc<AtomicBool>,
    active_socket: Arc<Mutex<Option<UnixStream>>>,
    active_child: Arc<AtomicI32>,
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
        let active_socket = Arc::new(Mutex::new(None));
        let active_child = Arc::new(AtomicI32::new(0));
        let thread_stop = Arc::clone(&should_stop);
        let thread_socket = Arc::clone(&active_socket);
        let thread_child = Arc::clone(&active_child);
        let thread = thread::spawn(move || {
            while !thread_stop.load(Ordering::Acquire) {
                match listener.accept() {
                    Ok((stream, _addr)) => {
                        if let Err(err) = stream.set_nonblocking(false) {
                            eprintln!("axis: remote bridge failed to prepare client socket: {err}");
                            continue;
                        }
                        if let Ok(copy) = stream.try_clone() {
                            *thread_socket.lock().unwrap_or_else(|e| e.into_inner()) = Some(copy);
                        }
                        if let Err(err) = bridge_connection(
                            stream,
                            &transport,
                            &remote_axis,
                            &session_name,
                            &thread_child,
                        ) {
                            if !thread_stop.load(Ordering::Acquire) {
                                eprintln!("axis: remote bridge failed: {err}");
                            }
                        }
                        *thread_socket.lock().unwrap_or_else(|e| e.into_inner()) = None;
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
            active_socket,
            active_child,
            thread: Some(thread),
        })
    }
}

impl Drop for StdioBridge {
    fn drop(&mut self) {
        self.should_stop.store(true, Ordering::Release);
        let _ = std::fs::remove_file(&self.local_socket);
        if let Some(stream) = self
            .active_socket
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        let pid = self.active_child.swap(0, Ordering::AcqRel);
        if pid > 0 {
            unsafe { libc::kill(pid, libc::SIGTERM) };
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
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
        BridgeTransport::OpenSsh { target, options } => {
            let mut command = Command::new("ssh");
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

pub(super) fn bridge_connection(
    stream: UnixStream,
    transport: &BridgeTransport,
    remote_axis: &str,
    session_name: &str,
    active_child: &AtomicI32,
) -> io::Result<()> {
    let mut command = bridge_command_process(transport, remote_axis, session_name);
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());

    let mut child = command
        .spawn()
        .map_err(|err| io::Error::new(err.kind(), format!("failed to start ssh bridge: {err}")))?;
    active_child.store(child.id() as i32, Ordering::Release);
    let mut child_stdin = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "ssh bridge stdin missing"))?;
    let mut child_stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "ssh bridge stdout missing"))?;
    let mut stream_to_child = stream.try_clone()?;
    let mut child_to_stream = stream;

    let upload = thread::spawn(move || {
        let _ = copy_flush(&mut stream_to_child, &mut child_stdin);
    });
    let download = thread::spawn(move || {
        let _ = copy_flush(&mut child_stdout, &mut child_to_stream);
        let _ = child_to_stream.shutdown(std::net::Shutdown::Write);
    });

    let status = child.wait()?;
    active_child.store(0, Ordering::Release);
    let _ = upload.join();
    let _ = download.join();

    if status.success() {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::ConnectionAborted,
            format!("ssh bridge exited with {status}"),
        ))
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

pub(crate) fn run_client_at(local_socket: &Path) -> io::Result<()> {
    run_client_process(local_socket, "", RemoteKeybindings::Local)
}

pub(super) fn run_client_process(
    local_socket: &Path,
    reattach_command: &str,
    keybindings: RemoteKeybindings,
) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let status = Command::new(exe)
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
        .stderr(Stdio::inherit())
        .status()?;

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
