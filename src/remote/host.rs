use super::bridge::{write_managed_ssh_config, BridgeTransport, StdioBridge};
use super::transport::{
    Bridge, BridgeRequest, RemoteTransport, TransportCapabilities, TransportError,
    TransportErrorKind,
};
use super::unix::*;
use std::fs;
use std::io;
use std::os::unix::process::CommandExt as _;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

pub(super) const BOOTSTRAP_PROBE_ARGS: [&str; 4] =
    ["__bootstrap", "probe", "--format", "axis-bootstrap-v1"];
const MAX_BOOTSTRAP_STDOUT: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RemotePlatform {
    pub(super) os: &'static str,
    pub(super) arch: &'static str,
}

impl RemotePlatform {
    fn from_wire(os: &str, arch: &str) -> Option<Self> {
        Some(Self {
            os: match os {
                "TARGET_OS_LINUX" => "linux",
                "TARGET_OS_MACOS" => "macos",
                _ => return None,
            },
            arch: match arch {
                "TARGET_ARCH_X86_64" => "x86_64",
                "TARGET_ARCH_AARCH64" => "aarch64",
                _ => return None,
            },
        })
    }
}

#[derive(Debug, Clone)]
pub(super) struct RemoteAxis {
    pub(super) shell_path: String,
}

impl RemoteAxis {
    pub(super) fn fixed() -> Self {
        Self {
            shell_path: fixed_remote_launcher().to_string(),
        }
    }
}

pub(super) fn fixed_remote_launcher() -> &'static str {
    remote_launcher_for_development_mode(crate::config::is_development_mode())
}

pub(super) fn remote_launcher_for_development_mode(development_mode: bool) -> &'static str {
    if development_mode {
        "axis-dev"
    } else {
        "axis"
    }
}

pub(super) struct PreparedRemoteAxis {
    pub(super) remote_axis: RemoteAxis,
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

pub(super) struct NetBirdTransport {
    pub(super) target: String,
    #[cfg(test)]
    pub(super) program: PathBuf,
}

pub(super) trait RemoteBootstrapTransport {
    fn run_bootstrap(
        &self,
        session: &str,
        args: &[&str],
        payload: Option<&crate::update::RemoteBootstrapPayload>,
    ) -> io::Result<Output>;
}

impl NetBirdTransport {
    pub(super) fn new(target: String) -> Self {
        Self {
            target,
            #[cfg(test)]
            program: PathBuf::from("netbird"),
        }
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
}

pub(super) fn run_bootstrap_command(
    mut command: Command,
    session: &str,
    args: &[&str],
    payload: Option<&crate::update::RemoteBootstrapPayload>,
) -> io::Result<Output> {
    crate::session::validate_name(session).map_err(io::Error::other)?;
    command
        .arg("env")
        .arg(format!("{}={session}", crate::session::SESSION_ENV_VAR))
        .arg(fixed_remote_launcher())
        .args(args);
    if let Some(payload) = payload {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        payload.write_framed(&mut child.stdin.take().ok_or_else(|| {
            io::Error::new(io::ErrorKind::BrokenPipe, "bootstrap stdin missing")
        })?)?;
        child.wait_with_output()
    } else {
        command.stdin(Stdio::null()).output()
    }
}

impl RemoteBootstrapTransport for OpenSshTransport {
    fn run_bootstrap(
        &self,
        session: &str,
        args: &[&str],
        payload: Option<&crate::update::RemoteBootstrapPayload>,
    ) -> io::Result<Output> {
        run_bootstrap_command(self.command(), session, args, payload)
    }
}

impl RemoteBootstrapTransport for NetBirdTransport {
    fn run_bootstrap(
        &self,
        session: &str,
        args: &[&str],
        payload: Option<&crate::update::RemoteBootstrapPayload>,
    ) -> io::Result<Output> {
        run_bootstrap_command(self.command(), session, args, payload)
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

    fn open_bridge(&self, request: BridgeRequest) -> Result<Box<dyn Bridge>, TransportError> {
        StdioBridge::start(
            BridgeTransport::OpenSsh {
                target: self.target.clone(),
                options: self.options().cloned(),
                #[cfg(test)]
                program: PathBuf::from("ssh"),
            },
            request.axis,
            request.local_socket,
            request.session,
        )
        .map(|bridge| Box::new(bridge) as Box<dyn Bridge>)
        .map_err(|err| TransportError::new(TransportErrorKind::Unavailable, err.to_string()))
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
        )
        .map(|bridge| Box::new(bridge) as Box<dyn Bridge>)
        .map_err(|err| TransportError::new(TransportErrorKind::Unavailable, err.to_string()))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct BootstrapProbe {
    pub(super) platform: RemotePlatform,
    pub(super) ready: bool,
}

pub(super) fn parse_bootstrap_output(output: &Output) -> io::Result<BootstrapProbe> {
    if output.stdout.len() > MAX_BOOTSTRAP_STDOUT {
        return Err(io::Error::other(
            "remote bootstrap stdout exceeds 4096 bytes",
        ));
    }
    let text = std::str::from_utf8(&output.stdout)
        .map_err(|_| io::Error::other("remote bootstrap stdout is not UTF-8"))?;
    let mut platform = None;
    let mut terminal = None;
    for line in text.lines() {
        let words = line.split_ascii_whitespace().collect::<Vec<_>>();
        match words.as_slice() {
            ["AXIS_BOOTSTRAP/1", "TARGET", os, arch] if platform.is_none() => {
                platform = RemotePlatform::from_wire(os, arch);
                if platform.is_none() {
                    return Err(io::Error::other(
                        "remote bootstrap reported an invalid target",
                    ));
                }
            }
            ["AXIS_BOOTSTRAP/1", "STATE", state]
                if matches!(
                    *state,
                    "PROBE_TARGET"
                        | "OFFER_SIGNED_MANIFEST"
                        | "TRANSFER_ARTIFACT"
                        | "VERIFY"
                        | "ATOMIC_INSTALL"
                        | "START_LINK_SERVER"
                ) => {}
            ["AXIS_BOOTSTRAP/1", "READY", "1", "0"] if terminal.is_none() => terminal = Some(true),
            ["AXIS_BOOTSTRAP/1", "ERROR", name]
                if terminal.is_none()
                    && matches!(
                        *name,
                        "INVALID_TARGET"
                            | "BAD_FRAMING"
                            | "BAD_MANIFEST"
                            | "BAD_SIGNATURE"
                            | "TARGET_MISMATCH"
                            | "ROLLBACK_REJECTED"
                            | "DIGEST_MISMATCH"
                            | "INSTALL_FAILED"
                            | "START_FAILED"
                    ) =>
            {
                terminal = Some(false)
            }
            _ => return Err(io::Error::other("remote bootstrap emitted invalid output")),
        }
    }
    Ok(BootstrapProbe {
        platform: platform.ok_or_else(|| io::Error::other("remote bootstrap omitted target"))?,
        ready: terminal
            .ok_or_else(|| io::Error::other("remote bootstrap omitted terminal status"))?,
    })
}

pub(super) fn find_existing_remote_axis(
    transport: &impl RemoteBootstrapTransport,
    session: &str,
) -> io::Result<RemoteAxis> {
    let output = transport.run_bootstrap(session, &BOOTSTRAP_PROBE_ARGS, None)?;
    let probe = parse_bootstrap_output(&output)?;
    if output.status.success() && probe.ready {
        Ok(RemoteAxis::fixed())
    } else {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            "compatible remote Axis bootstrap launcher is not ready",
        ))
    }
}

pub(super) fn prepare_remote_axis(
    transport: &impl RemoteBootstrapTransport,
    session: &str,
) -> io::Result<PreparedRemoteAxis> {
    let probe_output = transport.run_bootstrap(session, &BOOTSTRAP_PROBE_ARGS, None)?;
    let probe = parse_bootstrap_output(&probe_output).map_err(|error| {
        if probe_output.status.code() == Some(127) {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "finite signed remote bootstrap requires a preinstalled audited `axis` launcher; first-install packaging is not available",
            )
        } else {
            error
        }
    })?;
    if probe_output.status.success() && probe.ready {
        return Ok(PreparedRemoteAxis {
            remote_axis: RemoteAxis::fixed(),
        });
    }

    let payload =
        crate::update::prepare_remote_bootstrap_payload(probe.platform.os, probe.platform.arch)
            .map_err(io::Error::other)?;
    let args = [
        "__bootstrap",
        "install",
        "--target-os",
        payload.target_os,
        "--target-arch",
        payload.target_arch,
        "--channel",
        payload.channel,
    ];
    let output = transport.run_bootstrap(session, &args, Some(&payload))?;
    let result = parse_bootstrap_output(&output)?;
    if output.status.success() && result.ready && result.platform == probe.platform {
        Ok(PreparedRemoteAxis {
            remote_axis: RemoteAxis::fixed(),
        })
    } else {
        Err(command_failed(
            "finite signed remote bootstrap failed",
            &output,
        ))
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
    signal_process_group(&child, libc::SIGKILL);
    let _ = child.wait();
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

#[cfg(test)]
pub(super) fn remote_bridge_command(remote_axis: &RemoteAxis, session_name: &str) -> String {
    bridge_command(&remote_axis.shell_path, session_name)
}

pub(super) fn bridge_command(axis: &str, session_name: &str) -> String {
    format!(
        "exec {axis} --session {} remote-client-bridge",
        shell_quote(session_name)
    )
}

pub(super) fn reattach_command(
    target: &str,
    session_name: &str,
    keybindings: RemoteKeybindings,
    live_handoff: bool,
) -> String {
    let mut command = format!(
        "{} --remote {}",
        fixed_remote_launcher(),
        shell_quote(target)
    );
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
