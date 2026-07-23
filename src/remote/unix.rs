//! Remote thin-client launcher over SSH command stdio.

use std::collections::BTreeMap;
use std::io;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

use super::transport::{
    Bridge, BridgeRequest, GatewayForward, HelperCommand, HelperControl, RemoteTransport,
};
use std::thread;
use std::time::Duration;

pub(super) const BRIDGE_ACCEPT_POLL: Duration = Duration::from_millis(50);
pub(super) const BRIDGE_TERMINATE_GRACE: Duration = Duration::from_millis(250);
pub(super) const BRIDGE_SOCKET_PERMISSION_MODE: u32 = 0o600;
pub(super) const REMOTE_SERVER_SHUTDOWN_CONFIRM_TIMEOUT: Duration = Duration::from_secs(5);
pub(super) const REMOTE_SERVER_SHUTDOWN_POLL_INTERVAL: Duration = Duration::from_millis(100);
pub(super) const CURRENT_PROTOCOL: u32 = crate::protocol::PROTOCOL_VERSION;
pub(super) const STABLE_UPDATE_MANIFEST_URL: &str = "https://axis.dev/latest.json";
pub(super) const PREVIEW_UPDATE_MANIFEST_URL: &str = "https://axis.dev/preview.json";
pub(super) const REMOTE_BINARY_ENV_VAR: &str = "AXIS_REMOTE_BINARY";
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
    let mut index = 1;
    while index < args.len() {
        let arg = &args[index];
        if arg == "--" {
            cleaned.extend_from_slice(&args[index..]);
            break;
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
    });
    if remote.is_none() && keybindings_seen {
        return Err("--remote-keybindings requires --remote".to_string());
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
    let program = std::env::args()
        .next()
        .unwrap_or_else(|| "axis".to_string());
    let reattach_command = reattach_command(
        &program,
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
        auto_forward_ports: false,
        default_session: None,
        keybindings: BTreeMap::new(),
    };
    let transport = select_transport(&connection, manage_ssh_config)?;
    let SelectedTransportKind::OpenSsh(remote_ssh) = &transport.0 else {
        return Err(io::Error::other("--remote requires OpenSSH"));
    };
    let prepared_remote = prepare_remote_axis(remote_ssh, &session_name, remote.live_handoff)?;
    ensure_remote_server_ready(
        remote_ssh,
        &prepared_remote.remote_axis,
        &session_name,
        prepared_remote.installed_or_replaced,
        prepared_remote.stop_after_install_approved,
        remote.live_handoff,
    )?;

    debug_assert!(transport.capabilities().long_lived_bridge);
    let _bridge = transport
        .open_bridge(BridgeRequest {
            axis: prepared_remote.remote_axis.shell_path,
            session: session_name.clone(),
            local_socket: local_socket.clone(),
            gateway: None,
            require_running: false,
        })
        .map_err(io::Error::from)?;

    run_client_process(
        &local_socket,
        &reattach_command,
        remote.keybindings,
        Some(("remote", &session_name)),
        None,
    )
}

fn reserve_gateway_forward(session_name: &str) -> io::Result<Option<GatewayForward>> {
    let listener = match std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)) {
        Ok(listener) => listener,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
            ) =>
        {
            return Ok(None)
        }
        Err(error) => return Err(error),
    };
    let local_port = listener.local_addr()?.port();
    drop(listener);
    Ok(Some(GatewayForward {
        local_port,
        remote_port: crate::server::tcp_gateway::port_for_session(session_name),
    }))
}

pub(crate) struct PreparedNamedConnection {
    pub(crate) socket: PathBuf,
    pub(crate) gateway: Option<std::net::SocketAddr>,
    _bridge: Box<dyn Bridge>,
}

pub(crate) fn prepare_named_connection(
    connection: &crate::control_plane::ConnectionConfig,
    session_name: &str,
    manage_ssh_config: bool,
) -> io::Result<PreparedNamedConnection> {
    crate::session::parse_target_name(session_name)
        .map_err(|message| io::Error::new(io::ErrorKind::InvalidInput, message))?;
    let (target, auto_forward_ports) = match connection {
        crate::control_plane::ConnectionConfig::Remote {
            target,
            auto_forward_ports,
            ..
        } => (target, *auto_forward_ports),
        crate::control_plane::ConnectionConfig::Local { .. } => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "local connection has no remote transport",
            ));
        }
    };
    let gateway = if auto_forward_ports {
        reserve_gateway_forward(session_name).unwrap_or_else(|error| {
            tracing::warn!(%error, "automatic port gateway unavailable; attaching without it");
            None
        })
    } else {
        None
    };
    let local_socket = local_forward_socket_path(target, session_name);
    let transport = select_transport(connection, manage_ssh_config)?;
    let helper_axis = match &transport.0 {
        SelectedTransportKind::OpenSsh(ssh) => {
            let prepared = prepare_remote_axis(ssh, session_name, true)?;
            ensure_remote_server_ready(
                ssh,
                &prepared.remote_axis,
                session_name,
                prepared.installed_or_replaced,
                prepared.stop_after_install_approved,
                true,
            )?;
            prepared.remote_axis.shell_path
        }
        SelectedTransportKind::NetBird(netbird) => {
            let prepared = prepare_remote_axis(netbird, session_name, true)?;
            ensure_remote_server_ready(
                netbird,
                &prepared.remote_axis,
                session_name,
                prepared.installed_or_replaced,
                prepared.stop_after_install_approved,
                true,
            )?;
            prepared.remote_axis.shell_path
        }
    };
    let request = crate::control_plane::HostControlRequest {
        version: crate::control_plane::HOST_CONTROL_PROTOCOL_VERSION,
        id: "connection-attach".into(),
        request: crate::control_plane::HostRequest::HostStatus {},
    };
    let mut input = serde_json::to_vec(&request).map_err(io::Error::other)?;
    input.push(b'\n');
    let output = transport
        .execute_helper(
            HelperCommand::HostControl { axis: &helper_axis },
            &input,
            HelperControl::default(),
        )
        .map_err(io::Error::from)?;
    let remote_axis = compatible_host_executable(&output.stdout, &request.id)?;
    let bridge = transport
        .open_bridge(BridgeRequest {
            axis: shell_quote(&remote_axis),
            session: session_name.into(),
            local_socket: local_socket.clone(),
            gateway,
            require_running: false,
        })
        .map_err(io::Error::from)?;
    Ok(PreparedNamedConnection {
        socket: local_socket,
        gateway: gateway.map(|forward| {
            std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, forward.local_port))
        }),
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
    let (target, auto_forward_ports) = match connection {
        crate::control_plane::ConnectionConfig::Remote {
            target,
            auto_forward_ports,
            ..
        } => (target, *auto_forward_ports),
        crate::control_plane::ConnectionConfig::Local { .. } => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "local connection has no remote transport",
            ))
        }
    };
    let gateway = if auto_forward_ports {
        reserve_gateway_forward(session_name).unwrap_or_else(|error| {
            tracing::warn!(%error, "automatic port gateway unavailable; attaching without it");
            None
        })
    } else {
        None
    };
    let local_socket = local_forward_socket_path(target, session_name);
    let transport = select_transport(connection, manage_ssh_config)?;
    let remote_axis = match &transport.0 {
        SelectedTransportKind::OpenSsh(ssh) => find_existing_remote_axis(ssh)?,
        SelectedTransportKind::NetBird(netbird) => find_existing_remote_axis(netbird)?,
    };
    transport
        .execute_helper(
            HelperCommand::RequireRunning {
                axis: &remote_axis.shell_path,
                session: session_name,
            },
            &[],
            HelperControl::default(),
        )
        .map_err(io::Error::from)?;
    let bridge = transport
        .open_bridge(BridgeRequest {
            axis: remote_axis.shell_path,
            session: session_name.into(),
            local_socket: local_socket.clone(),
            gateway,
            require_running: true,
        })
        .map_err(io::Error::from)?;
    Ok(PreparedNamedConnection {
        socket: local_socket,
        gateway: gateway.map(|forward| {
            std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, forward.local_port))
        }),
        _bridge: bridge,
    })
}

fn compatible_host_executable(bytes: &[u8], expected_id: &str) -> io::Result<String> {
    use crate::control_plane::{HostControlResponse, HostResult, HOST_CONTROL_PROTOCOL_VERSION};

    match serde_json::from_slice::<HostControlResponse>(bytes) {
        Ok(HostControlResponse::Success {
            version,
            id,
            result:
                HostResult::HostStatus {
                    protocol_version,
                    executable,
                    ..
                },
            ..
        }) if id == expected_id
            && version == HOST_CONTROL_PROTOCOL_VERSION
            && protocol_version == HOST_CONTROL_PROTOCOL_VERSION
            && !executable.is_empty() =>
        {
            Ok(executable)
        }
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "remote host returned an incompatible host.status response",
        )),
        Err(error) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("remote host returned invalid host.status: {error}"),
        )),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RemoteBridgeOptions {
    require_running: bool,
    check_only: bool,
}

fn parse_remote_client_bridge_args(args: &[String]) -> io::Result<RemoteBridgeOptions> {
    match args {
        [] => Ok(RemoteBridgeOptions {
            require_running: false,
            check_only: false,
        }),
        [require] if require == "--require-running" => Ok(RemoteBridgeOptions {
            require_running: true,
            check_only: false,
        }),
        [require, check] if require == "--require-running" && check == "--check" => {
            Ok(RemoteBridgeOptions {
                require_running: true,
                check_only: true,
            })
        }
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "usage: axis remote-client-bridge [--require-running [--check]]",
        )),
    }
}

pub(crate) fn run_remote_client_bridge(args: &[String]) -> io::Result<()> {
    let options = parse_remote_client_bridge_args(args)?;
    if options.require_running {
        require_remote_server_running()?;
    } else {
        ensure_remote_server_running()?;
    }
    if options.check_only {
        return Ok(());
    }

    let socket_path = crate::server::socket_paths::client_socket_path();
    let stream = UnixStream::connect(&socket_path).map_err(|err| {
        io::Error::new(
            err.kind(),
            format!(
                "failed to connect to remote Axis client socket {}: {err}",
                socket_path.display()
            ),
        )
    })?;

    let mut stdout = io::stdout().lock();
    let mut socket_to_stdout = stream.try_clone()?;
    let mut stdin_to_socket = stream;

    let _upload = thread::spawn(move || {
        let mut stdin = io::stdin();
        let _ = copy_flush(&mut stdin, &mut stdin_to_socket);
        let _ = stdin_to_socket.shutdown(std::net::Shutdown::Write);
    });

    copy_flush(&mut socket_to_stdout, &mut stdout).map(|_| ())
}

fn require_remote_server_running() -> io::Result<()> {
    require_remote_server_running_at(
        &crate::api::socket_path(),
        &crate::server::socket_paths::client_socket_path(),
    )
}

fn require_remote_server_running_at(
    api_socket: &std::path::Path,
    socket_path: &std::path::Path,
) -> io::Result<()> {
    let status = crate::api::read_runtime_status_at(api_socket, Duration::from_millis(500))?
        .ok_or_else(|| io::Error::other("remote target session is not running"))?;
    require_remote_server_identity(status.version.as_deref(), status.protocol)?;
    if !status
        .capabilities
        .as_ref()
        .is_some_and(|capabilities| capabilities.detached_server_daemon)
    {
        return Err(io::Error::other(
            "remote target session does not advertise observed durable ownership",
        ));
    }
    crate::ipc::connect_local_stream(socket_path)
        .map(|_| ())
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("remote target session is not accepting clients: {error}"),
            )
        })
}

fn require_remote_server_identity(version: Option<&str>, protocol: Option<u32>) -> io::Result<()> {
    if protocol != Some(CURRENT_PROTOCOL) {
        return Err(io::Error::other(
            "remote target session uses an incompatible server protocol; update Axis on the remote host",
        ));
    }
    let expected = crate::build_info::version();
    if version != Some(expected.as_str()) {
        return Err(io::Error::other(format!(
            "remote target session runs Axis {}, but this client requires Axis {expected}; update Axis on the remote host before reconnecting",
            version.unwrap_or("unknown")
        )));
    }
    Ok(())
}

fn ensure_remote_server_running() -> io::Result<()> {
    let socket_path = crate::server::socket_paths::client_socket_path();
    if crate::server::autodetect::is_server_listening() {
        let status = crate::api::read_runtime_status_at(
            &crate::api::socket_path(),
            Duration::from_millis(500),
        )?
        .ok_or_else(|| io::Error::other("remote server status API is unavailable"))?;
        if status.protocol != Some(CURRENT_PROTOCOL) {
            return Err(io::Error::other(
                "remote axis server must restart before this bridge can attach; rerun `axis --remote` from an interactive terminal to approve stopping it",
            ));
        }
        if !status
            .capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.detached_server_daemon)
        {
            let session = crate::session::active_name()
                .unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.to_owned());
            return Err(io::Error::other(format!(
                "refusing to attach to remote session {session} because its server does not advertise observed durable ownership; rerun `axis --remote` from an interactive terminal to approve handoff or restart"
            )));
        }
        return Ok(());
    }

    crate::server::autodetect::spawn_server_daemon()?;
    crate::server::autodetect::wait_for_server_socket(&socket_path, Duration::from_secs(5))
}

use super::bridge::*;
use super::host::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::transport::{
        TransportCapabilities, TransportErrorKind, MAX_HELPER_MESSAGE_BYTES,
    };
    use std::fs;
    use std::io::Write as _;
    use std::path::Path;
    use std::process::Command;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    use std::time::Instant;

    #[test]
    fn bridge_socket_is_user_only() {
        use std::os::unix::fs::PermissionsExt;

        let socket = std::env::temp_dir().join(format!(
            "axis-bridge-permissions-test-{}.sock",
            std::process::id()
        ));
        let remote_axis = RemoteAxis::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let bridge = StdioBridge::start(
            BridgeTransport::OpenSsh {
                target: "example".to_string(),
                options: None,
                #[cfg(test)]
                program: std::path::PathBuf::from("ssh"),
            },
            remote_axis.shell_path,
            socket.clone(),
            "default".to_string(),
            None,
            false,
        )
        .expect("start bridge listener");

        let mode = std::fs::metadata(&socket).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, BRIDGE_SOCKET_PERMISSION_MODE);

        drop(bridge);
        let _ = std::fs::remove_file(socket);
    }

    #[test]
    fn active_bridge_drop_terminates_copy_child_and_socket() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!("axis-bridge-drop-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        let fake = dir.join("netbird");
        let pid_file = dir.join("child.pid");
        fs::write(
            &fake,
            format!(
                "#!/bin/sh\ntrap '' TERM\necho $$ > '{}'\nwhile :; do :; done\n",
                pid_file.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
        let socket = dir.join("bridge.sock");
        let bridge = StdioBridge::start(
            BridgeTransport::NetBird {
                target: "peer".into(),
                program: fake,
            },
            "axis".into(),
            socket.clone(),
            "default".into(),
            None,
            false,
        )
        .unwrap();
        let mut client = UnixStream::connect(&socket).unwrap();
        client.write_all(b"active").unwrap();
        for _ in 0..50 {
            if pid_file.exists() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let pid: libc::pid_t = fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let started = std::time::Instant::now();
        drop(bridge);
        assert!(started.elapsed() >= BRIDGE_TERMINATE_GRACE);
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(!socket.exists());
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        drop(client);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn managed_ssh_config_includes_user_config_then_fallback() {
        use std::os::unix::fs::PermissionsExt;

        let managed_config = write_managed_ssh_config().expect("write managed config");
        let path = managed_config.options.config_path.clone();
        let control_path = managed_config.options.control_path.clone();
        let contents = std::fs::read_to_string(&path).expect("read keepalive config");

        // axis's fallback transport settings are present...
        assert!(
            contents.contains("Host *"),
            "config should add a Host * fallback block: {contents}"
        );
        assert!(
            contents.contains("ServerAliveInterval 15"),
            "config should set the keepalive interval: {contents}"
        );
        assert!(
            contents.contains("ServerAliveCountMax 4"),
            "config should set the keepalive count: {contents}"
        );
        assert!(!contents.contains("ControlMaster"));
        assert!(!contents.contains("ControlPersist"));
        assert!(!contents.contains("ControlPath"));
        // ...and any user config is Included (quoted) BEFORE it so
        // first-value-wins keeps the user's own settings.
        if let Some(home) = std::env::var_os("HOME") {
            let user_config = PathBuf::from(home).join(".ssh").join("config");
            if user_config.is_file() {
                let include = format!(
                    "Include {}",
                    ssh_config_quote(&user_config.to_string_lossy())
                        .expect("valid user config path")
                );
                let include_at = contents.find(&include).expect("user config Included");
                let fallback_at = contents.find("Host *").expect("fallback present");
                assert!(
                    include_at < fallback_at,
                    "user config must be Included before axis's fallback: {contents}"
                );
            }
        }

        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, BRIDGE_SOCKET_PERMISSION_MODE,
            "keepalive config must be user-only"
        );
        // The config lives in a private 0700 dir, not a predictable temp path.
        let dir = path.parent().expect("config has a parent dir");
        let dir_mode = std::fs::metadata(dir).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700, "ssh config dir must be user-only");
        assert!(
            fits_unix_socket_path(&control_path),
            "control socket path must fit portable Unix socket limits"
        );

        drop(managed_config);
    }

    #[test]
    fn ssh_config_quote_wraps_path_with_spaces() {
        assert_eq!(
            ssh_config_quote("/home/a b/.ssh/config").expect("valid path"),
            "\"/home/a b/.ssh/config\""
        );
    }

    #[test]
    fn ssh_config_quote_escapes_metacharacters_and_rejects_newlines() {
        assert_eq!(
            ssh_config_quote("/home/a\\b\"c/.ssh/config").expect("valid path"),
            "\"/home/a\\\\b\\\"c/.ssh/config\""
        );
        assert!(ssh_config_quote("/home/a\nHost *").is_err());
        assert!(ssh_config_quote("/home/a*/.ssh/config").is_err());
        assert!(ssh_config_quote("/home/%d/.ssh/config").is_err());
    }

    #[test]
    fn remote_ssh_command_uses_managed_config_when_present() {
        let managed_config = write_managed_ssh_config().expect("write managed config");
        let config_path = managed_config.options.config_path.clone();
        let control_path = managed_config.options.control_path.clone();
        let ssh = OpenSshTransport {
            target: "example".to_string(),
            managed_config: Some(managed_config),
            program: PathBuf::from("ssh"),
        };

        let command = ssh.command();
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();

        assert_eq!(
            args,
            vec![
                "-F".to_string(),
                config_path.to_string_lossy().into_owned(),
                "-S".to_string(),
                control_path.to_string_lossy().into_owned(),
                "-o".to_string(),
                "ControlMaster=auto".to_string(),
                "-o".to_string(),
                "ControlPersist=yes".to_string(),
                "-T".to_string(),
                "example".to_string(),
            ]
        );
    }

    #[test]
    fn remote_ssh_command_is_plain_without_managed_config() {
        let ssh = OpenSshTransport {
            target: "example".to_string(),
            managed_config: None,
            program: PathBuf::from("ssh"),
        };

        let command = ssh.command();
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();

        assert_eq!(args, vec!["-T".to_string(), "example".to_string()]);
    }

    #[test]
    fn remote_install_stream_command_avoids_shell_c_wrapper() {
        let command = remote_install_stream_command("/home/a b/.local/bin/axis.tmp.123");

        assert_eq!(command, "tee '/home/a b/.local/bin/axis.tmp.123'");
    }

    #[test]
    fn remote_install_prepare_and_commit_scripts_quote_paths() {
        let remote_axis = RemoteAxis::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let prepare = remote_install_prepare_script(&remote_axis);

        assert!(prepare.contains("mkdir -p \"$dir\""));
        assert!(prepare.contains("printf '%s\\0%s\\0' \"$tmp\" \"$dest\""));
        assert_eq!(
            parse_remote_install_paths(b"/home/a b/axis.tmp.42\0/home/a b/axis\0").unwrap(),
            (
                "/home/a b/axis.tmp.42".to_string(),
                "/home/a b/axis".to_string()
            )
        );
        assert_eq!(
            parse_remote_install_paths(b"/home/a b\n/axis.tmp.42\0/home/a b\n/axis\0").unwrap(),
            (
                "/home/a b\n/axis.tmp.42".to_string(),
                "/home/a b\n/axis".to_string()
            )
        );
        assert_eq!(
            remote_install_commit_script("/home/a b/axis.tmp.42", "/home/a b/axis"),
            "set -eu\nchmod 755 '/home/a b/axis.tmp.42'\nmv '/home/a b/axis.tmp.42' '/home/a b/axis'\n"
        );
    }

    #[test]
    fn extract_remote_args_removes_space_form() {
        let args = vec![
            "axis".into(),
            "--remote".into(),
            "dev".into(),
            "--help".into(),
        ];
        let (cleaned, remote) = extract_remote_args(&args).unwrap();
        assert_eq!(cleaned, vec!["axis", "--help"]);
        let remote = remote.unwrap();
        assert_eq!(remote.target, "dev");
        assert_eq!(remote.keybindings, RemoteKeybindings::Local);
    }

    #[test]
    fn extract_remote_args_removes_equals_form() {
        let args = vec!["axis".into(), "--remote=user@host".into()];
        let (cleaned, remote) = extract_remote_args(&args).unwrap();
        assert_eq!(cleaned, vec!["axis"]);
        let remote = remote.unwrap();
        assert_eq!(remote.target, "user@host");
        assert_eq!(remote.keybindings, RemoteKeybindings::Local);
    }

    #[test]
    fn extract_remote_args_accepts_remote_keybindings_server() {
        let args = vec![
            "axis".into(),
            "--remote".into(),
            "dev".into(),
            "--remote-keybindings=server".into(),
        ];
        let (cleaned, remote) = extract_remote_args(&args).unwrap();
        assert_eq!(cleaned, vec!["axis"]);
        let remote = remote.unwrap();
        assert_eq!(remote.target, "dev");
        assert_eq!(remote.keybindings, RemoteKeybindings::Server);
    }

    #[test]
    fn extract_remote_args_accepts_remote_keybindings_space_form() {
        let args = vec![
            "axis".into(),
            "--remote=dev".into(),
            "--remote-keybindings".into(),
            "server".into(),
        ];
        let (cleaned, remote) = extract_remote_args(&args).unwrap();
        assert_eq!(cleaned, vec!["axis"]);
        assert_eq!(remote.unwrap().keybindings, RemoteKeybindings::Server);
    }

    #[test]
    fn extract_remote_args_accepts_explicit_handoff() {
        let args = vec!["axis".into(), "--remote=dev".into(), "--handoff".into()];

        let (cleaned, remote) = extract_remote_args(&args).unwrap();

        assert_eq!(cleaned, vec!["axis"]);
        let remote = remote.unwrap();
        assert_eq!(remote.target, "dev");
        assert!(remote.live_handoff);
    }

    #[test]
    fn extract_remote_args_preserves_child_remote_options_after_separator() {
        let args = vec![
            "axis".into(),
            "agent".into(),
            "start".into(),
            "repro".into(),
            "--".into(),
            "child".into(),
            "--remote".into(),
            "dev".into(),
            "--remote-keybindings=server".into(),
            "--handoff".into(),
        ];

        let (cleaned, remote) = extract_remote_args(&args).unwrap();

        assert_eq!(cleaned, args);
        assert!(remote.is_none());
    }

    #[test]
    fn extract_remote_args_preserves_handoff_without_remote() {
        let args = vec!["axis".into(), "update".into(), "--handoff".into()];

        let (cleaned, remote) = extract_remote_args(&args).unwrap();

        assert_eq!(cleaned, args);
        assert!(remote.is_none());
    }

    #[test]
    fn extract_remote_args_rejects_remote_keybindings_without_remote() {
        let args = vec!["axis".into(), "--remote-keybindings=server".into()];
        let err = extract_remote_args(&args).unwrap_err();
        assert_eq!(err, "--remote-keybindings requires --remote");
    }

    #[test]
    fn extract_remote_args_rejects_duplicate_remote_keybindings() {
        let args = vec![
            "axis".into(),
            "--remote=dev".into(),
            "--remote-keybindings=local".into(),
            "--remote-keybindings=server".into(),
        ];
        let err = extract_remote_args(&args).unwrap_err();
        assert_eq!(err, "--remote-keybindings can only be specified once");
    }

    #[test]
    fn extract_remote_args_requires_value() {
        let args = vec!["axis".into(), "--remote".into()];
        let err = extract_remote_args(&args).unwrap_err();
        assert_eq!(err, "missing value for --remote");
    }

    #[test]
    fn extract_remote_args_rejects_empty_value() {
        let args = vec!["axis".into(), "--remote=".into()];
        let err = extract_remote_args(&args).unwrap_err();
        assert_eq!(err, "missing value for --remote");
    }

    #[test]
    fn extract_remote_args_rejects_duplicate_values() {
        let args = vec!["axis".into(), "--remote=dev".into(), "--remote=prod".into()];
        let err = extract_remote_args(&args).unwrap_err();
        assert_eq!(err, "--remote can only be specified once");
    }

    #[test]
    fn extract_remote_args_rejects_option_like_target() {
        let args = vec!["axis".into(), "--remote".into(), "-oProxyCommand=x".into()];
        let err = extract_remote_args(&args).unwrap_err();
        assert_eq!(err, "--remote target must not start with '-'");
    }

    #[test]
    fn sanitize_path_component_removes_shell_sensitive_chars() {
        assert_eq!(sanitize_path_component("user@host:22"), "user-host-22");
    }

    #[test]
    fn remote_platform_maps_uname_values() {
        assert_eq!(
            RemotePlatform::from_uname("Linux", "amd64")
                .unwrap()
                .asset_key(),
            "linux-x86_64"
        );
        assert_eq!(
            RemotePlatform::from_uname("Darwin", "arm64")
                .unwrap()
                .asset_key(),
            "macos-aarch64"
        );
        assert!(RemotePlatform::from_uname("FreeBSD", "x86_64").is_none());
    }

    #[test]
    fn reattach_command_includes_remote_and_session() {
        assert_eq!(
            reattach_command(
                "target/release/axis",
                "user@host",
                "work",
                RemoteKeybindings::Local,
                false,
            ),
            "target/release/axis --remote user@host --session work"
        );
        assert_eq!(
            reattach_command(
                "axis",
                "host name",
                crate::session::DEFAULT_SESSION_NAME,
                RemoteKeybindings::Local,
                false,
            ),
            "axis --remote 'host name' --session default"
        );
        assert_eq!(
            reattach_command(
                "axis",
                "host",
                crate::session::DEFAULT_SESSION_NAME,
                RemoteKeybindings::Server,
                false,
            ),
            "axis --remote host --remote-keybindings server --session default"
        );
        assert_eq!(
            reattach_command(
                "axis",
                "host",
                crate::session::DEFAULT_SESSION_NAME,
                RemoteKeybindings::Local,
                true,
            ),
            "axis --remote host --handoff --session default"
        );
    }

    #[test]
    fn transport_helper_and_bridge_commands_are_fixed() {
        assert_eq!(
            helper_command(HelperCommand::HostControl {
                axis: "'/opt/axis bin/axis'"
            }),
            "'/opt/axis bin/axis' host-control"
        );
        assert_eq!(
            helper_command(HelperCommand::FleetUpdate),
            "AXIS=$(command -v axis 2>/dev/null) || AXIS=; if [ -z \"$AXIS\" ]; then for AXIS in \"${HOME:-}/.local/bin/axis\" \"${HOME:-}/.cargo/bin/axis\"; do [ -x \"$AXIS\" ] && break; AXIS=; done; fi; if [ -z \"$AXIS\" ]; then printf '%s\\n' 'Axis executable not found' >&2; exit 127; fi; exec \"$AXIS\" fleet-update-helper"
        );
        assert_eq!(
            helper_command(HelperCommand::RequireRunning {
                axis: "'/opt/axis bin/axis'",
                session: "work session",
            }),
            "'/opt/axis bin/axis' --session 'work session' remote-client-bridge --require-running --check"
        );
        assert_eq!(
            bridge_command("'/opt/axis bin/axis'", "work", false),
            "exec '/opt/axis bin/axis' --session work remote-client-bridge"
        );
        assert_eq!(
            bridge_command("'/opt/axis bin/axis'", "work session", true),
            "exec '/opt/axis bin/axis' --session 'work session' remote-client-bridge --require-running"
        );
    }

    #[test]
    fn fleet_helper_command_uses_fixed_resolution_order() {
        let root = std::env::temp_dir().join(format!("axis-fleet-command-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let path_bin = root.join("path");
        let local = root.join(".local/bin");
        let cargo = root.join(".cargo/bin");
        for directory in [&path_bin, &local, &cargo] {
            fs::create_dir_all(directory).unwrap();
        }
        use std::os::unix::fs::PermissionsExt as _;
        for (directory, label) in [(&path_bin, "path"), (&local, "local"), (&cargo, "cargo")] {
            let axis = directory.join("axis");
            fs::write(&axis, format!("#!/bin/sh\nprintf {label}")).unwrap();
            fs::set_permissions(&axis, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let run = |path: &std::path::Path| {
            Command::new("/bin/sh")
                .arg("-c")
                .arg(helper_command(HelperCommand::FleetUpdate))
                .env("PATH", path)
                .env("HOME", &root)
                .output()
                .unwrap()
        };
        assert_eq!(run(&path_bin).stdout, b"path");
        fs::remove_file(path_bin.join("axis")).unwrap();
        assert_eq!(run(&path_bin).stdout, b"local");
        fs::remove_file(local.join("axis")).unwrap();
        assert_eq!(run(&path_bin).stdout, b"cargo");
        fs::remove_file(cargo.join("axis")).unwrap();
        let missing = run(&path_bin);
        assert_eq!(missing.status.code(), Some(127));
        assert_eq!(missing.stderr, b"Axis executable not found\n");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn remote_bridge_require_running_cli_is_explicit() {
        assert_eq!(
            parse_remote_client_bridge_args(&[]).unwrap(),
            RemoteBridgeOptions {
                require_running: false,
                check_only: false
            }
        );
        assert_eq!(
            parse_remote_client_bridge_args(&["--require-running".into()]).unwrap(),
            RemoteBridgeOptions {
                require_running: true,
                check_only: false
            }
        );
        assert_eq!(
            parse_remote_client_bridge_args(&["--require-running".into(), "--check".into()])
                .unwrap(),
            RemoteBridgeOptions {
                require_running: true,
                check_only: true
            }
        );
        assert!(parse_remote_client_bridge_args(&["--check".into()]).is_err());
    }

    #[test]
    fn require_running_bridge_command_is_identical_for_openssh_and_netbird() {
        let openssh = bridge_command_process(
            &BridgeTransport::OpenSsh {
                target: "peer".into(),
                options: None,
                program: "ssh".into(),
            },
            "axis",
            "work",
            None,
            true,
        );
        let netbird = bridge_command_process(
            &BridgeTransport::NetBird {
                target: "peer".into(),
                program: "netbird".into(),
            },
            "axis",
            "work",
            None,
            true,
        );
        assert_eq!(openssh.get_args().last(), netbird.get_args().last(),);
        assert_eq!(
            openssh.get_args().last().unwrap(),
            "exec axis --session work remote-client-bridge --require-running",
        );
    }

    #[test]
    fn require_running_rejects_server_version_mismatch() {
        let error =
            require_remote_server_identity(Some("0.0.0"), Some(CURRENT_PROTOCOL)).unwrap_err();
        assert!(error.to_string().contains("update Axis on the remote host"));
        assert!(error.to_string().contains(&crate::build_info::version()));
    }

    #[test]
    fn require_running_rejects_missing_target_without_creating_files() {
        let dir = std::env::temp_dir().join(format!(
            "axis-remote-require-running-missing-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let api_socket = dir.join("axis.sock");
        let client_socket = dir.join("axis-client.sock");
        let error = require_remote_server_running_at(&api_socket, &client_socket).unwrap_err();
        assert!(error.to_string().contains("not running"));
        assert!(!dir.exists());
    }

    fn remote_connection(
        transport: crate::control_plane::RemoteTransport,
    ) -> crate::control_plane::ConnectionConfig {
        crate::control_plane::ConnectionConfig::Remote {
            transport,
            target: "peer".to_string(),
            propagate_keybindings: true,
            auto_forward_ports: false,
            default_session: None,
            keybindings: BTreeMap::new(),
        }
    }

    #[test]
    fn configured_transport_selector_uses_declared_transport() {
        for (kind, managed_keepalive) in [
            (crate::control_plane::RemoteTransport::Openssh, false),
            (crate::control_plane::RemoteTransport::Netbird, false),
        ] {
            let selected = select_transport(&remote_connection(kind), false).unwrap();
            assert!(matches!(
                (&selected, kind),
                (
                    SelectedTransport(SelectedTransportKind::OpenSsh(_)),
                    crate::control_plane::RemoteTransport::Openssh
                ) | (
                    SelectedTransport(SelectedTransportKind::NetBird(_)),
                    crate::control_plane::RemoteTransport::Netbird
                )
            ));
            assert_eq!(selected.capabilities().managed_keepalive, managed_keepalive);
        }
    }

    #[test]
    fn configured_local_connection_rejects_remote_transport_selection() {
        let config = crate::control_plane::ConnectionConfig::Local {
            default_session: None,
            keybindings: BTreeMap::new(),
        };
        let error = select_transport(&config, false).err().unwrap();
        assert_eq!(error.kind, TransportErrorKind::Unsupported);
    }

    #[test]
    fn netbird_reports_unsupported_openssh_forwarding_capabilities() {
        let transport = select_transport(
            &remote_connection(crate::control_plane::RemoteTransport::Netbird),
            true,
        )
        .unwrap();
        assert!(transport.capabilities().long_lived_bridge);
        assert!(!transport.capabilities().managed_keepalive);
        assert!(transport.capabilities().bootstrap);
        assert!(transport.capabilities().live_handoff);
    }

    #[test]
    fn helper_failures_classify_device_flow_and_network_without_exposing_details() {
        for (stderr, expected) in [
            (
                "device authorization required: private-code",
                TransportErrorKind::Authentication,
            ),
            (
                "connection timed out: private-host",
                TransportErrorKind::Connection,
            ),
        ] {
            let mut command = Command::new("/bin/sh");
            command
                .arg("-c")
                .arg(format!("printf '%s' '{}' >&2; exit 1", stderr));
            let error = execute_helper_command(command, b"", HelperControl::default()).unwrap_err();
            assert_eq!(error.kind, expected);
            assert!(!error.to_string().contains("private"));
        }
    }

    #[test]
    fn helper_failure_includes_bounded_stderr() {
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg("printf 'useful helper detail' >&2; exit 2");
        let error = execute_helper_command(command, b"", HelperControl::default()).unwrap_err();
        assert!(error.to_string().contains("useful helper detail"));

        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg("head -c 2048 /dev/zero | tr '\\0' x >&2; exit 2");
        let error = execute_helper_command(command, b"", HelperControl::default()).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("[truncated]"));
        assert!(message.len() < 1200);

        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg("printf 'helper secret-token detail' >&2; exit 2");
        let error = execute_helper_command(command, b"", HelperControl::default()).unwrap_err();
        assert!(error.to_string().contains("[redacted]"));
        assert!(!error.to_string().contains("secret-token"));
    }

    #[test]
    fn netbird_command_uses_native_cli_without_openssh_or_cache_flags() {
        let transport = NetBirdTransport::new("user@peer;not-a-shell".into());
        let mut command = transport.command();
        command.arg(helper_command(HelperCommand::HostControl { axis: "axis" }));
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();

        assert_eq!(
            args,
            vec!["ssh", "user@peer;not-a-shell", "axis host-control"]
        );
        assert!(!args.iter().any(|arg| matches!(
            arg.as_str(),
            "--no-cache" | "-F" | "-S" | "ControlMaster=auto"
        )));
        assert_eq!(
            transport.capabilities(),
            TransportCapabilities {
                long_lived_bridge: true,
                managed_keepalive: false,
                bootstrap: true,
                live_handoff: true,
            }
        );
    }

    #[test]
    fn gateway_forward_args_are_typed_and_transport_ordered() {
        let gateway = Some(GatewayForward {
            local_port: 41_001,
            remote_port: 42_002,
        });
        let openssh = bridge_command_process(
            &BridgeTransport::OpenSsh {
                target: "peer".into(),
                options: None,
                program: std::path::PathBuf::from("ssh"),
            },
            "axis",
            "work",
            gateway,
            false,
        );
        assert_eq!(
            openssh
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            vec![
                "-o",
                "ExitOnForwardFailure=no",
                "-L",
                "127.0.0.1:41001:127.0.0.1:42002",
                "-T",
                "peer",
                "exec axis --session work remote-client-bridge",
            ]
        );

        let netbird = NetBirdTransport::new("peer".into());
        let netbird = bridge_command_process(
            &BridgeTransport::NetBird {
                target: netbird.target,
                program: netbird.program,
            },
            "axis",
            "work",
            gateway,
            false,
        );
        assert_eq!(
            netbird
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            vec![
                "ssh",
                "-L",
                "127.0.0.1:41001:127.0.0.1:42002",
                "peer",
                "exec axis --session work remote-client-bridge",
            ]
        );
    }

    #[test]
    fn netbird_bridge_uses_native_stdio_command() {
        let transport = NetBirdTransport::new("peer".into());
        let command = bridge_command_process(
            &BridgeTransport::NetBird {
                target: transport.target,
                program: transport.program,
            },
            "axis",
            "work",
            None,
            false,
        );
        assert_eq!(
            command
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<_>>(),
            vec![
                "ssh",
                "peer",
                "exec axis --session work remote-client-bridge"
            ]
        );
    }

    #[test]
    fn netbird_missing_binary_is_unavailable() {
        let error = NetBirdTransport::with_program(
            "peer".into(),
            PathBuf::from("/definitely/missing/axis-netbird"),
        )
        .execute_helper(
            HelperCommand::HostControl { axis: "axis" },
            b"",
            HelperControl::default(),
        )
        .unwrap_err();
        assert_eq!(error.kind, TransportErrorKind::Unavailable);
    }

    #[test]
    fn netbird_bootstrap_streams_to_fixed_managed_path_and_surfaces_errors() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "axis-netbird-bootstrap-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap_or("test")
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        let fake = dir.join("netbird");
        let source = dir.join("axis-source");
        let uploaded = dir.join("uploaded");
        let log = dir.join("commands");
        fs::write(&source, b"current-axis").unwrap();
        fs::write(
            &fake,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncase \"$3\" in\n  '/bin/sh -s') cat >/dev/null; printf '{}\\0{}\\0' ;;\n  'tee '*) cat > '{}' ;;\n  *) cat >/dev/null ;;\nesac\n",
                log.display(), uploaded.display(), dir.join("axis").display(), uploaded.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
        let transport = NetBirdTransport::with_program("peer;literal".into(), fake.clone());
        transport
            .install_axis(&RemoteAxis::for_platform(RemotePlatform::local()), &source)
            .unwrap();
        assert_eq!(fs::read(&uploaded).unwrap(), b"current-axis");
        let commands = fs::read_to_string(&log).unwrap();
        assert!(commands
            .lines()
            .all(|line| line.starts_with("ssh peer;literal ")));
        assert!(!commands.contains("sh -c"));

        fs::write(&fake, "#!/bin/sh\ncat >/dev/null\nexit 7\n").unwrap();
        let error = transport
            .install_axis(&RemoteAxis::for_platform(RemotePlatform::local()), &source)
            .unwrap_err();
        assert!(error.to_string().contains("preparation failed"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn netbird_helper_runs_through_fixed_fake_binary() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "axis-netbird-fake-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap_or("test")
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        let fake = dir.join("netbird");
        fs::write(
            &fake,
            "#!/bin/sh\n[ \"$1\" = ssh ] && [ \"$2\" = 'user@peer;literal' ] && [ \"$3\" = 'axis host-control' ] || exit 9\ncat\n",
        )
        .unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();

        let output = NetBirdTransport::with_program("user@peer;literal".into(), fake)
            .execute_helper(
                HelperCommand::HostControl { axis: "axis" },
                b"request\n",
                HelperControl::default(),
            )
            .unwrap();
        assert_eq!(output.stdout, b"request\n");
        let _ = fs::remove_dir_all(dir);
    }

    fn assert_helper_stopped(
        transport: &dyn RemoteTransport,
        control: HelperControl,
        expected: TransportErrorKind,
    ) {
        let error = transport
            .execute_helper(HelperCommand::HostControl { axis: "axis" }, b"", control)
            .unwrap_err();
        assert_eq!(error.kind, expected);
    }

    #[test]
    fn helper_reader_join_is_bounded_when_descendant_keeps_pipe_open() {
        let pid_file = std::env::temp_dir().join(format!(
            "axis-helper-reader-{}-{}.pid",
            std::process::id(),
            std::thread::current().name().unwrap_or("test")
        ));
        let mut command = Command::new("/bin/sh");
        command.arg("-c").arg(format!(
            "sleep 10 >&1 & echo $! > '{}'; exit 0",
            pid_file.display()
        ));
        let started = Instant::now();
        execute_helper_command(
            command,
            b"",
            HelperControl {
                timeout: Duration::from_secs(1),
                cancelled: Arc::new(AtomicBool::new(false)),
            },
        )
        .unwrap();
        assert!(started.elapsed() < Duration::from_secs(1));

        let pid: libc::pid_t = fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        while unsafe { libc::kill(pid, 0) } == 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        let _ = fs::remove_file(pid_file);
    }

    #[test]
    fn openssh_control_master_drop_is_bounded_and_reaps_child() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "axis-ssh-drop-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap_or("test")
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).unwrap();
        let fake = dir.join("ssh");
        let pid_file = dir.join("ssh.pid");
        fs::write(
            &fake,
            format!(
                "#!/bin/sh\ntrap '' TERM\necho $$ > '{}'\nwhile :; do :; done\n",
                pid_file.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
        let managed = write_managed_ssh_config().unwrap();
        let transport = OpenSshTransport {
            target: "peer".into(),
            managed_config: Some(managed),
            program: fake,
        };

        let started = Instant::now();
        drop(transport);
        assert!(started.elapsed() < Duration::from_secs(2));
        let pid: libc::pid_t = fs::read_to_string(pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn openssh_timeout_terminates_helper_child() {
        use std::os::unix::fs::PermissionsExt;

        let fake = std::env::temp_dir().join(format!("axis-ssh-timeout-{}", std::process::id()));
        let pid_file = PathBuf::from(format!("{}.pid", fake.display()));
        fs::write(
            &fake,
            "#!/bin/sh\necho $$ > \"$0.pid\"\nwhile :; do :; done\n",
        )
        .unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
        assert_helper_stopped(
            &OpenSshTransport::with_program("peer".into(), fake.clone()),
            HelperControl {
                timeout: Duration::from_millis(100),
                cancelled: Arc::new(AtomicBool::new(false)),
            },
            TransportErrorKind::Timeout,
        );
        let pid: libc::pid_t = fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        let _ = fs::remove_file(fake);
        let _ = fs::remove_file(pid_file);
    }

    #[test]
    fn netbird_cancellation_terminates_helper_child() {
        use std::os::unix::fs::PermissionsExt;

        let fake = std::env::temp_dir().join(format!("axis-netbird-cancel-{}", std::process::id()));
        let pid_file = PathBuf::from(format!("{}.pid", fake.display()));
        fs::write(
            &fake,
            "#!/bin/sh\necho $$ > \"$0.pid\"\nwhile :; do :; done\n",
        )
        .unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
        let cancelled = Arc::new(AtomicBool::new(false));
        let trigger = cancelled.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            trigger.store(true, Ordering::Relaxed);
        });
        assert_helper_stopped(
            &NetBirdTransport::with_program("peer".into(), fake.clone()),
            HelperControl {
                timeout: Duration::from_secs(1),
                cancelled,
            },
            TransportErrorKind::Cancelled,
        );
        let pid: libc::pid_t = fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1);
        let _ = fs::remove_file(fake);
        let _ = fs::remove_file(pid_file);
    }

    #[test]
    fn netbird_auth_failure_is_typed_and_sanitized() {
        use std::os::unix::fs::PermissionsExt;

        let fake = std::env::temp_dir().join(format!(
            "axis-netbird-auth-fake-{}-{}",
            std::process::id(),
            std::thread::current().name().unwrap_or("test")
        ));
        fs::write(
            &fake,
            "#!/bin/sh\nprintf 'authentication failed: private-device-code' >&2\nexit 1\n",
        )
        .unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
        let error = NetBirdTransport::with_program("peer".into(), fake.clone())
            .execute_helper(
                HelperCommand::HostControl { axis: "axis" },
                b"",
                HelperControl::default(),
            )
            .unwrap_err();
        assert_eq!(error.kind, TransportErrorKind::Authentication);
        assert!(!error.to_string().contains("private-device-code"));
        assert!(error.to_string().contains("netbird up"));
        assert!(error.to_string().len() < 160);
        let _ = fs::remove_file(fake);
    }

    #[test]
    fn helper_rejects_oversized_input_without_spawning() {
        let transport = OpenSshTransport::new("example".into(), false);
        let error = transport
            .execute_helper(
                HelperCommand::HostControl { axis: "axis" },
                &vec![0; MAX_HELPER_MESSAGE_BYTES + 1],
                HelperControl::default(),
            )
            .expect_err("oversized input");
        assert_eq!(error.kind, TransportErrorKind::Bounds);
    }

    #[test]
    fn helper_rejects_oversized_output() {
        let mut command = Command::new("/bin/sh");
        command.arg("-c").arg("head -c 65537 /dev/zero");
        let error = execute_helper_command(command, b"", HelperControl::default())
            .expect_err("oversized output");
        assert_eq!(error.kind, TransportErrorKind::Bounds);
    }

    #[test]
    fn helper_drains_stderr_while_uploading() {
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg("head -c 131072 /dev/zero >&2; cat >/dev/null; printf ok");
        let output = execute_helper_command(
            command,
            &vec![b'x'; MAX_HELPER_MESSAGE_BYTES],
            HelperControl::default(),
        )
        .expect("helper should not deadlock on full stderr pipe");
        assert_eq!(output.stdout, b"ok");
        assert_eq!(output.stderr.len(), MAX_HELPER_MESSAGE_BYTES + 1);
    }

    #[test]
    fn helper_failure_is_typed_without_exposing_stderr() {
        let mut command = Command::new("/bin/sh");
        command
            .arg("-c")
            .arg("printf 'Permission denied: secret-token' >&2; exit 255");
        let error = execute_helper_command(command, b"", HelperControl::default())
            .expect_err("authentication failure");
        assert_eq!(error.kind, TransportErrorKind::Authentication);
        assert!(!error.to_string().contains("secret-token"));
    }

    #[test]
    fn remote_bridge_command_uses_installed_binary() {
        let remote_axis = RemoteAxis::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        assert_eq!(
            remote_bridge_command(&remote_axis, crate::session::DEFAULT_SESSION_NAME),
            "exec \"$HOME/.local/bin/axis\" --session default remote-client-bridge"
        );
        assert_eq!(
            remote_bridge_command(&remote_axis, "work"),
            "exec \"$HOME/.local/bin/axis\" --session work remote-client-bridge"
        );
    }

    #[test]
    fn remote_lifecycle_commands_target_selected_session() {
        let remote_axis = RemoteAxis::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let prefix = "\"$HOME/.local/bin/axis\" --session work";

        assert_eq!(
            remote_server_status_command(&remote_axis, "work"),
            format!("{prefix} status server --json")
        );
        assert_eq!(
            remote_stop_command(&remote_axis, "work"),
            format!("{prefix} server stop")
        );
        assert_eq!(
            remote_live_handoff_command(&remote_axis, "work"),
            format!(
                "{prefix} server live-handoff --import-exe \"$HOME/.local/bin/axis\" --expected-protocol {} --expected-version {}",
                CURRENT_PROTOCOL,
                current_version()
            )
        );
    }

    #[test]
    fn named_connection_rejects_unvalidated_session_before_transport() {
        let error = prepare_named_connection(
            &crate::control_plane::ConnectionConfig::Local {
                default_session: None,
                keybindings: BTreeMap::new(),
            },
            "../wrong",
            false,
        )
        .err()
        .expect("invalid session must fail");

        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn remote_path_discovery_uses_path_binary() {
        let remote_axis = RemoteAxis::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let remote_axis =
            remote_axis_from_path_discovery(&remote_axis, "/usr/bin/axis\n").expect("path binary");

        assert_eq!(
            remote_bridge_command(&remote_axis, crate::session::DEFAULT_SESSION_NAME),
            "exec /usr/bin/axis --session default remote-client-bridge"
        );
    }

    #[test]
    fn remote_path_discovery_quotes_discovered_binary() {
        let remote_axis = RemoteAxis::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let remote_axis = remote_axis_from_path_discovery(&remote_axis, "/opt/axis bin/axis\n")
            .expect("path binary");

        assert_eq!(
            remote_bridge_command(&remote_axis, crate::session::DEFAULT_SESSION_NAME),
            "exec '/opt/axis bin/axis' --session default remote-client-bridge"
        );
    }

    #[test]
    fn remote_path_discovery_uses_macos_path_binary() {
        let remote_axis = RemoteAxis::for_platform(RemotePlatform {
            os: "macos",
            arch: "aarch64",
        });
        let remote_axis = remote_axis_from_path_discovery(&remote_axis, "/opt/homebrew/bin/axis\n")
            .expect("path binary");

        assert_eq!(
            remote_bridge_command(&remote_axis, crate::session::DEFAULT_SESSION_NAME),
            "exec /opt/homebrew/bin/axis --session default remote-client-bridge"
        );
        assert_eq!(remote_axis.platform.asset_key(), "macos-aarch64");
    }

    #[test]
    fn remote_path_discovery_reads_multiple_absolute_paths() {
        let remote_axis = RemoteAxis::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let candidates = remote_axiss_from_path_discovery(
            &remote_axis,
            "/usr/bin/axis\nbin/axis\n /opt/axis bin/axis\n",
        );

        assert_eq!(candidates.len(), 2);
        assert_eq!(candidates[0].shell_path, "/usr/bin/axis");
        assert_eq!(candidates[1].shell_path, "'/opt/axis bin/axis'");
    }

    #[test]
    fn remote_path_discovery_ignores_mise_shims() {
        let remote_axis = RemoteAxis::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let candidates = remote_axiss_from_path_discovery(
            &remote_axis,
            "/home/can/.local/share/mise/shims/axis\n/home/can/.local/share/mise/installs/axis/0.7.1/bin/axis\n",
        );

        assert_eq!(candidates.len(), 1);
        assert_eq!(
            candidates[0].shell_path,
            "/home/can/.local/share/mise/installs/axis/0.7.1/bin/axis"
        );
    }

    #[test]
    fn known_remote_binary_candidate_script_includes_mise_and_nix_paths() {
        let script = known_remote_binary_candidate_script(&RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });

        assert!(script.contains("emit \"$home/.local/bin/axis\""));
        assert!(!script.contains("mise/shims/axis"));
        assert!(script.contains(&format!("version={}", shell_quote(&current_version()))));
        assert!(script.contains("emit \"$home/.local/share/mise/installs/axis/$version/bin/axis\""));
        assert!(script.contains(
            "emit \"$home/.local/share/mise/installs/github-ogulcancelik-axis/$version/axis\""
        ));
        assert!(script.contains("emit \"$home/.nix-profile/bin/axis\""));
        assert!(script.contains("emit \"/etc/profiles/per-user/$user/bin/axis\""));
        assert!(script.contains("emit \"/run/current-system/sw/bin/axis\""));
        assert!(script.contains("emit \"/home/linuxbrew/.linuxbrew/bin/axis\""));
        assert!(!script.contains("emit \"/opt/homebrew/bin/axis\""));
    }

    #[test]
    fn known_remote_binary_candidate_script_includes_macos_homebrew_paths() {
        let script = known_remote_binary_candidate_script(&RemotePlatform {
            os: "macos",
            arch: "aarch64",
        });

        assert!(script.contains("emit \"/opt/homebrew/bin/axis\""));
        assert!(script.contains("emit \"/usr/local/bin/axis\""));
        assert!(!script.contains("emit \"/home/linuxbrew/.linuxbrew/bin/axis\""));
    }

    #[test]
    fn remote_path_discovery_quotes_single_quotes_in_discovered_binary() {
        let remote_axis = RemoteAxis::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let remote_axis = remote_axis_from_path_discovery(&remote_axis, "/opt/axis's/bin/axis\n")
            .expect("path binary");

        assert_eq!(
            remote_bridge_command(&remote_axis, crate::session::DEFAULT_SESSION_NAME),
            "exec '/opt/axis'\\''s/bin/axis' --session default remote-client-bridge"
        );
    }

    #[test]
    fn remote_path_discovery_ignores_relative_paths() {
        let remote_axis = RemoteAxis::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let remote_axis = remote_axis_from_path_discovery(&remote_axis, "bin/axis\n");

        assert!(remote_axis.is_none());
    }

    #[test]
    fn remote_path_discovery_ignores_empty_output() {
        let remote_axis = RemoteAxis::for_platform(RemotePlatform {
            os: "linux",
            arch: "x86_64",
        });
        let remote_axis = remote_axis_from_path_discovery(&remote_axis, "\n");

        assert!(remote_axis.is_none());
    }

    #[test]
    fn remote_shell_path_warning_accepts_managed_install() {
        assert!(remote_shell_resolves_managed_install(
            "/home/can/.local/bin/axis\n"
        ));
        assert!(remote_shell_resolves_managed_install(
            "/Users/can/.local/bin/axis\n"
        ));
        assert!(!remote_shell_resolves_managed_install(
            "/usr/local/bin/axis\n"
        ));
        assert!(!remote_shell_resolves_managed_install(""));
    }

    #[test]
    fn parse_client_status_json_reads_protocol() {
        assert_eq!(
            parse_client_status_json(r#"{"version":"x","protocol":8,"binary":"/bin/axis"}"#)
                .map(|status| status.protocol),
            Some(8)
        );
        assert!(parse_client_status_json(r#"{"protocol":"unknown"}"#).is_none());
    }

    #[test]
    fn parse_remote_server_status_json_reads_running_server() {
        assert_eq!(
            parse_remote_server_status_json(
                r#"{"status":"running","running":true,"version":"0.6.0","protocol":8,"capabilities":{"live_handoff":true,"detached_server_daemon":true}}"#
            )
            .unwrap(),
            RemoteServerStatus::Running {
                version: Some("0.6.0".into()),
                protocol: Some(8),
                live_handoff: true,
                detached_server_daemon: true
            }
        );
    }

    #[test]
    fn parse_remote_server_status_json_treats_missing_capability_as_old_server() {
        assert_eq!(
            parse_remote_server_status_json(
                r#"{"status":"running","running":true,"version":"0.6.0","protocol":8}"#
            )
            .unwrap(),
            RemoteServerStatus::Running {
                version: Some("0.6.0".into()),
                protocol: Some(8),
                live_handoff: false,
                detached_server_daemon: false
            }
        );
    }

    #[test]
    fn parse_remote_server_status_json_reads_stopped_server() {
        assert_eq!(
            parse_remote_server_status_json(
                r#"{"status":"not_running","running":false,"version":null,"protocol":null}"#
            )
            .unwrap(),
            RemoteServerStatus::NotRunning
        );
    }

    #[test]
    fn remote_update_manifest_uses_root_assets_for_latest_version() {
        let manifest: RemoteUpdateManifest = serde_json::from_str(
            r#"{
                "version": "1.2.3",
                "assets": {
                    "linux-x86_64": "https://example.com/latest"
                },
                "releases": {
                    "1.2.3": {
                        "assets": {
                            "linux-x86_64": "https://example.com/archive"
                        }
                    }
                }
            }"#,
        )
        .unwrap();

        assert_eq!(
            manifest
                .release_for_version("1.2.3")
                .and_then(|release| release.assets.get("linux-x86_64"))
                .map(RemoteAssetRef::url),
            Some("https://example.com/latest")
        );
    }

    #[test]
    fn remote_update_manifest_reads_archived_release_assets() {
        let manifest: RemoteUpdateManifest = serde_json::from_str(
            r#"{
                "version": "1.2.4",
                "assets": {
                    "linux-x86_64": "https://example.com/latest"
                },
                "releases": {
                    "1.2.3": {
                        "notes": "ignored",
                        "assets": {
                            "linux-x86_64": "https://example.com/archive"
                        }
                    }
                }
            }"#,
        )
        .unwrap();

        assert_eq!(
            manifest
                .release_for_version("1.2.3")
                .and_then(|release| release.assets.get("linux-x86_64"))
                .map(RemoteAssetRef::url),
            Some("https://example.com/archive")
        );
    }

    #[test]
    fn remote_update_manifest_uses_archived_release_protocol() {
        let manifest: RemoteUpdateManifest = serde_json::from_str(
            r#"{
                "version": "1.2.4",
                "protocol": 42,
                "assets": {
                    "linux-x86_64": "https://example.com/latest"
                },
                "releases": {
                    "1.2.3": {
                        "notes": "ignored",
                        "protocol": 41,
                        "assets": {
                            "linux-x86_64": "https://example.com/archive"
                        }
                    }
                }
            }"#,
        )
        .unwrap();

        assert_eq!(
            manifest
                .release_for_version("1.2.3")
                .and_then(|release| release.protocol),
            Some(41)
        );
    }

    #[test]
    fn remote_update_manifest_does_not_inherit_latest_protocol_for_archived_assets() {
        let manifest: RemoteUpdateManifest = serde_json::from_str(
            r#"{
                "version": "1.2.4",
                "protocol": 42,
                "assets": {
                    "linux-x86_64": "https://example.com/latest"
                },
                "releases": {
                    "1.2.3": {
                        "notes": "ignored",
                        "assets": {
                            "linux-x86_64": "https://example.com/archive"
                        }
                    }
                }
            }"#,
        )
        .unwrap();

        assert_eq!(
            manifest
                .release_for_version("1.2.3")
                .and_then(|release| release.protocol),
            None
        );
    }

    #[test]
    fn remote_preview_manifest_falls_back_to_archived_exact_build_assets() {
        let manifest: RemotePreviewManifest = serde_json::from_str(
            r#"{
                "build_id": "2026-06-06-new",
                "protocol": 12,
                "assets": {
                    "linux-x86_64": {
                        "url": "https://example.com/new",
                        "sha256": "new"
                    }
                },
                "builds": {
                    "2026-06-02-old": {
                        "protocol": 11,
                        "assets": {
                            "linux-x86_64": {
                                "url": "https://example.com/old",
                                "sha256": "old"
                            }
                        }
                    }
                }
            }"#,
        )
        .unwrap();

        let (protocol, assets) =
            preview_assets_for_build(&manifest, "2026-06-02-old").expect("archived build");
        let asset = assets.get("linux-x86_64").expect("asset");
        assert_eq!(protocol, 11);
        assert_eq!(asset.url(), "https://example.com/old");
        assert_eq!(asset.sha256(), Some("old"));
    }

    #[test]
    fn remote_named_attach_refuses_non_durable_server_for_supported_transports() {
        use std::os::unix::fs::PermissionsExt;

        let dir = std::env::temp_dir().join(format!(
            "axis-remote-durability-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("remote-shell");
        fs::write(
            &fake,
            format!(
                "#!/bin/sh\ncat >/dev/null\nprintf '%s\\n' '{{\"running\":true,\"version\":\"{}\",\"protocol\":{},\"capabilities\":{{\"live_handoff\":false,\"detached_server_daemon\":false}}}}'\n",
                current_version(),
                CURRENT_PROTOCOL
            ),
        )
        .unwrap();
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o700)).unwrap();
        let remote_axis = RemoteAxis::for_platform(RemotePlatform::local());

        fn assert_refused(transport: &impl RemoteBootstrapTransport, remote_axis: &RemoteAxis) {
            let error =
                ensure_remote_server_ready(transport, remote_axis, "work", false, false, false)
                    .unwrap_err();
            assert!(error.to_string().contains(
                "refusing to attach to remote session work because its server does not advertise observed durable ownership"
            ));
        }
        assert_refused(
            &OpenSshTransport::with_program("peer".into(), fake.clone()),
            &remote_axis,
        );
        assert_refused(
            &NetBirdTransport::with_program("peer".into(), fake),
            &remote_axis,
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn remote_server_restart_reason_requires_stop_for_protocol_mismatch() {
        assert_eq!(
            remote_server_restart_reason(Some(&current_version()), Some(0), true, false),
            Some(RemoteServerRestartReason::ProtocolMismatch)
        );
    }

    #[test]
    fn remote_server_restart_reason_allows_unchanged_compatible_server() {
        assert_eq!(
            remote_server_restart_reason(
                Some(&current_version()),
                Some(CURRENT_PROTOCOL),
                true,
                false
            ),
            None
        );
    }

    #[test]
    fn remote_server_restart_reason_requires_restart_for_old_daemon() {
        assert_eq!(
            remote_server_restart_reason(
                Some(&current_version()),
                Some(CURRENT_PROTOCOL),
                false,
                false
            ),
            Some(RemoteServerRestartReason::DaemonDetachMissing)
        );
    }

    #[test]
    fn remote_server_restart_reason_requires_restart_after_helper_update() {
        assert_eq!(
            remote_server_restart_reason(
                Some(&current_version()),
                Some(CURRENT_PROTOCOL),
                true,
                true
            ),
            Some(RemoteServerRestartReason::BinaryUpdated)
        );
    }

    #[test]
    fn remote_server_restart_reason_allows_compatible_version_mismatch() {
        assert_eq!(
            remote_server_restart_reason(Some("0.0.0"), Some(CURRENT_PROTOCOL), true, false),
            None
        );
        assert_eq!(
            remote_server_restart_reason(None, Some(CURRENT_PROTOCOL), true, false),
            None
        );
    }

    #[test]
    fn remote_server_restart_reason_allows_current_server() {
        assert_eq!(
            remote_server_restart_reason(
                Some(&current_version()),
                Some(CURRENT_PROTOCOL),
                true,
                false
            ),
            None
        );
    }

    #[test]
    fn remote_install_plan_keeps_compatible_running_server() {
        assert_eq!(
            remote_install_running_server_plan(
                Some(&current_version()),
                Some(CURRENT_PROTOCOL),
                true,
                false,
                false,
                false
            ),
            RemoteInstallRunningServerPlan::KeepRunning
        );
    }

    #[test]
    fn remote_install_plan_requires_stop_for_old_daemon() {
        assert_eq!(
            remote_install_running_server_plan(
                Some(&current_version()),
                Some(CURRENT_PROTOCOL),
                false,
                true,
                false,
                false
            ),
            RemoteInstallRunningServerPlan::StopRequired(
                RemoteServerRestartReason::DaemonDetachMissing
            )
        );
    }

    #[test]
    fn remote_install_plan_requires_stop_after_helper_update() {
        assert_eq!(
            remote_install_running_server_plan(
                Some(&current_version()),
                Some(CURRENT_PROTOCOL),
                true,
                true,
                false,
                false
            ),
            RemoteInstallRunningServerPlan::StopRequired(RemoteServerRestartReason::BinaryUpdated)
        );
    }

    #[test]
    fn remote_install_plan_ignores_semver_when_protocol_is_compatible() {
        assert_eq!(
            remote_install_running_server_plan(
                Some("0.0.0"),
                Some(CURRENT_PROTOCOL),
                true,
                false,
                false,
                false
            ),
            RemoteInstallRunningServerPlan::KeepRunning
        );
    }

    #[test]
    fn remote_install_plan_uses_live_handoff_for_incompatible_running_server() {
        assert_eq!(
            remote_install_running_server_plan(
                Some("0.0.0"),
                Some(CURRENT_PROTOCOL),
                true,
                true,
                true,
                true
            ),
            RemoteInstallRunningServerPlan::LiveHandoff
        );
    }

    #[test]
    fn install_source_description_uses_override_binary() {
        let platform = RemotePlatform {
            os: "linux",
            arch: "aarch64",
        };
        assert_eq!(
            install_source_description_for(&platform, Some(Path::new("/tmp/axis-aarch64")), false),
            "AXIS_REMOTE_BINARY (/tmp/axis-aarch64)"
        );
    }

    #[test]
    fn install_source_description_uses_local_binary_when_allowed() {
        let platform = RemotePlatform::local();

        assert_eq!(
            install_source_description_for(&platform, None, true),
            "the current local axis binary"
        );
    }

    #[test]
    fn install_source_description_uses_release_asset_when_local_binary_cannot_seed_remote() {
        let platform = RemotePlatform::local();

        assert_eq!(
            install_source_description_for(&platform, None, false),
            format!(
                "the {} {} asset for {}",
                current_version(),
                current_channel(),
                platform.asset_key()
            )
        );
    }

    #[test]
    fn resolve_install_source_uses_override_binary_without_temporary_cleanup() {
        let platform = RemotePlatform {
            os: "linux",
            arch: "aarch64",
        };
        let source = resolve_install_source(&platform, Some(PathBuf::from("/tmp/axis-aarch64")))
            .expect("override source");
        assert_eq!(source.path, PathBuf::from("/tmp/axis-aarch64"));
        assert!(source.temporary_dir.is_none());
    }

    fn remote_env_lock() -> &'static std::sync::Mutex<()> {
        static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
        LOCK.get_or_init(|| std::sync::Mutex::new(()))
    }

    fn socket_path_byte_len(path: &Path) -> usize {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().len()
    }

    #[test]
    fn host_status_resolves_only_compatible_executable() {
        let response = crate::control_plane::HostControlResponse::Success {
            version: crate::control_plane::HOST_CONTROL_PROTOCOL_VERSION,
            id: "test".into(),
            result: crate::control_plane::HostResult::HostStatus {
                axis_version: current_version(),
                protocol_version: crate::control_plane::HOST_CONTROL_PROTOCOL_VERSION,
                executable: "/opt/axis bin/axis".into(),
                capabilities: crate::control_plane::HostCapabilities {
                    host: vec!["inspect".into()],
                    session: vec!["inspect".into()],
                },
            },
        };
        let bytes = serde_json::to_vec(&response).unwrap();
        assert_eq!(
            compatible_host_executable(&bytes, "test").unwrap(),
            "/opt/axis bin/axis"
        );
        assert_eq!(
            compatible_host_executable(&bytes, "other")
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );

        let different_semver = crate::control_plane::HostControlResponse::Success {
            version: crate::control_plane::HOST_CONTROL_PROTOCOL_VERSION,
            id: "test".into(),
            result: crate::control_plane::HostResult::HostStatus {
                axis_version: "0.0.0".into(),
                protocol_version: crate::control_plane::HOST_CONTROL_PROTOCOL_VERSION,
                executable: "/opt/axis bin/axis".into(),
                capabilities: Default::default(),
            },
        };
        assert_eq!(
            compatible_host_executable(&serde_json::to_vec(&different_semver).unwrap(), "test")
                .unwrap(),
            "/opt/axis bin/axis"
        );
        let incompatible_protocol = crate::control_plane::HostControlResponse::Success {
            version: crate::control_plane::HOST_CONTROL_PROTOCOL_VERSION,
            id: "test".into(),
            result: crate::control_plane::HostResult::HostStatus {
                axis_version: current_version(),
                protocol_version: 0,
                executable: "/opt/axis bin/axis".into(),
                capabilities: Default::default(),
            },
        };
        assert_eq!(
            compatible_host_executable(
                &serde_json::to_vec(&incompatible_protocol).unwrap(),
                "test"
            )
            .unwrap_err()
            .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            compatible_host_executable(b"not-json", "test")
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn same_target_attachments_get_unique_socket_paths() {
        assert_ne!(
            local_forward_socket_path("dev", "default"),
            local_forward_socket_path("dev", "default")
        );
    }

    #[test]
    fn local_forward_socket_path_uses_readable_name_when_it_fits() {
        let _guard = remote_env_lock().lock().unwrap();
        // Short target + session leave plenty of room — keep the human-
        // readable form so the socket path stays grep-friendly.
        let path = local_forward_socket_path("dev", "default");
        let filename = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        assert!(
            filename.starts_with("axis-remote-"),
            "expected readable name, got {filename}"
        );
        assert!(filename.contains("-dev-default."), "got {filename}");
        assert!(
            fits_unix_socket_path(&path),
            "socket path too long: {} ({} bytes)",
            path.display(),
            socket_path_byte_len(&path)
        );
    }

    #[test]
    fn local_forward_socket_path_fits_in_sun_path() {
        let _guard = remote_env_lock().lock().unwrap();
        // Worst case for the readable form: macOS-style 49-char TMPDIR +
        // max-length sanitized components. Should fall back to the hashed
        // short name, which fits under TMPDIR.
        let target = "longish-host.example.com";
        let session = "a-fairly-long-session-name-here";
        let path = local_forward_socket_path(target, session);
        assert!(
            fits_unix_socket_path(&path),
            "socket path too long for sun_path: {} ({} bytes)",
            path.display(),
            socket_path_byte_len(&path)
        );
    }

    #[test]
    fn local_forward_socket_path_falls_back_to_tmp_when_dir_is_long() {
        let _guard = remote_env_lock().lock().unwrap();
        // Force a TMPDIR long enough that even the hashed short name cannot
        // fit inside it. The fallback should drop to /tmp.
        let prior = std::env::var_os("TMPDIR");
        let long_dir = std::env::temp_dir().join("a".repeat(80));
        let _ = fs::create_dir_all(&long_dir);
        std::env::set_var("TMPDIR", &long_dir);

        let path = local_forward_socket_path("longish-host.example.com", "default");
        let fits = fits_unix_socket_path(&path);
        let parent = path.parent().map(Path::to_path_buf);
        let filename = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();

        match prior {
            Some(v) => std::env::set_var("TMPDIR", v),
            None => std::env::remove_var("TMPDIR"),
        }
        let _ = fs::remove_dir_all(&long_dir);

        assert!(fits, "fallback path still overflows: {}", path.display());
        assert_eq!(parent.as_deref(), Some(Path::new("/tmp")));
        assert!(
            filename.starts_with("axis-r-"),
            "expected hashed fallback, got {filename}"
        );
    }

    #[test]
    fn install_source_cleanup_removes_temporary_directory() {
        let dir = std::env::temp_dir().join(format!(
            "axis-install-source-cleanup-test-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir(&dir).expect("create temp dir");
        let path = dir.join("axis.tmp");
        fs::write(&path, b"test").expect("write temp file");

        InstallSource::temporary(path, dir.clone()).cleanup();

        assert!(!dir.exists());
    }
}
