//! Axis Link TUI and terminal clients.
//!
//! Axis Link is the sole runtime client/server protocol.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, BufRead as _, Read as _, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;

use crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture,
};
use crossterm::execute;
use tracing::{debug, info};

use crate::protocol::axis_link_v1::carrier::{canonical_endpoint_path, LocalConnection};
use crate::protocol::axis_link_v1::client_runtime::{
    ClientHostEffect, ClientLinkRuntime, ClientRuntimeError, DrainAction,
};
use crate::protocol::axis_link_v1::core::encode_frame;
pub(crate) mod port_loopback;

use crate::protocol::axis_link_v1::generated::{
    self, envelope, input_event, presentation_control, snapshot, Domain, InputEvent,
    PresentationControl, PresentationEncoding, Role,
};

const MAX_KEYBINDING_REVISION_BYTES: usize = 4096;
const INITIAL_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const INITIAL_HANDSHAKE_PARK_TIMEOUT: Duration = Duration::from_millis(1);
const INITIAL_RECONNECT_QUIESCENCE: Duration = Duration::from_millis(500);

/// Invocation facts retained for the public startup contract. Typed Link drain/reconnect
/// owns future re-exec; the candidate client never falls back to legacy transport.
pub struct ClientLaunchContext {
    _executable: std::path::PathBuf,
    _args: Vec<std::ffi::OsString>,
    remote: bool,
    port_map_loopback: bool,
}

impl ClientLaunchContext {
    pub fn capture() -> io::Result<Self> {
        let connection = std::env::var(crate::remote::CONNECTION_CONTEXT_ENV_VAR).ok();
        let (remote, port_map_loopback) = port_map_launch_flags(connection.as_deref());
        Ok(Self {
            _executable: std::env::current_exe()?,
            _args: std::env::args_os().collect(),
            remote,
            port_map_loopback,
        })
    }
}

fn port_map_launch_flags(connection: Option<&str>) -> (bool, bool) {
    (
        connection.is_some(),
        connection.is_some_and(|value| value != "remote-no-port-map-loopback"),
    )
}

#[derive(Clone)]
enum LaunchMode {
    App,
    Attach { pane_id: String, takeover: bool },
    Observe { pane_id: String },
    Control { pane_id: String, takeover: bool },
}

impl LaunchMode {
    fn role(&self) -> Role {
        match self {
            Self::App => Role::FullApp,
            Self::Observe { .. } => Role::TerminalObserve,
            Self::Attach { .. } | Self::Control { .. } => Role::TerminalControl,
        }
    }

    fn pane_id(&self) -> Option<&str> {
        match self {
            Self::App => None,
            Self::Attach { pane_id, .. }
            | Self::Observe { pane_id }
            | Self::Control { pane_id, .. } => Some(pane_id),
        }
    }
}

#[derive(Debug)]
enum ClientEvent {
    Input(Vec<u8>),
    Resize(u16, u16, u32, u32),
    Scroll {
        event: InputEvent,
        attached: bool,
    },
    Mouse(InputEvent),
    ControlPlaneCompleted {
        generation: u64,
        result: generated::ClientControlPlaneResult,
    },
}

enum ConnectionAction {
    Drain(DrainAction),
    Switch {
        connection: LocalConnection,
        runtime: ClientLinkRuntime,
        server_instance_id: Vec<u8>,
        attachment: crate::connection::ClientAttachment,
    },
}

const CLIENT_CONTROL_PLANE_TIMEOUT: Duration = Duration::from_secs(30);
const INITIAL_TARGET_PROJECTION_TIMEOUT: Duration = Duration::from_secs(10);

fn spawn_control_plane_worker(
    event_tx: tokio::sync::mpsc::Sender<ClientEvent>,
    active_generation: Arc<AtomicU64>,
) -> std::sync::mpsc::SyncSender<(u64, generated::ClientControlPlaneRequest)> {
    spawn_control_plane_worker_with(
        event_tx,
        active_generation,
        CLIENT_CONTROL_PLANE_TIMEOUT,
        execute_control_plane_request,
    )
}

fn spawn_control_plane_worker_with(
    event_tx: tokio::sync::mpsc::Sender<ClientEvent>,
    active_generation: Arc<AtomicU64>,
    timeout: Duration,
    execute: impl Fn(generated::ClientControlPlaneRequest) -> generated::ClientControlPlaneResult
        + Send
        + Sync
        + 'static,
) -> std::sync::mpsc::SyncSender<(u64, generated::ClientControlPlaneRequest)> {
    let (tx, rx) = std::sync::mpsc::sync_channel::<(u64, generated::ClientControlPlaneRequest)>(8);
    let execute = Arc::new(execute);
    std::thread::spawn(move || {
        let mut circuit_open = false;
        while let Ok((generation, request)) = rx.recv() {
            if active_generation.load(Ordering::Acquire) != generation {
                continue;
            }
            let result = if circuit_open {
                control_plane_error_result(
                    request,
                    "control-plane worker is unavailable after a timed-out operation".into(),
                )
            } else {
                let fallback = request.clone();
                let panic_fallback = fallback.clone();
                let execute = execute.clone();
                let (result_tx, result_rx) = std::sync::mpsc::sync_channel(1);
                std::thread::spawn(move || {
                    let result =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| execute(request)))
                            .unwrap_or_else(|_| {
                                control_plane_error_result(
                                    panic_fallback,
                                    "control-plane worker panicked".into(),
                                )
                            });
                    let _ = result_tx.send(result);
                });
                match result_rx.recv_timeout(timeout) {
                    Ok(result) => result,
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        circuit_open = true;
                        control_plane_error_result(
                            fallback,
                            "control-plane operation timed out".into(),
                        )
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                        control_plane_error_result(
                            fallback,
                            "control-plane worker stopped unexpectedly".into(),
                        )
                    }
                }
            };
            if active_generation.load(Ordering::Acquire) != generation {
                continue;
            }
            if event_tx
                .blocking_send(ClientEvent::ControlPlaneCompleted { generation, result })
                .is_err()
            {
                break;
            }
        }
    });
    tx
}

fn execute_control_plane_request(
    mut request: generated::ClientControlPlaneRequest,
) -> generated::ClientControlPlaneResult {
    let operation = match request.operation.take() {
        Some(operation) => {
            match crate::protocol::client_control_plane::operation_from_link(operation) {
                Ok(operation) => operation,
                Err(error) => return control_plane_error_result(request, error),
            }
        }
        None => {
            return control_plane_error_result(request, "missing control-plane operation".into())
        }
    };
    let (catalog, reconnect, error) =
        crate::app::control_plane_runtime::execute_client_control_plane_operation(operation);
    generated::ClientControlPlaneResult {
        client_id: request.client_id,
        epoch: request.epoch,
        request_id: request.request_id,
        catalog: catalog.map(crate::protocol::client_control_plane::catalog_to_link),
        reconnect_session: reconnect
            .map(crate::protocol::client_control_plane::session_ref_to_link),
        error: error.map(bounded_control_plane_error),
    }
}

fn control_plane_error_result(
    request: generated::ClientControlPlaneRequest,
    error: String,
) -> generated::ClientControlPlaneResult {
    generated::ClientControlPlaneResult {
        client_id: request.client_id,
        epoch: request.epoch,
        request_id: request.request_id,
        error: Some(bounded_control_plane_error(error)),
        ..Default::default()
    }
}

fn bounded_control_plane_error(mut error: String) -> String {
    if error.len() > 1024 {
        let mut end = 1024;
        while !error.is_char_boundary(end) {
            end -= 1;
        }
        error.truncate(end);
    }
    error
}

#[derive(Default)]
struct ClientGraphics {
    server_instance_id: Vec<u8>,
    rendered_sequence: u64,
    rendered_objects: BTreeMap<String, BTreeSet<u32>>,
}

impl ClientGraphics {
    fn cleanup(&mut self, mut writer: impl Write) -> io::Result<()> {
        let ids = self
            .rendered_objects
            .values()
            .flatten()
            .copied()
            .collect::<BTreeSet<_>>();
        write_targeted_deletes(&mut writer, ids)?;
        self.rendered_objects.clear();
        self.rendered_sequence = 0;
        writer.flush()
    }
}

struct TerminalGuard {
    graphics: ClientGraphics,
    mouse_capture: bool,
}

impl TerminalGuard {
    fn enter(mouse: bool) -> io::Result<Self> {
        ratatui::init();
        crate::terminal_modes::clear_host_mouse_reporting(&mut io::stdout())?;
        if mouse {
            execute!(
                io::stdout(),
                EnableMouseCapture,
                EnableBracketedPaste,
                EnableFocusChange
            )?;
        } else {
            execute!(io::stdout(), EnableBracketedPaste, EnableFocusChange)?;
        }
        Ok(Self {
            graphics: ClientGraphics::default(),
            mouse_capture: mouse,
        })
    }

    fn set_mouse_capture(&mut self, enabled: bool) -> io::Result<()> {
        if self.mouse_capture == enabled {
            return Ok(());
        }
        if enabled {
            execute!(io::stdout(), EnableMouseCapture)?;
        } else {
            execute!(io::stdout(), DisableMouseCapture)?;
        }
        self.mouse_capture = enabled;
        Ok(())
    }
}

fn write_terminal_cleanup(mut writer: impl Write) -> io::Result<()> {
    execute!(
        writer,
        DisableFocusChange,
        DisableBracketedPaste,
        DisableMouseCapture
    )
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = self.graphics.cleanup(io::stdout());
        let _ = write_terminal_cleanup(io::stdout());
        let _ = crate::terminal_modes::clear_host_mouse_reporting(&mut io::stdout());
        ratatui::restore();
        let _ = io::stdout().write_all(b"\x1b[?25h\x1b[0 q");
        let _ = io::stdout().flush();
    }
}

pub fn run_client(launch: ClientLaunchContext) -> io::Result<()> {
    run_interactive(
        LaunchMode::App,
        launch.remote,
        launch.remote && launch.port_map_loopback,
    )
}

pub fn run_terminal_attach(pane_id: String, takeover: bool) -> io::Result<()> {
    run_interactive(LaunchMode::Attach { pane_id, takeover }, false, false)
}

pub fn run_terminal_session_observe(pane_id: String, cols: u16, rows: u16) -> io::Result<()> {
    run_line_client(LaunchMode::Observe { pane_id }, cols, rows)
}

pub fn run_terminal_session_control(
    pane_id: String,
    takeover: bool,
    cols: u16,
    rows: u16,
) -> io::Result<()> {
    run_line_client(LaunchMode::Control { pane_id, takeover }, cols, rows)
}

fn run_interactive(mode: LaunchMode, remote: bool, port_map_loopback: bool) -> io::Result<()> {
    init_logging();
    let config = crate::config::Config::load().config;
    let mouse = config.ui.mouse_capture || !matches!(mode, LaunchMode::App);
    let keybinding_revision = requested_keybinding_revision(&config, &mode)?;
    let (cols, rows, pixel_width, pixel_height) = terminal_geometry();
    let (connection, mut runtime, server_instance_id) =
        connect(mode.role(), keybinding_revision.clone())?;
    let mut terminal = TerminalGuard::enter(mouse)?;
    terminal.graphics.server_instance_id = server_instance_id;
    let mut host_controls = HostPresentationControls::new(&config, mouse);
    let result = run_link_loop(
        connection,
        &mut runtime,
        mode,
        (cols, rows, pixel_width, pixel_height),
        Some(&mut terminal),
        Some(&mut host_controls),
        keybinding_revision,
        remote,
        port_map_loopback,
    );
    if result.is_err() {
        let _ = terminal.graphics.cleanup(io::stdout());
    }
    drop(terminal);
    crate::logging::shutdown("client");
    result
}

fn run_line_client(mode: LaunchMode, cols: u16, rows: u16) -> io::Result<()> {
    init_logging();
    let (connection, mut runtime, _) = connect(mode.role(), None)?;
    run_link_loop(
        connection,
        &mut runtime,
        mode,
        (cols, rows, 0, 0),
        None,
        None,
        None,
        false,
        false,
    )
}

fn requested_keybinding_revision(
    config: &crate::config::Config,
    mode: &LaunchMode,
) -> io::Result<Option<String>> {
    requested_keybinding_revision_for(
        config,
        mode,
        std::env::var(crate::remote::REMOTE_KEYBINDINGS_ENV_VAR)
            .ok()
            .as_deref(),
    )
}

fn requested_keybinding_revision_for(
    config: &crate::config::Config,
    mode: &LaunchMode,
    remote_mode: Option<&str>,
) -> io::Result<Option<String>> {
    let local = matches!(mode, LaunchMode::App) && remote_mode.is_none_or(|value| value == "local");
    if !local {
        return Ok(None);
    }
    let revision = config
        .local_keybindings_profile_toml()
        .map_err(io::Error::other)?;
    if revision.len() > MAX_KEYBINDING_REVISION_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "normalized local keybindings exceed Axis Link limit",
        ));
    }
    Ok(Some(revision))
}

fn connect(
    role: Role,
    keybinding_revision: Option<String>,
) -> io::Result<(LocalConnection, ClientLinkRuntime, Vec<u8>)> {
    crate::logging::startup("client");
    let id = crate::protocol::axis_link_v1::new_identity()?;
    let runtime = ClientLinkRuntime::new(id, id, role, vec![PresentationEncoding::AnsiBytes])
        .map_err(client_runtime_error)?;
    connect_attempt(runtime, None, keybinding_revision.as_deref())
}

fn connect_attempt(
    runtime: ClientLinkRuntime,
    reconnect: Option<generated::ReconnectProof>,
    keybinding_revision: Option<&str>,
) -> io::Result<(LocalConnection, ClientLinkRuntime, Vec<u8>)> {
    let path = canonical_endpoint_path();
    connect_attempt_at(
        &path,
        runtime,
        reconnect,
        keybinding_revision,
        None,
        INITIAL_HANDSHAKE_TIMEOUT,
    )
}

fn connect_attempt_at(
    path: &std::path::Path,
    mut runtime: ClientLinkRuntime,
    reconnect: Option<generated::ReconnectProof>,
    keybinding_revision: Option<&str>,
    reconnect_target: Option<&crate::control_plane::ReconnectTarget>,
    timeout: Duration,
) -> io::Result<(LocalConnection, ClientLinkRuntime, Vec<u8>)> {
    info!(path = %path.display(), role = ?runtime.requested_role(), reconnect = reconnect.is_some(), "connecting through Axis Link");
    let mut connection = LocalConnection::connect_at(path).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "failed to connect to Axis Link at {}: {error}",
                path.display()
            ),
        )
    })?;
    connection.set_nonblocking()?;
    let deadline = Instant::now() + timeout;
    let expected_lineage = reconnect
        .as_ref()
        .map(|proof| proof.destination_server_lineage.clone());
    write_handshake_envelope(
        &mut connection,
        &runtime.hello_envelope(reconnect),
        deadline,
    )?;

    let mut hello = false;
    let mut baseline = false;
    let mut server_instance_id = Vec::new();
    while !(hello && baseline) {
        let envelope = read_handshake_envelope(&mut connection, deadline)?.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Axis Link closed during handshake",
            )
        })?;
        if let Some(envelope::Body::Close(close)) = envelope.body.as_ref() {
            if let Some(error) = server_close_error(close) {
                return Err(error);
            }
        }
        if expected_lineage
            .as_ref()
            .is_some_and(|expected| expected != &envelope.server_instance_id)
        {
            return Err(client_runtime_error(ClientRuntimeError::InvalidReconnect));
        }
        server_instance_id.clone_from(&envelope.server_instance_id);
        let is_hello = matches!(&envelope.body, Some(envelope::Body::ServerHello(_)));
        let is_baseline = matches!(
            &envelope.body,
            Some(envelope::Body::PresentationBaseline(_))
        );
        if is_baseline && !hello {
            return Err(client_runtime_error(ClientRuntimeError::InvalidHandshake));
        }
        hello |= is_hello;
        baseline |= is_baseline;
        runtime
            .accept_server_envelope(envelope)
            .map_err(client_runtime_error)?;
        flush_stream_outbound_sync(&mut connection, &mut runtime, deadline)?;
    }
    if let Some(target) = reconnect_target {
        target
            .validate()
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "invalid reconnect target"))?;
        let result =
            crate::protocol::client_control_plane::reconnect_result_to_link(1, 1, target, None);
        let envelope = runtime
            .control_plane_result(result)
            .map_err(client_runtime_error)?;
        write_handshake_envelope(&mut connection, &envelope, deadline)?;
    }
    write_handshake_envelope(
        &mut connection,
        &runtime
            .presentation_control(PresentationControl {
                control: Some(presentation_control::Control::KeybindingConfig(
                    generated::KeybindingConfig {
                        revision: keybinding_revision.unwrap_or_default().to_owned(),
                    },
                )),
            })
            .map_err(client_runtime_error)?,
        deadline,
    )?;
    if reconnect_target.is_some() {
        loop {
            let envelope =
                read_handshake_envelope(&mut connection, deadline)?.ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "Axis Link closed during reconnect acceptance",
                    )
                })?;
            if let Some(envelope::Body::Close(close)) = envelope.body.as_ref() {
                if let Some(error) = server_close_error(close) {
                    return Err(error);
                }
            }
            runtime
                .accept_server_envelope(envelope)
                .map_err(client_runtime_error)?;
            flush_stream_outbound_sync(&mut connection, &mut runtime, deadline)?;
            if let Some(request) = runtime.take_control_plane_request() {
                if crate::protocol::client_control_plane::is_reconnect_accept(&request) {
                    break;
                }
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "unexpected control-plane request during reconnect acceptance",
                ));
            }
        }
    }
    Ok((connection, runtime, server_instance_id))
}

fn initial_reconnect_quiescence(remaining: Duration) -> Option<Duration> {
    (remaining > INITIAL_RECONNECT_QUIESCENCE).then_some(INITIAL_RECONNECT_QUIESCENCE)
}

fn handshake_timeout() -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        "Axis Link initial handshake timed out",
    )
}

fn wait_for_handshake_io(deadline: Instant) -> io::Result<()> {
    if Instant::now() >= deadline {
        return Err(handshake_timeout());
    }
    std::thread::park_timeout(INITIAL_HANDSHAKE_PARK_TIMEOUT);
    Ok(())
}

fn read_handshake_envelope(
    connection: &mut LocalConnection,
    deadline: Instant,
) -> io::Result<Option<generated::Envelope>> {
    loop {
        if Instant::now() >= deadline {
            return Err(handshake_timeout());
        }
        match connection.read_envelope() {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                wait_for_handshake_io(deadline)?
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            result => return result,
        }
    }
}

fn write_handshake_envelope(
    connection: &mut LocalConnection,
    envelope: &generated::Envelope,
    deadline: Instant,
) -> io::Result<()> {
    let frame = encode_frame(envelope)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("{error:?}")))?;
    let mut offset = 0;
    while offset < frame.len() {
        if Instant::now() >= deadline {
            return Err(handshake_timeout());
        }
        match connection.write_partial(&frame[offset..]) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "Axis Link handshake closed",
                ))
            }
            Ok(written) => offset += written,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                wait_for_handshake_io(deadline)?
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn reconnect_connection(
    service: &crate::connection::ConnectionService,
    runtime: ClientLinkRuntime,
    target: &crate::control_plane::ReconnectTarget,
    keybinding_revision: Option<&str>,
) -> io::Result<ConnectionAction> {
    let attachment = service
        .begin_existing_reconnect_attachment(&target.session)
        .map_err(connection_error)?;
    let path = attachment
        .socket()
        .ok_or_else(|| io::Error::other("reconnect attachment has no carrier"))?
        .to_path_buf();
    let (connection, runtime, server_instance_id) = connect_attempt_at(
        &path,
        runtime,
        None,
        keybinding_revision,
        Some(target),
        INITIAL_HANDSHAKE_TIMEOUT,
    )?;
    Ok(ConnectionAction::Switch {
        connection,
        runtime,
        server_instance_id,
        attachment,
    })
}

fn connection_error(error: crate::connection::ConnectionError) -> io::Error {
    io::Error::other(format!("{}: {}", error.code, error.message))
}

fn release_inherited_attachment() {
    #[cfg(unix)]
    if let Some(marker) = std::env::var_os(crate::remote::HANDOFF_READY_MARKER_ENV_VAR) {
        let _ = std::fs::write(marker, b"ready");
        std::env::remove_var(crate::remote::HANDOFF_READY_MARKER_ENV_VAR);
    }
}

fn run_link_loop(
    mut connection: LocalConnection,
    runtime: &mut ClientLinkRuntime,
    mode: LaunchMode,
    geometry: (u16, u16, u32, u32),
    mut terminal: Option<&mut TerminalGuard>,
    mut host_controls: Option<&mut HostPresentationControls>,
    keybinding_revision: Option<String>,
    remote: bool,
    port_map_loopback: bool,
) -> io::Result<()> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(io::Error::other)?;
    rt.block_on(async {
        let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(128);
        let stop = Arc::new(AtomicBool::new(false));
        let interactive = terminal.is_some();
        let has_event_readers = interactive || matches!(mode, LaunchMode::Control { .. });
        let mut line_reader_done = None;
        let control_plane_generation = Arc::new(AtomicU64::new(0));
        let control_plane_worker = spawn_control_plane_worker(
            event_tx.clone(),
            control_plane_generation.clone(),
        );
        if interactive {
            spawn_stdin_reader(event_tx.clone(), stop.clone());
            spawn_resize_reader(event_tx.clone(), stop.clone(), geometry);
        } else if matches!(mode, LaunchMode::Control { .. }) {
            let (done_tx, done_rx) = tokio::sync::oneshot::channel();
            spawn_line_reader(event_tx.clone(), stop.clone(), done_tx);
            line_reader_done = Some(done_rx);
        }
        drop(event_tx);

        let connection_service = matches!(mode, LaunchMode::App)
            .then(|| {
                crate::connection::ConnectionService::from_config(
                    &crate::config::Config::load().config,
                )
                .map_err(connection_error)
            })
            .transpose()?;
        let mut active_attachment: Option<crate::connection::ClientAttachment> = None;
        let mut projection_deadline: Option<Instant> = None;
        let mut connection_generation = 0_u64;
        let mut port_loopback = port_loopback::PortLoopback::new(
            port_map_loopback && matches!(mode, LaunchMode::App),
        );
        let result = 'connections: loop {
            connection_generation = connection_generation.wrapping_add(1);
            let active_generation = connection_generation;
            control_plane_generation.store(active_generation, Ordering::Release);
            let mut transport = connection.spawn_tasks()?;
            let connection_result: io::Result<Option<ConnectionAction>> = async {
            let mut target_ready = try_send_initial_control(
                runtime,
                &transport.outbound,
                &mode,
                geometry,
            )
            .await?;
            if target_ready {
                projection_deadline = None;
            } else if projection_deadline.is_none() {
                projection_deadline = Some(Instant::now() + INITIAL_TARGET_PROJECTION_TIMEOUT);
            }
            port_loopback.reconcile(runtime);
            render_projection(runtime, terminal.as_deref_mut().map(|value| &mut value.graphics))?;
            if let (Some(terminal), Some(controls)) =
                (terminal.as_deref_mut(), host_controls.as_deref_mut())
            {
                apply_client_effects(runtime, terminal, controls)?;
                flush_stream_outbound(runtime, &transport.outbound).await?;
            }

            let action = loop {
                tokio::select! {
                    incoming = transport.inbound.recv() => {
                        let Some(incoming) = incoming else {
                            if !target_ready {
                                return Err(projection_not_ready("focused target before Axis Link closed"));
                            }
                            break None;
                        };
                        let envelope = incoming?;
                        let close = match &envelope.body {
                            Some(envelope::Body::Close(close)) => Some(close.clone()),
                            _ => None,
                        };
                        let baseline = matches!(&envelope.body, Some(envelope::Body::PresentationBaseline(_)));
                        let closing = matches!(&envelope.body, Some(envelope::Body::Close(_) | envelope::Body::Drain(_)));
                        if let Some(graphics) = terminal.as_deref_mut().map(|value| &mut value.graphics) {
                            let reset = graphics.server_instance_id != envelope.server_instance_id;
                            if baseline || closing || reset {
                                graphics.cleanup(io::stdout())?;
                            }
                            if reset {
                                if let Some(controls) = host_controls.as_deref_mut() {
                                    controls.reset();
                                }
                            }
                            graphics.server_instance_id.clone_from(&envelope.server_instance_id);
                        }
                        runtime.accept_server_envelope(envelope).map_err(client_runtime_error)?;
                        if let Some(close) = close {
                            if let Some(error) = server_close_error(&close) {
                                return Err(error);
                            }
                        }
                        let mut reconnect = None;
                        while let Some(request) = runtime.take_control_plane_request() {
                            if let Some(target) = crate::protocol::client_control_plane::reconnect_request_from_link(&request) {
                                reconnect = Some((request, target));
                                break;
                            }
                            let failed = match control_plane_worker
                                .try_send((active_generation, request))
                            {
                                Ok(()) => None,
                                Err(std::sync::mpsc::TrySendError::Full((_, request))) => {
                                    Some((request, "control-plane worker queue is full"))
                                }
                                Err(std::sync::mpsc::TrySendError::Disconnected((_, request))) => {
                                    Some((request, "control-plane worker is unavailable"))
                                }
                            };
                            if let Some((request, error)) = failed {
                                let result = control_plane_error_result(request, error.into());
                                transport.outbound.send(
                                    runtime.control_plane_result(result).map_err(client_runtime_error)?
                                ).await.map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "Axis Link writer closed"))?;
                            }
                        }
                        if let Some((request, target)) = reconnect {
                            let result = match connection_service.as_ref() {
                                Some(service) => {
                                    let service = service.clone();
                                    let replacement = runtime
                                        .reconnect_runtime(crate::protocol::axis_link_v1::new_identity()?)
                                        .map_err(client_runtime_error)?;
                                    let reconnect_target = target.clone();
                                    let keybinding_revision = keybinding_revision.clone();
                                    tokio::task::spawn_blocking(move || {
                                        reconnect_connection(
                                            &service,
                                            replacement,
                                            &reconnect_target,
                                            keybinding_revision.as_deref(),
                                        )
                                    })
                                    .await
                                    .map_err(|error| io::Error::other(format!("reconnect worker failed: {error}")))?
                                }
                                None => Err(io::Error::other("reconnect requires a FullApp connection")),
                            };
                            let error = result.as_ref().err().map(ToString::to_string);
                            transport.outbound.send(
                                runtime.control_plane_result(
                                    crate::protocol::client_control_plane::reconnect_result_to_link(
                                        request.client_id,
                                        request.epoch,
                                        &target,
                                        error,
                                    ),
                                ).map_err(client_runtime_error)?
                            ).await.map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "Axis Link writer closed"))?;
                            if let Ok(action) = result {
                                break Some(action);
                            }
                        }
                        port_loopback.reconcile(runtime);
                        port_loopback.tick(runtime)?;
                        flush_stream_outbound(runtime, &transport.outbound).await?;
                        if !target_ready {
                            target_ready = try_send_initial_control(
                                runtime,
                                &transport.outbound,
                                &mode,
                                geometry,
                            )
                            .await?;
                            if target_ready {
                                projection_deadline = None;
                            }
                        }
                        if let Some(action) = runtime.take_drain_action() {
                            tokio::time::sleep(Duration::from_millis(10)).await;
                            break Some(ConnectionAction::Drain(action));
                        }
                        if closing {
                            if !target_ready {
                                return Err(projection_not_ready("focused target before Axis Link closed"));
                            }
                            break None;
                        }
                        render_projection(runtime, terminal.as_deref_mut().map(|value| &mut value.graphics))?;
                        if let (Some(terminal), Some(controls)) =
                            (terminal.as_deref_mut(), host_controls.as_deref_mut())
                        {
                            apply_client_effects(runtime, terminal, controls)?;
                            flush_stream_outbound(runtime, &transport.outbound).await?;
                        }
                    }
                    _ = async {
                        if let Some(deadline) = projection_deadline {
                            tokio::time::sleep_until(deadline.into()).await;
                        } else {
                            std::future::pending::<()>().await;
                        }
                    }, if !target_ready => {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "Axis Link focused target projection was not ready before the deadline",
                        ));
                    }
                    _ = async {
                        match line_reader_done.as_mut() {
                            Some(done) => { let _ = done.await; }
                            None => std::future::pending().await,
                        }
                    } => break None,
                    _ = tokio::time::sleep(Duration::from_millis(10)), if port_map_loopback => {
                        port_loopback.tick(runtime)?;
                        flush_stream_outbound(runtime, &transport.outbound).await?;
                    }
                    event = event_rx.recv(), if target_ready && has_event_readers => {
                        let Some(event) = event else { break None };
                        match event {
                            ClientEvent::Input(bytes) => {
                                if remote && matches!(mode, LaunchMode::App) && image_paste_trigger(&bytes) {
                                    debug!("remote clipboard image paste trigger received");
                                    if let Some(image) = crate::platform::read_clipboard_image() {
                                        debug!(bytes = image.bytes.len(), media = image.extension, "starting canonical clipboard blob upload");
                                        if let Ok(offer) = runtime.cache_clipboard_image(image.bytes, image.extension) {
                                            runtime.start_clipboard_upload(&offer.object_id, None).map_err(client_runtime_error)?;
                                            flush_stream_outbound(runtime, &transport.outbound).await?;
                                            continue;
                                        }
                                    }
                                    debug!("remote clipboard image paste trigger had no valid bounded image");
                                }
                                let (pane_id, generation) = input_target(runtime, &mode)?;
                                let events = if matches!(mode, LaunchMode::App) {
                                    normalized_input_events(&bytes)
                                } else {
                                    vec![raw_input_event(bytes)]
                                };
                                let envelope = runtime.input_batch(pane_id, generation, events).map_err(client_runtime_error)?;
                                transport.outbound.send(envelope).await.map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "Axis Link writer closed"))?;
                            }
                            ClientEvent::Resize(cols, rows, pixel_width, pixel_height) => {
                                send_resize(runtime, &transport.outbound, &mode, (cols, rows, pixel_width, pixel_height)).await?;
                            }
                            ClientEvent::Mouse(event) => {
                                send_input_events(runtime, &transport.outbound, &mode, vec![event]).await?;
                            }
                            ClientEvent::Scroll { event, attached } => {
                                let (pane_id, _) = input_target(runtime, &mode)?;
                                let control = PresentationControl {
                                    control: Some(presentation_control::Control::ScrollAttach(
                                        generated::ScrollAttach { pane_id, attached },
                                    )),
                                };
                                transport.outbound.send(runtime.presentation_control(control).map_err(client_runtime_error)?).await.map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "Axis Link writer closed"))?;
                                send_input_events(runtime, &transport.outbound, &mode, vec![event]).await?;
                            }
                            ClientEvent::ControlPlaneCompleted { generation, result }
                                if generation == active_generation =>
                            {
                                transport.outbound.send(
                                    runtime.control_plane_result(result).map_err(client_runtime_error)?
                                ).await.map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "Axis Link writer closed"))?;
                            }
                            ClientEvent::ControlPlaneCompleted { .. } => {}
                        }
                    }
                }
            };
            Ok(action)
            }
            .await;
            control_plane_generation.store(0, Ordering::Release);
            if matches!(&connection_result, Ok(Some(ConnectionAction::Switch { .. }))) {
                transport.flush_close().await;
            } else {
                transport.hard_close().await;
            }
            port_loopback.shutdown();
            let Some(action) = connection_result? else { break 'connections Ok(()) };
            match action {
                ConnectionAction::Switch {
                    connection: next_connection,
                    runtime: next_runtime,
                    server_instance_id,
                    attachment,
                } => {
                    release_inherited_attachment();
                    let _ = active_attachment.replace(attachment);
                    connection = next_connection;
                    *runtime = next_runtime;
                    projection_deadline = None;
                    if let Some(graphics) = terminal.as_deref_mut().map(|value| &mut value.graphics) {
                        graphics.cleanup(io::stdout())?;
                        graphics.server_instance_id = server_instance_id;
                    }
                    if let Some(controls) = host_controls.as_deref_mut() {
                        controls.reset();
                    }
                    continue 'connections;
                }
                ConnectionAction::Drain(DrainAction::Exit) => break 'connections Ok(()),
                ConnectionAction::Drain(DrainAction::Reconnect { proof, deadline }) => {
                    if let Some(graphics) = terminal.as_deref_mut().map(|value| &mut value.graphics) {
                        graphics.cleanup(io::stdout())?;
                        graphics.server_instance_id.clear();
                    }
                    // Drain carries the transferable nonce plan before the replacement listener
                    // can bind; avoid spending bridge generations reconnecting to the stale socket.
                    if let Some(delay) = initial_reconnect_quiescence(
                        deadline.saturating_duration_since(Instant::now()),
                    ) {
                        tokio::time::sleep(delay).await;
                    }
                    runtime.close();
                    let reconnect_started = Instant::now();
                    let mut attempt = 0_u64;
                    info!(
                        attempt,
                        elapsed_ms = reconnect_started.elapsed().as_millis(),
                        deadline_remaining_ms = deadline.saturating_duration_since(Instant::now()).as_millis(),
                        "Axis Link reconnect start"
                    );
                    let mut replacement = runtime
                        .reconnect_runtime(crate::protocol::axis_link_v1::new_identity()?)
                        .map_err(client_runtime_error)?;
                    loop {
                        attempt = attempt.saturating_add(1);
                        info!(
                            attempt,
                            elapsed_ms = reconnect_started.elapsed().as_millis(),
                            deadline_remaining_ms = deadline.saturating_duration_since(Instant::now()).as_millis(),
                            "Axis Link reconnect attempt"
                        );
                        match connect_attempt(
                            replacement,
                            Some(proof.clone()),
                            keybinding_revision.as_deref(),
                        ) {
                            Ok((next_connection, next_runtime, server_instance_id)) => {
                                info!(
                                    attempt,
                                    elapsed_ms = reconnect_started.elapsed().as_millis(),
                                    deadline_remaining_ms = deadline.saturating_duration_since(Instant::now()).as_millis(),
                                    outcome = "success",
                                    "Axis Link reconnect result"
                                );
                                connection = next_connection;
                                *runtime = next_runtime;
                                projection_deadline = Some(deadline);
                                if let Some(graphics) = terminal.as_deref_mut().map(|value| &mut value.graphics) {
                                    graphics.server_instance_id = server_instance_id;
                                }
                                if let Some(controls) = host_controls.as_deref_mut() {
                                    controls.reset();
                                }
                                continue 'connections;
                            }
                            Err(error) if Instant::now() < deadline && reconnect_retryable(&error) => {
                                info!(
                                    attempt,
                                    elapsed_ms = reconnect_started.elapsed().as_millis(),
                                    deadline_remaining_ms = deadline.saturating_duration_since(Instant::now()).as_millis(),
                                    outcome = "retry",
                                    error_kind = ?error.kind(),
                                    "Axis Link reconnect result"
                                );
                                replacement = runtime
                                    .reconnect_runtime(crate::protocol::axis_link_v1::new_identity()?)
                                    .map_err(client_runtime_error)?;
                                tokio::time::sleep(Duration::from_millis(50)).await;
                            }
                            Err(error) => {
                                info!(
                                    attempt,
                                    elapsed_ms = reconnect_started.elapsed().as_millis(),
                                    deadline_remaining_ms = deadline.saturating_duration_since(Instant::now()).as_millis(),
                                    outcome = "failed",
                                    error_kind = ?error.kind(),
                                    "Axis Link reconnect result"
                                );
                                break 'connections Err(io::Error::new(
                                    error.kind(),
                                    format!("Axis Link reconnect failed without fallback: {error}"),
                                ));
                            }
                        }
                    }
                }
            }
        };
        stop.store(true, Ordering::Release);
        if let Some(graphics) = terminal.as_deref_mut().map(|value| &mut value.graphics) {
            let _ = graphics.cleanup(io::stdout());
        }
        runtime.close();
        result
    })
}

fn raw_input_event(data: Vec<u8>) -> InputEvent {
    InputEvent {
        event: Some(input_event::Event::Raw(generated::RawInput { data })),
    }
}

fn normalized_input_events(data: &[u8]) -> Vec<InputEvent> {
    let events = crate::raw_input::parse_raw_input_bytes_sync(data);
    let normalized = events
        .into_iter()
        .map(|event| match event {
            crate::raw_input::RawInputEvent::Key(key) => Some(InputEvent {
                event: Some(input_event::Event::Key(generated::KeyEvent {
                    key: link_key_name(key.code)?,
                    modifiers: u32::from(key.modifiers.bits()),
                    repeat: key.kind == crossterm::event::KeyEventKind::Repeat,
                })),
            }),
            crate::raw_input::RawInputEvent::Mouse(mouse) => Some(InputEvent {
                event: Some(input_event::Event::Mouse(generated::MouseEvent {
                    column: u32::from(mouse.column),
                    row: u32::from(mouse.row),
                    button: link_mouse_button(mouse.kind),
                    modifiers: u32::from(mouse.modifiers.bits()),
                    action: link_mouse_action(mouse.kind)?.to_owned(),
                })),
            }),
            crate::raw_input::RawInputEvent::Paste(text) => Some(InputEvent {
                event: Some(input_event::Event::Paste(generated::PasteEvent { text })),
            }),
            crate::raw_input::RawInputEvent::OuterFocusGained => Some(InputEvent {
                event: Some(input_event::Event::Focus(generated::FocusEvent {
                    focused: true,
                })),
            }),
            crate::raw_input::RawInputEvent::OuterFocusLost => Some(InputEvent {
                event: Some(input_event::Event::Focus(generated::FocusEvent {
                    focused: false,
                })),
            }),
            _ => None,
        })
        .collect::<Option<Vec<_>>>();
    normalized
        .filter(|events| !events.is_empty())
        .unwrap_or_else(|| vec![raw_input_event(data.to_vec())])
}

fn link_key_name(code: crossterm::event::KeyCode) -> Option<String> {
    use crossterm::event::KeyCode;
    Some(match code {
        KeyCode::Char(ch) => format!("char:{ch}"),
        KeyCode::F(number) => format!("f:{number}"),
        KeyCode::Backspace => "backspace".to_owned(),
        KeyCode::Enter => "enter".to_owned(),
        KeyCode::Left => "left".to_owned(),
        KeyCode::Right => "right".to_owned(),
        KeyCode::Up => "up".to_owned(),
        KeyCode::Down => "down".to_owned(),
        KeyCode::Home => "home".to_owned(),
        KeyCode::End => "end".to_owned(),
        KeyCode::PageUp => "page_up".to_owned(),
        KeyCode::PageDown => "page_down".to_owned(),
        KeyCode::Tab => "tab".to_owned(),
        KeyCode::BackTab => "back_tab".to_owned(),
        KeyCode::Delete => "delete".to_owned(),
        KeyCode::Insert => "insert".to_owned(),
        KeyCode::Esc => "esc".to_owned(),
        KeyCode::Null => "null".to_owned(),
        _ => return None,
    })
}

fn link_mouse_button(kind: crossterm::event::MouseEventKind) -> u32 {
    use crossterm::event::{MouseButton, MouseEventKind};
    match kind {
        MouseEventKind::Down(MouseButton::Left)
        | MouseEventKind::Up(MouseButton::Left)
        | MouseEventKind::Drag(MouseButton::Left) => 1,
        MouseEventKind::Down(MouseButton::Middle)
        | MouseEventKind::Up(MouseButton::Middle)
        | MouseEventKind::Drag(MouseButton::Middle) => 2,
        MouseEventKind::Down(MouseButton::Right)
        | MouseEventKind::Up(MouseButton::Right)
        | MouseEventKind::Drag(MouseButton::Right) => 3,
        _ => 0,
    }
}

fn link_mouse_action(kind: crossterm::event::MouseEventKind) -> Option<&'static str> {
    use crossterm::event::MouseEventKind;
    Some(match kind {
        MouseEventKind::Down(_) => "down",
        MouseEventKind::Up(_) => "up",
        MouseEventKind::Drag(_) => "drag",
        MouseEventKind::Moved => "moved",
        MouseEventKind::ScrollUp => "scroll_up",
        MouseEventKind::ScrollDown => "scroll_down",
        MouseEventKind::ScrollLeft => "scroll_left",
        MouseEventKind::ScrollRight => "scroll_right",
    })
}

fn reconnect_retryable(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::TimedOut
            | io::ErrorKind::WouldBlock
            | io::ErrorKind::UnexpectedEof
    )
}

async fn send_resize(
    runtime: &mut ClientLinkRuntime,
    outbound: &tokio::sync::mpsc::Sender<generated::Envelope>,
    mode: &LaunchMode,
    (cols, rows, pixel_width, pixel_height): (u16, u16, u32, u32),
) -> io::Result<()> {
    send_input_events(
        runtime,
        outbound,
        mode,
        vec![resize_input_event(cols, rows, pixel_width, pixel_height)],
    )
    .await
}

async fn send_input_events(
    runtime: &mut ClientLinkRuntime,
    outbound: &tokio::sync::mpsc::Sender<generated::Envelope>,
    mode: &LaunchMode,
    events: Vec<InputEvent>,
) -> io::Result<()> {
    let (pane_id, generation) = input_target(runtime, mode)?;
    outbound
        .send(
            runtime
                .input_batch(pane_id, generation, events)
                .map_err(client_runtime_error)?,
        )
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "Axis Link writer closed"))
}

fn resize_input_event(cols: u16, rows: u16, pixel_width: u32, pixel_height: u32) -> InputEvent {
    InputEvent {
        event: Some(input_event::Event::Resize(generated::ResizeEvent {
            dimensions: Some(generated::Dimensions {
                columns: u32::from(cols),
                rows: u32::from(rows),
                pixel_width,
                pixel_height,
            }),
        })),
    }
}

async fn try_send_initial_control(
    runtime: &mut ClientLinkRuntime,
    outbound: &tokio::sync::mpsc::Sender<generated::Envelope>,
    mode: &LaunchMode,
    geometry: (u16, u16, u32, u32),
) -> io::Result<bool> {
    if !matches!(mode, LaunchMode::Observe { .. }) {
        match input_target(runtime, mode) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(error) => return Err(error),
        }
    }
    let control = match mode {
        LaunchMode::App => {
            send_resize(runtime, outbound, mode, geometry).await?;
            return Ok(true);
        }
        LaunchMode::Observe { pane_id } => {
            presentation_control::Control::TerminalObserve(generated::TerminalObserve {
                pane_id: pane_id.clone(),
                dimensions: Some(generated::Dimensions {
                    columns: u32::from(geometry.0),
                    rows: u32::from(geometry.1),
                    pixel_width: geometry.2,
                    pixel_height: geometry.3,
                }),
            })
        }
        LaunchMode::Attach { pane_id, takeover } | LaunchMode::Control { pane_id, takeover } => {
            if *takeover {
                presentation_control::Control::TerminalTakeover(generated::TerminalTakeover {
                    pane_id: pane_id.clone(),
                    expected_ownership_generation: pane_generation(runtime, pane_id)?,
                })
            } else {
                presentation_control::Control::TerminalAttach(generated::TerminalAttach {
                    pane_id: pane_id.clone(),
                })
            }
        }
    };
    outbound
        .send(
            runtime
                .presentation_control(PresentationControl {
                    control: Some(control),
                })
                .map_err(client_runtime_error)?,
        )
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "Axis Link writer closed"))?;
    if !matches!(mode, LaunchMode::Observe { .. }) {
        send_resize(runtime, outbound, mode, geometry).await?;
    }
    Ok(true)
}

fn input_target(runtime: &ClientLinkRuntime, mode: &LaunchMode) -> io::Result<(String, u64)> {
    if matches!(mode, LaunchMode::App) {
        return Ok((runtime.app_input_target(), 1));
    }
    if let Some(pane_id) = mode.pane_id() {
        return Ok((pane_id.to_owned(), pane_generation(runtime, pane_id)?));
    }

    let Some(snapshot::Value::Session(session)) = runtime.runtime_state.value(Domain::Session)
    else {
        return Err(projection_not_ready("session"));
    };
    let workspace_id = session
        .focused_workspace_id
        .as_deref()
        .ok_or_else(|| projection_not_ready("focused workspace"))?;
    let Some(snapshot::Value::Workspaces(workspaces)) =
        runtime.runtime_state.value(Domain::Workspaces)
    else {
        return Err(projection_not_ready("workspaces"));
    };
    let tab_id = workspaces
        .workspaces
        .iter()
        .find(|workspace| workspace.workspace_id == workspace_id)
        .and_then(|workspace| workspace.focused_tab_id.as_deref())
        .ok_or_else(|| projection_not_ready("focused tab"))?;
    let Some(snapshot::Value::Tabs(tabs)) = runtime.runtime_state.value(Domain::Tabs) else {
        return Err(projection_not_ready("tabs"));
    };
    let pane_id = tabs
        .tabs
        .iter()
        .find(|tab| tab.workspace_id == workspace_id && tab.tab_id == tab_id)
        .and_then(|tab| tab.focused_pane_id.as_deref())
        .ok_or_else(|| projection_not_ready("focused pane"))?;
    Ok((pane_id.to_owned(), pane_generation(runtime, pane_id)?))
}

fn pane_generation(runtime: &ClientLinkRuntime, pane_id: &str) -> io::Result<u64> {
    let Some(snapshot::Value::Panes(panes)) = runtime.runtime_state.value(Domain::Panes) else {
        return Err(projection_not_ready("panes"));
    };
    panes
        .panes
        .iter()
        .find(|pane| pane.pane_id == pane_id)
        .map(|pane| pane.ownership_generation)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("Axis Link pane {pane_id} is unavailable"),
            )
        })
}

fn projection_not_ready(target: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::WouldBlock,
        format!("Axis Link {target} projection is not ready"),
    )
}

fn flush_stream_outbound_sync(
    connection: &mut LocalConnection,
    runtime: &mut ClientLinkRuntime,
    deadline: Instant,
) -> io::Result<()> {
    while let Some(envelope) = runtime.take_stream_outbound() {
        write_handshake_envelope(connection, &envelope, deadline)?;
    }
    Ok(())
}

async fn flush_stream_outbound(
    runtime: &mut ClientLinkRuntime,
    outbound: &tokio::sync::mpsc::Sender<generated::Envelope>,
) -> io::Result<()> {
    while let Some(envelope) = runtime.take_stream_outbound() {
        outbound
            .send(envelope)
            .await
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "Axis Link writer closed"))?;
    }
    Ok(())
}

fn render_projection(
    runtime: &mut ClientLinkRuntime,
    graphics: Option<&mut ClientGraphics>,
) -> io::Result<()> {
    let Some(bytes) = runtime.presentation.ansi() else {
        return Ok(());
    };
    let sequence = runtime.presentation.frame_sequence();
    let Some(graphics) = graphics else {
        let dimensions = runtime.presentation.dimensions();
        let value = serde_json::json!({
            "type": "terminal.frame",
            "seq": sequence,
            "encoding": "ansi",
            "width": dimensions.map_or(0, |value| value.columns),
            "height": dimensions.map_or(0, |value| value.rows),
            "bytes": base64::engine::general_purpose::STANDARD.encode(bytes),
        });
        let mut stdout = io::stdout().lock();
        serde_json::to_writer(&mut stdout, &value)?;
        stdout.write_all(b"\n")?;
        return stdout.flush();
    };

    render_interactive_projection(runtime, graphics, io::stdout().lock())
}

fn render_interactive_projection(
    runtime: &mut ClientLinkRuntime,
    graphics: &mut ClientGraphics,
    mut stdout: impl Write,
) -> io::Result<()> {
    let sequence = runtime.presentation.frame_sequence();
    if graphics.rendered_sequence != sequence {
        if let Some(bytes) = runtime.presentation.ansi() {
            stdout.write_all(bytes)?;
        }
        graphics.rendered_sequence = sequence;
    }

    let referenced = runtime
        .presentation
        .graphics()
        .iter()
        .map(|placement| placement.object_id.clone())
        .collect::<BTreeSet<_>>();
    let stale = graphics
        .rendered_objects
        .keys()
        .filter(|object_id| !referenced.contains(*object_id))
        .cloned()
        .collect::<Vec<_>>();
    let stale_ids = stale
        .iter()
        .filter_map(|object_id| graphics.rendered_objects.remove(object_id))
        .flatten()
        .collect::<BTreeSet<_>>();
    let retained_ids = graphics
        .rendered_objects
        .values()
        .flatten()
        .copied()
        .collect::<BTreeSet<_>>();
    write_targeted_deletes(&mut stdout, stale_ids.difference(&retained_ids).copied())?;

    for object_id in referenced {
        if graphics.rendered_objects.contains_key(&object_id) {
            continue;
        }
        let Some(blob) = runtime.take_graphics_blob(&object_id) else {
            continue;
        };
        let Some(ids) = kitty_image_ids(&blob) else {
            debug!(%object_id, "discarding invalid Axis Link graphics object");
            continue;
        };
        stdout.write_all(b"\x1b7")?;
        stdout.write_all(&blob)?;
        stdout.write_all(b"\x1b8")?;
        graphics.rendered_objects.insert(object_id, ids);
    }
    stdout.flush()
}

fn kitty_image_ids(bytes: &[u8]) -> Option<BTreeSet<u32>> {
    let bytes = bytes
        .strip_prefix(b"\x1b7")
        .and_then(|bytes| bytes.strip_suffix(b"\x1b8"))
        .unwrap_or(bytes);
    if let Some(command) = kitty_command(bytes).filter(|(_, rest)| rest.is_empty()) {
        return kitty_delete_id(command.0).map(|id| BTreeSet::from([id]));
    }

    let (first, mut rest) = kitty_command(bytes)?;
    let (header, payload) = first.split_once(';')?;
    let values = exact_parameters(header, &["a=t", "t=d", "f", "s", "v", "i", "q=2", "m"])?;
    if !matches!(values[2], "24" | "32" | "100")
        || positive(values[3]).is_none()
        || positive(values[4]).is_none()
        || positive(values[5]).is_none()
        || !matches!(values[7], "0" | "1")
        || payload.is_empty()
        || base64::engine::general_purpose::STANDARD
            .decode(payload)
            .is_err()
    {
        return None;
    }
    let id = positive(values[5])?;
    let mut more = values[7] == "1";
    while more {
        let (command, next) = kitty_command(rest)?;
        let (header, payload) = command.split_once(';')?;
        let values = exact_parameters(header, &["m"])?;
        if !matches!(values[0], "0" | "1")
            || payload.is_empty()
            || base64::engine::general_purpose::STANDARD
                .decode(payload)
                .is_err()
        {
            return None;
        }
        more = values[0] == "1";
        rest = next;
    }

    rest = cursor_position(rest)?;
    let (placement, rest) = kitty_command(rest)?;
    if !rest.is_empty() || !valid_kitty_placement(placement, id) {
        return None;
    }
    Some(BTreeSet::from([id]))
}

fn kitty_command(bytes: &[u8]) -> Option<(&str, &[u8])> {
    let bytes = bytes.strip_prefix(b"\x1b_G")?;
    let end = bytes.windows(2).position(|value| value == b"\x1b\\")?;
    Some((std::str::from_utf8(&bytes[..end]).ok()?, &bytes[end + 2..]))
}

fn kitty_delete_id(command: &str) -> Option<u32> {
    let values = if command.starts_with("a=d,d=I,") {
        exact_parameters(command, &["a=d", "d=I", "i", "q=2;"])?
    } else {
        let values = exact_parameters(command, &["a=d", "d=i", "i", "p", "q=2;"])?;
        positive(values[3])?;
        values
    };
    positive(values[2])
}

fn exact_parameters<'a>(input: &'a str, expected: &[&str]) -> Option<Vec<&'a str>> {
    let parameters = input.split(',').collect::<Vec<_>>();
    if parameters.len() != expected.len() {
        return None;
    }
    parameters
        .into_iter()
        .zip(expected)
        .map(|(parameter, expected)| {
            if parameter == *expected {
                Some("")
            } else {
                parameter.strip_prefix(*expected)?.strip_prefix('=')
            }
        })
        .collect()
}

fn positive(value: &str) -> Option<u32> {
    value.parse::<u32>().ok().filter(|value| *value != 0)
}

fn cursor_position(bytes: &[u8]) -> Option<&[u8]> {
    let bytes = bytes.strip_prefix(b"\x1b[")?;
    let end = bytes.iter().position(|byte| *byte == b'H')?;
    let position = std::str::from_utf8(&bytes[..end]).ok()?;
    let (row, column) = position.split_once(';')?;
    positive(row)?;
    positive(column)?;
    Some(&bytes[end + 1..])
}

fn valid_kitty_placement(command: &str, image_id: u32) -> bool {
    let Some((header, payload)) = command.split_once(';') else {
        return false;
    };
    if !payload.is_empty() {
        return false;
    }
    let parameters = header.split(',').collect::<Vec<_>>();
    if !(8..=14).contains(&parameters.len())
        || parameters[0] != "a=p"
        || parameters[1] != format!("i={image_id}")
        || !parameters[2].starts_with("p=")
        || !parameters[3].starts_with("c=")
        || !parameters[4].starts_with("r=")
        || !parameters[5].starts_with("z=")
        || parameters[6] != "C=1"
        || parameters.get(7) != Some(&"q=2")
    {
        return false;
    }
    if positive(&parameters[2][2..]).is_none()
        || positive(&parameters[3][2..]).is_none()
        || positive(&parameters[4][2..]).is_none()
        || parameters[5][2..].parse::<i32>().is_err()
    {
        return false;
    }
    let optional = ["x=", "y=", "w=", "h=", "X=", "Y="];
    let mut next = 0;
    for parameter in &parameters[8..] {
        let Some(offset) = optional[next..]
            .iter()
            .position(|prefix| parameter.starts_with(*prefix))
        else {
            return false;
        };
        next += offset + 1;
        if positive(&parameter[optional[next - 1].len()..]).is_none() {
            return false;
        }
    }
    true
}

fn write_targeted_deletes(
    mut writer: impl Write,
    ids: impl IntoIterator<Item = u32>,
) -> io::Result<()> {
    for id in ids {
        write!(writer, "\x1b_Ga=d,d=I,i={id},q=2;\x1b\\")?;
    }
    Ok(())
}

struct HostPresentationControls<
    I: crate::platform::PrefixInputSource = crate::platform::RealPrefixInputSource,
> {
    mouse_allowed: bool,
    input_source_allowed: bool,
    sound_config: crate::config::SoundConfig,
    applied_mouse_revision: u64,
    applied_input_source_revision: u64,
    applied_sound_revision: u64,
    prefix_input_source: I,
}

impl HostPresentationControls {
    fn new(config: &crate::config::Config, _mouse_active: bool) -> Self {
        Self {
            mouse_allowed: config.ui.mouse_capture,
            input_source_allowed: config.experimental.switch_ascii_input_source_in_prefix,
            sound_config: config.ui.sound.clone(),
            applied_mouse_revision: 0,
            applied_input_source_revision: 0,
            applied_sound_revision: 0,
            prefix_input_source: Default::default(),
        }
    }
}

impl<I: crate::platform::PrefixInputSource> HostPresentationControls<I> {
    fn reset(&mut self) {
        self.applied_mouse_revision = 0;
        self.applied_input_source_revision = 0;
        self.applied_sound_revision = 0;
    }

    fn apply_input_source(&mut self, revision: u64, name: &str) {
        if revision == 0 || revision == self.applied_input_source_revision {
            return;
        }
        if name == "ascii" && self.input_source_allowed {
            self.prefix_input_source.switch_to_ascii();
        } else {
            self.prefix_input_source.restore();
        }
        self.applied_input_source_revision = revision;
    }
}

impl<I: crate::platform::PrefixInputSource> Drop for HostPresentationControls<I> {
    fn drop(&mut self) {
        self.prefix_input_source.restore();
    }
}

fn apply_client_effects<I: crate::platform::PrefixInputSource>(
    runtime: &mut ClientLinkRuntime,
    terminal: &mut TerminalGuard,
    controls: &mut HostPresentationControls<I>,
) -> io::Result<()> {
    let state = &mut runtime.presentation_state;
    if state.mouse_capture_revision != 0
        && state.mouse_capture_revision != controls.applied_mouse_revision
    {
        terminal.set_mouse_capture(state.mouse_capture && controls.mouse_allowed)?;
        controls.applied_mouse_revision = state.mouse_capture_revision;
    }
    controls.apply_input_source(state.input_source_revision, &state.input_source);
    if state.sound_control_revision != 0
        && state.sound_control_revision != controls.applied_sound_revision
    {
        let local = crate::config::Config::load().config.ui.sound;
        controls.sound_config = local;
        controls.sound_config.enabled &= state.sound_enabled;
        controls.applied_sound_revision = state.sound_control_revision;
    }
    if let Some(title) = state.window_title.take() {
        write!(io::stdout(), "\x1b]0;{}\x07", title.unwrap_or_default())?;
    }
    io::stdout().flush()?;

    while let Some(effect) = runtime.take_host_effect() {
        let request_id = effect.request_id();
        let result = match effect {
            ClientHostEffect::BrowserOpen { target, .. } => {
                crate::browser_url::validate_browser_open_url(&target.url)
                    .map_err(|detail| generated::Error {
                        code: generated::ErrorCode::InvalidArgument as i32,
                        detail: detail.into(),
                    })
                    .and_then(|()| {
                        crate::platform::open_url(&target.url).map_err(|_| generated::Error {
                            code: generated::ErrorCode::Internal as i32,
                            detail: "failed to open browser URL".into(),
                        })
                    })
            }
            ClientHostEffect::Notification { notification, .. } => {
                execute_notification(&notification, &controls.sound_config, io::stdout()).map_err(
                    |_| generated::Error {
                        code: generated::ErrorCode::Internal as i32,
                        detail: "failed to deliver notification".into(),
                    },
                )
            }
            ClientHostEffect::Clipboard {
                capability,
                request,
                ..
            } => {
                apply_clipboard_effect(runtime, request_id, capability, &request)?;
                continue;
            }
        };
        runtime.complete_host_effect(request_id, result);
    }
    Ok(())
}

fn apply_clipboard_effect(
    runtime: &mut ClientLinkRuntime,
    request_id: u64,
    capability: generated::Capability,
    request: &generated::ClipboardRequest,
) -> io::Result<()> {
    use generated::Capability::*;
    let unavailable = || generated::Error {
        code: generated::ErrorCode::Unavailable as i32,
        detail: "clipboard content is unavailable".into(),
    };
    let result = match capability {
        ClipboardReadText => {
            use sha2::{Digest as _, Sha256};

            crate::platform::read_clipboard_text()
                .filter(|text| text.len() <= 4096)
                .and_then(|text| {
                    if request.object_id.is_some() || request.offer.is_some() {
                        let offer = request.offer.as_ref()?;
                        let object_id = request.object_id.as_deref().unwrap_or(&offer.object_id);
                        if object_id != offer.object_id
                            || offer.media_type != "text/plain"
                            || offer.declared_size != text.len() as u64
                            || offer.sha256 != Sha256::digest(text.as_bytes()).to_vec()
                        {
                            return None;
                        }
                    }
                    Some(Some(generated::ClipboardOffer {
                        text: Some(text),
                        ..Default::default()
                    }))
                })
                .ok_or_else(unavailable)
        }
        ClipboardWriteText => request
            .offer
            .as_ref()
            .and_then(|offer| offer.text.as_ref())
            .filter(|text| text.len() <= 4096)
            .ok_or_else(unavailable)
            .and_then(|text| {
                crate::platform::write_clipboard(text.as_bytes())
                    .then_some(None)
                    .ok_or_else(unavailable)
            }),
        ClipboardReadMedia if request.offer.is_none() && request.object_id.is_none() => {
            crate::platform::read_clipboard_image()
                .ok_or_else(unavailable)
                .and_then(|image| {
                    runtime
                        .cache_clipboard_image(image.bytes, image.extension)
                        .map(Some)
                })
        }
        ClipboardReadMedia if request.object_id.is_some() || request.offer.is_some() => {
            let Some(object_id) = request
                .object_id
                .as_deref()
                .or_else(|| request.offer.as_ref().map(|offer| offer.object_id.as_str()))
            else {
                runtime.complete_clipboard_effect(request_id, Err(unavailable()));
                return Ok(());
            };
            match runtime.start_clipboard_upload(object_id, Some(request_id)) {
                Ok(_) => return Ok(()),
                Err(_) => Err(unavailable()),
            }
        }
        ClipboardWriteMedia => request
            .offer
            .as_ref()
            .and_then(|offer| {
                runtime
                    .take_clipboard_object(offer)
                    .map(|bytes| (offer.media_type.as_str(), bytes))
            })
            .ok_or_else(unavailable)
            .and_then(|(media_type, bytes)| {
                crate::platform::write_clipboard_image(media_type, &bytes)
                    .then_some(None)
                    .ok_or_else(|| generated::Error {
                        code: generated::ErrorCode::UnsupportedOperation as i32,
                        detail: "writing clipboard images is unsupported on this client".into(),
                    })
            }),
        _ => Err(unavailable()),
    };
    runtime.complete_clipboard_effect(request_id, result);
    Ok(())
}

fn image_paste_trigger(bytes: &[u8]) -> bool {
    matches!(bytes, b"\x16" | b"\x1b[118;5u" | b"\x1b[200~\x1b[201~")
}

fn execute_notification(
    notification: &generated::Notification,
    sound_config: &crate::config::SoundConfig,
    mut writer: impl Write,
) -> io::Result<()> {
    let sound = match notification.level.as_str() {
        "api_request_notification_show_sound_done" => Some(crate::sound::Sound::Done),
        "api_request_notification_show_sound_request" => Some(crate::sound::Sound::Request),
        "sound" => approved_sound(&notification.title),
        _ => None,
    };
    if let Some(sound) = sound {
        crate::sound::play(sound, sound_config);
        return Ok(());
    }
    write!(
        writer,
        "\x1b]777;notify;{};{}\x07",
        notification.title, notification.body
    )?;
    writer.flush()
}

fn approved_sound(title: &str) -> Option<crate::sound::Sound> {
    match title {
        "agent done" => Some(crate::sound::Sound::Done),
        "agent attention" => Some(crate::sound::Sound::Request),
        _ => None,
    }
}

fn spawn_stdin_reader(tx: tokio::sync::mpsc::Sender<ClientEvent>, stop: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let mut stdin = io::stdin();
        let mut bytes = [0_u8; 16 * 1024];
        while !stop.load(Ordering::Acquire) {
            match stdin.read(&mut bytes) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Ok(0) => {
                    // PTYs can transiently report EOF while a live handoff redraws.
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) if retry_stdin_error(&error) => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
                Ok(count)
                    if tx
                        .blocking_send(ClientEvent::Input(bytes[..count].to_vec()))
                        .is_err() =>
                {
                    break
                }
                Ok(_) => {}
            }
        }
    });
}

fn retry_stdin_error(error: &io::Error) -> bool {
    if error.kind() == io::ErrorKind::WouldBlock {
        return true;
    }
    #[cfg(unix)]
    {
        error.raw_os_error() == Some(libc::EIO)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

fn spawn_resize_reader(
    tx: tokio::sync::mpsc::Sender<ClientEvent>,
    stop: Arc<AtomicBool>,
    initial: (u16, u16, u32, u32),
) {
    std::thread::spawn(move || {
        let mut current = initial;
        while !stop.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(100));
            let next = terminal_geometry();
            if next != current {
                current = next;
                if tx
                    .blocking_send(ClientEvent::Resize(next.0, next.1, next.2, next.3))
                    .is_err()
                {
                    break;
                }
            }
        }
    });
}

fn spawn_line_reader(
    tx: tokio::sync::mpsc::Sender<ClientEvent>,
    stop: Arc<AtomicBool>,
    done: tokio::sync::oneshot::Sender<()>,
) {
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines() {
            if stop.load(Ordering::Acquire) {
                break;
            }
            let Ok(line) = line else { break };
            if line.trim().is_empty() {
                continue;
            }
            match terminal_control_bytes(&line, Role::TerminalControl) {
                Ok(Some(event)) => {
                    if tx.blocking_send(event).is_err() {
                        break;
                    }
                }
                Ok(None) => break,
                Err(error) => eprintln!("axis: terminal control input ignored: {error}"),
            }
        }
        let _ = done.send(());
    });
}

#[derive(serde::Deserialize)]
#[serde(tag = "type")]
enum TerminalControlCommand {
    #[serde(rename = "terminal.input")]
    Input {
        text: Option<String>,
        bytes: Option<String>,
    },
    #[serde(rename = "terminal.resize")]
    Resize {
        cols: u16,
        rows: u16,
        #[serde(default)]
        cell_width_px: u32,
        #[serde(default)]
        cell_height_px: u32,
    },
    #[serde(rename = "terminal.scroll")]
    Scroll {
        direction: TerminalControlScrollDirection,
        lines: u16,
        #[serde(default)]
        source: TerminalControlScrollSource,
        #[serde(default)]
        column: Option<u16>,
        #[serde(default)]
        row: Option<u16>,
        #[serde(default)]
        modifiers: u8,
    },
    #[serde(rename = "terminal.mouse")]
    Mouse {
        action: String,
        column: u16,
        row: u16,
        button: u8,
        #[serde(default)]
        modifiers: u8,
    },
    #[serde(rename = "terminal.release")]
    Release {},
}

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum TerminalControlScrollDirection {
    Up,
    Down,
}

#[derive(Clone, Copy, Default, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum TerminalControlScrollSource {
    #[default]
    Wheel,
    PageKey,
}

fn terminal_control_bytes(line: &str, role: Role) -> Result<Option<ClientEvent>, String> {
    if role != Role::TerminalControl {
        return Err("terminal observe cannot send control commands".into());
    }
    match serde_json::from_str::<TerminalControlCommand>(line)
        .map_err(|error| format!("invalid json command: {error}"))?
    {
        TerminalControlCommand::Input { text, bytes } => match (text, bytes) {
            (Some(_), Some(_)) => Err("terminal.input accepts text or bytes, not both".into()),
            (Some(text), None) => Ok(Some(ClientEvent::Input(text.into_bytes()))),
            (None, Some(bytes)) => base64::engine::general_purpose::STANDARD
                .decode(bytes)
                .map(ClientEvent::Input)
                .map(Some)
                .map_err(|error| format!("invalid terminal.input bytes: {error}")),
            (None, None) => Err("terminal.input requires text or bytes".into()),
        },
        TerminalControlCommand::Resize {
            cols,
            rows,
            cell_width_px,
            cell_height_px,
        } => {
            if cols == 0 || rows == 0 {
                return Err("terminal.resize cols and rows must be greater than 0".into());
            }
            let pixel_width = u32::from(cols)
                .checked_mul(cell_width_px)
                .ok_or("terminal.resize pixel width is out of range")?;
            let pixel_height = u32::from(rows)
                .checked_mul(cell_height_px)
                .ok_or("terminal.resize pixel height is out of range")?;
            Ok(Some(ClientEvent::Resize(
                cols,
                rows,
                pixel_width,
                pixel_height,
            )))
        }
        TerminalControlCommand::Scroll {
            direction,
            lines,
            source,
            column,
            row,
            modifiers,
        } => {
            if lines == 0 {
                return Err("terminal.scroll lines must be greater than 0".into());
            }
            if column.is_some() != row.is_some() {
                return Err("terminal.scroll column and row must be provided together".into());
            }
            let lines = match direction {
                TerminalControlScrollDirection::Up => -i64::from(lines),
                TerminalControlScrollDirection::Down => i64::from(lines),
            };
            let attached = lines > 0;
            let event = match source {
                TerminalControlScrollSource::Wheel => InputEvent {
                    event: Some(input_event::Event::Scroll(generated::ScrollEvent {
                        lines,
                        attach_to_bottom: attached,
                    })),
                },
                TerminalControlScrollSource::PageKey => raw_input_event(if lines < 0 {
                    b"\x1b[5~".to_vec()
                } else {
                    b"\x1b[6~".to_vec()
                }),
            };
            let _ = (column, row, modifiers);
            Ok(Some(ClientEvent::Scroll { event, attached }))
        }
        TerminalControlCommand::Mouse {
            action,
            column,
            row,
            button,
            modifiers,
        } => {
            if !matches!(action.as_str(), "down" | "up" | "drag" | "moved") {
                return Err("terminal.mouse action must be down, up, drag, or moved".into());
            }
            if button > 3 || (action != "moved" && button == 0) {
                return Err("terminal.mouse button is out of range".into());
            }
            Ok(Some(ClientEvent::Mouse(InputEvent {
                event: Some(input_event::Event::Mouse(generated::MouseEvent {
                    column: u32::from(column),
                    row: u32::from(row),
                    button: u32::from(button),
                    modifiers: u32::from(modifiers),
                    action,
                })),
            })))
        }
        TerminalControlCommand::Release {} => Ok(None),
    }
}

fn terminal_geometry() -> (u16, u16, u32, u32) {
    let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
    let size = crossterm::terminal::window_size().ok();
    (
        cols.max(1),
        rows.max(1),
        size.as_ref().map_or(0, |value| u32::from(value.width)),
        size.as_ref().map_or(0, |value| u32::from(value.height)),
    )
}

fn client_runtime_error(error: ClientRuntimeError) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("Axis Link error: {error:?}"),
    )
}

fn server_close_error(close: &generated::Close) -> Option<io::Error> {
    (close.reason != generated::CloseReason::Normal as i32).then(|| {
        io::Error::new(
            io::ErrorKind::ConnectionAborted,
            format!("Axis Link closed: {}", close.detail),
        )
    })
}

fn init_logging() {
    crate::logging::init_file_logging("axis-client.log");
}

#[cfg(test)]
mod tests {
    use super::*;
    use prost::Message as _;
    use std::cell::Cell;
    use std::rc::Rc;

    #[test]
    fn initial_reconnect_quiescence_never_consumes_the_typed_deadline() {
        assert_eq!(
            initial_reconnect_quiescence(Duration::from_millis(501)),
            Some(Duration::from_millis(500))
        );
        assert_eq!(
            initial_reconnect_quiescence(Duration::from_millis(500)),
            None
        );
    }

    #[test]
    fn stdin_retry_is_limited_to_transient_terminal_errors() {
        assert!(retry_stdin_error(&io::Error::from(
            io::ErrorKind::WouldBlock
        )));
        assert!(!retry_stdin_error(&io::Error::other("permanent")));
        #[cfg(unix)]
        assert!(retry_stdin_error(&io::Error::from_raw_os_error(libc::EIO)));
    }

    struct MockInputSource {
        switches: Rc<Cell<usize>>,
        restores: Rc<Cell<usize>>,
    }

    impl crate::platform::PrefixInputSource for MockInputSource {
        fn switch_to_ascii(&mut self) {
            self.switches.set(self.switches.get() + 1);
        }

        fn restore(&mut self) {
            self.restores.set(self.restores.get() + 1);
        }
    }

    #[tokio::test]
    async fn control_plane_worker_times_out_once_then_opens_its_circuit() {
        let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(4);
        let active_generation = Arc::new(AtomicU64::new(9));
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(0);
        let release_rx = Arc::new(std::sync::Mutex::new(release_rx));
        let worker = spawn_control_plane_worker_with(
            event_tx,
            active_generation,
            Duration::from_millis(10),
            move |request| {
                let _ = release_rx.lock().unwrap().recv();
                generated::ClientControlPlaneResult {
                    client_id: request.client_id,
                    epoch: request.epoch,
                    request_id: request.request_id,
                    ..Default::default()
                }
            },
        );
        let request = |request_id| generated::ClientControlPlaneRequest {
            client_id: 1,
            epoch: 2,
            request_id,
            operation: Some(crate::protocol::client_control_plane::operation_to_link(
                crate::protocol::ClientControlPlaneOperation::Refresh,
            )),
        };

        worker.send((9, request(3))).unwrap();
        let first = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
            .await
            .unwrap()
            .unwrap();
        let ClientEvent::ControlPlaneCompleted { result, .. } = first else {
            panic!("control-plane timeout result")
        };
        assert!(result.error.unwrap().contains("timed out"));

        worker.send((9, request(4))).unwrap();
        let second = tokio::time::timeout(Duration::from_secs(1), event_rx.recv())
            .await
            .unwrap()
            .unwrap();
        let ClientEvent::ControlPlaneCompleted { result, .. } = second else {
            panic!("control-plane circuit result")
        };
        assert!(result.error.unwrap().contains("unavailable"));
        release_tx.send(()).unwrap();
    }

    #[test]
    fn host_input_source_transition_is_idempotent_and_reset_reapplies() {
        let switches = Rc::new(Cell::new(0));
        let restores = Rc::new(Cell::new(0));
        let mut controls = HostPresentationControls {
            mouse_allowed: true,
            input_source_allowed: true,
            sound_config: Default::default(),
            applied_mouse_revision: 0,
            applied_input_source_revision: 0,
            applied_sound_revision: 0,
            prefix_input_source: MockInputSource {
                switches: switches.clone(),
                restores: restores.clone(),
            },
        };
        controls.apply_input_source(1, "ascii");
        controls.apply_input_source(1, "ascii");
        assert_eq!(switches.get(), 1);
        controls.reset();
        controls.apply_input_source(1, "ascii");
        assert_eq!(switches.get(), 2);
        controls.apply_input_source(2, "restore");
        assert_eq!(restores.get(), 1);
        drop(controls);
        assert_eq!(restores.get(), 2);
    }

    #[test]
    fn disabled_local_input_source_preference_only_restores() {
        let switches = Rc::new(Cell::new(0));
        let restores = Rc::new(Cell::new(0));
        let mut controls = HostPresentationControls {
            mouse_allowed: true,
            input_source_allowed: false,
            sound_config: Default::default(),
            applied_mouse_revision: 0,
            applied_input_source_revision: 0,
            applied_sound_revision: 0,
            prefix_input_source: MockInputSource {
                switches: switches.clone(),
                restores: restores.clone(),
            },
        };
        controls.apply_input_source(1, "ascii");
        assert_eq!(switches.get(), 0);
        assert_eq!(restores.get(), 1);
    }

    #[test]
    fn notification_host_effect_uses_bounded_osc_or_known_sound() {
        let mut output = Vec::new();
        execute_notification(
            &generated::Notification {
                title: "ready".into(),
                body: "done".into(),
                level: "info".into(),
            },
            &Default::default(),
            &mut output,
        )
        .unwrap();
        assert_eq!(output, b"\x1b]777;notify;ready;done\x07");
        assert_eq!(approved_sound("command:play"), None);
    }

    #[test]
    fn sound_controls_are_bounded_to_known_embedded_sounds() {
        assert_eq!(
            approved_sound("agent done"),
            Some(crate::sound::Sound::Done)
        );
        assert_eq!(
            approved_sound("agent attention"),
            Some(crate::sound::Sound::Request)
        );
        assert_eq!(approved_sound("/tmp/play.mp3"), None);
        assert_eq!(approved_sound("command:play"), None);
    }

    #[test]
    fn terminal_cleanup_always_disables_mouse_capture() {
        let mut output = Vec::new();
        write_terminal_cleanup(&mut output).unwrap();
        assert!(output.windows(8).any(|bytes| bytes == b"\x1b[?1000l"));
    }

    #[test]
    fn terminal_control_json_stays_outside_link_framing() {
        assert!(matches!(
            terminal_control_bytes(
                r#"{"type":"terminal.input","text":"hello"}"#,
                Role::TerminalControl
            )
            .unwrap(),
            Some(ClientEvent::Input(bytes)) if bytes == b"hello"
        ));
        assert!(
            terminal_control_bytes(r#"{"type":"terminal.release"}"#, Role::TerminalControl)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn terminal_control_commands_map_to_link_events() {
        assert!(matches!(
            terminal_control_bytes(
                r#"{"type":"terminal.resize","cols":100,"rows":30,"cell_width_px":8,"cell_height_px":16}"#,
                Role::TerminalControl
            ).unwrap(),
            Some(ClientEvent::Resize(100, 30, 800, 480))
        ));
        assert!(matches!(
            terminal_control_bytes(
                r#"{"type":"terminal.scroll","direction":"up","lines":3}"#,
                Role::TerminalControl
            )
            .unwrap(),
            Some(ClientEvent::Scroll {
                event: InputEvent {
                    event: Some(input_event::Event::Scroll(generated::ScrollEvent {
                        lines: -3,
                        attach_to_bottom: false
                    }))
                },
                attached: false,
            })
        ));
        assert!(matches!(
            terminal_control_bytes(
                r#"{"type":"terminal.mouse","action":"down","column":4,"row":7,"button":1,"modifiers":2}"#,
                Role::TerminalControl
            ).unwrap(),
            Some(ClientEvent::Mouse(InputEvent {
                event: Some(input_event::Event::Mouse(generated::MouseEvent {
                    column: 4,
                    row: 7,
                    button: 1,
                    modifiers: 2,
                    action,
                })),
            })) if action == "down"
        ));
    }

    #[test]
    fn terminal_control_rejects_invalid_fields_and_observers() {
        for (command, error) in [
            (
                r#"{"type":"terminal.resize","cols":0,"rows":24}"#,
                "terminal.resize cols and rows must be greater than 0",
            ),
            (
                r#"{"type":"terminal.scroll","direction":"up","lines":0}"#,
                "terminal.scroll lines must be greater than 0",
            ),
            (
                r#"{"type":"terminal.mouse","action":"down","column":1,"row":1,"button":4}"#,
                "terminal.mouse button is out of range",
            ),
        ] {
            assert_eq!(
                terminal_control_bytes(command, Role::TerminalControl).unwrap_err(),
                error
            );
        }
        assert_eq!(
            terminal_control_bytes(
                r#"{"type":"terminal.input","text":"denied"}"#,
                Role::TerminalObserve
            )
            .unwrap_err(),
            "terminal observe cannot send control commands"
        );
    }

    #[test]
    fn terminal_control_events_use_projected_target_and_generation() {
        let mut runtime = runtime_with_pane("pane", 7);
        let event = match terminal_control_bytes(
            r#"{"type":"terminal.mouse","action":"down","column":4,"row":7,"button":1}"#,
            Role::TerminalControl,
        )
        .unwrap()
        .unwrap()
        {
            ClientEvent::Mouse(event) => event,
            other => panic!("unexpected event: {other:?}"),
        };
        let (pane_id, generation) = input_target(
            &runtime,
            &LaunchMode::Control {
                pane_id: "pane".into(),
                takeover: false,
            },
        )
        .unwrap();
        let envelope = runtime
            .input_batch(pane_id, generation, vec![event])
            .unwrap();
        assert!(matches!(
            envelope.body,
            Some(envelope::Body::InputBatch(generated::InputBatch {
                pane_id,
                ownership_generation: 7,
                events,
            })) if pane_id == "pane" && matches!(events.as_slice(), [InputEvent { event: Some(input_event::Event::Mouse(_)) }])
        ));

        let envelope = runtime
            .presentation_control(PresentationControl {
                control: Some(presentation_control::Control::ScrollAttach(
                    generated::ScrollAttach {
                        pane_id: "pane".into(),
                        attached: false,
                    },
                )),
            })
            .unwrap();
        assert!(matches!(
            envelope.body,
            Some(envelope::Body::PresentationControl(PresentationControl {
                control: Some(presentation_control::Control::ScrollAttach(
                    generated::ScrollAttach { pane_id, attached: false }
                )),
            })) if pane_id == "pane"
        ));
    }

    #[test]
    fn full_app_input_is_normalized_but_attach_input_stays_raw() {
        let key = normalized_input_events(b"\x01");
        assert!(matches!(
            key.as_slice(),
            [InputEvent { event: Some(input_event::Event::Key(generated::KeyEvent { key, modifiers, .. })) }]
                if key == "char:a" && *modifiers == u32::from(crossterm::event::KeyModifiers::CONTROL.bits())
        ));

        let mouse = normalized_input_events(b"\x1b[<0;4;7M");
        assert!(matches!(
            mouse.as_slice(),
            [InputEvent { event: Some(input_event::Event::Mouse(generated::MouseEvent { column: 3, row: 6, button: 1, modifiers: 0, action })) }]
                if action == "down"
        ));

        let raw = raw_input_event(b"\x1b[A".to_vec());
        assert!(
            matches!(raw.event, Some(input_event::Event::Raw(generated::RawInput { data })) if data == b"\x1b[A")
        );
    }

    #[test]
    fn full_app_paste_and_focus_are_normalized() {
        assert!(matches!(
            normalized_input_events(b"\x1b[200~hello\x1b[201~").as_slice(),
            [InputEvent { event: Some(input_event::Event::Paste(generated::PasteEvent { text })) }] if text == "hello"
        ));
        assert!(matches!(
            normalized_input_events(b"\x1b[I").as_slice(),
            [InputEvent {
                event: Some(input_event::Event::Focus(generated::FocusEvent {
                    focused: true
                }))
            }]
        ));
    }

    #[test]
    fn clipboard_image_paste_triggers_are_exact() {
        for trigger in [b"\x16".as_slice(), b"\x1b[118;5u", b"\x1b[200~\x1b[201~"] {
            assert!(image_paste_trigger(trigger));
        }
        for ordinary in [b"v".as_slice(), b"\x1b[200~x\x1b[201~", b"\x16x"] {
            assert!(!image_paste_trigger(ordinary));
        }
    }

    #[test]
    fn reconnect_retries_only_endpoint_availability_failures() {
        assert!(reconnect_retryable(&io::Error::new(
            io::ErrorKind::ConnectionRefused,
            "restarting",
        )));
        assert!(!reconnect_retryable(&client_runtime_error(
            ClientRuntimeError::InvalidReconnect,
        )));
    }

    fn runtime_with_pane(pane_id: &str, generation: u64) -> ClientLinkRuntime {
        let mut runtime = ClientLinkRuntime::new(
            [1; 16],
            [2; 16],
            Role::TerminalControl,
            vec![PresentationEncoding::AnsiBytes],
        )
        .unwrap();
        runtime
            .accept_server_envelope(server_envelope(
                1,
                generated::Priority::ResponseState,
                envelope::Body::ServerHello(generated::ServerHello {
                    product: Some(generated::ProductIdentity::default()),
                    process_epoch: vec![3; 16],
                    session_id: "session".into(),
                    principal: Some(generated::TransportPrincipal {
                        kind: generated::PrincipalKind::UnixUid as i32,
                        server_evidence: Some(
                            generated::transport_principal::ServerEvidence::UnixUid(1000),
                        ),
                    }),
                    role: Role::TerminalControl as i32,
                    granted_capabilities: vec![generated::Capability::TerminalInput as i32],
                    presentation_encoding: PresentationEncoding::AnsiBytes as i32,
                    limits: Some(
                        crate::protocol::axis_link_v1::client_runtime::production_limits(),
                    ),
                    state: generated::AttachmentState::Active as i32,
                }),
            ))
            .unwrap();
        runtime
            .runtime_state
            .apply_snapshot(
                [3; 16],
                generated::Snapshot {
                    domain: Domain::Panes as i32,
                    revision: 1,
                    complete: true,
                    value: Some(snapshot::Value::Panes(generated::PaneCatalogState {
                        panes: vec![generated::PaneState {
                            pane_id: pane_id.into(),
                            tab_id: "tab".into(),
                            workspace_id: "workspace".into(),
                            dimensions: Some(generated::Dimensions {
                                columns: 80,
                                rows: 24,
                                ..Default::default()
                            }),
                            ownership_generation: generation,
                            layout_ownership_generation: 1,
                            outer_rectangle: Some(generated::PaneRectangle {
                                width: 80,
                                height: 25,
                                ..Default::default()
                            }),
                            content_rectangle: Some(generated::PaneRectangle {
                                y: 1,
                                width: 80,
                                height: 24,
                                ..Default::default()
                            }),
                            focused: true,
                            ..Default::default()
                        }],
                    })),
                },
            )
            .unwrap();
        runtime
    }

    #[test]
    fn full_app_input_target_does_not_require_a_pane_projection() {
        let runtime = ClientLinkRuntime::new(
            [1; 16],
            [2; 16],
            Role::FullApp,
            vec![PresentationEncoding::AnsiBytes],
        )
        .unwrap();

        assert_eq!(
            input_target(&runtime, &LaunchMode::App).unwrap(),
            (runtime.app_input_target(), 1)
        );
    }

    fn apply_full_app_projection(runtime: &mut ClientLinkRuntime, populated: bool) {
        let values = [
            (
                Domain::Session,
                snapshot::Value::Session(generated::SessionState {
                    session_id: "session".into(),
                    focused_workspace_id: populated.then(|| "workspace".into()),
                    ..Default::default()
                }),
            ),
            (
                Domain::Workspaces,
                snapshot::Value::Workspaces(generated::WorkspaceCatalogState {
                    workspaces: populated
                        .then(|| generated::WorkspaceState {
                            workspace_id: "workspace".into(),
                            focused_tab_id: Some("tab".into()),
                            ..Default::default()
                        })
                        .into_iter()
                        .collect(),
                    ..Default::default()
                }),
            ),
            (
                Domain::Tabs,
                snapshot::Value::Tabs(generated::TabCatalogState {
                    tabs: populated
                        .then(|| generated::TabState {
                            tab_id: "tab".into(),
                            workspace_id: "workspace".into(),
                            focused_pane_id: Some("pane".into()),
                            ..Default::default()
                        })
                        .into_iter()
                        .collect(),
                }),
            ),
            (
                Domain::Panes,
                snapshot::Value::Panes(generated::PaneCatalogState {
                    panes: populated
                        .then(|| generated::PaneState {
                            pane_id: "pane".into(),
                            tab_id: "tab".into(),
                            workspace_id: "workspace".into(),
                            dimensions: Some(generated::Dimensions {
                                columns: 80,
                                rows: 24,
                                ..Default::default()
                            }),
                            ownership_generation: 7,
                            layout_ownership_generation: 1,
                            outer_rectangle: Some(generated::PaneRectangle {
                                width: 80,
                                height: 24,
                                ..Default::default()
                            }),
                            content_rectangle: Some(generated::PaneRectangle {
                                width: 80,
                                height: 24,
                                ..Default::default()
                            }),
                            focused: true,
                            ..Default::default()
                        })
                        .into_iter()
                        .collect(),
                }),
            ),
        ];
        for (domain, value) in values {
            runtime
                .runtime_state
                .apply_snapshot(
                    [9; 16],
                    generated::Snapshot {
                        domain: domain as i32,
                        revision: if populated { 3 } else { 2 },
                        complete: true,
                        value: Some(value),
                    },
                )
                .unwrap_or_else(|error| panic!("{domain:?}: {error:?}"));
        }
    }

    #[tokio::test]
    async fn link_terminal_observer_frames_client_startup_is_read_only() {
        let path = std::env::temp_dir().join(format!(
            "axis-link-observe-startup-{}-{}.sock",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        let endpoint =
            crate::protocol::axis_link_v1::carrier::LocalEndpoint::bind_at(path.clone()).unwrap();
        let server = std::thread::spawn(move || {
            let mut connection = endpoint.accept().unwrap();
            let mut runtime =
                crate::protocol::axis_link_v1::runtime::CanonicalRuntime::new_for_session(
                    [1; 16],
                    [2; 16],
                    "test".into(),
                    crate::protocol::axis_link_v1::request::ManualClock::default(),
                )
                .unwrap();
            let attachment =
                crate::protocol::axis_link_v1::client_runtime::serve_initial_handshake(
                    &mut connection,
                    &mut runtime,
                    &[(Domain::Session, 0)],
                    generated::PresentationBaseline {
                        sequence: 1,
                        dimensions: Some(generated::Dimensions {
                            columns: 80,
                            rows: 24,
                            pixel_width: 0,
                            pixel_height: 0,
                        }),
                        encoding: PresentationEncoding::AnsiBytes as i32,
                        graphics: Vec::new(),
                        content: Some(generated::presentation_baseline::Content::Ansi(Vec::new())),
                    },
                    crate::protocol::axis_link_v1::client_runtime::production_limits(),
                )
                .unwrap();
            while let Some(bytes) = runtime.writer_dequeue(attachment) {
                connection
                    .write_envelope(&generated::Envelope::decode(bytes.as_slice()).unwrap())
                    .unwrap();
            }
            connection.read_envelope().unwrap().unwrap()
        });

        let mut connection = LocalConnection::connect_at(&path).unwrap();
        let mut runtime = ClientLinkRuntime::new(
            [3; 16],
            [3; 16],
            Role::TerminalObserve,
            vec![PresentationEncoding::AnsiBytes],
        )
        .unwrap();
        connection
            .write_envelope(&runtime.hello_envelope(None))
            .unwrap();
        for _ in 0..3 {
            runtime
                .accept_server_envelope(connection.read_envelope().unwrap().unwrap())
                .unwrap();
        }
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        assert!(try_send_initial_control(
            &mut runtime,
            &tx,
            &LaunchMode::Observe {
                pane_id: "pane".into()
            },
            (80, 24, 0, 0),
        )
        .await
        .unwrap());
        let outbound = rx.recv().await.unwrap();
        assert!(matches!(&outbound.body,
            Some(envelope::Body::PresentationControl(PresentationControl {
                control: Some(presentation_control::Control::TerminalObserve(generated::TerminalObserve {
                    pane_id,
                    dimensions: Some(generated::Dimensions { columns: 80, rows: 24, .. }),
                })),
            })) if pane_id == "pane"
        ));
        connection.write_envelope(&outbound).unwrap();
        assert!(matches!(
            server.join().unwrap().body,
            Some(envelope::Body::PresentationControl(_))
        ));
    }

    #[test]
    fn reconnect_handshake_sends_exact_target_and_waits_for_acceptance() {
        let path = std::env::temp_dir().join(format!(
            "axis-link-reconnect-target-{}-{}.sock",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        let endpoint =
            crate::protocol::axis_link_v1::carrier::LocalEndpoint::bind_at(path.clone()).unwrap();
        let target = crate::control_plane::ReconnectTarget {
            session: crate::control_plane::SessionRef {
                connection: "mesh".into(),
                session: "work".into(),
            },
            workspace_id: Some("workspace-7".into()),
        };
        let expected = target.clone();
        let server = std::thread::spawn(move || {
            let mut connection = endpoint.accept().unwrap();
            let mut runtime =
                crate::protocol::axis_link_v1::runtime::CanonicalRuntime::new_for_session(
                    [1; 16],
                    [2; 16],
                    "work".into(),
                    crate::protocol::axis_link_v1::request::ManualClock::default(),
                )
                .unwrap();
            let attachment =
                crate::protocol::axis_link_v1::client_runtime::serve_initial_handshake(
                    &mut connection,
                    &mut runtime,
                    &[(Domain::Session, 0)],
                    generated::PresentationBaseline {
                        sequence: 1,
                        dimensions: Some(generated::Dimensions {
                            columns: 80,
                            rows: 24,
                            ..Default::default()
                        }),
                        encoding: PresentationEncoding::AnsiBytes as i32,
                        graphics: Vec::new(),
                        content: Some(generated::presentation_baseline::Content::Ansi(Vec::new())),
                    },
                    crate::protocol::axis_link_v1::client_runtime::production_limits(),
                )
                .unwrap();
            while let Some(bytes) = runtime.writer_dequeue(attachment) {
                connection
                    .write_envelope(&generated::Envelope::decode(bytes.as_slice()).unwrap())
                    .unwrap();
            }
            let reconnect = connection.read_envelope().unwrap().unwrap();
            let Some(envelope::Body::ClientControlPlaneResult(result)) = reconnect.body.as_ref()
            else {
                panic!("typed reconnect result")
            };
            assert_eq!(
                crate::protocol::client_control_plane::reconnect_target_from_result(result),
                Some(expected)
            );
            runtime
                .validate_client_envelope(attachment, &reconnect)
                .unwrap();
            let keybindings = connection.read_envelope().unwrap().unwrap();
            runtime
                .validate_client_envelope(attachment, &keybindings)
                .unwrap();
            runtime
                .publish_outbound_body(
                    attachment,
                    envelope::Body::ClientControlPlaneRequest(
                        crate::protocol::client_control_plane::reconnect_accept_to_link(1, 1),
                    ),
                )
                .unwrap();
            while let Some(bytes) = runtime.writer_dequeue(attachment) {
                connection
                    .write_envelope(&generated::Envelope::decode(bytes.as_slice()).unwrap())
                    .unwrap();
            }
        });
        let runtime = ClientLinkRuntime::new(
            [3; 16],
            [3; 16],
            Role::FullApp,
            vec![PresentationEncoding::AnsiBytes],
        )
        .unwrap();

        connect_attempt_at(
            &path,
            runtime,
            None,
            None,
            Some(&target),
            Duration::from_secs(1),
        )
        .unwrap();
        server.join().unwrap();
    }

    #[test]
    fn initial_handshake_times_out_against_silent_same_principal_endpoint() {
        let path = std::env::temp_dir().join(format!(
            "axis-link-silent-handshake-{}-{}.sock",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        let endpoint =
            crate::protocol::axis_link_v1::carrier::LocalEndpoint::bind_at(path.clone()).unwrap();
        let server = std::thread::spawn(move || {
            let _connection = endpoint.accept().unwrap();
            std::thread::sleep(Duration::from_millis(50));
        });
        let runtime = ClientLinkRuntime::new(
            [3; 16],
            [3; 16],
            Role::TerminalObserve,
            vec![PresentationEncoding::AnsiBytes],
        )
        .unwrap();
        let error =
            match connect_attempt_at(&path, runtime, None, None, None, Duration::from_millis(10)) {
                Err(error) => error,
                Ok(_) => panic!("silent endpoint completed handshake"),
            };
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        server.join().unwrap();
    }

    #[test]
    fn link_carrier_bounded_close_after_client_error() {
        let path = std::env::temp_dir().join(format!(
            "axis-link-client-close-{}-{}.sock",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        let endpoint =
            crate::protocol::axis_link_v1::carrier::LocalEndpoint::bind_at(path.clone()).unwrap();
        let connection = LocalConnection::connect_at(&path).unwrap();
        let mut peer = endpoint.accept().unwrap();
        peer.write_envelope(&server_envelope(
            1,
            generated::Priority::Control,
            envelope::Body::Close(generated::Close {
                reason: generated::CloseReason::ServerShutdown as i32,
                detail: "test shutdown".into(),
            }),
        ))
        .unwrap();

        let mut runtime = ClientLinkRuntime::new(
            [1; 16],
            [2; 16],
            Role::TerminalObserve,
            vec![PresentationEncoding::AnsiBytes],
        )
        .unwrap();
        let error = run_link_loop(
            connection,
            &mut runtime,
            LaunchMode::Observe {
                pane_id: "pane".into(),
            },
            (80, 24, 0, 0),
            None,
            None,
            None,
            false,
            false,
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);

        peer.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        while peer.read_envelope().unwrap().is_some() {}
    }

    #[test]
    fn non_normal_server_close_surfaces_detail() {
        let close = generated::Close {
            reason: generated::CloseReason::ServerShutdown as i32,
            detail: "terminal attach failed: terminal pane_missing not found".into(),
        };
        let error = server_close_error(&close).expect("non-normal close must fail");
        assert_eq!(error.kind(), io::ErrorKind::ConnectionAborted);
        assert_eq!(
            error.to_string(),
            "Axis Link closed: terminal attach failed: terminal pane_missing not found"
        );
        assert!(server_close_error(&generated::Close {
            reason: generated::CloseReason::Normal as i32,
            detail: "normal shutdown".into(),
        })
        .is_none());
    }

    #[tokio::test]
    async fn full_app_initial_control_sends_resize_without_a_pane_projection() {
        let mut runtime = graphics_client();
        apply_full_app_projection(&mut runtime, false);
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let geometry = (187, 44, 1496, 704);

        assert!(
            try_send_initial_control(&mut runtime, &tx, &LaunchMode::App, geometry)
                .await
                .unwrap()
        );
        assert!(matches!(
            rx.try_recv().unwrap().body,
            Some(envelope::Body::InputBatch(generated::InputBatch {
                pane_id,
                ownership_generation: 1,
                events,
            })) if pane_id == runtime.app_input_target() && matches!(events.as_slice(), [InputEvent {
                event: Some(input_event::Event::Resize(generated::ResizeEvent {
                    dimensions: Some(generated::Dimensions {
                        columns: 187,
                        rows: 44,
                        pixel_width: 1496,
                        pixel_height: 704,
                    })
                }))
            }])
        ));
    }

    #[test]
    fn pane_input_uses_projected_generation() {
        let runtime = runtime_with_pane("pane", 7);
        let mode = LaunchMode::Control {
            pane_id: "pane".into(),
            takeover: false,
        };

        assert_eq!(input_target(&runtime, &mode).unwrap(), ("pane".into(), 7));
    }

    #[tokio::test]
    async fn link_terminal_control_input_resize_orders_control_before_resize() {
        let mut runtime = runtime_with_pane("pane", 7);
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        assert!(try_send_initial_control(
            &mut runtime,
            &tx,
            &LaunchMode::Attach {
                pane_id: "pane".into(),
                takeover: false,
            },
            (100, 30, 800, 480),
        )
        .await
        .unwrap());
        assert!(matches!(
            rx.recv().await.unwrap().body,
            Some(envelope::Body::PresentationControl(PresentationControl {
                control: Some(presentation_control::Control::TerminalAttach(_)),
            }))
        ));
        assert!(matches!(
            rx.recv().await.unwrap().body,
            Some(envelope::Body::InputBatch(generated::InputBatch {
                ownership_generation: 7,
                events,
                ..
            })) if matches!(events.as_slice(), [InputEvent {
                event: Some(input_event::Event::Resize(_)),
            }])
        ));
    }

    #[test]
    fn removed_pane_is_unavailable() {
        let runtime = runtime_with_pane("remaining", 7);
        let mode = LaunchMode::Attach {
            pane_id: "removed".into(),
            takeover: true,
        };

        assert_eq!(
            input_target(&runtime, &mode).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    fn graphics_client() -> ClientLinkRuntime {
        let mut runtime = ClientLinkRuntime::new(
            [1; 16],
            [2; 16],
            Role::FullApp,
            vec![PresentationEncoding::AnsiBytes],
        )
        .unwrap();
        runtime
            .accept_server_envelope(server_envelope(
                1,
                generated::Priority::ResponseState,
                envelope::Body::ServerHello(generated::ServerHello {
                    product: Some(generated::ProductIdentity::default()),
                    process_epoch: vec![3; 16],
                    session_id: "session".into(),
                    principal: Some(generated::TransportPrincipal {
                        kind: generated::PrincipalKind::UnixUid as i32,
                        server_evidence: Some(
                            generated::transport_principal::ServerEvidence::UnixUid(1000),
                        ),
                    }),
                    role: Role::FullApp as i32,
                    granted_capabilities: vec![
                        generated::Capability::ArtifactReceive as i32,
                        generated::Capability::TerminalInput as i32,
                    ],
                    presentation_encoding: PresentationEncoding::AnsiBytes as i32,
                    limits: Some(
                        crate::protocol::axis_link_v1::client_runtime::production_limits(),
                    ),
                    state: generated::AttachmentState::Active as i32,
                }),
            ))
            .unwrap();
        runtime
    }

    fn server_envelope(
        message_id: u64,
        priority: generated::Priority,
        body: envelope::Body,
    ) -> generated::Envelope {
        generated::Envelope {
            protocol_major: 1,
            protocol_minor: 0,
            server_instance_id: vec![9; 16],
            attachment_id: vec![2; 16],
            message_id,
            priority: priority as i32,
            body: Some(body),
        }
    }

    fn graphics_baseline(sequence: u64, object_id: &str, ansi: &[u8]) -> envelope::Body {
        envelope::Body::PresentationBaseline(generated::PresentationBaseline {
            sequence,
            dimensions: Some(generated::Dimensions {
                columns: 80,
                rows: 24,
                ..Default::default()
            }),
            encoding: PresentationEncoding::AnsiBytes as i32,
            content: Some(generated::presentation_baseline::Content::Ansi(
                ansi.to_vec(),
            )),
            graphics: vec![generated::GraphicPlacement {
                object_id: object_id.into(),
                width_cells: 1,
                height_cells: 1,
                ..Default::default()
            }],
        })
    }

    fn accept_graphics(
        runtime: &mut ClientLinkRuntime,
        first_message_id: u64,
        stream_id: u64,
        object_id: &str,
        bytes: &[u8],
    ) -> Result<(), ClientRuntimeError> {
        use sha2::{Digest as _, Sha256};
        let bodies = [
            envelope::Body::StreamOpen(generated::StreamOpen {
                stream_id,
                direction: generated::StreamDirection::ServerToClient as i32,
                initial_credit_bytes: 0,
                purpose: Some(generated::stream_open::Purpose::GraphicsBlob(
                    generated::GraphicsBlobPurpose {
                        object_id: object_id.into(),
                        declared_size: bytes.len() as u64,
                        sha256: Sha256::digest(bytes).to_vec(),
                    },
                )),
            }),
            envelope::Body::StreamData(generated::StreamData {
                stream_id,
                offset: 0,
                data: bytes[..bytes.len() / 2].to_vec(),
            }),
            envelope::Body::StreamData(generated::StreamData {
                stream_id,
                offset: (bytes.len() / 2) as u64,
                data: bytes[bytes.len() / 2..].to_vec(),
            }),
            envelope::Body::StreamHalfClose(generated::StreamHalfClose {
                stream_id,
                direction: generated::HalfCloseDirection::SenderToReceiver as i32,
            }),
            envelope::Body::StreamFinish(generated::StreamFinish {
                stream_id,
                final_length: Some(bytes.len() as u64),
                sha256: Some(Sha256::digest(bytes).to_vec()),
            }),
        ];
        for (offset, body) in bodies.into_iter().enumerate() {
            runtime.accept_server_envelope(server_envelope(
                first_message_id + offset as u64,
                generated::Priority::Stream,
                body,
            ))?;
        }
        Ok(())
    }

    #[test]
    fn fragmented_graphics_stream_queues_accept_credit_and_complete() {
        let mut runtime = graphics_client();
        let blob = b"\x1b_Ga=t,i=42,q=2;AAAA\x1b\\";
        accept_graphics(&mut runtime, 2, 7, "graphic", blob).unwrap();
        let bodies = std::iter::from_fn(|| runtime.take_stream_outbound())
            .map(|envelope| envelope.body.unwrap())
            .collect::<Vec<_>>();

        assert!(matches!(bodies[0], envelope::Body::StreamAccept(_)));
        assert_eq!(
            bodies
                .iter()
                .filter(|body| matches!(body, envelope::Body::StreamCredit(_)))
                .count(),
            2
        );
        assert!(matches!(
            bodies.last(),
            Some(envelope::Body::StreamComplete(_))
        ));
    }

    const VALID_GRAPHICS: &[u8] = b"\x1b_Ga=t,t=d,f=32,s=1,v=1,i=42,q=2,m=0;AAAA\x1b\\\x1b[1;1H\x1b_Ga=p,i=42,p=7,c=1,r=1,z=0,C=1,q=2;\x1b\\";

    #[test]
    fn current_collector_graphics_grammar_is_accepted() {
        assert_eq!(kitty_image_ids(VALID_GRAPHICS), Some(BTreeSet::from([42])));
        assert_eq!(
            kitty_image_ids(b"\x1b7\x1b_Ga=d,d=I,i=42,q=2;\x1b\\\x1b8"),
            Some(BTreeSet::from([42]))
        );
        assert_eq!(
            kitty_image_ids(b"\x1b_Ga=d,d=i,i=42,p=7,q=2;\x1b\\"),
            Some(BTreeSet::from([42]))
        );
    }

    #[test]
    fn ansi_precedes_blob_missing_blob_defers_and_completed_blob_renders_once() {
        let mut runtime = graphics_client();
        runtime
            .accept_server_envelope(server_envelope(
                2,
                generated::Priority::Presentation,
                graphics_baseline(1, "graphic", b"ansi"),
            ))
            .unwrap();
        let mut graphics = ClientGraphics::default();
        let mut output = Vec::new();
        render_interactive_projection(&mut runtime, &mut graphics, &mut output).unwrap();
        assert_eq!(output, b"ansi");

        let blob = VALID_GRAPHICS;
        accept_graphics(&mut runtime, 3, 7, "graphic", blob).unwrap();
        render_interactive_projection(&mut runtime, &mut graphics, &mut output).unwrap();
        render_interactive_projection(&mut runtime, &mut graphics, &mut output).unwrap();
        assert_eq!(output, [b"ansi\x1b7", blob, b"\x1b8"].concat());
        assert!(runtime.graphics_blob("graphic").is_none());
    }

    #[test]
    fn stale_replacement_and_cleanup_delete_only_owned_images() {
        let mut graphics = ClientGraphics::default();
        graphics
            .rendered_objects
            .insert("old".into(), BTreeSet::from([42]));
        graphics
            .rendered_objects
            .insert("shared".into(), BTreeSet::from([43]));
        let mut output = Vec::new();
        graphics.cleanup(&mut output).unwrap();
        let output = String::from_utf8(output).unwrap();
        assert!(output.contains("d=I,i=42"));
        assert!(output.contains("d=I,i=43"));
        assert!(!output.contains("d=A"));
    }

    #[test]
    fn unsafe_or_malformed_graphics_blobs_are_rejected_without_rendering() {
        let rejected = [
            [b"\x1b[31m".as_slice(), VALID_GRAPHICS].concat(),
            [VALID_GRAPHICS, b"\x1b[0m".as_slice()].concat(),
            b"\x1b_Ga=t,t=f,f=32,s=1,v=1,i=42,q=2,m=0;L3RtcC9pbWFnZQ==\x1b\\".to_vec(),
            b"\x1b_Ga=t,t=d,f=32,s=1,v=1,i=42,q=2,m=0;AAAA\x1b\\\x1b[1;1H\x1b_Ga=p,i=43,p=7,c=1,r=1,z=0,C=1,q=2;\x1b\\".to_vec(),
            b"\x1b_Ga=t,t=d,f=32,s=1,v=1,i=0,q=2,m=0;AAAA\x1b\\\x1b[1;1H\x1b_Ga=p,i=0,p=7,c=1,r=1,z=0,C=1,q=2;\x1b\\".to_vec(),
            b"\x1b_Ga=q,i=42;\x1b\\".to_vec(),
            b"\x1b_Ga=a,x=/tmp/image,i=42;\x1b\\".to_vec(),
            b"\x1b_Ga=t,t=d,f=32,s=1,v=1,i=42,q=2,m=0;AAAA".to_vec(),
        ];
        for blob in rejected {
            assert!(kitty_image_ids(&blob).is_none());

            let mut runtime = graphics_client();
            runtime
                .accept_server_envelope(server_envelope(
                    2,
                    generated::Priority::Presentation,
                    graphics_baseline(1, "graphic", b"ansi"),
                ))
                .unwrap();
            accept_graphics(&mut runtime, 3, 7, "graphic", &blob).unwrap();
            let mut graphics = ClientGraphics::default();
            let mut output = Vec::new();
            render_interactive_projection(&mut runtime, &mut graphics, &mut output).unwrap();
            assert_eq!(output, b"ansi");
        }

        let mut output = Vec::new();
        write_targeted_deletes(&mut output, [7]).unwrap();
        assert_eq!(output, b"\x1b_Ga=d,d=I,i=7,q=2;\x1b\\");
    }

    #[test]
    fn link_full_app_mouse_graphics_input_controls_and_rendering() {
        let mut runtime = graphics_client();
        let input = runtime
            .input_batch(
                "pane".into(),
                1,
                vec![InputEvent {
                    event: Some(input_event::Event::Mouse(generated::MouseEvent {
                        column: 3,
                        row: 6,
                        button: 1,
                        modifiers: 0,
                        action: "down".into(),
                    })),
                }],
            )
            .unwrap();
        assert!(matches!(
            input.body,
            Some(envelope::Body::InputBatch(generated::InputBatch { events, .. }))
                if matches!(events.as_slice(), [InputEvent { event: Some(input_event::Event::Mouse(mouse)) }]
                    if mouse.column == 3 && mouse.row == 6 && mouse.action == "down")
        ));

        let keybindings = runtime
            .presentation_control(PresentationControl {
                control: Some(presentation_control::Control::KeybindingConfig(
                    generated::KeybindingConfig {
                        revision: "[keys]\nprefix = \"ctrl+a\"\n".into(),
                    },
                )),
            })
            .unwrap();
        assert!(matches!(
            keybindings.body,
            Some(envelope::Body::PresentationControl(PresentationControl {
                control: Some(presentation_control::Control::KeybindingConfig(_)),
            }))
        ));

        for (message_id, control) in [
            (
                2,
                presentation_control::Control::MouseCapture(generated::MouseCapture {
                    enabled: true,
                }),
            ),
            (
                3,
                presentation_control::Control::InputSource(generated::InputSource {
                    name: "ascii".into(),
                }),
            ),
        ] {
            runtime
                .accept_server_envelope(server_envelope(
                    message_id,
                    generated::Priority::ResponseState,
                    envelope::Body::PresentationControl(PresentationControl {
                        control: Some(control),
                    }),
                ))
                .unwrap();
        }
        assert!(runtime.presentation_state.mouse_capture);
        assert_eq!(runtime.presentation_state.input_source, "ascii");

        runtime
            .accept_server_envelope(server_envelope(
                4,
                generated::Priority::Presentation,
                graphics_baseline(1, "graphic", b"ansi"),
            ))
            .unwrap();
        accept_graphics(&mut runtime, 5, 7, "graphic", VALID_GRAPHICS).unwrap();
        let mut graphics = ClientGraphics::default();
        let mut output = Vec::new();
        render_interactive_projection(&mut runtime, &mut graphics, &mut output).unwrap();
        assert!(output.starts_with(b"ansi\x1b7\x1b_G"));
        graphics.cleanup(&mut output).unwrap();
        assert!(output.ends_with(b"d=I,i=42,q=2;\x1b\\"));

        let oversized = generated::StreamOpen {
            stream_id: 9,
            direction: generated::StreamDirection::ServerToClient as i32,
            initial_credit_bytes: 0,
            purpose: Some(generated::stream_open::Purpose::GraphicsBlob(
                generated::GraphicsBlobPurpose {
                    object_id: "too-large".into(),
                    declared_size:
                        crate::protocol::axis_link_v1::presentation::MAX_GRAPHICS_BLOB_BYTES + 1,
                    sha256: vec![0; 32],
                },
            )),
        };
        assert!(runtime
            .accept_server_envelope(server_envelope(
                10,
                generated::Priority::Stream,
                envelope::Body::StreamOpen(oversized),
            ))
            .is_err());
    }

    #[test]
    fn local_and_named_remote_local_modes_share_normalized_revision() {
        let config: crate::config::Config =
            toml::from_str("[keys]\nprefix = \"ctrl+a\"\nnew_tab = \"prefix+n\"\n").unwrap();
        let local = requested_keybinding_revision_for(&config, &LaunchMode::App, None).unwrap();
        let remote =
            requested_keybinding_revision_for(&config, &LaunchMode::App, Some("local")).unwrap();
        assert_eq!(local, remote);
        assert_eq!(
            requested_keybinding_revision_for(&config, &LaunchMode::App, Some("server")).unwrap(),
            None
        );
        assert_eq!(
            requested_keybinding_revision_for(
                &config,
                &LaunchMode::Observe {
                    pane_id: "pane".into(),
                },
                Some("local"),
            )
            .unwrap(),
            None
        );
    }

    #[test]
    fn link_port_relay_backpressure_removal_is_remote_only_and_opt_out_is_explicit() {
        assert_eq!(port_map_launch_flags(None), (false, false));
        assert_eq!(port_map_launch_flags(Some("remote")), (true, true));
        assert_eq!(
            port_map_launch_flags(Some("remote-no-port-map-loopback")),
            (true, false)
        );
    }

    #[test]
    fn reconnect_reuses_exact_keybinding_revision() {
        let config: crate::config::Config =
            toml::from_str("[keys]\nprefix = \"ctrl+a\"\n").unwrap();
        let revision = requested_keybinding_revision_for(&config, &LaunchMode::App, None).unwrap();

        let reconnect_revision = revision.clone();
        assert_eq!(
            requested_keybinding_revision_for(&config, &LaunchMode::App, None).unwrap(),
            reconnect_revision
        );
        assert!(reconnect_revision
            .as_deref()
            .is_some_and(|revision| revision.starts_with("[keys]\nprefix = \"ctrl+a\"\n")));
    }
}
