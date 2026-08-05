#[cfg(unix)]
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::fd::{AsRawFd, RawFd};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
#[cfg(unix)]
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::process::Command;
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
use serde::{Deserialize, Serialize};
#[cfg(unix)]
use tracing::{info, warn};

#[cfg(unix)]
const HANDOFF_VERSION: u32 = 2;
#[cfg(unix)]
const READY_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(unix)]
const OWNED_ACK_TIMEOUT: Duration = Duration::from_millis(500);
#[cfg(unix)]
pub(crate) const MAX_FDS_PER_HANDOFF: usize = 64;
#[cfg(unix)]
pub(crate) const MAX_HISTORY_REPLAY_BYTES_PER_PANE: usize = 8 * 1024;
// Keep worst-case JSON escaping for 64 pane snapshots below the 16 MiB manifest limit.
pub(crate) const MAX_ALTERNATE_SCREEN_REPLAY_BYTES_PER_PANE: usize = 32 * 1024;
#[cfg(unix)]
pub(crate) const COMMIT_TIMEOUT: Duration = READY_TIMEOUT;

#[cfg(unix)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct UpdateHandoffContext {
    pub transaction_id: String,
    pub staged_object_id: String,
    pub owner_attachment_id: Vec<u8>,
    pub ownership_epoch: u64,
}

#[cfg(unix)]
#[derive(Serialize, Deserialize)]
pub(crate) struct HandoffManifest {
    pub version: u32,
    pub source_version: String,
    pub source_protocol: u32,
    pub expected_version: Option<String>,
    pub expected_protocol: Option<u32>,
    pub snapshot: crate::persist::SessionSnapshot,
    #[serde(default)]
    pub host_terminal_theme: crate::terminal_theme::TerminalTheme,
    pub panes: Vec<crate::handoff_runtime::HandoffRuntimeState>,
    #[serde(default)]
    pub link_server_instance_id: [u8; 16],
    #[serde(default)]
    pub link_process_epoch: [u8; 16],
    #[serde(default)]
    pub link_reconnect_context_id: String,
    #[serde(default)]
    pub link_transferable_nonces: Vec<Vec<u8>>,
    #[serde(default)]
    pub update: Option<UpdateHandoffContext>,
}

#[cfg(unix)]
pub(crate) struct ReceivedHandoff {
    pub manifest: HandoffManifest,
    pub fds: Vec<RawFd>,
    pub stream: UnixStream,
}

#[cfg(unix)]
pub(crate) fn handoff_socket_path() -> PathBuf {
    crate::session::data_dir().join(format!("axis-handoff-{}.sock", std::process::id()))
}

#[cfg(unix)]
pub(crate) fn spawn_handoff_import(
    socket_path: &Path,
    token: &str,
) -> io::Result<crate::platform::ManagedDaemonLaunch> {
    let exe = std::env::current_exe().map_err(|err| {
        io::Error::new(
            err.kind(),
            format!("failed to determine axis executable path: {err}"),
        )
    })?;
    let session = crate::session::active_name();
    let session_arg = (crate::api::link_socket_path()
        == crate::session::api_socket_path_for(session.as_deref()))
    .then(|| session.unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.to_owned()));
    let ownership_identity = socket_path.with_extension("owner");
    let mut command = Command::new(&exe);
    if let Some(session) = session_arg {
        command.arg("--session").arg(session);
    }
    command
        .arg("server")
        .arg("--handoff-import")
        .arg(socket_path)
        .arg(token)
        .arg(&ownership_identity)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    crate::platform::launch_managed_handoff_import_daemon(command, &ownership_identity).map_err(
        |err| {
            io::Error::new(
                err.kind(),
                format!(
                    "failed to launch managed handoff import server at {}: {err}",
                    exe.display()
                ),
            )
        },
    )
}

#[cfg(unix)]
pub(crate) fn spawn_handoff_import_from_verified_path(
    executable: std::fs::File,
    executable_path: &Path,
    socket_path: &Path,
    token: &str,
) -> io::Result<(crate::platform::ManagedDaemonLaunch, std::fs::File)> {
    let session = crate::session::active_name();
    let session_arg = (crate::api::link_socket_path()
        == crate::session::api_socket_path_for(session.as_deref()))
    .then(|| session.unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.to_owned()));
    let ownership_identity = socket_path.with_extension("owner");
    let mut command = Command::new(executable_path);
    if let Some(session) = session_arg {
        command.arg("--session").arg(session);
    }
    command
        .arg("server")
        .arg("--handoff-import")
        .arg(socket_path)
        .arg(token)
        .arg(&ownership_identity)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let launch =
        crate::platform::launch_managed_handoff_import_daemon(command, &ownership_identity)
            .map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!(
                        "failed to launch verified update candidate at {}: {error}",
                        executable_path.display()
                    ),
                )
            })?;
    Ok((launch, executable))
}

#[cfg(target_os = "linux")]
pub(crate) fn verify_launched_executable_digest(
    pid: u32,
    expected_sha256: &[u8],
) -> io::Result<()> {
    use sha2::{Digest, Sha256};
    let executable = std::fs::File::open(format!("/proc/{pid}/exe"))?;
    let mut reader = io::BufReader::new(executable);
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = reader.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    if hasher.finalize().as_slice() != expected_sha256 {
        return Err(io::Error::other(
            "launched update executable digest mismatch",
        ));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub(crate) fn verify_launched_executable_digest(
    pid: u32,
    expected_sha256: &[u8],
) -> io::Result<()> {
    use sha2::{Digest, Sha256};
    use std::os::unix::ffi::OsStringExt as _;

    let mut bytes = vec![0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let length =
        unsafe { libc::proc_pidpath(pid as i32, bytes.as_mut_ptr().cast(), bytes.len() as u32) };
    if length <= 0 {
        return Err(io::Error::last_os_error());
    }
    bytes.truncate(length as usize);
    let executable = std::fs::File::open(std::path::PathBuf::from(std::ffi::OsString::from_vec(
        bytes,
    )))?;
    let mut reader = io::BufReader::new(executable);
    let mut hasher = Sha256::new();
    io::copy(&mut reader, &mut hasher)?;
    if hasher.finalize().as_slice() != expected_sha256 {
        return Err(io::Error::other(
            "launched update executable digest mismatch",
        ));
    }
    Ok(())
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
pub(crate) fn verify_launched_executable_digest(
    _pid: u32,
    _expected_sha256: &[u8],
) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "verified update launch is unsupported on this platform",
    ))
}

#[cfg(unix)]
pub(crate) fn cleanup_failed_import(launch: &crate::platform::ManagedDaemonLaunch) {
    let pid = launch.pid;
    if pid == 0 {
        return;
    }
    if unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) } < 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::ESRCH) {
            warn!(pid, err = %err, "failed to kill handoff import server during rollback");
        }
        return;
    }

    let deadline = std::time::Instant::now() + Duration::from_millis(500);
    while std::time::Instant::now() < deadline {
        let waited =
            unsafe { libc::waitpid(pid as libc::pid_t, std::ptr::null_mut(), libc::WNOHANG) };
        if waited == pid as libc::pid_t
            || (waited < 0 && io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD))
        {
            info!(pid, "handoff import server stopped during rollback");
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    warn!(
        pid,
        "handoff import server did not exit promptly during rollback"
    );
}

#[cfg(unix)]
pub(crate) fn bind_listener(socket_path: &Path) -> io::Result<UnixListener> {
    let _ = std::fs::remove_file(socket_path);
    let listener = UnixListener::bind(socket_path)?;
    listener.set_nonblocking(true)?;
    restrict_socket_permissions(socket_path)?;
    Ok(listener)
}

#[cfg(unix)]
pub(crate) fn accept_and_validate_on(
    listener: UnixListener,
    socket_path: &Path,
    token: &str,
    manifest: &HandoffManifest,
) -> io::Result<UnixStream> {
    let (mut stream, _) = accept_with_timeout(&listener, READY_TIMEOUT)?;
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(READY_TIMEOUT))?;
    stream.set_write_timeout(Some(READY_TIMEOUT))?;
    let token_line = read_line_unbuffered(&mut stream)?;
    if token_line.trim_end() != token {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "handoff import token mismatch",
        ));
    }

    serde_json::to_writer(&mut stream, manifest).map_err(io::Error::other)?;
    stream.write_all(b"\n")?;
    stream.flush()?;

    stream.set_read_timeout(Some(READY_TIMEOUT))?;
    let validated = read_line_unbuffered(&mut stream)?;
    if validated.trim_end() != "validated" {
        return Err(io::Error::other("handoff import did not validate manifest"));
    }
    let _ = std::fs::remove_file(socket_path);
    Ok(stream)
}

#[cfg(unix)]
pub(crate) fn send_fds_and_wait_restored(stream: &mut UnixStream, fds: &[RawFd]) -> io::Result<()> {
    if fds.len() > MAX_FDS_PER_HANDOFF {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("handoff supports at most {MAX_FDS_PER_HANDOFF} pane file descriptors at once"),
        ));
    }
    send_fds(stream, fds)?;

    stream.set_read_timeout(Some(READY_TIMEOUT))?;
    let restored = read_line_unbuffered(&mut *stream)?;
    if restored.trim_end() != "restored" {
        return Err(io::Error::other(
            "handoff import did not report restored runtimes",
        ));
    }
    Ok(())
}

#[cfg(unix)]
pub(crate) fn wait_ready(stream: &mut UnixStream) -> io::Result<()> {
    stream.set_read_timeout(Some(READY_TIMEOUT))?;
    let ready = read_line_unbuffered(&mut *stream)?;
    if ready.trim_end() != "ready" {
        return Err(io::Error::other("handoff import did not report ready"));
    }
    Ok(())
}

#[cfg(unix)]
pub(crate) fn report_committed(stream: &mut UnixStream) -> io::Result<()> {
    stream.write_all(b"committed\n")?;
    stream.flush()
}

#[cfg(unix)]
pub(crate) fn wait_owned_result(stream: &mut UnixStream) -> io::Result<()> {
    stream.set_read_timeout(Some(OWNED_ACK_TIMEOUT))?;
    let owned = read_line_unbuffered(&mut *stream)?;
    if owned.trim_end() != "owned" {
        return Err(io::Error::other(
            "handoff import sent invalid ownership acknowledgment",
        ));
    }
    Ok(())
}

#[cfg(unix)]
pub(crate) fn wait_owned_ack(stream: &mut UnixStream) {
    if let Err(err) = wait_owned_result(stream) {
        warn!(err = %err, "handoff import ownership ack was not received after commit");
    }
}

#[cfg(unix)]
fn is_0_8_27_link_cutover(manifest: &HandoffManifest, current_version: &str) -> bool {
    manifest.source_version == "0.8.27"
        && manifest.source_protocol == 19
        && manifest.expected_version.as_deref() == Some(current_version)
        && manifest.expected_protocol
            == Some(crate::protocol::axis_link_v1::generated::PROTOCOL_MAJOR)
        && manifest.link_server_instance_id == [0; 16]
        && manifest.link_process_epoch == [0; 16]
        && manifest.link_reconnect_context_id.is_empty()
        && manifest.link_transferable_nonces.is_empty()
        && manifest.update.is_none()
}

#[cfg(unix)]
fn apply_link_cutover_authority_with(
    manifest: &mut HandoffManifest,
    current_version: &str,
    mut identity: impl FnMut() -> io::Result<[u8; 16]>,
) -> io::Result<()> {
    if is_0_8_27_link_cutover(manifest, current_version) {
        let server_instance_id = identity()?;
        let process_epoch = identity()?;
        if server_instance_id == [0; 16] || process_epoch == [0; 16] {
            return Err(io::Error::other("invalid zero handoff identity"));
        }
        manifest.link_server_instance_id = server_instance_id;
        manifest.link_process_epoch = process_epoch;
        manifest.link_reconnect_context_id = "axis-link-v1-cutover".into();
    }
    Ok(())
}

#[cfg(unix)]
pub(crate) fn receive(socket_path: &Path, token: &str) -> io::Result<ReceivedHandoff> {
    let mut stream = UnixStream::connect(socket_path)?;
    stream.write_all(token.as_bytes())?;
    stream.write_all(b"\n")?;
    stream.flush()?;

    let manifest_line = read_line_unbuffered(&mut stream)?;
    let mut manifest: HandoffManifest =
        serde_json::from_str(&manifest_line).map_err(io::Error::other)?;
    if manifest.version != HANDOFF_VERSION {
        return Err(io::Error::other(format!(
            "unsupported handoff version {}",
            manifest.version
        )));
    }
    let current_version = crate::build_info::version();
    apply_link_cutover_authority_with(&mut manifest, &current_version, || {
        crate::protocol::axis_link_v1::new_identity()
    })?;
    let invalid_update = manifest.update.as_ref().is_some_and(|update| {
        update.transaction_id.is_empty()
            || update.transaction_id.len() > 256
            || update.staged_object_id.is_empty()
            || update.staged_object_id.len() > 4096
            || update.owner_attachment_id.len() != 16
            || update.ownership_epoch == 0
    });
    if manifest.link_server_instance_id == [0; 16]
        || manifest.link_process_epoch == [0; 16]
        || manifest.link_reconnect_context_id.is_empty()
        || manifest.link_reconnect_context_id.len() > 4096
        || manifest.link_transferable_nonces.len() > 64
        || invalid_update
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "handoff Axis Link reconnect authority is invalid",
        ));
    }
    if manifest.expected_protocol.is_some_and(|protocol| {
        protocol != crate::protocol::axis_link_v1::generated::PROTOCOL_MAJOR
    }) {
        return Err(io::Error::other(format!(
            "handoff expected protocol {}, but this server speaks protocol {}",
            manifest.expected_protocol.unwrap_or_default(),
            crate::protocol::axis_link_v1::generated::PROTOCOL_MAJOR
        )));
    }
    if manifest
        .expected_version
        .as_deref()
        .is_some_and(|version| version != crate::build_info::version())
    {
        return Err(io::Error::other(format!(
            "handoff expected axis v{}, but this server is v{}",
            manifest.expected_version.as_deref().unwrap_or("unknown"),
            crate::build_info::version()
        )));
    }
    stream.write_all(b"validated\n")?;
    stream.flush()?;
    let fds = recv_fds(&stream, manifest.panes.len())?;
    Ok(ReceivedHandoff {
        manifest,
        fds,
        stream,
    })
}

#[cfg(unix)]
pub(crate) fn report_restored(stream: &mut UnixStream) -> io::Result<()> {
    stream.write_all(b"restored\n")?;
    stream.flush()
}

#[cfg(unix)]
pub(crate) fn report_ready(stream: &mut UnixStream) -> io::Result<()> {
    stream.write_all(b"ready\n")?;
    stream.flush()
}

#[cfg(unix)]
pub(crate) fn wait_committed(stream: &mut UnixStream) -> io::Result<()> {
    stream.set_read_timeout(Some(READY_TIMEOUT))?;
    let committed = read_line_unbuffered(&mut *stream)?;
    if committed.trim_end() != "committed" {
        return Err(io::Error::other("handoff source did not commit"));
    }
    Ok(())
}

#[cfg(unix)]
pub(crate) fn report_owned(stream: &mut UnixStream) -> io::Result<()> {
    stream.write_all(b"owned\n")?;
    stream.flush()
}

#[cfg(unix)]
pub(crate) fn manifest_for(
    snapshot: crate::persist::SessionSnapshot,
    host_terminal_theme: crate::terminal_theme::TerminalTheme,
    panes: Vec<crate::handoff_runtime::HandoffRuntimeState>,
    link_server_instance_id: [u8; 16],
    link_process_epoch: [u8; 16],
    link_reconnect_context_id: String,
    link_transferable_nonces: Vec<Vec<u8>>,
    expected_protocol: Option<u32>,
    expected_version: Option<String>,
) -> HandoffManifest {
    HandoffManifest {
        version: HANDOFF_VERSION,
        source_version: crate::build_info::version(),
        source_protocol: crate::protocol::axis_link_v1::generated::PROTOCOL_MAJOR,
        expected_version,
        expected_protocol,
        snapshot,
        host_terminal_theme,
        panes,
        link_server_instance_id,
        link_process_epoch,
        link_reconnect_context_id,
        link_transferable_nonces,
        update: None,
    }
}

#[cfg(unix)]
pub(crate) fn manifest_for_update(
    mut manifest: HandoffManifest,
    update: UpdateHandoffContext,
) -> io::Result<HandoffManifest> {
    if update.transaction_id.is_empty()
        || update.transaction_id.len() > 256
        || update.staged_object_id.is_empty()
        || update.staged_object_id.len() > 4096
        || update.owner_attachment_id.len() != 16
        || update.ownership_epoch == 0
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid update handoff context",
        ));
    }
    manifest.update = Some(update);
    Ok(manifest)
}

#[cfg(unix)]
fn restrict_socket_permissions(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

#[cfg(unix)]
fn accept_with_timeout(
    listener: &UnixListener,
    timeout: Duration,
) -> io::Result<(UnixStream, std::os::unix::net::SocketAddr)> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok(accepted) => return Ok(accepted),
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                if std::time::Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        "timed out waiting for handoff import connection",
                    ));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
}

#[cfg(unix)]
fn read_line_unbuffered(stream: &mut UnixStream) -> io::Result<String> {
    let mut bytes = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let read = stream.read(&mut byte)?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "handoff stream closed while reading line",
            ));
        }
        bytes.push(byte[0]);
        if byte[0] == b'\n' {
            return String::from_utf8(bytes)
                .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err));
        }
        if bytes.len() > 16 * 1024 * 1024 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "handoff line exceeded maximum size",
            ));
        }
    }
}

#[cfg(unix)]
fn send_fds(stream: &UnixStream, fds: &[RawFd]) -> io::Result<()> {
    if fds.is_empty() {
        return Ok(());
    }
    let byte = b"F";
    let iov = [libc::iovec {
        iov_base: byte.as_ptr() as *mut libc::c_void,
        iov_len: byte.len(),
    }];
    let fd_bytes = std::mem::size_of_val(fds);
    let mut control = vec![0u8; unsafe { libc::CMSG_SPACE(fd_bytes as u32) as usize }];
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = iov.as_ptr() as *mut libc::iovec;
    msg.msg_iovlen = iov.len() as _;
    msg.msg_control = control.as_mut_ptr() as *mut libc::c_void;
    msg.msg_controllen = control.len() as _;

    unsafe {
        let cmsg = libc::CMSG_FIRSTHDR(&msg);
        if cmsg.is_null() {
            return Err(io::Error::other("failed to allocate fd control message"));
        }
        (*cmsg).cmsg_level = libc::SOL_SOCKET;
        (*cmsg).cmsg_type = libc::SCM_RIGHTS;
        (*cmsg).cmsg_len = libc::CMSG_LEN(fd_bytes as u32) as _;
        std::ptr::copy_nonoverlapping(fds.as_ptr() as *const u8, libc::CMSG_DATA(cmsg), fd_bytes);
        if libc::sendmsg(stream.as_raw_fd(), &msg, 0) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

#[cfg(unix)]
fn recv_fds(stream: &UnixStream, expected: usize) -> io::Result<Vec<RawFd>> {
    if expected == 0 {
        return Ok(Vec::new());
    }
    let mut byte = [0u8; 1];
    let mut iov = [libc::iovec {
        iov_base: byte.as_mut_ptr() as *mut libc::c_void,
        iov_len: byte.len(),
    }];
    let fd_bytes = expected * std::mem::size_of::<RawFd>();
    let mut control = vec![0u8; unsafe { libc::CMSG_SPACE(fd_bytes as u32) as usize }];
    let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
    msg.msg_iov = iov.as_mut_ptr();
    msg.msg_iovlen = iov.len() as _;
    msg.msg_control = control.as_mut_ptr() as *mut libc::c_void;
    msg.msg_controllen = control.len() as _;

    let read = unsafe { libc::recvmsg(stream.as_raw_fd(), &mut msg, 0) };
    if read < 0 {
        return Err(io::Error::last_os_error());
    }
    if msg.msg_flags & libc::MSG_CTRUNC != 0 {
        return Err(io::Error::other("handoff fd control message was truncated"));
    }

    let mut out = Vec::new();
    unsafe {
        let cmsg = libc::CMSG_FIRSTHDR(&msg);
        if cmsg.is_null()
            || (*cmsg).cmsg_level != libc::SOL_SOCKET
            || (*cmsg).cmsg_type != libc::SCM_RIGHTS
        {
            return Err(io::Error::other("handoff fd message missing SCM_RIGHTS"));
        }
        let data_len = ((*cmsg).cmsg_len as usize).saturating_sub(libc::CMSG_LEN(0) as usize);
        let count = data_len / std::mem::size_of::<RawFd>();
        let data = libc::CMSG_DATA(cmsg) as *const RawFd;
        for idx in 0..count {
            out.push(*data.add(idx));
        }
    }
    if out.len() != expected {
        for fd in out {
            let _ = unsafe { libc::close(fd) };
        }
        return Err(io::Error::other(format!(
            "expected {expected} handoff fds, received fewer"
        )));
    }
    Ok(out)
}

#[cfg(unix)]
pub(crate) fn log_import_result(panes: usize) {
    info!(panes, "handoff import ready");
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn update_owned_ack_is_strict() {
        for (reply, accepted) in [("owned\n", true), ("ready\n", false)] {
            let (mut source, mut replacement) = UnixStream::pair().unwrap();
            std::thread::spawn(move || replacement.write_all(reply.as_bytes()).unwrap());
            assert_eq!(wait_owned_result(&mut source).is_ok(), accepted);
        }
    }

    #[test]
    fn cutover_gate_rejects_every_near_match() {
        let manifest = || HandoffManifest {
            version: HANDOFF_VERSION,
            source_version: "0.8.27".into(),
            source_protocol: 19,
            expected_version: Some(crate::build_info::version()),
            expected_protocol: Some(crate::protocol::axis_link_v1::generated::PROTOCOL_MAJOR),
            snapshot: serde_json::from_value(serde_json::json!({
                "version": 3,
                "workspaces": [],
                "active": null,
                "selected": 0
            }))
            .unwrap(),
            host_terminal_theme: crate::terminal_theme::TerminalTheme::default(),
            panes: vec![],
            link_server_instance_id: [0; 16],
            link_process_epoch: [0; 16],
            link_reconnect_context_id: String::new(),
            link_transferable_nonces: vec![],
            update: None,
        };
        let current = crate::build_info::version();
        assert!(is_0_8_27_link_cutover(&manifest(), &current));

        let mut wrong_source = manifest();
        wrong_source.source_version = "0.8.26".into();
        assert!(!is_0_8_27_link_cutover(&wrong_source, &current));
        let mut wrong_protocol = manifest();
        wrong_protocol.expected_protocol = Some(19);
        assert!(!is_0_8_27_link_cutover(&wrong_protocol, &current));
        let mut preexisting_authority = manifest();
        preexisting_authority.link_server_instance_id = [1; 16];
        assert!(!is_0_8_27_link_cutover(&preexisting_authority, &current));

        let mut entropy_failure = manifest();
        assert!(
            apply_link_cutover_authority_with(&mut entropy_failure, &current, || {
                Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "injected entropy failure",
                ))
            })
            .is_err()
        );
        assert_eq!(entropy_failure.link_server_instance_id, [0; 16]);

        let mut identities = [[1; 16], [0; 16]].into_iter();
        let mut zero_epoch = manifest();
        assert!(
            apply_link_cutover_authority_with(&mut zero_epoch, &current, || {
                Ok(identities.next().unwrap())
            })
            .is_err()
        );
        assert_eq!(zero_epoch.link_server_instance_id, [0; 16]);
    }

    #[test]
    fn exact_0_8_27_cutover_import_gets_fresh_link_authority() {
        let socket_path = std::env::temp_dir().join(format!(
            "axis-handoff-cutover-{}-{}.sock",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let listener = UnixListener::bind(&socket_path).unwrap();
        let source = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            assert_eq!(read_line_unbuffered(&mut stream).unwrap(), "token\n");
            serde_json::to_writer(
                &mut stream,
                &serde_json::json!({
                    "version": 2,
                    "source_version": "0.8.27",
                    "source_protocol": 19,
                    "expected_version": crate::build_info::version(),
                    "expected_protocol": crate::protocol::axis_link_v1::generated::PROTOCOL_MAJOR,
                    "snapshot": {"version": 3, "workspaces": [], "active": null, "selected": 0},
                    "panes": []
                }),
            )
            .unwrap();
            stream.write_all(b"\n").unwrap();
            assert_eq!(read_line_unbuffered(&mut stream).unwrap(), "validated\n");
        });

        let received = receive(&socket_path, "token").unwrap();
        assert_ne!(received.manifest.link_server_instance_id, [0; 16]);
        assert_ne!(received.manifest.link_process_epoch, [0; 16]);
        assert_eq!(
            received.manifest.link_reconnect_context_id,
            "axis-link-v1-cutover"
        );
        assert!(received.manifest.link_transferable_nonces.is_empty());
        source.join().unwrap();
        std::fs::remove_file(socket_path).unwrap();
    }

    #[test]
    fn v1_import_is_rejected_before_source_socket_commit() {
        let socket_path = std::env::temp_dir().join(format!(
            "axis-handoff-v1-{}-{}.sock",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let listener = UnixListener::bind(&socket_path).unwrap();
        let source = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            assert_eq!(read_line_unbuffered(&mut stream).unwrap(), "token\n");
            serde_json::to_writer(
                &mut stream,
                &serde_json::json!({
                    "version": 1,
                    "source_version": "0.8.23",
                    "source_protocol": 17,
                    "expected_version": null,
                    "expected_protocol": 17,
                    "snapshot": {"version": 3, "workspaces": [], "active": null, "selected": 0},
                    "panes": []
                }),
            )
            .unwrap();
            stream.write_all(b"\n").unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).unwrap();
            assert!(response.is_empty(), "v1 import must not be validated");
        });

        let error = match receive(&socket_path, "token") {
            Ok(_) => panic!("v1 handoff unexpectedly accepted"),
            Err(error) => error,
        };
        assert!(error.to_string().contains("unsupported handoff version 1"));
        source.join().unwrap();
        assert!(
            socket_path.exists(),
            "source socket must remain for rollback"
        );
        std::fs::remove_file(socket_path).unwrap();
    }
}
