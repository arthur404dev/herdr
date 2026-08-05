//! Remote thin-client launcher over SSH command stdio.

use std::collections::BTreeMap;
use std::io;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

use super::transport::{Bridge, BridgeRequest, RemoteTransport};
use std::thread;
use std::time::Duration;

pub(super) const BRIDGE_ACCEPT_POLL: Duration = Duration::from_millis(50);
pub(super) const BRIDGE_TERMINATE_GRACE: Duration = Duration::from_millis(250);
pub(super) const BRIDGE_SOCKET_PERMISSION_MODE: u32 = 0o600;
pub(super) const SSH_CONTROL_SOCKET_NAME: &str = "ctl";
pub(crate) const REATTACH_COMMAND_ENV_VAR: &str = "AXIS_REATTACH_COMMAND";

pub(crate) const REMOTE_KEYBINDINGS_ENV_VAR: &str = "AXIS_REMOTE_KEYBINDINGS";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemoteKeybindings {
    Local,
    Server,
}

impl RemoteKeybindings {
    fn parse(value: &str) -> Result<Self, String> {
        match value {
            "local" => Ok(Self::Local),
            "server" => Ok(Self::Server),
            _ => Err("--remote-keybindings must be 'local' or 'server'".to_string()),
        }
    }

    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Server => "server",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RemoteLaunch {
    pub(crate) target: String,
    pub(crate) keybindings: RemoteKeybindings,
    pub(crate) live_handoff: bool,
    pub(crate) no_port_map_loopback: bool,
}

pub(crate) fn extract_remote_args(
    args: &[String],
) -> Result<(Vec<String>, Option<RemoteLaunch>), String> {
    let mut cleaned = Vec::with_capacity(args.len());
    if let Some(program) = args.first() {
        cleaned.push(program.clone());
    }

    let mut remote_target = None;
    let mut keybindings = RemoteKeybindings::Local;
    let mut keybindings_seen = false;
    let mut live_handoff = false;
    let mut no_port_map_loopback = false;
    let mut index = 1;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--" {
            cleaned.extend_from_slice(&args[index..]);
            break;
        }
        if arg == "--no-port-map-loopback" {
            no_port_map_loopback = true;
            index += 1;
            continue;
        }
        if arg == "--handoff" {
            live_handoff = true;
            index += 1;
            continue;
        }
        if arg == "--remote" {
            if remote_target.is_some() {
                return Err("--remote can only be specified once".to_string());
            }
            let Some(value) = args.get(index + 1) else {
                return Err("missing value for --remote".to_string());
            };
            remote_target = Some(validate_remote_target(value)?.to_owned());
            index += 2;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--remote=") {
            if remote_target.is_some() {
                return Err("--remote can only be specified once".to_string());
            }
            remote_target = Some(validate_remote_target(value)?.to_owned());
            index += 1;
            continue;
        }
        if arg == "--remote-keybindings" {
            if keybindings_seen {
                return Err("--remote-keybindings can only be specified once".to_string());
            }
            let Some(value) = args.get(index + 1) else {
                return Err("missing value for --remote-keybindings".to_string());
            };
            keybindings = RemoteKeybindings::parse(value)?;
            keybindings_seen = true;
            index += 2;
            continue;
        }
        if let Some(value) = arg.strip_prefix("--remote-keybindings=") {
            if keybindings_seen {
                return Err("--remote-keybindings can only be specified once".to_string());
            }
            keybindings = RemoteKeybindings::parse(value)?;
            keybindings_seen = true;
            index += 1;
            continue;
        }

        cleaned.push(arg.clone());
        index += 1;
    }

    let remote = remote_target.map(|target| RemoteLaunch {
        target,
        keybindings,
        live_handoff,
        no_port_map_loopback,
    });
    if remote.is_none() && keybindings_seen {
        return Err("--remote-keybindings requires --remote".to_string());
    }
    if remote.is_none() && no_port_map_loopback {
        return Err("--no-port-map-loopback requires --remote".to_string());
    }
    if remote.is_none() && live_handoff {
        cleaned.push("--handoff".to_string());
    }

    Ok((cleaned, remote))
}

fn validate_remote_target(target: &str) -> Result<&str, String> {
    if target.is_empty() {
        return Err("missing value for --remote".to_string());
    }
    if target.starts_with('-') {
        return Err("--remote target must not start with '-'".to_string());
    }
    Ok(target)
}

pub(crate) fn run_remote(remote: RemoteLaunch) -> io::Result<()> {
    let session_name = crate::session::active_name()
        .unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.to_string());
    let local_socket = local_forward_socket_path(&remote.target, &session_name);
    let reattach_command = reattach_command(
        &remote.target,
        &session_name,
        remote.keybindings,
        remote.live_handoff,
    );
    let manage_ssh_config = crate::config::Config::load()
        .config
        .remote
        .manage_ssh_config;
    let connection = crate::control_plane::ConnectionConfig::Remote {
        transport: crate::control_plane::RemoteTransport::Openssh,
        target: remote.target,
        propagate_keybindings: matches!(remote.keybindings, RemoteKeybindings::Local),
        default_session: None,
        keybindings: BTreeMap::new(),
    };
    let transport = select_transport(&connection, manage_ssh_config)?;
    let SelectedTransportKind::OpenSsh(remote_ssh) = &transport.0 else {
        return Err(io::Error::other("--remote requires OpenSSH"));
    };
    let prepared_remote = prepare_remote_axis(remote_ssh, &session_name)?;
    debug_assert!(transport.capabilities().long_lived_bridge);
    let _bridge = transport
        .open_bridge(BridgeRequest {
            axis: prepared_remote.remote_axis.shell_path,
            session: session_name.clone(),
            local_socket: local_socket.clone(),
        })
        .map_err(io::Error::from)?;

    run_client_process(
        &local_socket,
        &reattach_command,
        remote.keybindings,
        Some((
            if remote.no_port_map_loopback {
                "remote-no-port-map-loopback"
            } else {
                "remote"
            },
            &session_name,
        )),
    )
}

pub(crate) struct PreparedNamedConnection {
    pub(crate) socket: PathBuf,
    _bridge: Box<dyn Bridge>,
}

pub(crate) fn prepare_named_connection(
    connection: &crate::control_plane::ConnectionConfig,
    session_name: &str,
    manage_ssh_config: bool,
) -> io::Result<PreparedNamedConnection> {
    crate::session::parse_target_name(session_name)
        .map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, message))?;
    let target = match connection {
        crate::control_plane::ConnectionConfig::Remote { target, .. } => target,
        crate::control_plane::ConnectionConfig::Local { .. } => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "local connection has no remote transport",
            ));
        }
    };
    let local_socket = local_forward_socket_path(target, session_name);
    let transport = select_transport(connection, manage_ssh_config)?;
    let helper_axis = match &transport.0 {
        SelectedTransportKind::OpenSsh(ssh) => {
            prepare_remote_axis(ssh, session_name)?
                .remote_axis
                .shell_path
        }
        SelectedTransportKind::NetBird(netbird) => {
            prepare_remote_axis(netbird, session_name)?
                .remote_axis
                .shell_path
        }
    };
    let bridge = transport
        .open_bridge(BridgeRequest {
            axis: helper_axis,
            session: session_name.into(),
            local_socket: local_socket.clone(),
        })
        .map_err(io::Error::from)?;
    Ok(PreparedNamedConnection {
        socket: local_socket,
        _bridge: bridge,
    })
}

pub(crate) fn prepare_existing_named_connection(
    connection: &crate::control_plane::ConnectionConfig,
    session_name: &str,
    manage_ssh_config: bool,
) -> io::Result<PreparedNamedConnection> {
    crate::session::parse_target_name(session_name)
        .map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, message))?;
    let target = match connection {
        crate::control_plane::ConnectionConfig::Remote { target, .. } => target,
        crate::control_plane::ConnectionConfig::Local { .. } => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "local connection has no remote transport",
            ))
        }
    };
    let local_socket = local_forward_socket_path(target, session_name);
    let transport = select_transport(connection, manage_ssh_config)?;
    let remote_axis = match &transport.0 {
        SelectedTransportKind::OpenSsh(ssh) => find_existing_remote_axis(ssh, session_name)?,
        SelectedTransportKind::NetBird(netbird) => {
            find_existing_remote_axis(netbird, session_name)?
        }
    };
    let bridge = transport
        .open_bridge(BridgeRequest {
            axis: remote_axis.shell_path,
            session: session_name.into(),
            local_socket: local_socket.clone(),
        })
        .map_err(io::Error::from)?;
    Ok(PreparedNamedConnection {
        socket: local_socket,
        _bridge: bridge,
    })
}

pub(crate) fn run_remote_client_bridge(args: &[String]) -> io::Result<()> {
    if !args.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "usage: axis remote-client-bridge",
        ));
    }

    eprintln!("axis-link-remote-client-bridge stage=endpoint_connect_start");
    let socket_path = crate::protocol::axis_link_v1::carrier::canonical_endpoint_path();
    let stream = UnixStream::connect(&socket_path).map_err(|error| {
        eprintln!(
            "axis-link-remote-client-bridge stage=endpoint_connect_failure error_kind={:?}",
            error.kind()
        );
        io::Error::new(error.kind(), "remote Axis client socket connect failed")
    })?;
    eprintln!("axis-link-remote-client-bridge stage=endpoint_connect_success");

    let mut stdout = io::stdout().lock();
    let mut socket_to_stdout = stream.try_clone()?;
    let mut stdin_to_socket = stream;

    let _upload = thread::spawn(move || {
        let mut stdin = io::stdin();
        let _ = remote_bridge_pump("upload", &mut stdin, &mut stdin_to_socket);
        let _ = stdin_to_socket.shutdown(std::net::Shutdown::Write);
    });

    remote_bridge_pump("download", &mut socket_to_stdout, &mut stdout).map(|_| ())
}

fn remote_bridge_pump(
    direction: &str,
    source: &mut impl io::Read,
    destination: &mut impl io::Write,
) -> io::Result<u64> {
    eprintln!("axis-link-remote-client-bridge stage={direction}_pump_start");
    match crate::protocol::axis_link_v1::carrier::bridge_unchanged(source, destination) {
        Ok(bytes) => {
            eprintln!("axis-link-remote-client-bridge stage={direction}_pump_end bytes={bytes}");
            Ok(bytes)
        }
        Err(error) => {
            eprintln!(
                "axis-link-remote-client-bridge stage={direction}_pump_end error_kind={:?}",
                error.kind()
            );
            Err(error)
        }
    }
}

use super::bridge::*;
use super::host::*;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::process::{ExitStatus, Output};

    fn output(code: i32, stdout: &str) -> Output {
        use std::os::unix::process::ExitStatusExt;
        Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: stdout.as_bytes().to_vec(),
            stderr: Vec::new(),
        }
    }

    #[test]
    fn bootstrap_output_grammar_is_closed() {
        let valid = output(
            0,
            "AXIS_BOOTSTRAP/1 TARGET TARGET_OS_LINUX TARGET_ARCH_X86_64\nAXIS_BOOTSTRAP/1 STATE PROBE_TARGET\nAXIS_BOOTSTRAP/1 READY 1 0\n",
        );
        let parsed = parse_bootstrap_output(&valid).unwrap();
        assert!(parsed.ready);
        assert_eq!(parsed.platform.os, "linux");
        for invalid in [
            "AXIS_BOOTSTRAP/1 READY 1 0\n",
            "AXIS_BOOTSTRAP/1 TARGET TARGET_OS_LINUX TARGET_ARCH_X86_64\nnoise\nAXIS_BOOTSTRAP/1 READY 1 0\n",
            "AXIS_BOOTSTRAP/1 TARGET linux TARGET_ARCH_X86_64\nAXIS_BOOTSTRAP/1 ERROR START_FAILED\n",
        ] {
            assert!(parse_bootstrap_output(&output(1, invalid)).is_err());
        }
    }

    #[test]
    fn bootstrap_argv_is_fixed_and_has_no_shell_or_path_authority() {
        let ssh = OpenSshTransport {
            target: "peer".into(),
            managed_config: None,
            program: PathBuf::from("ssh"),
        };
        let mut command = ssh.command();
        command
            .arg(fixed_remote_launcher())
            .args(BOOTSTRAP_PROBE_ARGS);
        assert_eq!(
            command
                .get_args()
                .map(|v| v.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            vec![
                "-T",
                "peer",
                "axis-dev",
                "__bootstrap",
                "probe",
                "--format",
                "axis-bootstrap-v1"
            ]
        );
        assert!(std::env::var_os("AXIS_REMOTE_BINARY").is_none_or(|_| {
            command
                .get_envs()
                .all(|(name, _)| name != "AXIS_REMOTE_BINARY")
        }));
    }

    #[test]
    fn bootstrap_command_scopes_the_selected_session() {
        let dir = PathBuf::from("/dev/shm")
            .join(format!("axis-bootstrap-session-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        let program = dir.join("transport");
        fs::write(&program, "#!/bin/sh\nprintf '%s\\n' \"$@\"\n").unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();

        let output = run_bootstrap_command(
            std::process::Command::new(&program),
            "work",
            &BOOTSTRAP_PROBE_ARGS,
            None,
        )
        .unwrap();
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8(output.stdout)
                .unwrap()
                .lines()
                .collect::<Vec<_>>(),
            [
                "env",
                "AXIS_SESSION=work",
                fixed_remote_launcher(),
                "__bootstrap",
                "probe",
                "--format",
                "axis-bootstrap-v1",
            ]
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn bootstrap_framing_is_u32_be_and_exact() {
        let dir =
            PathBuf::from("/dev/shm").join(format!("axis-bootstrap-frame-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        let artifact_path = dir.join("artifact");
        fs::write(&artifact_path, b"artifact").unwrap();
        fs::set_permissions(&artifact_path, fs::Permissions::from_mode(0o600)).unwrap();
        let payload = crate::update::RemoteBootstrapPayload {
            envelope: vec![1, 2, 3],
            artifact: crate::update::DownloadedArtifact {
                path: artifact_path,
            },
            target_os: "TARGET_OS_LINUX",
            target_arch: "TARGET_ARCH_X86_64",
            channel: "UPDATE_CHANNEL_STABLE",
        };
        let mut framed = Vec::new();
        payload.write_framed(&mut framed).unwrap();
        assert_eq!(&framed[..4], &3_u32.to_be_bytes());
        assert_eq!(&framed[4..7], &[1, 2, 3]);
        assert_eq!(&framed[7..11], &8_u32.to_be_bytes());
        assert_eq!(&framed[11..], b"artifact");
        let _ = fs::remove_dir_all(dir);
    }

    struct CompatibleTransport(std::cell::Cell<usize>);

    impl RemoteBootstrapTransport for CompatibleTransport {
        fn run_bootstrap(
            &self,
            session: &str,
            args: &[&str],
            payload: Option<&crate::update::RemoteBootstrapPayload>,
        ) -> io::Result<Output> {
            self.0.set(self.0.get() + 1);
            assert_eq!(session, "work");
            assert_eq!(args, BOOTSTRAP_PROBE_ARGS);
            assert!(
                payload.is_none(),
                "compatible peer must never receive an install payload"
            );
            Ok(output(
                0,
                "AXIS_BOOTSTRAP/1 TARGET TARGET_OS_LINUX TARGET_ARCH_X86_64\nAXIS_BOOTSTRAP/1 STATE PROBE_TARGET\nAXIS_BOOTSTRAP/1 READY 1 0\n",
            ))
        }
    }

    #[test]
    fn compatible_peer_never_enters_bootstrap_install() {
        let transport = CompatibleTransport(std::cell::Cell::new(0));
        let prepared = prepare_remote_axis(&transport, "work").unwrap();
        assert_eq!(prepared.remote_axis.shell_path, fixed_remote_launcher());
        assert_eq!(transport.0.get(), 1);
    }

    #[test]
    fn axis_dev_remote_launcher_is_fixed() {
        assert_eq!(remote_launcher_for_development_mode(true), "axis-dev");
        assert_eq!(remote_launcher_for_development_mode(false), "axis");
        assert_eq!(fixed_remote_launcher(), "axis-dev");
        assert_eq!(RemoteAxis::fixed().shell_path, "axis-dev");
        assert_eq!(
            remote_bridge_command(&RemoteAxis::fixed(), "work"),
            "exec axis-dev --session work remote-client-bridge"
        );
    }

    #[test]
    fn remote_ssh_command_is_plain_without_managed_config() {
        let ssh = OpenSshTransport {
            target: "example".into(),
            managed_config: None,
            program: PathBuf::from("ssh"),
        };
        assert_eq!(
            ssh.command()
                .get_args()
                .map(|v| v.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            vec!["-T", "example"]
        );
    }

    fn remote_connection(
        transport: crate::control_plane::RemoteTransport,
    ) -> crate::control_plane::ConnectionConfig {
        crate::control_plane::ConnectionConfig::Remote {
            transport,
            target: "peer".into(),
            propagate_keybindings: true,
            default_session: None,
            keybindings: BTreeMap::new(),
        }
    }

    #[test]
    fn configured_transport_selector_is_allowlisted() {
        assert!(matches!(
            select_transport(
                &remote_connection(crate::control_plane::RemoteTransport::Openssh),
                false
            )
            .unwrap()
            .0,
            SelectedTransportKind::OpenSsh(_)
        ));
        assert!(matches!(
            select_transport(
                &remote_connection(crate::control_plane::RemoteTransport::Netbird),
                false
            )
            .unwrap()
            .0,
            SelectedTransportKind::NetBird(_)
        ));
    }

    #[test]
    fn extract_remote_args_rejects_option_like_target() {
        let args = vec!["axis".into(), "--remote".into(), "-oProxyCommand=x".into()];
        assert_eq!(
            extract_remote_args(&args).unwrap_err(),
            "--remote target must not start with '-'"
        );
    }
}
