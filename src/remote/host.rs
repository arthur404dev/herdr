use super::bridge::{write_managed_ssh_config, BridgeTransport, StdioBridge};
use super::transport::{
    Bridge, BridgeRequest, HelperCommand, HelperControl, RemoteTransport, TransportCapabilities,
    TransportError, TransportErrorKind, MAX_HELPER_MESSAGE_BYTES,
};
use super::unix::*;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, IsTerminal, Write as _};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::Ordering;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RemotePlatform {
    pub(super) os: &'static str,
    pub(super) arch: &'static str,
}

impl RemotePlatform {
    pub(super) fn from_uname(os: &str, arch: &str) -> Option<Self> {
        let os = match os.trim() {
            "Linux" => "linux",
            "Darwin" => "macos",
            _ => return None,
        };
        let arch = match arch.trim() {
            "x86_64" | "amd64" => "x86_64",
            "aarch64" | "arm64" => "aarch64",
            _ => return None,
        };
        Some(Self { os, arch })
    }

    pub(super) fn local() -> Self {
        let os = if cfg!(target_os = "linux") {
            "linux"
        } else if cfg!(target_os = "macos") {
            "macos"
        } else {
            "unknown"
        };

        let arch = if cfg!(target_arch = "x86_64") {
            "x86_64"
        } else if cfg!(target_arch = "aarch64") {
            "aarch64"
        } else {
            "unknown"
        };

        Self { os, arch }
    }

    pub(super) fn asset_key(&self) -> String {
        format!("{}-{}", self.os, self.arch)
    }
}

#[derive(Debug, Clone)]
pub(super) struct RemoteAxis {
    install_suffix: String,
    pub(super) shell_path: String,
    pub(super) platform: RemotePlatform,
}

impl RemoteAxis {
    pub(super) fn for_platform(platform: RemotePlatform) -> Self {
        let install_suffix = ".local/bin/axis".to_string();
        let shell_path = format!("\"$HOME/{install_suffix}\"");
        Self {
            install_suffix,
            shell_path,
            platform,
        }
    }

    fn with_shell_path(mut self, shell_path: String) -> Self {
        self.shell_path = shell_path;
        self
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub(super) enum RemoteAssetRef {
    Url(String),
    Object { url: String, sha256: Option<String> },
}

impl RemoteAssetRef {
    pub(super) fn url(&self) -> &str {
        match self {
            Self::Url(url) => url,
            Self::Object { url, .. } => url,
        }
    }

    pub(super) fn sha256(&self) -> Option<&str> {
        match self {
            Self::Url(_) => None,
            Self::Object { sha256, .. } => {
                sha256.as_deref().filter(|value| !value.trim().is_empty())
            }
        }
    }
}

#[derive(Deserialize)]
pub(super) struct RemoteUpdateManifest {
    version: String,
    protocol: Option<u32>,
    assets: BTreeMap<String, RemoteAssetRef>,
    #[serde(default, deserialize_with = "deserialize_remote_manifest_releases")]
    releases: BTreeMap<String, RemoteReleaseMetadata>,
}

#[derive(Deserialize)]
pub(super) struct RemoteReleaseMetadata {
    protocol: Option<u32>,
    #[serde(default)]
    assets: BTreeMap<String, RemoteAssetRef>,
}

#[derive(Deserialize)]
pub(super) struct RemotePreviewManifest {
    build_id: String,
    protocol: u32,
    assets: BTreeMap<String, RemoteAssetRef>,
    #[serde(default)]
    builds: BTreeMap<String, RemotePreviewBuildMetadata>,
}

#[derive(Deserialize)]
pub(super) struct RemotePreviewBuildMetadata {
    protocol: u32,
    assets: BTreeMap<String, RemoteAssetRef>,
}

pub(super) fn deserialize_remote_manifest_releases<'de, D>(
    deserializer: D,
) -> Result<BTreeMap<String, RemoteReleaseMetadata>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(match value {
        Some(serde_json::Value::Object(object)) => object
            .into_iter()
            .filter_map(|(version, release)| {
                serde_json::from_value::<RemoteReleaseMetadata>(release)
                    .ok()
                    .map(|metadata| (version, metadata))
            })
            .collect(),
        _ => BTreeMap::new(),
    })
}

impl RemoteUpdateManifest {
    pub(super) fn release_for_version(
        &self,
        version: &str,
    ) -> Option<RemoteManifestReleaseRef<'_>> {
        if self.version.trim_start_matches('v') == version {
            return Some(RemoteManifestReleaseRef {
                protocol: self.protocol,
                assets: &self.assets,
            });
        }

        self.releases.get(version).and_then(|release| {
            (!release.assets.is_empty()).then_some(RemoteManifestReleaseRef {
                protocol: release.protocol,
                assets: &release.assets,
            })
        })
    }
}

#[derive(Clone, Copy)]
pub(super) struct RemoteManifestReleaseRef<'a> {
    pub(super) protocol: Option<u32>,
    pub(super) assets: &'a BTreeMap<String, RemoteAssetRef>,
}

pub(super) fn current_version() -> String {
    crate::build_info::version()
}

pub(super) fn current_channel() -> &'static str {
    crate::build_info::channel()
}

pub(super) struct InstallSource {
    pub(super) path: PathBuf,
    pub(super) temporary_dir: Option<PathBuf>,
}

pub(super) struct RemoteReleaseAsset {
    url: String,
    sha256: Option<String>,
}

pub(super) struct PreparedRemoteAxis {
    pub(super) remote_axis: RemoteAxis,
    pub(super) installed_or_replaced: bool,
    pub(super) stop_after_install_approved: bool,
}

#[derive(Clone)]
pub(super) struct ManagedSshOptions {
    pub(super) config_path: PathBuf,
    pub(super) control_path: PathBuf,
}

pub(super) struct ManagedSshConfig {
    pub(super) options: ManagedSshOptions,
}

impl Drop for ManagedSshConfig {
    fn drop(&mut self) {
        if let Some(dir) = self.options.config_path.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

pub(super) struct OpenSshTransport {
    pub(super) target: String,
    pub(super) managed_config: Option<ManagedSshConfig>,
    #[cfg(test)]
    pub(super) program: PathBuf,
}

/// NetBird's native SSH client. The executable and all arguments are fixed and
/// passed directly to `Command`; targets and helper commands never enter a
/// local shell.
pub(super) struct NetBirdTransport {
    pub(super) target: String,
    #[cfg(test)]
    pub(super) program: PathBuf,
}

pub(super) trait RemoteBootstrapTransport {
    fn target(&self) -> &str;
    fn sh_output(&self, script: &str) -> io::Result<Output>;
    fn user_shell_output(&self, command: &str) -> io::Result<Output>;
    fn host_status(&self, remote_axis: &RemoteAxis) -> io::Result<()>;
    fn install_axis(&self, remote_axis: &RemoteAxis, source_path: &Path) -> io::Result<()>;
}

impl NetBirdTransport {
    pub(super) fn new(target: String) -> Self {
        Self {
            target,
            #[cfg(test)]
            program: PathBuf::from("netbird"),
        }
    }

    #[cfg(test)]
    pub(super) fn with_program(target: String, program: PathBuf) -> Self {
        Self { target, program }
    }

    pub(super) fn command(&self) -> Command {
        #[cfg(not(test))]
        let mut command = Command::new("netbird");
        #[cfg(test)]
        let mut command = Command::new(&self.program);
        command.arg("ssh").arg(&self.target);
        command
    }
}

pub(crate) struct SelectedTransport(pub(super) SelectedTransportKind);

pub(super) enum SelectedTransportKind {
    OpenSsh(OpenSshTransport),
    NetBird(NetBirdTransport),
}

impl RemoteTransport for SelectedTransport {
    fn capabilities(&self) -> TransportCapabilities {
        match &self.0 {
            SelectedTransportKind::OpenSsh(transport) => transport.capabilities(),
            SelectedTransportKind::NetBird(transport) => transport.capabilities(),
        }
    }

    fn execute_helper(
        &self,
        helper: HelperCommand<'_>,
        stdin: &[u8],
        control: HelperControl,
    ) -> Result<Output, TransportError> {
        match &self.0 {
            SelectedTransportKind::OpenSsh(transport) => {
                transport.execute_helper(helper, stdin, control)
            }
            SelectedTransportKind::NetBird(transport) => {
                transport.execute_helper(helper, stdin, control)
            }
        }
    }

    fn open_bridge(&self, request: BridgeRequest) -> Result<Box<dyn Bridge>, TransportError> {
        match &self.0 {
            SelectedTransportKind::OpenSsh(transport) => transport.open_bridge(request),
            SelectedTransportKind::NetBird(transport) => transport.open_bridge(request),
        }
    }
}

pub(crate) fn select_transport(
    config: &crate::control_plane::ConnectionConfig,
    manage_ssh_config: bool,
) -> Result<SelectedTransport, TransportError> {
    use crate::control_plane::{ConnectionConfig, RemoteTransport as ConfigTransport};

    match config {
        ConnectionConfig::Remote {
            transport: ConfigTransport::Openssh,
            target,
            ..
        } => Ok(SelectedTransport(SelectedTransportKind::OpenSsh(
            OpenSshTransport::new(target.clone(), manage_ssh_config),
        ))),
        ConnectionConfig::Remote {
            transport: ConfigTransport::Netbird,
            target,
            ..
        } => Ok(SelectedTransport(SelectedTransportKind::NetBird(
            NetBirdTransport::new(target.clone()),
        ))),
        ConnectionConfig::Local { .. } => Err(TransportError::new(
            TransportErrorKind::Unsupported,
            "local connections do not use a remote transport",
        )),
    }
}

impl OpenSshTransport {
    pub(super) fn new(target: String, manage_ssh_config: bool) -> Self {
        let managed_config = if manage_ssh_config {
            write_managed_ssh_config()
                .inspect_err(|err| {
                    tracing::debug!(%err, "could not write managed ssh config; using plain ssh");
                })
                .ok()
        } else {
            None
        };

        Self {
            target,
            managed_config,
            #[cfg(test)]
            program: PathBuf::from("ssh"),
        }
    }

    #[cfg(test)]
    pub(super) fn with_program(target: String, program: PathBuf) -> Self {
        Self {
            target,
            managed_config: None,
            program,
        }
    }

    fn target(&self) -> &str {
        &self.target
    }

    fn options(&self) -> Option<&ManagedSshOptions> {
        self.managed_config.as_ref().map(|config| &config.options)
    }

    pub(super) fn command(&self) -> Command {
        let mut command = self.base_command();
        command.arg("-T").arg(&self.target);
        command
    }

    fn base_command(&self) -> Command {
        #[cfg(not(test))]
        let mut command = Command::new("ssh");
        #[cfg(test)]
        let mut command = Command::new(&self.program);
        apply_managed_ssh_options(&mut command, self.options());
        command
    }

    fn sh_output(&self, script: &str) -> io::Result<Output> {
        let mut child = self
            .command()
            .arg("/bin/sh -s")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;

        let write_result = if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(script.as_bytes())
        } else {
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "ssh bootstrap stdin missing",
            ))
        };
        let output = child.wait_with_output()?;
        write_result?;
        Ok(output)
    }

    fn user_shell_output(&self, command: &str) -> io::Result<Output> {
        self.command().arg(command).output()
    }

    fn host_status(&self, remote_axis: &RemoteAxis) -> io::Result<()> {
        host_status_via_transport(self, remote_axis)
    }

    fn install_axis(&self, remote_axis: &RemoteAxis, source_path: &Path) -> io::Result<()> {
        let output = self.sh_output(&remote_install_prepare_script(remote_axis))?;
        if !output.status.success() {
            return Err(command_failed("remote install preparation failed", &output));
        }
        let (tmp_path, dest_path) = parse_remote_install_paths(&output.stdout)?;

        let mut child = self
            .command()
            .arg(remote_install_stream_command(&tmp_path))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|err| {
                io::Error::new(err.kind(), format!("failed to start ssh install: {err}"))
            })?;

        let mut source = File::open(source_path)?;
        let copy_result = if let Some(mut stdin) = child.stdin.take() {
            io::copy(&mut source, &mut stdin).map(|_| ())
        } else {
            Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "ssh install stdin missing",
            ))
        };
        let status = child.wait()?;
        copy_result?;

        if status.success() {
            let output = self.sh_output(&remote_install_commit_script(&tmp_path, &dest_path))?;
            if output.status.success() {
                Ok(())
            } else {
                Err(command_failed("remote install commit failed", &output))
            }
        } else {
            Err(io::Error::other(format!(
                "remote install exited with {status}"
            )))
        }
    }
}

pub(super) fn remote_install_prepare_script(remote_axis: &RemoteAxis) -> String {
    format!(
        r#"set -eu
dest="$HOME/{install_suffix}"
dir="${{dest%/*}}"
mkdir -p "$dir"
tmp="${{dest}}.tmp.$$"
printf '%s\0%s\0' "$tmp" "$dest"
"#,
        install_suffix = remote_axis.install_suffix
    )
}

pub(super) fn parse_remote_install_paths(stdout: &[u8]) -> io::Result<(String, String)> {
    let mut parts = stdout.split(|byte| *byte == 0);
    let tmp_path = parts.next().unwrap_or_default();
    let dest_path = parts.next().unwrap_or_default();
    if tmp_path.is_empty() || dest_path.is_empty() {
        return Err(io::Error::other(
            "remote install preparation did not return destination paths",
        ));
    }
    let tmp_path = String::from_utf8(tmp_path.to_vec()).map_err(|err| {
        io::Error::other(format!(
            "remote install temporary path is not valid UTF-8: {err}"
        ))
    })?;
    let dest_path = String::from_utf8(dest_path.to_vec()).map_err(|err| {
        io::Error::other(format!(
            "remote install destination path is not valid UTF-8: {err}"
        ))
    })?;
    Ok((tmp_path, dest_path))
}

pub(super) fn remote_install_stream_command(tmp_path: &str) -> String {
    format!("tee {}", shell_quote(tmp_path))
}

pub(super) fn remote_install_commit_script(tmp_path: &str, dest_path: &str) -> String {
    format!(
        "set -eu\nchmod 755 {tmp_path}\nmv {tmp_path} {dest_path}\n",
        tmp_path = shell_quote(tmp_path),
        dest_path = shell_quote(dest_path)
    )
}

impl RemoteBootstrapTransport for OpenSshTransport {
    fn target(&self) -> &str {
        self.target()
    }

    fn sh_output(&self, script: &str) -> io::Result<Output> {
        self.sh_output(script)
    }

    fn user_shell_output(&self, command: &str) -> io::Result<Output> {
        self.user_shell_output(command)
    }

    fn host_status(&self, remote_axis: &RemoteAxis) -> io::Result<()> {
        self.host_status(remote_axis)
    }

    fn install_axis(&self, remote_axis: &RemoteAxis, source_path: &Path) -> io::Result<()> {
        self.install_axis(remote_axis, source_path)
    }
}

fn host_status_via_transport(
    transport: &impl RemoteTransport,
    remote_axis: &RemoteAxis,
) -> io::Result<()> {
    use crate::control_plane::{
        HostControlRequest, HostControlResponse, HostRequest, HostResult,
        HOST_CONTROL_PROTOCOL_VERSION,
    };

    let mut input = serde_json::to_vec(&HostControlRequest {
        version: HOST_CONTROL_PROTOCOL_VERSION,
        id: "remote-probe".to_string(),
        request: HostRequest::HostStatus {},
    })
    .map_err(|err| io::Error::other(format!("could not encode host probe: {err}")))?;
    input.push(b'\n');
    let output = transport
        .execute_helper(
            HelperCommand::HostControl {
                axis: &remote_axis.shell_path,
            },
            &input,
            HelperControl::default(),
        )
        .map_err(io::Error::from)?;
    match serde_json::from_slice::<HostControlResponse>(&output.stdout) {
        Ok(HostControlResponse::Success {
            version,
            id,
            result: HostResult::HostStatus {
                protocol_version, ..
            },
            ..
        }) if id == "remote-probe"
            && version == HOST_CONTROL_PROTOCOL_VERSION
            && protocol_version == HOST_CONTROL_PROTOCOL_VERSION =>
        {
            Ok(())
        }
        Ok(response) => Err(TransportError::new(
            TransportErrorKind::Protocol,
            format!("remote host control probe returned an incompatible response: {response:?}"),
        )
        .into()),
        Err(err) => Err(TransportError::new(
            TransportErrorKind::Protocol,
            format!("could not decode remote host control response: {err}"),
        )
        .into()),
    }
}

impl RemoteTransport for OpenSshTransport {
    fn capabilities(&self) -> TransportCapabilities {
        TransportCapabilities {
            long_lived_bridge: true,
            managed_keepalive: self.managed_config.is_some(),
            bootstrap: true,
            live_handoff: true,
        }
    }

    fn execute_helper(
        &self,
        helper: HelperCommand<'_>,
        stdin: &[u8],
        control: HelperControl,
    ) -> Result<Output, TransportError> {
        if !helper.accepts_stdin_len(stdin.len()) {
            return Err(TransportError::new(
                TransportErrorKind::Bounds,
                "remote helper input exceeds its operation limit",
            ));
        }
        let remote_command = helper_command(helper);
        let mut command = self.command();
        command.arg(remote_command);
        execute_helper_command(command, stdin, control)
    }

    fn open_bridge(&self, request: BridgeRequest) -> Result<Box<dyn Bridge>, TransportError> {
        StdioBridge::start(
            BridgeTransport::OpenSsh {
                target: self.target.clone(),
                options: self.options().cloned(),
                #[cfg(test)]
                program: std::path::PathBuf::from("ssh"),
            },
            request.axis,
            request.local_socket,
            request.session,
            request.gateway,
            request.require_running,
        )
        .map(|bridge| Box::new(bridge) as Box<dyn Bridge>)
        .map_err(|err| TransportError::new(TransportErrorKind::Unavailable, err.to_string()))
    }
}

impl RemoteBootstrapTransport for NetBirdTransport {
    fn target(&self) -> &str {
        &self.target
    }

    fn sh_output(&self, script: &str) -> io::Result<Output> {
        let mut child = self
            .command()
            .arg("/bin/sh -s")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        child
            .stdin
            .take()
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::BrokenPipe, "NetBird bootstrap stdin missing")
            })?
            .write_all(script.as_bytes())?;
        child.wait_with_output()
    }

    fn user_shell_output(&self, command: &str) -> io::Result<Output> {
        self.command().arg(command).output()
    }

    fn host_status(&self, remote_axis: &RemoteAxis) -> io::Result<()> {
        host_status_via_transport(self, remote_axis)
    }

    fn install_axis(&self, remote_axis: &RemoteAxis, source_path: &Path) -> io::Result<()> {
        let output = self.sh_output(&remote_install_prepare_script(remote_axis))?;
        if !output.status.success() {
            return Err(command_failed("remote install preparation failed", &output));
        }
        let (tmp_path, dest_path) = parse_remote_install_paths(&output.stdout)?;
        let mut child = self
            .command()
            .arg(remote_install_stream_command(&tmp_path))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut source = File::open(source_path)?;
        let copy_result = child
            .stdin
            .take()
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::BrokenPipe, "NetBird install stdin missing")
            })
            .and_then(|mut stdin| io::copy(&mut source, &mut stdin).map(|_| ()));
        let output = child.wait_with_output()?;
        copy_result?;
        if !output.status.success() {
            return Err(command_failed("remote install stream failed", &output));
        }
        let output = self.sh_output(&remote_install_commit_script(&tmp_path, &dest_path))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(command_failed("remote install commit failed", &output))
        }
    }
}

impl RemoteTransport for NetBirdTransport {
    fn capabilities(&self) -> TransportCapabilities {
        TransportCapabilities {
            long_lived_bridge: true,
            managed_keepalive: false,
            bootstrap: true,
            live_handoff: true,
        }
    }

    fn execute_helper(
        &self,
        helper: HelperCommand<'_>,
        stdin: &[u8],
        control: HelperControl,
    ) -> Result<Output, TransportError> {
        if !helper.accepts_stdin_len(stdin.len()) {
            return Err(TransportError::new(
                TransportErrorKind::Bounds,
                "remote helper input exceeds its operation limit",
            ));
        }
        let mut command = self.command();
        command.arg(helper_command(helper));
        execute_helper_command(command, stdin, control).map_err(|error| {
            if error.kind == TransportErrorKind::Authentication {
                TransportError::new(
                    error.kind,
                    "NetBird authentication required; run `netbird up`, complete device login, then retry",
                )
            } else {
                error
            }
        })
    }

    fn open_bridge(&self, request: BridgeRequest) -> Result<Box<dyn Bridge>, TransportError> {
        StdioBridge::start(
            BridgeTransport::NetBird {
                target: self.target.clone(),
                #[cfg(test)]
                program: self.program.clone(),
            },
            request.axis,
            request.local_socket,
            request.session,
            request.gateway,
            request.require_running,
        )
        .map(|bridge| Box::new(bridge) as Box<dyn Bridge>)
        .map_err(|err| TransportError::new(TransportErrorKind::Unavailable, err.to_string()))
    }
}

pub(super) fn helper_command(helper: HelperCommand<'_>) -> String {
    match helper {
        HelperCommand::HostControl { axis } => format!("{axis} host-control"),
        HelperCommand::RequireRunning { axis, session } => format!(
            "{axis} --session {} remote-client-bridge --require-running --check",
            shell_quote(session)
        ),
        HelperCommand::FleetUpdate => "AXIS=$(command -v axis 2>/dev/null) || AXIS=; if [ -z \"$AXIS\" ]; then for AXIS in \"${HOME:-}/.local/bin/axis\" \"${HOME:-}/.cargo/bin/axis\"; do [ -x \"$AXIS\" ] && break; AXIS=; done; fi; if [ -z \"$AXIS\" ]; then printf '%s\\n' 'Axis executable not found' >&2; exit 127; fi; exec \"$AXIS\" fleet-update-helper".to_string(),
    }
}

const PROCESS_TERMINATE_GRACE: Duration = Duration::from_millis(250);

fn child_exited_by(child: &mut Child, deadline: Instant) -> bool {
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) => thread::sleep(Duration::from_millis(5)),
            Err(_) => return false,
        }
    }
    false
}

fn signal_process_group(child: &Child, signal: libc::c_int) {
    unsafe {
        libc::kill(-(child.id() as libc::pid_t), signal);
    }
}

pub(super) fn terminate_child(mut child: Child) {
    signal_process_group(&child, libc::SIGTERM);
    let _ = child_exited_by(&mut child, Instant::now() + PROCESS_TERMINATE_GRACE);
    // The leader can exit before descendants that inherited its pipes.
    signal_process_group(&child, libc::SIGKILL);
    let _ = child.wait();
}

pub(super) fn execute_helper_command(
    mut command: Command,
    stdin: &[u8],
    control: HelperControl,
) -> Result<Output, TransportError> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = command
        .spawn()
        .map_err(|err| TransportError::new(TransportErrorKind::Unavailable, err.to_string()))?;
    let pipes = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let (Some(mut child_stdin), Some(mut child_stdout), Some(mut child_stderr)) = pipes else {
        terminate_child(child);
        return Err(TransportError::new(
            TransportErrorKind::Unavailable,
            "remote helper pipe missing",
        ));
    };
    let input = stdin.to_vec();
    let upload = thread::spawn(move || child_stdin.write_all(&input));
    let stdout = thread::spawn(move || read_bounded(&mut child_stdout));
    let stderr = thread::spawn(move || read_bounded(&mut child_stderr));
    let deadline = Instant::now() + control.timeout;
    let status = loop {
        let kind = if control.cancelled.load(Ordering::Relaxed) {
            Some(TransportErrorKind::Cancelled)
        } else if Instant::now() >= deadline {
            Some(TransportErrorKind::Timeout)
        } else {
            None
        };
        if let Some(kind) = kind {
            terminate_child(child);
            drain_helper_io(upload, stdout, stderr);
            return Err(TransportError::new(
                kind,
                if kind == TransportErrorKind::Cancelled {
                    "remote helper was cancelled"
                } else {
                    "remote helper timed out"
                },
            ));
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => thread::sleep(Duration::from_millis(10)),
            Err(err) => {
                terminate_child(child);
                drain_helper_io(upload, stdout, stderr);
                return Err(TransportError::new(
                    TransportErrorKind::Connection,
                    err.to_string(),
                ));
            }
        }
    };
    // The direct helper may exit while a descendant still owns its pipes.
    // Killing the owned process group closes every inherited endpoint before joins.
    signal_process_group(&child, libc::SIGKILL);
    let upload = join_io(upload, "remote helper upload");
    let stdout = join_io(stdout, "remote helper stdout reader");
    let stderr = join_io(stderr, "remote helper stderr reader");
    upload?;
    let stdout = stdout?;
    let stderr = stderr?;
    if stdout.len() > MAX_HELPER_MESSAGE_BYTES {
        return Err(TransportError::new(
            TransportErrorKind::Bounds,
            "remote helper output exceeds 65536 bytes",
        ));
    }
    if !status.success() {
        let kind = classify_helper_failure(&stderr);
        let mut message = format!("remote helper failed with {status}");
        if kind == TransportErrorKind::HelperFailure {
            let detail = helper_stderr_detail(&stderr);
            if !detail.is_empty() {
                message.push_str(": ");
                message.push_str(&detail);
            }
        }
        return Err(TransportError::new(kind, message));
    }
    Ok(Output {
        status,
        stdout,
        stderr,
    })
}

fn drain_helper_io(
    upload: JoinHandle<io::Result<()>>,
    stdout: JoinHandle<io::Result<Vec<u8>>>,
    stderr: JoinHandle<io::Result<Vec<u8>>>,
) {
    let _ = upload.join();
    let _ = stdout.join();
    let _ = stderr.join();
}

pub(super) fn join_io<T>(
    thread: JoinHandle<io::Result<T>>,
    context: &str,
) -> Result<T, TransportError> {
    thread
        .join()
        .map_err(|_| {
            TransportError::new(
                TransportErrorKind::HelperFailure,
                format!("{context} panicked"),
            )
        })?
        .map_err(|err| {
            TransportError::new(
                TransportErrorKind::Connection,
                format!("{context} failed: {err}"),
            )
        })
}

pub(super) fn classify_helper_failure(stderr: &[u8]) -> TransportErrorKind {
    let stderr = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    if stderr.contains("permission denied")
        || stderr.contains("authentication failed")
        || stderr.contains("failed to get jwt")
        || stderr.contains("login required")
        || stderr.contains("device authorization")
    {
        TransportErrorKind::Authentication
    } else if stderr.contains("connection refused")
        || stderr.contains("connection timed out")
        || stderr.contains("no route to host")
        || stderr.contains("could not resolve hostname")
    {
        TransportErrorKind::Connection
    } else {
        TransportErrorKind::HelperFailure
    }
}

const MAX_HELPER_STDERR_DETAIL_BYTES: usize = 1024;

fn helper_stderr_detail(stderr: &[u8]) -> String {
    let stderr = String::from_utf8_lossy(stderr);
    let mut detail = stderr
        .split_whitespace()
        .map(|word| {
            let lower = word.to_ascii_lowercase();
            if ["secret", "token", "password", "authorization", "private"]
                .iter()
                .any(|marker| lower.contains(marker))
            {
                "[redacted]"
            } else {
                word
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let end = (0..=detail.len().min(MAX_HELPER_STDERR_DETAIL_BYTES))
        .rev()
        .find(|&index| detail.is_char_boundary(index))
        .unwrap_or(0);
    detail.truncate(end);
    let detail = detail.trim();
    if stderr.len() > MAX_HELPER_STDERR_DETAIL_BYTES {
        format!("{detail}… [truncated]")
    } else {
        detail.to_string()
    }
}

pub(super) fn read_bounded(reader: &mut impl io::Read) -> io::Result<Vec<u8>> {
    let mut kept = Vec::new();
    let mut buffer = [0_u8; 4096];
    loop {
        let count = reader.read(&mut buffer)?;
        if count == 0 {
            return Ok(kept);
        }
        let remaining = (MAX_HELPER_MESSAGE_BYTES + 1).saturating_sub(kept.len());
        kept.extend_from_slice(&buffer[..count.min(remaining)]);
    }
}

impl Drop for OpenSshTransport {
    fn drop(&mut self) {
        if self.managed_config.is_none() {
            return;
        }

        let child = self
            .base_command()
            .arg("-O")
            .arg("exit")
            .arg("-o")
            .arg("BatchMode=yes")
            .arg(&self.target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn();
        if let Ok(mut child) = child {
            if !child_exited_by(&mut child, Instant::now() + PROCESS_TERMINATE_GRACE) {
                terminate_child(child);
            }
        }
    }
}

pub(super) fn apply_managed_ssh_options(
    command: &mut Command,
    options: Option<&ManagedSshOptions>,
) {
    let Some(options) = options else {
        return;
    };

    command
        .arg("-F")
        .arg(&options.config_path)
        .arg("-S")
        .arg(&options.control_path)
        .arg("-o")
        .arg("ControlMaster=auto")
        .arg("-o")
        .arg("ControlPersist=yes");
}

impl InstallSource {
    fn persistent(path: PathBuf) -> Self {
        Self {
            path,
            temporary_dir: None,
        }
    }

    pub(super) fn temporary(path: PathBuf, temporary_dir: PathBuf) -> Self {
        Self {
            path,
            temporary_dir: Some(temporary_dir),
        }
    }

    pub(super) fn cleanup(&self) {
        if let Some(dir) = &self.temporary_dir {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

pub(super) fn find_existing_remote_axis(
    transport: &impl RemoteBootstrapTransport,
) -> io::Result<RemoteAxis> {
    let platform = detect_remote_platform(transport)?;
    let remote_axis = RemoteAxis::for_platform(platform);
    for candidate in remote_binary_candidates(transport, &remote_axis)? {
        if remote_binary_matches(transport, &candidate).unwrap_or(false) {
            return Ok(candidate);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!(
            "matching remote axis {} is not already installed",
            current_version()
        ),
    ))
}

pub(super) fn prepare_remote_axis(
    transport: &impl RemoteBootstrapTransport,
    session_name: &str,
    live_handoff_enabled: bool,
) -> io::Result<PreparedRemoteAxis> {
    let platform = detect_remote_platform(transport)?;
    let remote_axis = RemoteAxis::for_platform(platform);
    let override_binary = remote_binary_override_path()?;
    let remote_binary_candidates = remote_binary_candidates(transport, &remote_axis)?;

    if override_binary.is_none() {
        for candidate in &remote_binary_candidates {
            if remote_binary_compatible(transport, candidate).unwrap_or(false) {
                return Ok(PreparedRemoteAxis {
                    remote_axis: candidate.clone(),
                    installed_or_replaced: false,
                    stop_after_install_approved: false,
                });
            }
        }
        if remote_binary_compatible(transport, &remote_axis)? {
            return Ok(PreparedRemoteAxis {
                remote_axis,
                installed_or_replaced: false,
                stop_after_install_approved: false,
            });
        }
    }

    let mut stop_after_install_approved = false;
    if let Some(status_probe_axis) = remote_binary_candidates.first().or_else(|| {
        remote_binary_exists(transport, &remote_axis)
            .ok()
            .and_then(|exists| exists.then_some(&remote_axis))
    }) {
        stop_after_install_approved = confirm_remote_install_with_running_server(
            transport,
            status_probe_axis,
            session_name,
            live_handoff_enabled,
        )?;
    }
    confirm_remote_install(
        transport.target(),
        &remote_axis,
        &install_source_description(&remote_axis.platform, override_binary.as_deref()),
    )?;
    let source = resolve_install_source(&remote_axis.platform, override_binary)?;
    let install_result = transport.install_axis(&remote_axis, &source.path);
    source.cleanup();
    install_result?;

    if !remote_binary_matches(transport, &remote_axis)? {
        return Err(io::Error::other(format!(
            "installed remote axis at {}, but it did not report version {}",
            remote_axis.shell_path,
            current_version()
        )));
    }
    warn_if_remote_bin_not_on_path(transport)?;

    Ok(PreparedRemoteAxis {
        remote_axis,
        installed_or_replaced: true,
        stop_after_install_approved,
    })
}

pub(super) fn detect_remote_platform(
    ssh: &impl RemoteBootstrapTransport,
) -> io::Result<RemotePlatform> {
    let output = ssh.sh_output("uname -s\nuname -m\n")?;
    if !output.status.success() {
        return Err(command_failed("remote platform detection failed", &output));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut lines = stdout.lines();
    let os = lines.next().unwrap_or_default();
    let arch = lines.next().unwrap_or_default();
    RemotePlatform::from_uname(os, arch).ok_or_else(|| {
        io::Error::other(format!(
            "unsupported remote platform: {} {}",
            os.trim(),
            arch.trim()
        ))
    })
}

pub(super) fn remote_binary_candidates(
    ssh: &impl RemoteBootstrapTransport,
    remote_axis: &RemoteAxis,
) -> io::Result<Vec<RemoteAxis>> {
    let mut candidates = Vec::new();

    if let Some(path_candidate) = remote_binary_on_path_any(ssh, remote_axis)? {
        push_if_new_remote_binary_candidate(&mut candidates, path_candidate);
    }

    let output = ssh.sh_output(&known_remote_binary_candidate_script(&remote_axis.platform))?;
    if !output.status.success() {
        return Err(command_failed("remote binary discovery failed", &output));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    for candidate in remote_axiss_from_path_discovery(remote_axis, &stdout) {
        push_if_new_remote_binary_candidate(&mut candidates, candidate);
    }

    Ok(candidates)
}

pub(super) fn push_if_new_remote_binary_candidate(
    candidates: &mut Vec<RemoteAxis>,
    candidate: RemoteAxis,
) {
    if !candidates
        .iter()
        .any(|existing| existing.shell_path == candidate.shell_path)
    {
        candidates.push(candidate);
    }
}

pub(super) fn known_remote_binary_candidate_script(platform: &RemotePlatform) -> String {
    let mut script = String::from(
        r#"home=${HOME:-}
user=${USER:-}
version="#,
    );
    script.push_str(&shell_quote(&current_version()));
    script.push_str(
        r#"
emit() {
    path=$1
    if [ -n "$path" ] && [ -x "$path" ]; then
        printf '%s\n' "$path"
    fi
}
if [ -n "$home" ]; then
    emit "$home/.local/bin/axis"
fi
"#,
    );
    if platform.os == "macos" {
        script.push_str(
            r#"    emit "/opt/homebrew/bin/axis"
    emit "/usr/local/bin/axis"
"#,
        );
    } else if platform.os == "linux" {
        script.push_str(
            r#"    emit "/home/linuxbrew/.linuxbrew/bin/axis"
"#,
        );
    }
    script.push_str(
        r#"if [ -n "$home" ]; then
    emit "$home/.local/share/mise/installs/axis/$version/bin/axis"
    emit "$home/.local/share/mise/installs/github-ogulcancelik-axis/$version/axis"
    emit "$home/.nix-profile/bin/axis"
fi
if [ -n "$user" ]; then
    emit "/etc/profiles/per-user/$user/bin/axis"
fi
emit "/nix/var/nix/profiles/default/bin/axis"
emit "/run/current-system/sw/bin/axis"
"#,
    );

    script
}

pub(super) fn remote_binary_on_path_any(
    ssh: &impl RemoteBootstrapTransport,
    remote_axis: &RemoteAxis,
) -> io::Result<Option<RemoteAxis>> {
    let output = ssh.user_shell_output("command -v axis")?;
    if !output.status.success() {
        return Ok(None);
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    Ok(remote_axis_from_path_discovery(remote_axis, &stdout))
}

pub(super) fn remote_axiss_from_path_discovery(
    remote_axis: &RemoteAxis,
    stdout: &str,
) -> Vec<RemoteAxis> {
    stdout
        .lines()
        .filter_map(|path| remote_axis_from_path(remote_axis, path))
        .collect()
}

pub(super) fn remote_axis_from_path_discovery(
    remote_axis: &RemoteAxis,
    stdout: &str,
) -> Option<RemoteAxis> {
    stdout
        .lines()
        .find_map(|path| remote_axis_from_path(remote_axis, path))
}

pub(super) fn remote_axis_from_path(remote_axis: &RemoteAxis, path: &str) -> Option<RemoteAxis> {
    let path = path.trim();
    if !path.starts_with('/') {
        return None;
    }
    if is_mise_shim_path(path) {
        return None;
    }
    Some(remote_axis.clone().with_shell_path(shell_quote(path)))
}

pub(super) fn is_mise_shim_path(path: &str) -> bool {
    path.ends_with("/mise/shims/axis")
}

fn remote_binary_identity(
    ssh: &impl RemoteBootstrapTransport,
    remote_axis: &RemoteAxis,
) -> io::Result<Option<(String, u32)>> {
    let command = format!(
        "test -x {0} && {0} --version && {0} status client --json",
        remote_axis.shell_path
    );
    let output = ssh.sh_output(&command)?;
    if !output.status.success() {
        return Ok(None);
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut lines = stdout.lines();
    let version = lines.next().unwrap_or_default().trim();
    let status = lines.next().unwrap_or_default();
    Ok(parse_client_status_json(status)
        .filter(|_| ssh.host_status(remote_axis).is_ok())
        .map(|status| (version.to_string(), status.protocol)))
}

fn remote_binary_compatible(
    ssh: &impl RemoteBootstrapTransport,
    remote_axis: &RemoteAxis,
) -> io::Result<bool> {
    Ok(remote_binary_identity(ssh, remote_axis)?
        .is_some_and(|(_, protocol)| protocol == CURRENT_PROTOCOL))
}

pub(super) fn remote_binary_matches(
    ssh: &impl RemoteBootstrapTransport,
    remote_axis: &RemoteAxis,
) -> io::Result<bool> {
    Ok(
        remote_binary_identity(ssh, remote_axis)?.is_some_and(|(version, protocol)| {
            version == format!("axis {}", current_version()) && protocol == CURRENT_PROTOCOL
        }),
    )
}

pub(super) fn remote_binary_exists(
    ssh: &impl RemoteBootstrapTransport,
    remote_axis: &RemoteAxis,
) -> io::Result<bool> {
    let command = format!("test -x {}", remote_axis.shell_path);
    Ok(ssh.sh_output(&command)?.status.success())
}

pub(super) fn remote_binary_override_path() -> io::Result<Option<PathBuf>> {
    let Some(value) = std::env::var_os(REMOTE_BINARY_ENV_VAR) else {
        return Ok(None);
    };
    if value.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{REMOTE_BINARY_ENV_VAR} must not be empty"),
        ));
    }

    let path = PathBuf::from(value);
    let metadata = fs::metadata(&path).map_err(|err| {
        io::Error::new(
            err.kind(),
            format!(
                "failed to inspect {REMOTE_BINARY_ENV_VAR} path {}: {err}",
                path.display()
            ),
        )
    })?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "{REMOTE_BINARY_ENV_VAR} path is not a file: {}",
                path.display()
            ),
        ));
    }

    Ok(Some(path))
}

pub(super) fn install_source_description(
    platform: &RemotePlatform,
    override_binary: Option<&Path>,
) -> String {
    install_source_description_for(
        platform,
        override_binary,
        local_binary_can_seed_remote(platform),
    )
}

pub(super) fn install_source_description_for(
    platform: &RemotePlatform,
    override_binary: Option<&Path>,
    local_binary_can_seed_remote: bool,
) -> String {
    if let Some(path) = override_binary {
        return format!("{REMOTE_BINARY_ENV_VAR} ({})", path.display());
    }

    if local_binary_can_seed_remote {
        "the current local axis binary".to_string()
    } else {
        format!(
            "the {} {} asset for {}",
            current_version(),
            current_channel(),
            platform.asset_key()
        )
    }
}

pub(super) fn resolve_install_source(
    platform: &RemotePlatform,
    override_binary: Option<PathBuf>,
) -> io::Result<InstallSource> {
    if let Some(path) = override_binary {
        return Ok(InstallSource::persistent(path));
    }

    if *platform == RemotePlatform::local() {
        let path = std::env::current_exe()?;
        if !crate::update::is_package_manager_managed_exe_path(&path) {
            return Ok(InstallSource::persistent(path));
        }
    }

    download_release_asset(platform)
}

pub(super) fn local_binary_can_seed_remote(platform: &RemotePlatform) -> bool {
    if *platform != RemotePlatform::local() {
        return false;
    }

    std::env::current_exe()
        .map(|path| !crate::update::is_package_manager_managed_exe_path(&path))
        .unwrap_or(false)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RemoteServerStatus {
    Running {
        version: Option<String>,
        protocol: Option<u32>,
        live_handoff: bool,
        detached_server_daemon: bool,
    },
    NotRunning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RemoteServerRestartReason {
    ProtocolMismatch,
    DaemonDetachMissing,
    BinaryUpdated,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RemoteInstallRunningServerPlan {
    KeepRunning,
    LiveHandoff,
    StopRequired(RemoteServerRestartReason),
}

pub(super) fn ensure_remote_server_ready(
    ssh: &impl RemoteBootstrapTransport,
    remote_axis: &RemoteAxis,
    session_name: &str,
    remote_binary_changed: bool,
    stop_after_install_approved: bool,
    live_handoff_enabled: bool,
) -> io::Result<()> {
    let status = remote_server_status(ssh, remote_axis, session_name)?;
    let RemoteServerStatus::Running {
        version,
        protocol,
        live_handoff,
        detached_server_daemon,
    } = status
    else {
        return Ok(());
    };

    let Some(reason) = remote_server_restart_reason(
        version.as_deref(),
        protocol,
        detached_server_daemon,
        remote_binary_changed,
    ) else {
        return Ok(());
    };

    if live_handoff_enabled && live_handoff {
        match live_handoff_remote_server(ssh, remote_axis, session_name) {
            Ok(()) => {
                require_remote_server_durable(ssh, remote_axis, session_name)?;
                return Ok(());
            }
            Err(err) => {
                eprintln!("remote live handoff failed: {err}");
                eprintln!("falling back to remote server restart.");
            }
        }
    }

    if stop_after_install_approved {
        stop_remote_server(ssh, remote_axis, session_name)?;
        return Ok(());
    }

    if confirm_remote_server_stop(ssh.target(), version.as_deref(), protocol, reason)? {
        stop_remote_server(ssh, remote_axis, session_name)?;
        return Ok(());
    }
    if reason == RemoteServerRestartReason::DaemonDetachMissing {
        return Err(io::Error::other(format!(
            "refusing to attach to remote session {} because its server does not advertise observed durable ownership; rerun from an interactive terminal to approve handoff or restart",
            shell_quote(session_name)
        )));
    }
    Ok(())
}

pub(super) fn remote_server_restart_reason(
    _version: Option<&str>,
    protocol: Option<u32>,
    detached_server_daemon: bool,
    remote_binary_changed: bool,
) -> Option<RemoteServerRestartReason> {
    if protocol != Some(CURRENT_PROTOCOL) {
        return Some(RemoteServerRestartReason::ProtocolMismatch);
    }
    if !detached_server_daemon {
        return Some(RemoteServerRestartReason::DaemonDetachMissing);
    }
    if remote_binary_changed {
        return Some(RemoteServerRestartReason::BinaryUpdated);
    }
    None
}

pub(super) fn confirm_remote_install_with_running_server(
    ssh: &impl RemoteBootstrapTransport,
    remote_axis: &RemoteAxis,
    session_name: &str,
    live_handoff_enabled: bool,
) -> io::Result<bool> {
    let target = ssh.target();
    let status = match remote_server_status(ssh, remote_axis, session_name) {
        Ok(status) => status,
        Err(err) => {
            if !io::stdin().is_terminal() {
                return Err(io::Error::other(format!(
                    "could not inspect the running remote axis server on {target} before installing: {err}; run from an interactive terminal to approve updating the remote binary"
                )));
            }
            eprintln!(
                "could not inspect the running remote axis server on {target} before installing: {err}"
            );
            eprint!("continue installing the remote axis binary? [y/N] ");
            io::stderr().flush()?;

            let mut answer = String::new();
            io::stdin().read_line(&mut answer)?;
            let answer = answer.trim().to_ascii_lowercase();
            if answer != "y" && answer != "yes" {
                return Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "remote axis install cancelled",
                ));
            }
            return Ok(false);
        }
    };
    let RemoteServerStatus::Running {
        version,
        protocol,
        live_handoff,
        detached_server_daemon,
    } = &status
    else {
        return Ok(false);
    };
    let plan = remote_install_running_server_plan(
        version.as_deref(),
        *protocol,
        *detached_server_daemon,
        true,
        *live_handoff,
        live_handoff_enabled,
    );

    if plan == RemoteInstallRunningServerPlan::KeepRunning {
        if io::stdin().is_terminal() {
            eprintln!("remote axis server on {target} is already compatible:");
            eprintln!("  server: v{}", version_label(version.as_deref()));
            eprintln!(
                "Axis will install {} without stopping the running remote server.",
                current_version()
            );
        }
        return Ok(false);
    }

    if !io::stdin().is_terminal() {
        match plan {
            RemoteInstallRunningServerPlan::LiveHandoff => return Ok(false),
            RemoteInstallRunningServerPlan::StopRequired(_) => {
                return Err(io::Error::other(format!(
                    "remote axis server on {target} is running v{}; run from an interactive terminal to approve stopping it for the update",
                    version_label(version.as_deref())
                )));
            }
            RemoteInstallRunningServerPlan::KeepRunning => return Ok(false),
        }
    }

    if plan == RemoteInstallRunningServerPlan::LiveHandoff {
        eprintln!("remote axis server on {target} is currently running:");
        eprintln!("  server: v{}", version_label(version.as_deref()));
        eprintln!(
            "Axis will install {} and hand off live pane processes to the prepared server.",
            current_version()
        );
        return Ok(false);
    }

    eprintln!("remote axis server on {target} is currently running:");
    eprintln!("  server: v{}", version_label(version.as_deref()));
    eprintln!(
        "To complete the remote update, Axis must stop the running remote server after installing."
    );
    eprintln!("This stops active remote pane processes, including shells, dev servers, and tests.");
    eprintln!();
    eprint!(
        "Install {} and stop the remote server now? [y/N] ",
        current_version()
    );
    io::stderr().flush()?;

    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    let answer = answer.trim().to_ascii_lowercase();
    if answer != "y" && answer != "yes" {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "remote axis install cancelled",
        ));
    }

    Ok(true)
}

pub(super) fn remote_install_running_server_plan(
    version: Option<&str>,
    protocol: Option<u32>,
    detached_server_daemon: bool,
    remote_binary_changed: bool,
    live_handoff: bool,
    live_handoff_enabled: bool,
) -> RemoteInstallRunningServerPlan {
    let Some(reason) = remote_server_restart_reason(
        version,
        protocol,
        detached_server_daemon,
        remote_binary_changed,
    ) else {
        return RemoteInstallRunningServerPlan::KeepRunning;
    };

    if live_handoff_enabled && live_handoff {
        return RemoteInstallRunningServerPlan::LiveHandoff;
    }

    RemoteInstallRunningServerPlan::StopRequired(reason)
}

pub(super) fn remote_server_status(
    ssh: &impl RemoteBootstrapTransport,
    remote_axis: &RemoteAxis,
    session_name: &str,
) -> io::Result<RemoteServerStatus> {
    let output = ssh.sh_output(&remote_server_status_command(remote_axis, session_name))?;
    if !output.status.success() {
        return Err(command_failed("remote server status failed", &output));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_remote_server_status_json(stdout.trim())
}

fn require_remote_server_durable(
    ssh: &impl RemoteBootstrapTransport,
    remote_axis: &RemoteAxis,
    session_name: &str,
) -> io::Result<()> {
    match remote_server_status(ssh, remote_axis, session_name)? {
        RemoteServerStatus::Running {
            detached_server_daemon: true,
            ..
        } => Ok(()),
        RemoteServerStatus::Running { .. } => Err(io::Error::other(format!(
            "replacement server for remote session {} did not advertise observed durable ownership",
            shell_quote(session_name)
        ))),
        RemoteServerStatus::NotRunning => Err(io::Error::other(format!(
            "replacement server for remote session {} is not running",
            shell_quote(session_name)
        ))),
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct RemoteClientStatusJson {
    pub(super) protocol: u32,
}

#[derive(Debug, Deserialize)]
pub(super) struct RemoteServerStatusJson {
    running: bool,
    version: Option<String>,
    protocol: Option<u32>,
    capabilities: Option<RemoteServerCapabilitiesJson>,
}

#[derive(Debug, Deserialize)]
pub(super) struct RemoteServerCapabilitiesJson {
    live_handoff: bool,
    #[serde(default)]
    detached_server_daemon: bool,
}

pub(super) fn parse_client_status_json(status: &str) -> Option<RemoteClientStatusJson> {
    serde_json::from_str(status).ok()
}

pub(super) fn parse_remote_server_status_json(status: &str) -> io::Result<RemoteServerStatus> {
    let parsed: RemoteServerStatusJson = serde_json::from_str(status).map_err(|err| {
        io::Error::other(format!(
            "could not parse remote server status JSON from `{status}`: {err}"
        ))
    })?;
    if !parsed.running {
        return Ok(RemoteServerStatus::NotRunning);
    }

    let capabilities = parsed.capabilities;

    Ok(RemoteServerStatus::Running {
        version: parsed.version,
        protocol: parsed.protocol,
        live_handoff: capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.live_handoff),
        detached_server_daemon: capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.detached_server_daemon),
    })
}

pub(super) fn confirm_remote_server_stop(
    target: &str,
    version: Option<&str>,
    _protocol: Option<u32>,
    reason: RemoteServerRestartReason,
) -> io::Result<bool> {
    if !io::stdin().is_terminal() {
        if reason == RemoteServerRestartReason::ProtocolMismatch {
            return Err(io::Error::other(format!(
                "remote axis server on {target} must stop before this client can attach; run from an interactive terminal to approve stopping it"
            )));
        }

        eprintln!(
            "remote axis server on {target} is still running v{}; it will use {} after it restarts.",
            version_label(version),
            current_version()
        );
        return Ok(false);
    }

    eprintln!("remote axis server on {target} is currently running:");
    eprintln!("  server: v{}", version_label(version));
    eprintln!("  prepared binary: {}", current_version());
    eprintln!();

    match reason {
        RemoteServerRestartReason::ProtocolMismatch => {
            eprintln!("the remote server must stop before this client can attach.");
        }
        RemoteServerRestartReason::DaemonDetachMissing => {
            eprintln!(
                "the remote server was started by a axis build that may not survive SSH connection loss. restart it so network drops disconnect only this client."
            );
        }
        RemoteServerRestartReason::BinaryUpdated => {
            eprintln!(
                "the remote axis binary was installed or replaced. restart the remote server so it uses the prepared binary."
            );
        }
    }

    let prompt = if reason == RemoteServerRestartReason::ProtocolMismatch {
        "stop the remote server and continue attaching? [Y/n] "
    } else {
        "restart the remote server now? [y/N] "
    };
    eprint!("{prompt}");
    io::stderr().flush()?;

    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    let answer = answer.trim().to_ascii_lowercase();
    if answer == "y" || answer == "yes" {
        return Ok(true);
    }
    if answer.is_empty() && reason == RemoteServerRestartReason::ProtocolMismatch {
        return Ok(true);
    }
    if reason == RemoteServerRestartReason::ProtocolMismatch {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "remote axis server stop cancelled",
        ));
    }

    Ok(false)
}

pub(super) fn live_handoff_remote_server(
    ssh: &impl RemoteBootstrapTransport,
    remote_axis: &RemoteAxis,
    session_name: &str,
) -> io::Result<()> {
    let output = ssh.sh_output(&remote_live_handoff_command(remote_axis, session_name))?;
    if !output.status.success() {
        return Err(command_failed("remote server live handoff failed", &output));
    }

    eprintln!(
        "handed off the remote axis server on {}; reconnecting to the prepared server.",
        ssh.target()
    );
    Ok(())
}

pub(super) fn stop_remote_server(
    ssh: &impl RemoteBootstrapTransport,
    remote_axis: &RemoteAxis,
    session_name: &str,
) -> io::Result<()> {
    let output = ssh.sh_output(&remote_stop_command(remote_axis, session_name))?;
    if !output.status.success() {
        return Err(command_failed("remote server stop failed", &output));
    }

    wait_for_remote_server_shutdown(ssh, remote_axis, session_name)?;
    eprintln!(
        "stopped the remote axis server on {}; it will restart when the remote client bridge attaches.",
        ssh.target()
    );
    Ok(())
}

pub(super) fn wait_for_remote_server_shutdown(
    ssh: &impl RemoteBootstrapTransport,
    remote_axis: &RemoteAxis,
    session_name: &str,
) -> io::Result<()> {
    let deadline = Instant::now() + REMOTE_SERVER_SHUTDOWN_CONFIRM_TIMEOUT;
    loop {
        if remote_server_status(ssh, remote_axis, session_name)? == RemoteServerStatus::NotRunning {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "shutdown was requested, but the old remote axis server on {target} is still responding after {} seconds",
                    REMOTE_SERVER_SHUTDOWN_CONFIRM_TIMEOUT.as_secs(),
                    target = ssh.target()
                ),
            ));
        }
        thread::sleep(REMOTE_SERVER_SHUTDOWN_POLL_INTERVAL);
    }
}

pub(super) fn version_label(version: Option<&str>) -> &str {
    version.unwrap_or("unknown")
}

pub(super) fn warn_if_remote_bin_not_on_path(
    ssh: &impl RemoteBootstrapTransport,
) -> io::Result<()> {
    let output = ssh.user_shell_output("command -v axis")?;
    if output.status.success()
        && remote_shell_resolves_managed_install(&String::from_utf8_lossy(&output.stdout))
    {
        return Ok(());
    }

    eprintln!(
        "axis: installed remote binary to ~/.local/bin/axis, but the remote shell does not resolve `axis` to that path"
    );
    Ok(())
}

pub(super) fn remote_shell_resolves_managed_install(stdout: &str) -> bool {
    stdout
        .lines()
        .next()
        .map(str::trim)
        .is_some_and(|path| path.ends_with("/.local/bin/axis"))
}

pub(super) fn download_release_asset(platform: &RemotePlatform) -> io::Result<InstallSource> {
    let asset_key = platform.asset_key();
    let asset = remote_release_asset(&asset_key)?;

    let dir = private_download_dir(&asset_key)?;
    let path = dir.join("axis.tmp");
    let status = Command::new("curl")
        .args(["-sfL", "--max-time", "120", "-o"])
        .arg(&path)
        .arg(&asset.url)
        .status()
        .map_err(|err| io::Error::new(err.kind(), format!("download failed: {err}")))?;
    if !status.success() {
        let _ = fs::remove_dir_all(&dir);
        return Err(io::Error::other("download failed"));
    }
    if let Some(expected) = &asset.sha256 {
        if let Err(err) = crate::checksum::verify_sha256(&path, expected) {
            let _ = fs::remove_dir_all(&dir);
            return Err(io::Error::new(
                err.kind(),
                format!("downloaded remote asset checksum verification failed: {err}"),
            ));
        }
    }

    Ok(InstallSource::temporary(path, dir))
}

pub(super) fn fetch_remote_manifest(url: &str) -> io::Result<Vec<u8>> {
    let output = Command::new("curl")
        .args([
            "-sfL",
            "--retry",
            "3",
            "--connect-timeout",
            "10",
            "--max-time",
            "20",
            url,
        ])
        .output()
        .map_err(|err| io::Error::new(err.kind(), format!("curl failed: {err}")))?;
    if !output.status.success() {
        return Err(command_failed("failed to fetch update manifest", &output));
    }
    Ok(output.stdout)
}

pub(super) fn remote_asset_info(asset: &RemoteAssetRef) -> RemoteReleaseAsset {
    RemoteReleaseAsset {
        url: asset.url().to_string(),
        sha256: asset.sha256().map(str::to_string),
    }
}

pub(super) fn preview_assets_for_build<'a>(
    manifest: &'a RemotePreviewManifest,
    build_id: &str,
) -> io::Result<(u32, &'a BTreeMap<String, RemoteAssetRef>)> {
    if manifest.build_id == build_id {
        return Ok((manifest.protocol, &manifest.assets));
    }
    let build = manifest.builds.get(build_id).ok_or_else(|| {
        io::Error::other(format!(
            "preview manifest no longer includes build {build_id}; run `axis update` locally or set {REMOTE_BINARY_ENV_VAR}=target/release/axis"
        ))
    })?;
    Ok((build.protocol, &build.assets))
}

pub(super) fn remote_release_asset(asset_key: &str) -> io::Result<RemoteReleaseAsset> {
    if crate::build_info::is_preview() {
        let build_id = crate::build_info::build_id().ok_or_else(|| {
            io::Error::other("preview client has no build id; set AXIS_REMOTE_BINARY or install Axis on the remote manually")
        })?;
        let manifest_bytes = fetch_remote_manifest(PREVIEW_UPDATE_MANIFEST_URL)?;
        let manifest: RemotePreviewManifest =
            serde_json::from_slice(&manifest_bytes).map_err(|err| {
                io::Error::other(format!("failed to parse preview manifest JSON: {err}"))
            })?;
        let (protocol, assets) = preview_assets_for_build(&manifest, build_id)?;
        if protocol != CURRENT_PROTOCOL {
            return Err(io::Error::other(format!(
                "preview manifest has build {build_id} protocol {protocol}, but this client needs protocol {CURRENT_PROTOCOL}; set {REMOTE_BINARY_ENV_VAR}=target/release/axis or install a matching Axis on the remote host manually"
            )));
        }
        return assets.get(asset_key).map(remote_asset_info).ok_or_else(|| {
            io::Error::other(format!(
                "no {asset_key} binary in the preview manifest for build {build_id}"
            ))
        });
    }

    let current_version = current_version();
    let manifest_bytes = fetch_remote_manifest(STABLE_UPDATE_MANIFEST_URL)?;
    let manifest: RemoteUpdateManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|err| io::Error::other(format!("failed to parse update manifest JSON: {err}")))?;
    let release = manifest.release_for_version(&current_version).ok_or_else(|| {
        io::Error::other(format!(
            "release manifest does not include axis {current_version}; build axis for {} or install it there manually",
            asset_key
        ))
    })?;
    if let Some(protocol) = release.protocol {
        if protocol != CURRENT_PROTOCOL {
            return Err(io::Error::other(format!(
                "release manifest has axis {current_version} protocol {protocol}, but this client needs protocol {CURRENT_PROTOCOL}; set {REMOTE_BINARY_ENV_VAR}=target/release/axis or install a matching axis on the remote host manually"
            )));
        }
    }
    release
        .assets
        .get(asset_key)
        .map(remote_asset_info)
        .ok_or_else(|| {
            io::Error::other(format!(
                "no {asset_key} binary in the release manifest for axis {current_version}"
            ))
        })
}

pub(super) fn private_download_dir(asset_key: &str) -> io::Result<PathBuf> {
    let base = std::env::temp_dir();
    for attempt in 0..100 {
        let dir = base.join(format!(
            "axis-remote-{}-{}-{attempt}",
            std::process::id(),
            asset_key
        ));
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "failed to create private axis remote download directory",
    ))
}

pub(super) fn confirm_remote_install(
    target: &str,
    remote_axis: &RemoteAxis,
    source_description: &str,
) -> io::Result<()> {
    if !io::stdin().is_terminal() {
        return Err(io::Error::other(format!(
            "matching remote axis {} is not installed at {}; run from an interactive terminal to approve installation",
            current_version(),
            remote_axis.shell_path
        )));
    }

    eprintln!(
        "matching axis {} is not installed on {target} for {}.",
        current_version(),
        remote_axis.platform.asset_key()
    );
    eprint!(
        "Install {} to {}? [Y/n] ",
        source_description, remote_axis.shell_path
    );
    io::stderr().flush()?;

    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    let answer = answer.trim().to_ascii_lowercase();
    if answer == "n" || answer == "no" {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "remote axis installation cancelled",
        ));
    }

    Ok(())
}

#[cfg(test)]
pub(super) fn remote_bridge_command(remote_axis: &RemoteAxis, session_name: &str) -> String {
    bridge_command(&remote_axis.shell_path, session_name, false)
}

pub(super) fn remote_session_command(remote_axis: &RemoteAxis, session_name: &str) -> String {
    format!(
        "{} --session {}",
        remote_axis.shell_path,
        shell_quote(session_name)
    )
}

pub(super) fn remote_server_status_command(remote_axis: &RemoteAxis, session_name: &str) -> String {
    format!(
        "{} status server --json",
        remote_session_command(remote_axis, session_name)
    )
}

pub(super) fn remote_stop_command(remote_axis: &RemoteAxis, session_name: &str) -> String {
    format!(
        "{} server stop",
        remote_session_command(remote_axis, session_name)
    )
}

pub(super) fn remote_live_handoff_command(remote_axis: &RemoteAxis, session_name: &str) -> String {
    format!(
        "{} server live-handoff --import-exe {} --expected-protocol {} --expected-version {}",
        remote_session_command(remote_axis, session_name),
        remote_axis.shell_path,
        CURRENT_PROTOCOL,
        current_version()
    )
}

pub(super) fn bridge_command(axis: &str, session_name: &str, require_running: bool) -> String {
    format!(
        "exec {axis} --session {} remote-client-bridge{}",
        shell_quote(session_name),
        if require_running {
            " --require-running"
        } else {
            ""
        }
    )
}

pub(super) fn reattach_command(
    program: &str,
    target: &str,
    session_name: &str,
    keybindings: RemoteKeybindings,
    live_handoff: bool,
) -> String {
    let program = if program.is_empty() { "axis" } else { program };
    let mut command = format!("{} --remote {}", shell_quote(program), shell_quote(target));
    if keybindings != RemoteKeybindings::Local {
        command.push_str(" --remote-keybindings ");
        command.push_str(keybindings.as_str());
    }
    if live_handoff {
        command.push_str(" --handoff");
    }
    command.push_str(" --session ");
    command.push_str(&shell_quote(session_name));
    command
}

pub(super) fn shell_quote(value: &str) -> String {
    if !value.is_empty()
        && value.chars().all(|ch| {
            ch.is_ascii_alphanumeric()
                || matches!(
                    ch,
                    '@' | '%' | '_' | '+' | '=' | ':' | ',' | '.' | '/' | '-'
                )
        })
    {
        return value.to_string();
    }

    format!("'{}'", value.replace('\'', "'\\''"))
}

pub(super) fn command_failed(context: &str, output: &Output) -> io::Error {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stderr = stderr.trim();
    if stderr.is_empty() {
        io::Error::other(format!("{context}: {}", output.status))
    } else {
        io::Error::other(format!("{context}: {stderr}"))
    }
}
