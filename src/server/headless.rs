//! Headless server mode — runs the axis event loop without a real terminal.
//!
//! The server owns AppState and PTYs, listens on the single Axis Link session
//! endpoint, dispatches typed operations on the owner thread, and renders client
//! presentation into an in-memory ratatui buffer. It never reads stdin or enters
//! terminal raw mode and continues running across client disconnects.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{KeyModifiers, MouseEventKind};
use ratatui::layout::Rect;
use tokio::sync::mpsc;
use tracing::{debug, error, info, warn};

use base64::Engine;
use bytes::Bytes;

use crate::api;
use crate::app;
use crate::config;
use crate::events::AppEvent;
use crate::protocol::axis_link_v1::carrier::LocalEndpoint;
use crate::protocol::{self, AttachScrollDirection, AttachScrollSource, FrameData};
#[cfg(windows)]
use crate::server::client_accept::HandshakePermit;
#[cfg(unix)]
use crate::server::client_accept::{
    accept_pending_client_connections, reject_pending_client_connections,
};
use crate::server::client_transport::{
    AutomationWriterWake, ClientWriter, LinkOutbound, ServerEvent, SharedLinkRuntime,
};
#[cfg(unix)]
use crate::server::client_transport::{ReconnectDrainOutcome, TransferableReconnectPlan};
use crate::server::clients::{
    events_include_interaction, latest_app_client, render_targets, terminal_stream_client_ids,
    ClientConnection, ClientConnectionMode, ClientSurfaceState, StagedClipboardFile,
};
use crate::server::keybindings::{app_keybindings, apply_keybindings};
use crate::server::notifications::{
    should_forward_toast_to_clients, toast_message_from_state_change, toast_notify_kind,
};
use crate::server::presentation_output::ServerOutput;
use crate::server::terminal_attach::paste_payload_for_runtime;

const MAX_STAGED_CLIPBOARD_FILES_PER_CLIENT: usize = 64;
const STAGED_CLIPBOARD_FILE_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
#[cfg(test)]
use crate::protocol::RenderEncoding;
#[cfg(test)]
use std::fs;

fn sound_notify_message(sound: crate::sound::Sound) -> &'static str {
    match sound {
        crate::sound::Sound::Done => "agent done",
        crate::sound::Sound::Request => "agent attention",
    }
}

fn notification_show_response_shown(response: &str) -> bool {
    let Ok(response) = serde_json::from_str::<api::schema::SuccessResponse>(response) else {
        return false;
    };
    matches!(
        response.result,
        api::schema::ResponseResult::NotificationShow { shown: true, .. }
    )
}

fn non_empty_body(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_owned())
}

fn fallback_attachment_id(client_id: u64) -> [u8; 16] {
    let mut id = [0_u8; 16];
    id[8..].copy_from_slice(&client_id.to_be_bytes());
    id
}

fn link_server_message(_attachment_id: [u8; 16], message: &ServerOutput) -> Option<LinkOutbound> {
    use crate::protocol::axis_link_v1::generated::{
        envelope, presentation_baseline, presentation_control, Close, CloseReason, Drain,
        InputSource, MouseCapture, PresentationBaseline, PresentationControl, PresentationEncoding,
        SoundConfig,
    };
    match message {
        ServerOutput::Terminal(frame) => Some(LinkOutbound::baseline(PresentationBaseline {
            sequence: frame.seq.max(1),
            dimensions: Some(crate::protocol::axis_link_v1::generated::Dimensions {
                columns: u32::from(frame.width.max(1)),
                rows: u32::from(frame.height.max(1)),
                pixel_width: 0,
                pixel_height: 0,
            }),
            encoding: PresentationEncoding::AnsiBytes as i32,
            graphics: Vec::new(),
            content: Some(presentation_baseline::Content::Ansi(frame.bytes.clone())),
        })),
        ServerOutput::ServerShutdown {
            disposition: crate::protocol::ShutdownDisposition::LiveHandoff,
            reason,
        } => Some(LinkOutbound::body(envelope::Body::Drain(Drain {
            reason: reason.clone().unwrap_or_else(|| "server handoff".into()),
            deadline_ms: 5_000,
            reconnect_required: true,
            destination_server_lineage: Vec::new(),
        }))),
        ServerOutput::ServerShutdown { reason, .. } => {
            Some(LinkOutbound::body(envelope::Body::Close(Close {
                reason: CloseReason::ServerShutdown as i32,
                detail: reason.clone().unwrap_or_else(|| "server shutdown".into()),
            })))
        }
        ServerOutput::MouseCapture { enabled } => Some(LinkOutbound::body(
            envelope::Body::PresentationControl(PresentationControl {
                control: Some(presentation_control::Control::MouseCapture(MouseCapture {
                    enabled: *enabled,
                })),
            }),
        )),
        ServerOutput::PrefixInputSource { active } => Some(LinkOutbound::body(
            envelope::Body::PresentationControl(PresentationControl {
                control: Some(presentation_control::Control::InputSource(InputSource {
                    name: if *active { "ascii" } else { "restore" }.into(),
                })),
            }),
        )),
        ServerOutput::ReloadSoundConfig => Some(LinkOutbound::body(
            envelope::Body::PresentationControl(PresentationControl {
                control: Some(presentation_control::Control::SoundConfig(SoundConfig {
                    revision: "reload".into(),
                    enabled: true,
                })),
            }),
        )),
        ServerOutput::ControlPlaneRequest {
            client_id,
            epoch,
            request_id,
            operation,
        } => Some(LinkOutbound::body(
            envelope::Body::ClientControlPlaneRequest(
                crate::protocol::axis_link_v1::generated::ClientControlPlaneRequest {
                    client_id: *client_id,
                    epoch: *epoch,
                    request_id: *request_id,
                    operation: Some(crate::protocol::client_control_plane::operation_to_link(
                        operation.clone(),
                    )),
                },
            ),
        )),
        ServerOutput::Reconnect {
            client_id,
            epoch,
            target,
        } => Some(LinkOutbound::body(
            envelope::Body::ClientControlPlaneRequest(
                crate::protocol::client_control_plane::reconnect_request_to_link(
                    *client_id,
                    *epoch,
                    target.clone(),
                ),
            ),
        )),
        ServerOutput::ReconnectAccepted { error: None } => Some(LinkOutbound::body(
            envelope::Body::ClientControlPlaneRequest(
                crate::protocol::client_control_plane::reconnect_accept_to_link(1, 1),
            ),
        )),
        ServerOutput::ReconnectAccepted { error: Some(error) } => {
            Some(LinkOutbound::body(envelope::Body::Close(Close {
                reason: CloseReason::ReconnectRejected as i32,
                detail: error.clone(),
            })))
        }
        // Host effects must be created by CanonicalRuntime with current authority.
        ServerOutput::Frame(_)
        | ServerOutput::WindowTitle { .. }
        | ServerOutput::Notify { .. }
        | ServerOutput::Clipboard { .. } => None,
    }
}

// ---------------------------------------------------------------------------
// Loop event enum for the headless server event loop
// ---------------------------------------------------------------------------

/// Events that the headless server event loop can process.
enum LoopEvent {
    Timer,
    Internal(AppEvent),
    Api(Box<api::ApiRequestMessage>),
    ServerEvent(ServerEvent),
    Operation(Box<crate::server::link_operations::ScheduledOperation>),
    RenderRequested,
}

fn rect_fits_frame(rect: Rect, frame: &FrameData) -> bool {
    rect.x.saturating_add(rect.width) <= frame.width
        && rect.y.saturating_add(rect.height) <= frame.height
}

fn apply_terminal_dirty_patch(
    frame: &mut FrameData,
    area: Rect,
    patch: crate::pane::TerminalDirtyPatch,
) -> bool {
    if !rect_fits_frame(area, frame) {
        return false;
    }
    let width = usize::from(frame.width);
    for (local_y, row_cells) in patch.rows {
        if local_y >= area.height || row_cells.len() != usize::from(area.width) {
            return false;
        }
        let frame_y = area.y + local_y;
        let start = usize::from(frame_y) * width + usize::from(area.x);
        let end = start + usize::from(area.width);
        if end > frame.cells.len() {
            return false;
        }
        frame.cells[start..end].clone_from_slice(&row_cells);
    }
    true
}

fn dirty_patch_intersects_hyperlinks(
    frame: &FrameData,
    area: Rect,
    patch: &crate::pane::TerminalDirtyPatch,
) -> bool {
    if frame.hyperlinks.is_empty() || !rect_fits_frame(area, frame) {
        return false;
    }
    let width = usize::from(frame.width);
    for (local_y, _) in &patch.rows {
        if *local_y >= area.height {
            return true;
        }
        let frame_y = area.y + *local_y;
        let start = usize::from(frame_y) * width + usize::from(area.x);
        let end = start + usize::from(area.width);
        if end > frame.cells.len() {
            return true;
        }
        if frame.cells[start..end]
            .iter()
            .any(|cell| cell.hyperlink.is_some())
        {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// Default shared runtime size (columns, rows) when no clients are attached.
const MIN_COLS: u16 = 80;
const MIN_ROWS: u16 = 24;

#[derive(Clone, Copy)]
struct WorkspaceClientGeometry {
    owner_client_id: u64,
    terminal_size: (u16, u16),
    cell_size: crate::kitty_graphics::HostCellSize,
}

/// Timeout for in-flight API requests during shutdown.
#[allow(dead_code)]
const SHUTDOWN_API_TIMEOUT: Duration = Duration::from_secs(5);

/// How often the idle headless loop wakes to poll the local listener for new
/// client connections.
///
/// The listener is non-blocking and not integrated into `tokio::select!`, so
/// a low-frequency wake is required to notice new thin-client attaches while
/// otherwise idle. Keep this much slower than the old resize-poll cadence to
/// avoid reintroducing the idle CPU spin.
const CLIENT_ACCEPT_POLL_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, PartialEq, Eq)]
enum InternalShutdownReason {
    AppState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ShutdownCause {
    Api { request_id: String },
    Signal(crate::platform::ServerShutdownSignal),
    Handoff,
    Internal(InternalShutdownReason),
}

// ---------------------------------------------------------------------------
// Headless server
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ClientControlPlaneRequestKey {
    client_id: u64,
    epoch: u64,
    request_id: u64,
}

/// The headless server — runs the axis event loop without a real terminal.
pub struct HeadlessServer {
    app: app::App,
    #[cfg(unix)]
    client_listener: LocalEndpoint,
    link_runtime: SharedLinkRuntime,
    verified_link_snapshots: Vec<crate::protocol::axis_link_v1::generated::Snapshot>,
    link_generations: crate::server::link_runtime_state::Generations,
    link_attachments: HashMap<u64, [u8; 16]>,
    automation_writers: HashMap<[u8; 16], (u64, AutomationWriterWake)>,
    reconnect_session: String,
    #[cfg(unix)]
    reconnect_plans: Vec<TransferableReconnectPlan>,
    clients: HashMap<u64, ClientConnection>,
    control_plane_discovery_jobs:
        HashMap<u64, crate::app::control_plane_runtime::ControlPlaneDiscoveryJob>,
    control_plane_discovery_pending: std::collections::HashSet<u64>,
    pending_control_plane_request: Option<ClientControlPlaneRequestKey>,
    control_plane_catalog_client_id: Option<u64>,
    #[cfg(unix)]
    next_client_id: u64,
    /// The client currently driving the shared pane runtime size, theme, and input keybindings.
    foreground_client_id: Option<u64>,
    /// Server-owned keybindings, restored when foreground clients use server mode.
    server_keybindings: crate::config::LiveKeybindConfig,
    /// Full server config warning shown to clients that use server keybindings.
    server_config_diagnostic: Option<String>,
    /// Server config warning with keybinding diagnostics removed for local-keybinding clients.
    server_config_diagnostic_without_keybindings: Option<String>,
    /// Writable direct attach owner per terminal id string.
    terminal_attach_owners: HashMap<String, u64>,
    /// Per-workspace app-client geometry owner and size.
    workspace_geometries: HashMap<String, WorkspaceClientGeometry>,
    /// Monotonic activity counter used to pick the most recently active client.
    next_activity_stamp: u64,
    /// Shared pane runtime size derived from the foreground client,
    /// or MIN_COLS × MIN_ROWS when no clients are connected.
    effective_size: (u16, u16),
    /// Flag set when shutdown is initiated.
    shutting_down: bool,
    /// First accepted shutdown cause. Later competing requests are ignored.
    shutdown_cause: Option<ShutdownCause>,
    /// Flag set while exporting live PTYs to a replacement server.
    handoff_in_progress: bool,
    pending_link_stop_shutdown: bool,
    pending_link_stop_response_ack: Option<PendingStopResponseAck>,
    pending_update_activation: Option<PendingUpdateActivation>,
    #[cfg(unix)]
    update_handoff_context: Option<crate::server::handoff::UpdateHandoffContext>,
    /// Imported panes get one app-safe resize nudge after the first client attaches.
    #[cfg(unix)]
    pending_handoff_repaint_nudge: bool,
    /// Flag set by Ctrl+C or `server stop` signal.
    should_quit: Arc<AtomicBool>,
    /// Handshakes admitted before they can occupy a runtime attachment slot.
    handshakes_in_flight: Arc<AtomicUsize>,
    /// Channel for receiving server events from client connection threads.
    server_event_rx: mpsc::Receiver<ServerEvent>,
    /// Sender for server events (cloned for each client thread).
    server_event_tx: mpsc::Sender<ServerEvent>,
    operation_rx: mpsc::Receiver<crate::server::link_operations::ScheduledOperation>,
    deferred_link_operations: Vec<(
        crate::protocol::axis_link_v1::runtime::OperationKey,
        crate::server::link_operations::DeferredOperation,
        crate::protocol::axis_link_v1::runtime::CancellationToken,
    )>,
    link_port_mappings: BTreeMap<crate::protocol::axis_link_v1::runtime::OperationKey, Vec<u8>>,
    update_coordinator: Option<crate::server::update::UpdateCoordinator>,
    port_relay: crate::server::port_relay::PortRelay,
}

struct PendingStopResponseAck {
    receiver: std::sync::mpsc::Receiver<io::Result<()>>,
    cause: ShutdownCause,
}

struct PendingUpdateActivation {
    key: crate::protocol::axis_link_v1::runtime::OperationKey,
    transaction_id: String,
    owner_attachment_id: [u8; 16],
    receiver: Option<std::sync::mpsc::Receiver<io::Result<()>>>,
    deadline: Instant,
}

#[cfg(any(test, windows))]
fn windows_update_activation_supported() -> bool {
    false
}

fn update_transaction_identity() -> io::Result<(String, u64)> {
    update_transaction_identity_with(|| crate::protocol::axis_link_v1::new_identity())
}

fn update_transaction_identity_with(
    mut identity: impl FnMut() -> io::Result<[u8; 16]>,
) -> io::Result<(String, u64)> {
    let transaction = identity()?;
    let epoch_identity = identity()?;
    let mut epoch = [0_u8; 8];
    epoch.copy_from_slice(&epoch_identity[..8]);
    let epoch = u64::from_be_bytes(epoch);
    if transaction == [0; 16] || epoch == 0 {
        return Err(io::Error::other("invalid zero update identity"));
    }
    Ok((
        transaction
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
        epoch,
    ))
}

#[cfg(unix)]
fn new_handoff_token() -> io::Result<String> {
    Ok(crate::protocol::axis_link_v1::new_identity()?
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

fn update_error_code(
    error: crate::server::update::UpdateError,
) -> crate::protocol::axis_link_v1::generated::ErrorCode {
    use crate::protocol::axis_link_v1::generated::ErrorCode;
    use crate::server::update::UpdateError;
    match error {
        UpdateError::RollbackRejected { .. } => ErrorCode::RollbackRejected,
        UpdateError::Busy => ErrorCode::Busy,
        UpdateError::StagedArtifactNotFound => ErrorCode::NotFound,
        UpdateError::StagedArtifactLimit => ErrorCode::ResourceExhausted,
        UpdateError::InvalidTransition
        | UpdateError::MismatchedTransaction
        | UpdateError::MismatchedPriorArtifact => ErrorCode::FailedPrecondition,
        UpdateError::CorruptJournal(_)
        | UpdateError::InvalidRoot(_)
        | UpdateError::InvalidStagedArtifact(_) => ErrorCode::IntegrityFailed,
        UpdateError::Io(_) => ErrorCode::Unavailable,
        #[cfg(not(unix))]
        UpdateError::UnsupportedPlatform => ErrorCode::Unavailable,
    }
}

fn apply_terminal_attach_scroll(
    runtime: &crate::terminal::TerminalRuntime,
    source: AttachScrollSource,
    direction: AttachScrollDirection,
    lines: u16,
    column: Option<u16>,
    row: Option<u16>,
    modifiers: u8,
) -> Result<(), String> {
    let wheel_kind = match direction {
        AttachScrollDirection::Up => MouseEventKind::ScrollUp,
        AttachScrollDirection::Down => MouseEventKind::ScrollDown,
    };
    if let AttachScrollSource::PageKey { input } = source {
        let host_scroll = runtime
            .input_state()
            .is_some_and(crate::pane::InputState::plain_page_keys_use_host_scrollback);
        if host_scroll {
            match direction {
                AttachScrollDirection::Up => runtime.scroll_up(lines.max(1) as usize),
                AttachScrollDirection::Down => runtime.scroll_down(lines.max(1) as usize),
            }
            return Ok(());
        }
        return apply_terminal_attach_input(runtime, input);
    }

    match runtime.wheel_routing() {
        Some(crate::pane::WheelRouting::MouseReport) => {
            runtime.scroll_reset();
            let column = column.unwrap_or(0);
            let row = row.unwrap_or(0);
            let Some(bytes) = runtime.encode_mouse_wheel(
                wheel_kind,
                column,
                row,
                KeyModifiers::from_bits_truncate(modifiers),
            ) else {
                return Err(format!(
                    "failed to encode terminal attach mouse wheel event: {wheel_kind:?}"
                ));
            };
            runtime
                .try_send_bytes(Bytes::from(bytes))
                .map_err(|err| format!("terminal attach mouse wheel input failed: {err}"))?;
        }
        Some(crate::pane::WheelRouting::AlternateScroll) => {
            runtime.scroll_reset();
            let Some(bytes) = runtime.encode_alternate_scroll(wheel_kind) else {
                return Ok(());
            };
            runtime
                .try_send_bytes(Bytes::from(bytes))
                .map_err(|err| format!("terminal attach alternate scroll input failed: {err}"))?;
        }
        Some(crate::pane::WheelRouting::HostScroll) | None => match direction {
            AttachScrollDirection::Up => runtime.scroll_up(lines.max(1) as usize),
            AttachScrollDirection::Down => runtime.scroll_down(lines.max(1) as usize),
        },
    }
    Ok(())
}

fn link_input_events(
    event: crate::protocol::axis_link_v1::generated::InputEvent,
) -> Vec<crate::raw_input::RawInputEvent> {
    use crate::protocol::axis_link_v1::generated::input_event::Event;
    match event.event {
        Some(Event::Raw(raw)) => crate::raw_input::parse_raw_input_bytes_sync(&raw.data),
        Some(Event::Key(key)) => link_key_event(key).into_iter().collect(),
        Some(Event::Mouse(mouse)) => link_mouse_event(mouse).into_iter().collect(),
        Some(Event::Paste(paste)) => vec![crate::raw_input::RawInputEvent::Paste(paste.text)],
        Some(Event::Focus(focus)) if focus.focused => {
            vec![crate::raw_input::RawInputEvent::OuterFocusGained]
        }
        Some(Event::Focus(_)) => vec![crate::raw_input::RawInputEvent::OuterFocusLost],
        Some(Event::Scroll(scroll)) => {
            let kind = if scroll.lines < 0 {
                crossterm::event::MouseEventKind::ScrollUp
            } else {
                crossterm::event::MouseEventKind::ScrollDown
            };
            (0..scroll.lines.unsigned_abs().min(u64::from(u16::MAX)))
                .map(|_| {
                    crate::raw_input::RawInputEvent::Mouse(crossterm::event::MouseEvent {
                        kind,
                        column: 0,
                        row: 0,
                        modifiers: crossterm::event::KeyModifiers::empty(),
                    })
                })
                .collect()
        }
        // Resize is split into ClientResize by TerminalDispatch before this path.
        Some(Event::Resize(_)) | None => Vec::new(),
    }
}

fn link_key_event(
    key: crate::protocol::axis_link_v1::generated::KeyEvent,
) -> Option<crate::raw_input::RawInputEvent> {
    use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
    let code = match key.key.as_str() {
        "backspace" => KeyCode::Backspace,
        "enter" => KeyCode::Enter,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "page_up" => KeyCode::PageUp,
        "page_down" => KeyCode::PageDown,
        "tab" => KeyCode::Tab,
        "back_tab" => KeyCode::BackTab,
        "delete" => KeyCode::Delete,
        "insert" => KeyCode::Insert,
        "esc" => KeyCode::Esc,
        "null" => KeyCode::Null,
        value if value.starts_with("char:") => {
            let mut chars = value[5..].chars();
            let code = KeyCode::Char(chars.next()?);
            if chars.next().is_some() {
                return None;
            }
            code
        }
        value if value.starts_with("f:") => KeyCode::F(value[2..].parse().ok()?),
        _ => return None,
    };
    Some(crate::raw_input::RawInputEvent::Key(
        crate::input::TerminalKey::new(code, KeyModifiers::from_bits_truncate(key.modifiers as u8))
            .with_kind(if key.repeat {
                KeyEventKind::Repeat
            } else {
                KeyEventKind::Press
            }),
    ))
}

fn link_mouse_event(
    mouse: crate::protocol::axis_link_v1::generated::MouseEvent,
) -> Option<crate::raw_input::RawInputEvent> {
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
    let button = match mouse.button {
        1 => Some(MouseButton::Left),
        2 => Some(MouseButton::Middle),
        3 => Some(MouseButton::Right),
        0 => None,
        _ => return None,
    };
    let kind = match mouse.action.as_str() {
        "down" => MouseEventKind::Down(button?),
        "up" => MouseEventKind::Up(button?),
        "drag" => MouseEventKind::Drag(button?),
        "moved" if button.is_none() => MouseEventKind::Moved,
        "scroll_up" if button.is_none() => MouseEventKind::ScrollUp,
        "scroll_down" if button.is_none() => MouseEventKind::ScrollDown,
        "scroll_left" if button.is_none() => MouseEventKind::ScrollLeft,
        "scroll_right" if button.is_none() => MouseEventKind::ScrollRight,
        _ => return None,
    };
    Some(crate::raw_input::RawInputEvent::Mouse(MouseEvent {
        kind,
        column: mouse.column.min(u32::from(u16::MAX)) as u16,
        row: mouse.row.min(u32::from(u16::MAX)) as u16,
        modifiers: KeyModifiers::from_bits_truncate(mouse.modifiers as u8),
    }))
}

fn apply_terminal_attach_input(
    runtime: &crate::terminal::TerminalRuntime,
    data: Vec<u8>,
) -> Result<(), String> {
    runtime.scroll_reset();
    runtime
        .try_send_bytes(Bytes::from(data))
        .map_err(|err| format!("terminal attach input failed: {err}"))
}

#[cfg(windows)]
fn spawn_windows_client_accept_thread(
    listener: LocalEndpoint,
    runtime: SharedLinkRuntime,
    should_quit: Arc<AtomicBool>,
    server_event_tx: mpsc::Sender<ServerEvent>,
    handshakes_in_flight: Arc<AtomicUsize>,
) {
    std::thread::spawn(move || {
        let mut next_client_id = 1_u64;
        while !should_quit.load(Ordering::Acquire) {
            let connection = match listener.accept() {
                Ok(connection) => connection,
                Err(err) => {
                    if should_quit.load(Ordering::Acquire) {
                        break;
                    }
                    error!(err = %err, "client listener accept failed");
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
            };

            let Some(permit) = HandshakePermit::try_acquire(handshakes_in_flight.clone()) else {
                debug!("Axis Link handshake admission limit reached");
                continue;
            };
            let client_id = next_client_id;
            next_client_id = next_client_id.saturating_add(1);

            let runtime = runtime.clone();
            let should_quit = should_quit.clone();
            let server_event_tx = server_event_tx.clone();
            if let Err(err) = std::thread::Builder::new().spawn(move || {
                if let Err(err) =
                    crate::server::client_transport::handle_client_handshake_with_admission(
                        connection,
                        client_id,
                        runtime,
                        &server_event_tx,
                        &should_quit,
                        Some(permit),
                    )
                {
                    debug!(client_id, err = %err, "client handshake failed");
                }
            }) {
                error!(err = %err, "Axis Link handshake thread spawn failed");
            }
        }
    });
}

#[cfg(unix)]
type LinkHandoff = (
    [u8; 16],
    [u8; 16],
    String,
    Vec<crate::protocol::axis_link_v1::generated::TransferableReconnectNonce>,
    Option<crate::server::handoff::UpdateHandoffContext>,
);

#[cfg(not(unix))]
type LinkHandoff = (
    [u8; 16],
    [u8; 16],
    String,
    Vec<crate::protocol::axis_link_v1::generated::TransferableReconnectNonce>,
    Option<()>,
);

impl HeadlessServer {
    /// Returns the application owned by this server loop for typed Link operation dispatch.
    /// Callers must already be executing on the headless owner thread.
    pub(crate) fn link_operation_app_mut(&mut self) -> &mut app::App {
        &mut self.app
    }

    pub(crate) fn link_subscribe_state(
        &self,
        attachment_id: [u8; 16],
        domain: crate::protocol::axis_link_v1::generated::Domain,
    ) -> Result<(), crate::protocol::axis_link_v1::runtime::RuntimeError> {
        self.link_runtime
            .lock()
            .map_err(|_| crate::protocol::axis_link_v1::runtime::RuntimeError::Unavailable)?
            .subscribe_state(attachment_id, domain)
            .map(|_| ())
    }

    pub(crate) fn link_begin_event_wait(
        &self,
        key: crate::protocol::axis_link_v1::runtime::OperationKey,
        domain: crate::protocol::axis_link_v1::generated::Domain,
    ) -> Result<
        (
            crate::protocol::axis_link_v1::generated::Snapshot,
            crate::protocol::axis_link_v1::runtime::EventWaitReceiver,
        ),
        crate::protocol::axis_link_v1::generated::ErrorCode,
    > {
        self.link_runtime
            .lock()
            .map_err(|_| crate::protocol::axis_link_v1::generated::ErrorCode::Unavailable)?
            .begin_event_wait(key, domain)
    }

    pub(crate) fn link_operation_now_ms(
        &self,
    ) -> Result<u64, crate::protocol::axis_link_v1::generated::ErrorCode> {
        self.link_runtime
            .lock()
            .map(|runtime| runtime.now_ms())
            .map_err(|_| crate::protocol::axis_link_v1::generated::ErrorCode::Unavailable)
    }

    pub(crate) fn link_server_instance_id(
        &self,
    ) -> Result<[u8; 16], crate::protocol::axis_link_v1::runtime::RuntimeError> {
        self.link_runtime
            .lock()
            .map_err(|_| crate::protocol::axis_link_v1::runtime::RuntimeError::Unavailable)?
            .server_instance_id()
    }

    pub(crate) fn link_register_port_mapping(
        &mut self,
        key: crate::protocol::axis_link_v1::runtime::OperationKey,
        listener_id: Vec<u8>,
    ) -> Result<(), crate::protocol::axis_link_v1::generated::ErrorCode> {
        self.link_runtime
            .lock()
            .map_err(|_| crate::protocol::axis_link_v1::generated::ErrorCode::Unavailable)?
            .register_port_mapping(key)
            .map_err(|_| crate::protocol::axis_link_v1::generated::ErrorCode::Unavailable)?;
        self.link_port_mappings.insert(key, listener_id);
        Ok(())
    }

    pub(crate) fn link_forget_port_mapping(&mut self, listener_id: &[u8]) {
        self.link_port_mappings
            .retain(|_, candidate| candidate != listener_id);
    }

    pub(crate) fn link_snapshot(
        &self,
        domain: crate::protocol::axis_link_v1::generated::Domain,
    ) -> Result<
        crate::protocol::axis_link_v1::generated::Snapshot,
        crate::protocol::axis_link_v1::runtime::RuntimeError,
    > {
        self.link_runtime
            .lock()
            .map_err(|_| crate::protocol::axis_link_v1::runtime::RuntimeError::Unavailable)?
            .snapshot(domain)
    }

    pub(crate) fn link_reload_server_config(&mut self) -> crate::config::ConfigReloadReport {
        self.reload_server_config(true)
    }

    #[cfg(unix)]
    pub(crate) fn update_coordinator(&self) -> Option<&crate::server::update::UpdateCoordinator> {
        self.update_coordinator.as_ref()
    }

    pub(crate) fn update_coordinator_mut(
        &mut self,
    ) -> Option<&mut crate::server::update::UpdateCoordinator> {
        self.update_coordinator.as_mut()
    }

    pub(crate) fn begin_update_activation(
        &mut self,
        key: crate::protocol::axis_link_v1::runtime::OperationKey,
        owner_attachment_id: [u8; 16],
        owner_role: crate::protocol::axis_link_v1::generated::Role,
        staged_object_id: &str,
        anti_rollback_sequence: u64,
        channel: crate::protocol::axis_link_v1::generated::UpdateChannel,
    ) -> Result<
        crate::protocol::axis_link_v1::generated::UpdateTransaction,
        crate::protocol::axis_link_v1::generated::ErrorCode,
    > {
        use crate::protocol::axis_link_v1::generated::{snapshot, AttachmentState, Domain, Role};

        if key.attachment_id != owner_attachment_id {
            return Err(crate::protocol::axis_link_v1::generated::ErrorCode::PermissionDenied);
        }
        if self.pending_update_activation.is_some() || self.handoff_in_progress {
            return Err(crate::protocol::axis_link_v1::generated::ErrorCode::Busy);
        }
        #[cfg(windows)]
        if !windows_update_activation_supported() {
            // Windows cannot yet transfer the canonical Link endpoint to a verified candidate.
            // Fail before PREPARE so COMMIT, pointer changes, and process spawning are unreachable.
            return Err(crate::protocol::axis_link_v1::generated::ErrorCode::FailedPrecondition);
        }
        let peers = match self
            .link_snapshot(Domain::PeerCatalog)
            .map_err(|_| crate::protocol::axis_link_v1::generated::ErrorCode::Unavailable)?
            .value
        {
            Some(snapshot::Value::PeerCatalog(catalog)) => catalog.peers,
            _ => return Err(crate::protocol::axis_link_v1::generated::ErrorCode::Unavailable),
        };
        let mut participants = peers
            .into_iter()
            .filter(|peer| {
                matches!(
                    AttachmentState::try_from(peer.state),
                    Ok(AttachmentState::Active | AttachmentState::Draining)
                ) && (Role::try_from(peer.role) == Ok(Role::FullApp)
                    || (owner_role == Role::Automation
                        && peer.attachment_id == owner_attachment_id))
            })
            .map(|peer| peer.attachment_id)
            .filter(|id| id.len() == 16)
            .collect::<Vec<_>>();
        participants.sort();
        participants.dedup();
        if participants.len() > 64 {
            return Err(crate::protocol::axis_link_v1::generated::ErrorCode::ResourceExhausted);
        }
        if !participants
            .iter()
            .any(|id| id.as_slice() == owner_attachment_id)
        {
            return Err(crate::protocol::axis_link_v1::generated::ErrorCode::FailedPrecondition);
        }

        let (transaction_id, ownership_epoch) = update_transaction_identity()
            .map_err(|_| crate::protocol::axis_link_v1::generated::ErrorCode::Unavailable)?;
        let coordinator = self
            .update_coordinator_mut()
            .ok_or(crate::protocol::axis_link_v1::generated::ErrorCode::Unavailable)?;
        let staged = coordinator
            .staged_artifact(&owner_attachment_id, staged_object_id)
            .map_err(update_error_code)?
            .ok_or(crate::protocol::axis_link_v1::generated::ErrorCode::NotFound)?;
        if staged.identity.object_id != staged_object_id
            || staged.identity.anti_rollback_sequence != anti_rollback_sequence
            || staged.identity.channel != channel as i32
        {
            return Err(crate::protocol::axis_link_v1::generated::ErrorCode::FailedPrecondition);
        }
        if coordinator
            .active_artifact()
            .map_err(update_error_code)?
            .is_none()
        {
            return Err(crate::protocol::axis_link_v1::generated::ErrorCode::FailedPrecondition);
        }
        coordinator
            .prepare_activation(
                transaction_id.clone(),
                &owner_attachment_id,
                staged_object_id,
                participants,
                ownership_epoch,
            )
            .map_err(update_error_code)?;
        let transaction = coordinator
            .status()
            .active
            .ok_or(crate::protocol::axis_link_v1::generated::ErrorCode::Internal)?;
        if self.publish_update_status().is_err() {
            if let Some(coordinator) = self.update_coordinator_mut() {
                let _ = coordinator.fail(&transaction_id);
            }
            return Err(crate::protocol::axis_link_v1::generated::ErrorCode::Unavailable);
        }
        self.pending_update_activation = Some(PendingUpdateActivation {
            key,
            transaction_id,
            owner_attachment_id,
            receiver: None,
            deadline: Instant::now() + Duration::from_secs(5),
        });
        Ok(transaction)
    }

    pub(crate) fn claim_finalized_update(
        &mut self,
        attachment_id: [u8; 16],
        channel: crate::protocol::axis_link_v1::generated::UpdateChannel,
    ) -> Result<
        crate::protocol::axis_link_v1::runtime::FinalizedArtifact,
        crate::protocol::axis_link_v1::runtime::RuntimeError,
    > {
        self.link_runtime
            .lock()
            .map_err(|_| crate::protocol::axis_link_v1::runtime::RuntimeError::Unavailable)?
            .claim_finalized_artifact(attachment_id, channel)
    }

    pub(crate) fn release_finalized_update(&mut self, attachment_id: [u8; 16], object_id: &str) {
        if let Ok(mut runtime) = self.link_runtime.lock() {
            let _ = runtime.release_finalized_artifact(attachment_id, object_id);
        }
    }

    fn publish_update_status(&mut self) -> io::Result<()> {
        use crate::protocol::axis_link_v1::generated::{
            delta, snapshot, Domain, UpdateStatusDelta,
        };
        let status = self
            .update_coordinator
            .as_ref()
            .map(crate::server::update::UpdateCoordinator::status)
            .unwrap_or_default();
        let mut runtime = self
            .link_runtime
            .lock()
            .map_err(|_| io::Error::other("Axis Link runtime lock poisoned"))?;
        let lineage = runtime
            .server_instance_id()
            .map_err(|error| io::Error::other(format!("{error:?}")))?;
        runtime
            .publish_state(
                Domain::UpdateStatus,
                snapshot::Value::UpdateStatus(status.clone()),
                delta::Change::UpdateStatus(UpdateStatusDelta {
                    current: Some(status),
                }),
                lineage,
            )
            .map_err(|error| io::Error::other(format!("{error:?}")))?;
        Ok(())
    }

    fn apply_link_cleanup_events(&mut self) {
        use crate::server::client_transport::LinkCleanupEvent;

        for event in self.link_runtime.take_cleanup_events() {
            #[cfg(test)]
            if self.link_runtime.cleanup_failure_injected(event) {
                self.link_runtime.finish_cleanup_event(event, false);
                continue;
            }
            let succeeded = match event {
                LinkCleanupEvent::AbortStream {
                    attachment_id,
                    stream_id,
                } => {
                    self.port_relay.remove_stream(attachment_id, stream_id);
                    true
                }
                LinkCleanupEvent::Unsubscribe {
                    attachment_id,
                    domain,
                } => crate::protocol::axis_link_v1::generated::Domain::try_from(domain)
                    .ok()
                    .is_some_and(|domain| {
                        self.link_runtime.lock().is_ok_and(|mut runtime| {
                            runtime.unsubscribe_state(attachment_id, domain);
                            true
                        })
                    }),
                LinkCleanupEvent::UnmapPort {
                    attachment_id,
                    mapping_id,
                } => self.cleanup_link_port_mapping(
                    crate::protocol::axis_link_v1::runtime::OperationKey {
                        attachment_id,
                        request_id: mapping_id,
                    },
                ),
                LinkCleanupEvent::CancelJob {
                    attachment_id,
                    request_id,
                } => {
                    let key = crate::protocol::axis_link_v1::runtime::OperationKey {
                        attachment_id,
                        request_id,
                    };
                    self.deferred_link_operations
                        .retain(|(candidate, _, cancellation)| {
                            if *candidate == key {
                                cancellation.cancel();
                                false
                            } else {
                                true
                            }
                        });
                    true
                }
            };
            self.link_runtime.finish_cleanup_event(event, succeeded);
        }
    }

    fn cleanup_link_port_mapping(
        &mut self,
        key: crate::protocol::axis_link_v1::runtime::OperationKey,
    ) -> bool {
        let Some(listener_id) = self.link_port_mappings.get(&key).cloned() else {
            return true;
        };
        let Ok(lineage) = self.link_server_instance_id() else {
            return false;
        };
        match crate::server::link_runtime_state::unpublish_port(lineage, &listener_id) {
            Ok(()) | Err(crate::protocol::axis_link_v1::generated::ErrorCode::NotFound) => {}
            Err(_) => return false,
        }
        self.link_port_mappings.remove(&key);
        let mut mappings = crate::server::link_runtime_state::port_mappings(lineage);
        mappings
            .mappings
            .retain(|mapping| mapping.listener_id != listener_id);
        crate::server::link_runtime_state::replace_port_mappings(lineage, mappings);
        true
    }

    fn poll_link_runtime(&mut self) {
        self.apply_link_cleanup_events();
        let attachments = self
            .link_attachments
            .values()
            .copied()
            .chain(self.automation_writers.keys().copied())
            .collect::<BTreeSet<_>>();
        let (timer_queued, expired) = {
            let Ok(mut runtime) = self.link_runtime.lock() else {
                return;
            };
            let timer_queued = runtime.poll_timers();
            let expired = attachments
                .into_iter()
                .filter(|attachment_id| !runtime.attachment_is_open(*attachment_id))
                .collect::<Vec<_>>();
            (timer_queued, expired)
        };
        self.apply_link_cleanup_events();
        if timer_queued != 0 {
            for writer in self
                .clients
                .values()
                .filter_map(|client| client.writer.as_ref())
            {
                writer.wake_link_outbound();
            }
            for (_, wake) in self.automation_writers.values() {
                wake.wake();
            }
        }
        self.cleanup_expired_link_attachments(expired);

        let events = std::iter::from_fn(crate::server::client_transport::try_take_stream_event)
            .take(256)
            .collect::<Vec<_>>();
        let mut wake = {
            let Ok(mut runtime) = self.link_runtime.lock() else {
                return;
            };
            let Ok(lineage) = runtime.server_instance_id() else {
                return;
            };
            let mut wake = Vec::new();
            for event in events {
                // Credit can make deferred graphics writable without queueing a stream reply.
                wake.push(event.client_id);
                self.port_relay.handle(&mut runtime, lineage, event);
            }
            wake.extend(self.port_relay.reconcile(&mut runtime));
            wake
        };
        let actions = self.port_relay.poll_io();
        {
            let Ok(mut runtime) = self.link_runtime.lock() else {
                return;
            };
            wake.extend(self.port_relay.apply_io(&mut runtime, actions));
        }
        self.port_relay.finish_apply();
        wake.sort_unstable();
        wake.dedup();
        for client_id in wake {
            if let Some(writer) = self
                .clients
                .get(&client_id)
                .and_then(|client| client.writer.as_ref())
            {
                writer.wake_link_outbound();
            }
        }

        let owners = self
            .link_attachments
            .iter()
            .map(|(client, attachment)| (*attachment, *client))
            .collect::<HashMap<_, _>>();
        let foreground = self.foreground_client_id;
        let full_apps = self
            .clients
            .iter()
            .filter(|(_, client)| client.is_full_app_client())
            .map(|(id, _)| *id)
            .collect::<std::collections::HashSet<_>>();
        let (pastes, clipboard_text) = {
            let Ok(mut runtime) = self.link_runtime.lock() else {
                return;
            };
            let mut pastes = Vec::new();
            let mut clipboard_text = Vec::new();
            while let Some(completion) = runtime.take_server_clipboard_text() {
                let client_id = owners.get(&completion.attachment_id).copied();
                let valid = client_id.is_some_and(|client_id| {
                    foreground == Some(client_id)
                        && full_apps.contains(&client_id)
                        && runtime
                            .client_effect_target(completion.attachment_id)
                            .ok()
                            .flatten()
                            .is_some()
                });
                if let Some(client_id) = client_id.filter(|_| valid) {
                    clipboard_text.push((client_id, completion.text));
                }
            }
            while let Some(paste) = runtime.take_finalized_clipboard_paste() {
                let client_id = owners.get(&paste.attachment_id).copied();
                let valid = client_id.is_some_and(|client_id| {
                    foreground == Some(client_id)
                        && full_apps.contains(&client_id)
                        && runtime
                            .client_effect_target(paste.attachment_id)
                            .ok()
                            .flatten()
                            .is_some()
                });
                if valid {
                    match runtime.staged_object_export_path(&paste.receiver_object_id) {
                        Ok(source) => {
                            match crate::server::clipboard_image::materialize(
                                client_id.unwrap_or_default(),
                                &source,
                                &paste.media_type,
                            ) {
                                Ok(staged) => {
                                    runtime.delete_staged_object(&paste.receiver_object_id);
                                    pastes.push((client_id.unwrap_or_default(), staged));
                                }
                                Err(err) => {
                                    warn!(client_id, err = %err, "failed to materialize client clipboard image");
                                    runtime.delete_staged_object(&paste.receiver_object_id);
                                }
                            }
                        }
                        Err(_) => runtime.delete_staged_object(&paste.receiver_object_id),
                    }
                } else {
                    runtime.delete_staged_object(&paste.receiver_object_id);
                }
            }
            (pastes, clipboard_text)
        };
        for (client_id, text) in clipboard_text {
            let _ = self.with_shared_app_state(client_id, |this| {
                this.app.paste_into_active_text_input(&text);
            });
        }
        for (client_id, staged) in pastes {
            if let Some(client) = self.clients.get_mut(&client_id) {
                while client.staged_clipboard_files.len() >= MAX_STAGED_CLIPBOARD_FILES_PER_CLIENT {
                    let expired = client.staged_clipboard_files.remove(0);
                    let _ = std::fs::remove_file(expired.path);
                }
                client.staged_clipboard_files.push(StagedClipboardFile {
                    path: staged.path,
                    expires_at: Instant::now() + STAGED_CLIPBOARD_FILE_MAX_AGE,
                });
                self.paste_client_clipboard_image_path(client_id, staged.paste_text);
            } else {
                let _ = std::fs::remove_file(staged.path);
            }
        }
    }

    fn cleanup_expired_staged_clipboard_files(&mut self) {
        let now = Instant::now();
        for client in self.clients.values_mut() {
            client.staged_clipboard_files.retain(|file| {
                let keep = now < file.expires_at;
                if !keep {
                    let _ = std::fs::remove_file(&file.path);
                }
                keep
            });
        }
    }

    pub(crate) fn link_live_handoff(
        &mut self,
        params: crate::api::schema::ServerLiveHandoffParams,
    ) -> io::Result<()> {
        if let Err(error) = self.perform_live_handoff(params) {
            warn!(%error, "Axis Link live handoff failed");
            return Err(error);
        }
        self.request_shutdown(ShutdownCause::Handoff);
        Ok(())
    }

    /// Creates and starts the headless server.
    ///
    /// This:
    /// 1. Prepares the client socket path (cleans up stale sockets)
    /// 2. Binds the client socket listener
    /// 3. Returns the server ready to run
    pub fn new(app: app::App, config_diagnostics: &[String]) -> io::Result<Self> {
        Self::new_with_link_handoff(app, config_diagnostics, None)
    }

    fn new_with_link_handoff(
        mut app: app::App,
        config_diagnostics: &[String],
        link_handoff: Option<LinkHandoff>,
    ) -> io::Result<Self> {
        app.client_owned_control_plane = true;
        #[cfg(unix)]
        let update_handoff = link_handoff
            .as_ref()
            .and_then(|(_, _, _, _, update)| update.clone());
        let reconnect_session = crate::session::active_name()
            .unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.to_owned());
        let bootstrap_owned =
            crate::bootstrap::parse_owned_marker(&std::env::args().collect::<Vec<_>>())?;
        let link_runtime = if let Some((server, process, context, transfers, _)) = link_handoff {
            let runtime = crate::server::client_transport::new_shared_runtime_with_identity(
                reconnect_session.clone(),
                server,
                process,
            )?;
            runtime
                .lock()
                .map_err(|_| io::Error::other("Axis Link runtime lock poisoned"))?
                .install_transferable_reconnect_nonces(&transfers, &server, &context)
                .map_err(|error| io::Error::other(format!("{error:?}")))?;
            runtime
        } else {
            crate::server::client_transport::new_shared_runtime(reconnect_session.clone())?
        };
        let (verified_link_snapshots, link_generations) =
            crate::server::client_transport::seed_runtime(
                &link_runtime,
                &app.state,
                &app.terminal_runtimes,
                &reconnect_session,
                &reconnect_session,
            )?;
        let server_lineage = link_runtime
            .lock()
            .map_err(|_| io::Error::other("Axis Link runtime lock poisoned"))?
            .server_instance_id()
            .map_err(|error| io::Error::other(format!("{error:?}")))?;
        crate::server::link_runtime_state::replace_port_mappings(
            server_lineage,
            Default::default(),
        );
        #[cfg(unix)]
        let update_coordinator = {
            let update_root = crate::session::data_dir_for(
                (reconnect_session != crate::session::DEFAULT_SESSION_NAME)
                    .then_some(reconnect_session.as_str()),
            )
            .join("axis-link-update");
            let mut coordinator = crate::server::update::UpdateCoordinator::open(&update_root)
                .map_err(io::Error::other)?;
            use crate::server::update::UpdateRecoveryAction;
            let recovery = coordinator.recovery_action().map_err(io::Error::other)?;
            if bootstrap_owned.is_some() && recovery != UpdateRecoveryAction::CommitPointerNew {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "bootstrap ownership marker has no matching committed transaction",
                ));
            }
            match recovery {
                UpdateRecoveryAction::None
                | UpdateRecoveryAction::FinishOwned
                | UpdateRecoveryAction::FinishFailed => {}
                UpdateRecoveryAction::ResumePrepare | UpdateRecoveryAction::ResumeVerify => {
                    let transaction_id = coordinator
                        .status()
                        .active
                        .ok_or_else(|| io::Error::other("recovery transaction missing"))?
                        .transaction_id;
                    coordinator
                        .fail(&transaction_id)
                        .map_err(io::Error::other)?;
                }
                UpdateRecoveryAction::ResumeReady => {
                    let active = coordinator
                        .status()
                        .active
                        .ok_or_else(|| io::Error::other("recovery transaction missing"))?;
                    let exact_handoff = update_handoff.as_ref().is_some_and(|expected| {
                        active.transaction_id == expected.transaction_id
                            && active.staged_object_id == expected.staged_object_id
                            && active.ownership_epoch == expected.ownership_epoch
                    });
                    if !exact_handoff {
                        coordinator
                            .fail(&active.transaction_id)
                            .map_err(io::Error::other)?;
                    }
                }
                UpdateRecoveryAction::CommitPointerNew => {
                    let active = coordinator
                        .status()
                        .active
                        .ok_or_else(|| io::Error::other("recovery transaction missing"))?;
                    if let Some(marker) = bootstrap_owned.as_ref() {
                        if coordinator
                            .validate_running_bootstrap_candidate(
                                &marker.transaction_id,
                                marker.ownership_epoch,
                            )
                            .is_err()
                        {
                            return Err(io::Error::new(
                                io::ErrorKind::PermissionDenied,
                                "bootstrap ownership context does not match durable activation",
                            ));
                        }
                        // Bootstrap ownership is finalized only after the endpoint and canonical
                        // runtime are fully constructed below.
                    } else {
                        let expected = update_handoff.as_ref().ok_or_else(|| {
                            io::Error::other(
                                "committed update requires exact handoff or bootstrap ownership context",
                            )
                        })?;
                        if active.transaction_id != expected.transaction_id
                            || active.staged_object_id != expected.staged_object_id
                            || active.ownership_epoch != expected.ownership_epoch
                            || coordinator
                                .staged_artifact(
                                    &expected.owner_attachment_id,
                                    &expected.staged_object_id,
                                )
                                .map_err(io::Error::other)?
                                .is_none()
                        {
                            return Err(io::Error::other(
                                "update handoff context does not match durable transaction",
                            ));
                        }
                    }
                }
                UpdateRecoveryAction::CommitPointerOld | UpdateRecoveryAction::ResumeRollback => {
                    coordinator
                        .recover_failed_startup()
                        .map_err(io::Error::other)?;
                }
            }
            Some(coordinator)
        };
        #[cfg(windows)]
        if bootstrap_owned.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "offline bootstrap ownership is unsupported on Windows",
            ));
        }
        #[cfg(windows)]
        let update_coordinator = {
            let mut coordinator = crate::server::update::UpdateCoordinator::open(
                crate::session::data_dir_for(
                    (reconnect_session != crate::session::DEFAULT_SESSION_NAME)
                        .then_some(reconnect_session.as_str()),
                )
                .join("axis-link-update"),
            )
            .map_err(io::Error::other)?;
            use crate::server::update::UpdateRecoveryAction;
            match coordinator.recovery_action().map_err(io::Error::other)? {
                UpdateRecoveryAction::None
                | UpdateRecoveryAction::FinishOwned
                | UpdateRecoveryAction::FinishFailed => {}
                UpdateRecoveryAction::ResumePrepare
                | UpdateRecoveryAction::ResumeVerify
                | UpdateRecoveryAction::ResumeReady => {
                    let transaction_id = coordinator
                        .status()
                        .active
                        .ok_or_else(|| io::Error::other("recovery transaction missing"))?
                        .transaction_id;
                    coordinator
                        .fail(&transaction_id)
                        .map_err(io::Error::other)?;
                }
                UpdateRecoveryAction::CommitPointerNew => {
                    let active = coordinator
                        .status()
                        .active
                        .ok_or_else(|| io::Error::other("recovery transaction missing"))?;
                    let installed = coordinator
                        .active_artifact()
                        .map_err(io::Error::other)?
                        .ok_or_else(|| io::Error::other("active release pointer missing"))?;
                    let current = std::fs::canonicalize(std::env::current_exe()?)?;
                    if current != std::fs::canonicalize(&installed.path)?
                        || installed.identity.object_id != active.staged_object_id
                    {
                        return Err(io::Error::other(
                            "running image is not the exact committed Windows release",
                        ));
                    }
                    coordinator
                        .finish_activation_owned(&active.transaction_id, true, true)
                        .map_err(io::Error::other)?;
                }
                UpdateRecoveryAction::CommitPointerOld | UpdateRecoveryAction::ResumeRollback => {
                    coordinator
                        .recover_failed_startup()
                        .map_err(io::Error::other)?;
                }
            }
            Some(coordinator)
        };
        #[cfg(not(any(unix, windows)))]
        let update_coordinator = None;
        // Validate all durable update/bootstrap authority before occupying the public endpoint.
        let listener = LocalEndpoint::bind()?;
        info!(path = %listener.path().display(), "Axis Link endpoint listening");
        #[cfg(unix)]
        listener.set_nonblocking_accept()?;
        #[cfg(any(unix, windows))]
        if let Some(coordinator) = update_coordinator.as_ref() {
            let verifier = coordinator.manifest_verifier().map_err(io::Error::other)?;
            link_runtime
                .lock()
                .map_err(|_| io::Error::other("Axis Link runtime lock poisoned"))?
                .install_update_manifest_verifier(verifier)
                .map_err(|error| io::Error::other(format!("{error:?}")))?;
        }
        let (operation_tx, operation_rx) = mpsc::channel(64);
        link_runtime
            .lock()
            .map_err(|_| io::Error::other("Axis Link runtime lock poisoned"))?
            .register_operation_service(
                crate::server::link_operations::HeadlessOperationService::new(operation_tx),
            );

        let should_quit = Arc::new(AtomicBool::new(false));

        // Channel for server events from client threads.
        let (server_event_tx, server_event_rx) = mpsc::channel(64);
        let handshakes_in_flight = Arc::new(AtomicUsize::new(0));
        #[cfg(windows)]
        spawn_windows_client_accept_thread(
            listener,
            link_runtime.clone(),
            should_quit.clone(),
            server_event_tx.clone(),
            handshakes_in_flight.clone(),
        );

        let server_keybindings = app_keybindings(&app);
        let (server_config_diagnostic, server_config_diagnostic_without_keybindings) =
            server_config_diagnostic_summaries(config_diagnostics);
        let mut server = Self {
            app,
            #[cfg(unix)]
            client_listener: listener,
            link_runtime,
            verified_link_snapshots,
            link_generations,
            link_attachments: HashMap::new(),
            automation_writers: HashMap::new(),
            reconnect_session,
            #[cfg(unix)]
            reconnect_plans: Vec::new(),
            clients: HashMap::new(),
            control_plane_discovery_jobs: HashMap::new(),
            control_plane_discovery_pending: std::collections::HashSet::new(),
            pending_control_plane_request: None,
            control_plane_catalog_client_id: None,
            #[cfg(unix)]
            next_client_id: 1,
            foreground_client_id: None,
            server_keybindings,
            server_config_diagnostic,
            server_config_diagnostic_without_keybindings,
            terminal_attach_owners: HashMap::new(),
            workspace_geometries: HashMap::new(),
            next_activity_stamp: 1,
            effective_size: (MIN_COLS, MIN_ROWS),
            shutting_down: false,
            shutdown_cause: None,
            handoff_in_progress: false,
            pending_link_stop_shutdown: false,
            pending_link_stop_response_ack: None,
            pending_update_activation: None,
            #[cfg(unix)]
            update_handoff_context: None,
            #[cfg(unix)]
            pending_handoff_repaint_nudge: false,
            should_quit,
            handshakes_in_flight,
            server_event_rx,
            server_event_tx,
            operation_rx,
            deferred_link_operations: Vec::new(),
            link_port_mappings: BTreeMap::new(),
            update_coordinator,
            port_relay: Default::default(),
        };
        server.publish_update_status()?;
        #[cfg(unix)]
        if let Some(marker) = bootstrap_owned.as_ref() {
            server
                .update_coordinator_mut()
                .ok_or_else(|| io::Error::other("bootstrap update coordinator unavailable"))?
                .finish_activation_owned(&marker.transaction_id, true, true)
                .map_err(io::Error::other)?;
            server.publish_update_status()?;
        }
        Ok(server)
    }

    /// Runs the headless server event loop until shutdown.
    ///
    /// This is the server's main loop — analogous to `App::run()` but without
    /// a real terminal. It:
    /// - Drains internal events (pane death, state changes)
    /// - Drains API requests (from the JSON socket)
    /// - Accepts new client connections
    /// - Reads client messages and routes input
    /// - Handles scheduled tasks (resize poll, animation, session save, etc.)
    /// - Renders virtually and streams frames to clients
    pub async fn run(&mut self) -> io::Result<()> {
        crate::logging::startup("server");

        let quit_notify = self.server_event_tx.clone();
        crate::platform::install_server_shutdown_handler(move |signal| {
            let _ = quit_notify.blocking_send(ServerEvent::ShutdownSignal(signal));
        })?;

        // No input_rx needed — server doesn't read stdin.
        // We use None for input_rx so the event loop doesn't try to read from stdin.
        self.app.input_rx = None;

        let mut needs_render = true;
        let mut needs_full_render = true;

        loop {
            crate::render_prof::event("loop.tick");
            crate::render_prof::flush_if_due();

            self.poll_link_stop_response_ack();
            self.poll_update_activation_response_ack();

            // If shutdown has been initiated, complete it and exit.
            if self.shutting_down {
                self.complete_shutdown()?;
                break;
            }

            // Check if we should start shutting down.
            if (self.app.state.should_quit || self.should_quit.load(Ordering::Acquire))
                && self.pending_link_stop_response_ack.is_none()
            {
                self.request_shutdown(ShutdownCause::Internal(InternalShutdownReason::AppState));
                continue;
            }

            // 1. Check render_dirty flag from PTY reader tasks.
            if self.app.render_dirty.load(Ordering::Acquire) {
                self.app.sync_terminal_output_activity();
                needs_render = true;
                crate::render_prof::event("render.request.pty_dirty");
            }

            // 2. Drain a bounded internal-event batch. API handlers perform an
            // exhaustive forwarding-aware drain before reading pane/runtime state.
            if self.drain_internal_events_with_forwarding() {
                needs_render = true;
                needs_full_render = true;
                crate::render_prof::event("full_render_cause.internal_events");
            }
            self.complete_deferred_link_operations();

            // 3. Drain API requests.
            if self.drain_api_requests_with_shutdown_check() {
                needs_render = true;
                needs_full_render = true;
                crate::render_prof::event("full_render_cause.api_requests");
            }

            self.app.sync_focus_events();
            self.app.sync_session_save_schedule();

            // 4. Accept new client connections.
            self.accept_client_connections()?;

            // 5. Drain server events from client threads.
            if self.drain_server_events() {
                needs_render = true;
                needs_full_render = true;
                crate::render_prof::event("full_render_cause.server_events");
            }
            self.poll_link_runtime();

            // 6. Handle scheduled tasks.
            let now = Instant::now();
            if self.handle_scheduled_tasks_headless(now, needs_render) {
                needs_render = true;
                needs_full_render = true;
                crate::render_prof::event("full_render_cause.scheduled_tasks");
            }

            if self.handle_deferred_requests_headless() {
                needs_render = true;
                needs_full_render = true;
            }

            if latest_app_client(&self.clients).is_some() && self.app.ensure_default_workspace() {
                self.adopt_server_workspace_for_unclaimed_clients();
                needs_render = true;
                needs_full_render = true;
                crate::render_prof::event("full_render_cause.default_workspace");
            }

            self.drain_client_config_reload_request();
            self.stream_host_mouse_capture_mode();

            self.app.sync_headless_animation_timer(now);

            // 7. Render virtually and stream frames.
            if needs_render && self.app.can_render_now(now) {
                crate::render_prof::event("render.attempt");
                let pty_dirty = self.app.render_dirty.swap(false, Ordering::AcqRel);
                if pty_dirty {
                    crate::render_prof::event("render.attempt.pty_dirty");
                }
                if needs_full_render {
                    crate::render_prof::event("retained_gate.needs_full_render");
                } else if !pty_dirty {
                    crate::render_prof::event("retained_gate.not_pty_dirty");
                }
                let _ = self.publish_link_runtime_state_if_changed();
                let rendered_retained =
                    pty_dirty && !needs_full_render && self.render_retained_pty_update_and_stream();
                if !rendered_retained {
                    crate::render_prof::event("full_render.invoke");
                    self.render_and_stream();
                }
                // Virtual rendering can establish the startup pane geometry/runtime facts that
                // the pre-render projection intentionally rejects. Reconcile those mutations now.
                let _ = self.publish_link_runtime_state_if_changed();
                self.app.last_render_at = Some(now);
                needs_render = false;
                needs_full_render = false;
                continue;
            }

            // 8. Wait for next event.
            let next_deadline = self
                .app
                .next_headless_loop_deadline_with_git_refresh(
                    now,
                    needs_render,
                    self.has_app_client(),
                )
                .into_iter()
                .chain(
                    self.clients
                        .values()
                        .filter_map(|client| client.surface.as_ref())
                        .filter_map(ClientSurfaceState::next_deadline),
                )
                .min()
                .map(|deadline| deadline.min(now + CLIENT_ACCEPT_POLL_INTERVAL))
                .or(Some(now + CLIENT_ACCEPT_POLL_INTERVAL));
            let event = {
                tokio::select! {
                    maybe_api = self.app.api_rx.recv() => match maybe_api {
                        Some(msg) => LoopEvent::Api(Box::new(msg)),
                        None => LoopEvent::Timer,
                    },
                    maybe_ev = self.app.event_rx.recv() => match maybe_ev {
                        Some(ev) => LoopEvent::Internal(ev),
                        None => LoopEvent::Timer,
                    },
                    maybe_server_ev = self.server_event_rx.recv() => match maybe_server_ev {
                        Some(ev) => LoopEvent::ServerEvent(ev),
                        None => LoopEvent::Timer,
                    },
                    maybe_operation = self.operation_rx.recv() => match maybe_operation {
                        Some(operation) => LoopEvent::Operation(Box::new(operation)),
                        None => LoopEvent::Timer,
                    },
                    _ = sleep_until_or_pending(next_deadline) => LoopEvent::Timer,
                    _ = self.app.render_notify.notified() => LoopEvent::RenderRequested,
                }
            };

            match event {
                LoopEvent::Timer => {
                    self.poll_link_runtime();
                    if self.app.poll_control_plane_jobs()
                        || self.poll_client_control_plane_discoveries()
                    {
                        needs_render = true;
                        needs_full_render = true;
                    }
                    self.poll_client_control_planes();
                }
                LoopEvent::Internal(ev) => {
                    if self.handle_internal_event_with_forwarding(ev) {
                        needs_render = true;
                        needs_full_render = true;
                    }
                }
                LoopEvent::Api(msg) => {
                    if self.handle_api_request_with_shutdown_check(*msg) {
                        needs_render = true;
                        needs_full_render = true;
                    }
                }
                LoopEvent::ServerEvent(ev) => {
                    if self.handle_server_event(ev) {
                        needs_render = true;
                        needs_full_render = true;
                    }
                }
                LoopEvent::Operation(operation) => {
                    self.handle_link_operation(*operation);
                    needs_render = true;
                    needs_full_render = true;
                }
                LoopEvent::RenderRequested => {
                    if self.app.render_dirty.load(Ordering::Acquire) {
                        needs_render = true;
                    }
                }
            }
        }

        // Save session on exit.
        if !self.app.no_session {
            self.app.save_session_now();
        }

        info!("headless server exiting");
        Ok(())
    }

    fn handle_deferred_requests_headless(&mut self) -> bool {
        let mut needs_render = false;

        if self.app.state.request_complete_onboarding {
            self.app.state.request_complete_onboarding = false;
            self.app.open_settings_from_onboarding();
            needs_render = true;
            crate::render_prof::event("full_render_cause.deferred_onboarding");
        }

        if self.app.state.request_new_workspace {
            self.app.state.request_new_workspace = false;
            let response = self.headless_workspace_create("headless.workspace.create", None, None);
            if let Err(error) = response {
                error!(
                    code = %error.code,
                    message = %error.message,
                    "failed to create workspace"
                );
            }
            needs_render = true;
            crate::render_prof::event("full_render_cause.deferred_new_workspace");
        }

        if self.app.state.request_new_tab {
            self.app.state.request_new_tab = false;
            let label = self.app.state.requested_new_tab_name.take();
            let response = self.headless_tab_create("headless.tab.create", label);
            if let Err(error) = response {
                error!(
                    code = %error.code,
                    message = %error.message,
                    "failed to create tab"
                );
            }
            needs_render = true;
            crate::render_prof::event("full_render_cause.deferred_new_tab");
        }

        if let Some(ws_idx) = self.app.state.request_new_linked_worktree.take() {
            self.app.open_new_linked_worktree_dialog(ws_idx);
            needs_render = true;
            crate::render_prof::event("full_render_cause.deferred_worktree_dialog");
        }

        if let Some(ws_idx) = self.app.state.request_open_existing_worktree.take() {
            self.app.open_existing_worktree_dialog(ws_idx);
            needs_render = true;
            crate::render_prof::event("full_render_cause.deferred_worktree_dialog");
        }

        if let Some(cwd) = self.app.state.request_new_workspace_cwd.take() {
            let response = self.headless_workspace_create(
                "headless.workspace.create_cwd",
                Some(cwd.display().to_string()),
                None,
            );
            if let Err(error) = response {
                error!(
                    code = %error.code,
                    message = %error.message,
                    "failed to create workspace at requested cwd"
                );
                self.app.state.mode = app::Mode::Navigate;
            }
            needs_render = true;
            crate::render_prof::event("full_render_cause.deferred_workspace_cwd");
        }

        if let Some(ws_idx) = self.app.state.request_remove_linked_worktree.take() {
            self.app.open_remove_linked_worktree_confirmation(ws_idx);
            needs_render = true;
            crate::render_prof::event("full_render_cause.deferred_worktree_dialog");
        }

        if self.app.state.request_submit_worktree_create {
            self.app.state.request_submit_worktree_create = false;
            self.app.submit_worktree_create_via_api();
            needs_render = true;
            crate::render_prof::event("full_render_cause.deferred_worktree_submit");
        }

        if self.app.state.request_submit_worktree_open {
            self.app.state.request_submit_worktree_open = false;
            self.app.submit_worktree_open_via_api();
            needs_render = true;
            crate::render_prof::event("full_render_cause.deferred_worktree_submit");
        }

        if self.app.state.request_submit_worktree_remove {
            self.app.state.request_submit_worktree_remove = false;
            self.app.submit_worktree_remove_via_api();
            needs_render = true;
            crate::render_prof::event("full_render_cause.deferred_worktree_submit");
        }

        if self.app.state.request_reload_config {
            self.app.state.request_reload_config = false;
            self.reload_server_config(true);
            needs_render = true;
            crate::render_prof::event("full_render_cause.config_reload");
        }

        needs_render
    }

    fn headless_workspace_create(
        &mut self,
        id: &'static str,
        cwd: Option<String>,
        label: Option<String>,
    ) -> Result<(), api::schema::ErrorBody> {
        self.dispatch_headless_runtime_mutation(
            id,
            api::schema::Method::WorkspaceCreate(api::schema::WorkspaceCreateParams {
                cwd,
                focus: true,
                label,
                env: Default::default(),
            }),
        )
    }

    fn headless_tab_create(
        &mut self,
        id: &'static str,
        label: Option<String>,
    ) -> Result<(), api::schema::ErrorBody> {
        self.dispatch_headless_runtime_mutation(
            id,
            api::schema::Method::TabCreate(api::schema::TabCreateParams {
                workspace_id: None,
                cwd: None,
                focus: true,
                label,
                env: Default::default(),
            }),
        )
    }

    fn dispatch_headless_runtime_mutation(
        &mut self,
        id: &'static str,
        method: api::schema::Method,
    ) -> Result<(), api::schema::ErrorBody> {
        let (respond_to, response_rx) = std::sync::mpsc::channel();
        self.handle_api_request_with_shutdown_check_inner(
            api::ApiRequestMessage {
                request: api::schema::Request {
                    id: id.to_string(),
                    method,
                },
                respond_to,
                response_written: None,
            },
            true,
        );
        match response_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(response) => serde_json::from_str::<api::schema::ErrorResponse>(&response)
                .map(|response| Err(response.error))
                .unwrap_or(Ok(())),
            Err(err) => Err(api::schema::ErrorBody {
                code: "internal_error".into(),
                message: format!("headless runtime mutation response failed: {err}"),
            }),
        }
    }

    fn allocate_activity_stamp(&mut self) -> u64 {
        let stamp = self.next_activity_stamp;
        self.next_activity_stamp = self.next_activity_stamp.saturating_add(1);
        stamp
    }

    fn app_state_active_workspace_id(&self) -> Option<String> {
        self.app
            .state
            .active
            .and_then(|idx| self.app.state.workspaces.get(idx))
            .map(|ws| ws.id.clone())
    }

    fn selected_workspace_id(&self) -> Option<String> {
        self.app
            .state
            .workspaces
            .get(self.app.state.selected)
            .map(|ws| ws.id.clone())
    }

    fn adopt_server_workspace_for_unclaimed_clients(&mut self) -> bool {
        let active_workspace_id = self.app_state_active_workspace_id();
        let selected_workspace_id = self.selected_workspace_id();
        let mut changed = false;
        for client in self.clients.values_mut() {
            if !client.is_full_app_client() {
                continue;
            }
            let Some(surface) = client.surface.as_mut() else {
                continue;
            };
            if surface.workspace_claimed {
                continue;
            }
            if surface.active_workspace_id != active_workspace_id
                || surface.selected_workspace_id != selected_workspace_id
                || surface.mode != self.app.state.mode
            {
                *surface = ClientSurfaceState::new(&self.app.state);
                client.request_full_redraw();
                changed = true;
            }
        }
        changed
    }

    fn pane_workspace_id(&self, pane_id: crate::layout::PaneId) -> Option<String> {
        self.app.state.workspaces.iter().find_map(|ws| {
            ws.tabs
                .iter()
                .any(|tab| tab.panes.contains_key(&pane_id))
                .then(|| ws.id.clone())
        })
    }

    fn latest_app_client_viewing_workspace(&self, workspace_id: &str) -> Option<u64> {
        self.clients
            .iter()
            .filter(|(_, client)| {
                client.is_full_app_client()
                    && client
                        .surface
                        .as_ref()
                        .and_then(ClientSurfaceState::active_workspace_id)
                        == Some(workspace_id)
            })
            .max_by_key(|(_, client)| client.last_activity)
            .map(|(&client_id, _)| client_id)
    }

    fn transfer_workspace_geometry_owner(&mut self, workspace_id: &str) -> bool {
        let Some(next_owner) = self.latest_app_client_viewing_workspace(workspace_id) else {
            return false;
        };
        self.resize_app_client_workspace_to_client(next_owner, false);
        true
    }

    fn transfer_workspace_geometry_owner_if_owned_by(
        &mut self,
        workspace_id: &str,
        client_id: u64,
    ) -> bool {
        if self
            .workspace_geometries
            .get(workspace_id)
            .is_none_or(|geometry| geometry.owner_client_id != client_id)
        {
            return false;
        }
        self.transfer_workspace_geometry_owner(workspace_id)
    }

    fn notify_workspace_geometry_owner_disconnect(&mut self, client_id: u64) {
        let workspace_ids = self
            .workspace_geometries
            .iter()
            .filter(|(_, geometry)| geometry.owner_client_id == client_id)
            .map(|(workspace_id, _)| workspace_id.clone())
            .collect::<Vec<_>>();
        for workspace_id in workspace_ids {
            if !self.transfer_workspace_geometry_owner(&workspace_id) {
                self.workspace_geometries.remove(&workspace_id);
            }
        }
    }

    fn active_or_last_workspace_geometry(&self) -> Option<WorkspaceClientGeometry> {
        self.app_state_active_workspace_id()
            .and_then(|workspace_id| self.workspace_geometries.get(&workspace_id).copied())
            .or_else(|| self.workspace_geometries.values().next().copied())
    }

    fn with_shared_app_state<R>(
        &mut self,
        client_id: u64,
        f: impl FnOnce(&mut Self) -> R,
    ) -> Option<R> {
        if !self
            .clients
            .get(&client_id)
            .is_some_and(ClientConnection::has_app_surface)
        {
            return None;
        }
        let needs_surface_init = self.clients.get(&client_id).is_some_and(|client| {
            client.surface.as_ref().is_none_or(|surface| {
                !surface.workspace_claimed
                    && surface.active_workspace_id.is_none()
                    && surface.selected_workspace_id.is_none()
                    && surface.mode == crate::app::Mode::Navigate
            })
        });
        if needs_surface_init {
            let surface = ClientSurfaceState::new(&self.app.state);
            if let Some(client) = self.clients.get_mut(&client_id) {
                client.surface = Some(surface);
            }
        }
        let mut surface = {
            let client = self.clients.get_mut(&client_id)?;
            client
                .surface
                .take()
                .unwrap_or_else(|| ClientSurfaceState::new(&self.app.state))
        };
        surface.swap_with_app(&mut self.app);
        let result = f(self);
        surface.swap_with_app(&mut self.app);
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.surface = Some(surface);
        }
        Some(result)
    }

    fn sync_client_host_state(&mut self, client_id: Option<u64>) {
        let Some(client_id) = client_id else {
            self.effective_size = self
                .active_or_last_workspace_geometry()
                .map(|geometry| geometry.terminal_size)
                .unwrap_or((MIN_COLS, MIN_ROWS));
            self.app.state.outer_terminal_focus = None;
            let server_keybindings = self.server_keybindings.clone();
            apply_keybindings(&mut self.app, &server_keybindings);
            self.sync_visible_server_config_diagnostic(false);
            return;
        };
        let needs_surface_init = self
            .clients
            .get(&client_id)
            .is_some_and(|client| client.is_full_app_client() && client.surface.is_none());
        if needs_surface_init {
            let surface = ClientSurfaceState::new(&self.app.state);
            if let Some(client) = self.clients.get_mut(&client_id) {
                client.surface = Some(surface);
            }
        }
        let Some(client) = self.clients.get(&client_id) else {
            self.sync_client_host_state(None);
            return;
        };

        let terminal_size = client.terminal_size;
        let outer_terminal_focus = client.outer_terminal_focus;
        let host_terminal_theme = client.host_terminal_theme;
        let host_terminal_appearance = client.host_terminal_appearance;
        let host_terminal_appearance_explicit = client.host_terminal_appearance_explicit;
        let uses_local_keybindings = client.keybindings.is_some();
        let keybindings = client
            .keybindings
            .as_deref()
            .unwrap_or(&self.server_keybindings)
            .clone();

        self.effective_size = terminal_size;
        self.app.state.outer_terminal_focus = outer_terminal_focus;
        apply_keybindings(&mut self.app, &keybindings);
        self.sync_visible_server_config_diagnostic(uses_local_keybindings);
        if outer_terminal_focus == Some(true) {
            self.app.state.mark_active_tab_seen();
        }
        self.app.set_host_terminal_appearance_state(
            host_terminal_appearance,
            host_terminal_appearance_explicit,
        );
        self.app.set_host_terminal_theme(host_terminal_theme);
    }

    fn resize_app_client_workspace_to_client(
        &mut self,
        client_id: u64,
        start_pending_agent_resumes: bool,
    ) {
        let needs_surface_init = self
            .clients
            .get(&client_id)
            .is_some_and(|client| client.is_full_app_client() && client.surface.is_none());
        if needs_surface_init {
            let surface = ClientSurfaceState::new(&self.app.state);
            if let Some(client) = self.clients.get_mut(&client_id) {
                client.surface = Some(surface);
            }
        }
        let Some((terminal_size, cell_size, workspace_id)) =
            self.clients.get(&client_id).map(|client| {
                let workspace_id = client
                    .surface
                    .as_ref()
                    .and_then(ClientSurfaceState::active_workspace_id)
                    .map(str::to_owned);
                (client.terminal_size, client.cell_size, workspace_id)
            })
        else {
            if !start_pending_agent_resumes {
                self.app.pending_agent_resume_deadline = None;
            }
            return;
        };
        if let Some(workspace_id) = workspace_id {
            self.workspace_geometries.insert(
                workspace_id,
                WorkspaceClientGeometry {
                    owner_client_id: client_id,
                    terminal_size,
                    cell_size,
                },
            );
        }
        let _ = self.with_shared_app_state(client_id, |this| {
            this.sync_client_host_state(Some(client_id));
            let (cols, rows) = terminal_size;
            let area = Rect::new(0, 0, cols, rows);
            if this.app.state.kitty_graphics_enabled && cell_size.is_known() {
                crate::ui::compute_view_with_cell_size(
                    &mut this.app.state,
                    &this.app.terminal_runtimes,
                    area,
                    cell_size,
                );
            } else {
                crate::ui::compute_view_with_runtime_registry(
                    &mut this.app.state,
                    &this.app.terminal_runtimes,
                    area,
                );
            }
            for client in this.clients.values_mut() {
                client.request_full_redraw();
            }
            if !start_pending_agent_resumes {
                this.app.pending_agent_resume_deadline = None;
                return;
            }
            let now = Instant::now();
            this.app.sync_pending_agent_resume_deadline(now);
            if this
                .app
                .start_pending_agent_resumes(this.app.pending_agent_resume_due(now))
            {
                for client in this.clients.values_mut() {
                    client.request_full_redraw();
                }
            }
        });
        self.sync_foreground_client_state();
    }

    fn resize_shared_runtime_to_effective_size(&mut self) {
        self.resize_shared_runtime_to_effective_size_with_pending_agent_resumes(true);
    }

    fn resize_shared_runtime_to_effective_size_before_input(&mut self) {
        self.resize_shared_runtime_to_effective_size_with_pending_agent_resumes(false);
    }

    fn resize_shared_runtime_to_effective_size_with_pending_agent_resumes(
        &mut self,
        start_pending_agent_resumes: bool,
    ) {
        let Some(client_id) = self.foreground_client_id else {
            return;
        };
        self.resize_app_client_workspace_to_client(client_id, start_pending_agent_resumes);
    }

    fn sync_foreground_client_state(&mut self) {
        if self
            .foreground_client_id
            .is_some_and(|client_id| !self.clients.contains_key(&client_id))
        {
            self.foreground_client_id = None;
        }
        self.sync_client_host_state(self.foreground_client_id);
    }

    #[cfg(unix)]
    fn perform_update_activation(
        &mut self,
        transaction_id: &str,
        owner_attachment_id: [u8; 16],
    ) -> io::Result<()> {
        let transaction = self
            .update_coordinator()
            .and_then(|coordinator| coordinator.status().active)
            .filter(|transaction| transaction.transaction_id == transaction_id)
            .ok_or_else(|| io::Error::other("update transaction is no longer current"))?;
        let destination_lineage = self
            .link_runtime
            .lock()
            .map_err(|_| io::Error::other("Axis Link runtime lock poisoned"))?
            .server_instance_id()
            .map_err(|error| io::Error::other(format!("{error:?}")))?;
        self.prepare_clients_for_handoff(
            destination_lineage.to_vec(),
            format!("update:{transaction_id}"),
        )?;
        self.disconnect_all_clients_for_handoff();
        let remaining = match self
            .link_snapshot(crate::protocol::axis_link_v1::generated::Domain::PeerCatalog)
        {
            Ok(snapshot) => match snapshot.value {
                Some(crate::protocol::axis_link_v1::generated::snapshot::Value::PeerCatalog(
                    value,
                )) => value.peers.into_iter().any(|peer| {
                    transaction
                        .participant_attachment_ids
                        .contains(&peer.attachment_id)
                }),
                _ => true,
            },
            Err(_) => true,
        };
        if remaining {
            return Err(io::Error::other(
                "frozen update participants did not quiesce",
            ));
        }
        self.update_coordinator_mut()
            .ok_or_else(|| io::Error::other("update coordinator unavailable"))?
            .mark_activation_ready(transaction_id)
            .map_err(io::Error::other)?;
        self.publish_update_status()?;
        self.update_handoff_context = Some(crate::server::handoff::UpdateHandoffContext {
            transaction_id: transaction_id.to_owned(),
            staged_object_id: transaction.staged_object_id,
            owner_attachment_id: owner_attachment_id.to_vec(),
            ownership_epoch: transaction.ownership_epoch,
        });
        self.perform_live_handoff(crate::api::schema::ServerLiveHandoffParams {
            expected_version: transaction
                .signed_manifest
                .as_ref()
                .and_then(|signed| {
                    <crate::protocol::axis_link_v1::generated::UpdateManifest as prost::Message>::decode(
                        signed.manifest_protobuf.as_slice(),
                    )
                    .ok()
                })
                .map(|manifest| manifest.version),
            expected_protocol: Some(
                crate::protocol::axis_link_v1::generated::PROTOCOL_MAJOR,
            ),
        })
    }

    #[cfg(windows)]
    fn perform_update_activation(
        &mut self,
        _transaction_id: &str,
        _owner_attachment_id: [u8; 16],
    ) -> io::Result<()> {
        Err(io::Error::other(
            "transactional Windows update activation is disabled",
        ))
    }

    #[cfg(not(any(unix, windows)))]
    fn perform_update_activation(
        &mut self,
        _transaction_id: &str,
        _owner_attachment_id: [u8; 16],
    ) -> io::Result<()> {
        Err(io::Error::other(
            "transactional update activation is unsupported",
        ))
    }

    #[cfg(unix)]
    fn perform_live_handoff(
        &mut self,
        params: crate::api::schema::ServerLiveHandoffParams,
    ) -> io::Result<()> {
        crate::platform::validate_live_handoff_safety(self.app.terminal_runtimes.len() != 0)?;
        info!("starting live handoff");
        let socket_path = crate::server::handoff::handoff_socket_path();
        let token = new_handoff_token()?;
        let replacement_process_epoch = crate::protocol::axis_link_v1::new_identity()?;
        let listener = match crate::server::handoff::bind_listener(&socket_path) {
            Ok(listener) => listener,
            Err(err) => {
                self.handoff_in_progress = false;
                return Err(err);
            }
        };

        let mut pane_by_terminal = HashMap::new();
        for ws in &self.app.state.workspaces {
            for tab in &ws.tabs {
                for (pane_id, pane) in &tab.panes {
                    pane_by_terminal.insert(pane.attached_terminal_id.clone(), pane_id.raw());
                }
            }
        }
        if pane_by_terminal.len() > crate::server::handoff::MAX_FDS_PER_HANDOFF {
            let _ = std::fs::remove_file(&socket_path);
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "live handoff supports at most {} panes in one update; close panes or restart axis normally",
                    crate::server::handoff::MAX_FDS_PER_HANDOFF
                ),
            ));
        }

        self.handoff_in_progress = true;
        let destination_lineage = self
            .link_runtime
            .lock()
            .map_err(|_| io::Error::other("Axis Link runtime lock poisoned"))?
            .server_instance_id()
            .map_err(|error| io::Error::other(format!("{error:?}")))?;
        let target_context_id = format!("handoff:{token}");
        if let Err(error) = self
            .prepare_clients_for_handoff(destination_lineage.to_vec(), target_context_id.clone())
        {
            self.rollback_handoff_before_commit(&socket_path, &[]);
            return Err(error);
        }
        self.disconnect_all_clients_for_handoff();
        let _ = reject_pending_client_connections(&self.client_listener);

        let mut paused_terminal_ids = Vec::new();
        for terminal_id in pane_by_terminal.keys() {
            if let Some(runtime) = self.app.terminal_runtimes.get(terminal_id) {
                if let Err(err) = runtime.pause_handoff_reader(Duration::from_secs(2)) {
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                    return Err(err);
                }
                paused_terminal_ids.push(terminal_id.clone());
            }
        }

        let snapshot = crate::persist::capture(
            &self.app.state.workspaces,
            &self.app.state.terminals,
            &self.app.terminal_runtimes,
            &self.app.state.session_root,
            self.app.state.active,
            self.app.state.selected,
            self.app.state.sidebar_width,
            self.app.state.sidebar_section_split,
            self.app.state.collapsed_space_keys.clone(),
        );

        let mut handoff_entries = Vec::new();
        for (terminal_id, runtime) in self.app.terminal_runtimes.iter() {
            let Some(pane_id) = pane_by_terminal.get(terminal_id).copied() else {
                continue;
            };
            let mut handoff_runtime = runtime.handoff_runtime_state(pane_id);
            let has_agent_session = self
                .app
                .state
                .terminals
                .get(terminal_id)
                .is_some_and(|terminal| terminal.persisted_agent_session.is_some());
            if !has_agent_session {
                handoff_runtime.initial_history_ansi = runtime.handoff_history_ansi();
            }
            handoff_entries.push((terminal_id.clone(), handoff_runtime));
        }

        let panes = handoff_entries
            .iter()
            .map(|(_, runtime)| runtime.clone())
            .collect();
        let link_transfers = self
            .reconnect_plans
            .drain(..)
            .filter_map(TransferableReconnectPlan::into_transfer)
            .map(|transfer| prost::Message::encode_to_vec(&transfer))
            .collect::<Vec<_>>();
        info!(
            transfer_count = link_transfers.len(),
            "Axis Link handoff reconnect transfers exported"
        );
        let mut manifest = crate::server::handoff::manifest_for(
            snapshot,
            self.app.state.host_terminal_theme,
            panes,
            destination_lineage,
            replacement_process_epoch,
            target_context_id,
            link_transfers,
            params.expected_protocol,
            params.expected_version,
        );
        if let Some(update) = self.update_handoff_context.clone() {
            manifest = crate::server::handoff::manifest_for_update(manifest, update)?;
        }
        let mut retained_update_executable = None;
        let mut expected_candidate_digest = None;
        let import_launch = if let Some(update) = manifest.update.as_ref() {
            let owner: [u8; 16] = update
                .owner_attachment_id
                .as_slice()
                .try_into()
                .map_err(|_| io::Error::other("invalid update owner attachment"))?;
            let coordinator = self
                .update_coordinator()
                .ok_or_else(|| io::Error::other("update coordinator unavailable"))?;
            let staged = coordinator
                .staged_artifact(&owner, &update.staged_object_id)
                .map_err(io::Error::other)?
                .ok_or_else(|| io::Error::other("staged update executable missing"))?;
            expected_candidate_digest = Some(staged.artifact_sha256);
            let (file, path) = coordinator
                .reopen_staged_executable(&owner, &update.staged_object_id)
                .map_err(io::Error::other)?;
            match crate::server::handoff::spawn_handoff_import_from_verified_path(
                file,
                &path,
                &socket_path,
                &token,
            ) {
                Ok((launch, file)) => {
                    retained_update_executable = Some(file);
                    launch
                }
                Err(err) => {
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                    return Err(err);
                }
            }
        } else {
            match crate::server::handoff::spawn_handoff_import(&socket_path, &token) {
                Ok(launch) => launch,
                Err(err) => {
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                    return Err(err);
                }
            }
        };
        if let Some(expected) = expected_candidate_digest.as_deref() {
            if let Err(error) = crate::server::handoff::verify_launched_executable_digest(
                import_launch.pid,
                expected,
            ) {
                crate::server::handoff::cleanup_failed_import(&import_launch);
                self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                return Err(error);
            }
        }
        info!(
            pid = import_launch.pid,
            owner = ?import_launch.owner,
            socket = %socket_path.display(),
            "launched managed handoff import server"
        );

        let mut fds = Vec::new();
        let duplicate_result = (|| {
            for (terminal_id, _) in &handoff_entries {
                let Some(runtime) = self.app.terminal_runtimes.get(terminal_id) else {
                    continue;
                };
                fds.push(runtime.duplicate_handoff_fd()?);
            }
            Ok::<(), io::Error>(())
        })();
        if let Err(err) = duplicate_result {
            for fd in fds {
                let _ = unsafe { libc::close(fd) };
            }
            crate::server::handoff::cleanup_failed_import(&import_launch);
            self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
            return Err(err);
        }

        let mut stream = match crate::server::handoff::accept_and_validate_on(
            listener,
            &socket_path,
            &token,
            &manifest,
        ) {
            Ok(stream) => stream,
            Err(err) => {
                for fd in fds {
                    let _ = unsafe { libc::close(fd) };
                }
                crate::server::handoff::cleanup_failed_import(&import_launch);
                self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                return Err(err);
            }
        };

        let send_result = crate::server::handoff::send_fds_and_wait_restored(&mut stream, &fds);
        for fd in fds {
            let _ = unsafe { libc::close(fd) };
        }
        if let Err(err) = send_result {
            crate::server::handoff::cleanup_failed_import(&import_launch);
            self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
            return Err(err);
        }

        let update_transaction_id = manifest
            .update
            .as_ref()
            .map(|update| update.transaction_id.clone());
        if update_transaction_id.is_none() {
            let _ = self.client_listener.remove_socket_if_owned();
        }
        // Every replacement opens the session coordinator during construction. Release the
        // lifetime lock only after all runtimes are frozen and restored, never while both servers
        // can mutate update state.
        drop(self.update_coordinator.take());
        if let Err(err) = crate::server::handoff::wait_ready(&mut stream) {
            crate::server::handoff::cleanup_failed_import(&import_launch);
            if let Some(transaction_id) = update_transaction_id.as_deref() {
                self.restore_update_before_commit_failure(transaction_id)?;
                self.restore_public_socket_after_failed_handoff()?;
                self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                return Err(io::Error::other(format!(
                    "update replacement server did not become ready: {err}"
                )));
            }
            self.reopen_update_coordinator()?;
            match self.wait_then_restore_public_sockets_after_failed_handoff() {
                Ok(()) => {
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                }
                Err(restore_err) => {
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                    return Err(io::Error::other(format!(
                        "handoff replacement server did not become ready: {err}; old server could not restore public sockets: {restore_err}"
                    )));
                }
            }
            return Err(io::Error::other(format!(
                "handoff replacement server did not become ready: {err}"
            )));
        }
        if let Some(transaction_id) = update_transaction_id.as_deref() {
            self.reopen_update_coordinator()?;
            let coordinator = self
                .update_coordinator_mut()
                .ok_or_else(|| io::Error::other("update coordinator unavailable at commit"))?;
            if let Err(error) = coordinator
                .commit(transaction_id)
                .and_then(|()| coordinator.commit_activation_pointer(transaction_id))
            {
                crate::server::handoff::cleanup_failed_import(&import_launch);
                drop(self.update_coordinator.take());
                wait_for_old_link_socket_to_close(Duration::from_secs(2))?;
                self.reopen_update_coordinator()?;
                self.update_coordinator_mut()
                    .ok_or_else(|| {
                        io::Error::other("update coordinator unavailable after commit failure")
                    })?
                    .recover_failed_startup()
                    .map_err(io::Error::other)?;
                self.restore_public_socket_after_failed_handoff()?;
                self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                return Err(io::Error::other(error));
            }
            if let Err(error) = self.publish_update_status() {
                crate::server::handoff::cleanup_failed_import(&import_launch);
                drop(self.update_coordinator.take());
                self.rollback_committed_update(transaction_id, &socket_path, &paused_terminal_ids)?;
                return Err(error);
            }
            let _ = self.client_listener.remove_socket_if_owned();
            drop(self.update_coordinator.take());
        }
        if let Err(err) = crate::server::handoff::report_committed(&mut stream) {
            crate::server::handoff::cleanup_failed_import(&import_launch);
            if let Some(transaction_id) = update_transaction_id.as_deref() {
                self.rollback_committed_update(transaction_id, &socket_path, &paused_terminal_ids)?;
                return Err(err);
            }
            self.reopen_update_coordinator()?;
            match self.wait_then_restore_public_sockets_after_failed_handoff() {
                Ok(()) => {
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                }
                Err(restore_err) => {
                    self.rollback_handoff_before_commit(&socket_path, &paused_terminal_ids);
                    return Err(io::Error::other(format!(
                        "handoff replacement server was ready, but commit failed: {err}; old server could not restore public sockets: {restore_err}"
                    )));
                }
            }
            return Err(err);
        }

        if let Some(transaction_id) = update_transaction_id.as_deref() {
            if let Err(error) = crate::server::handoff::wait_owned_result(&mut stream) {
                crate::server::handoff::cleanup_failed_import(&import_launch);
                self.rollback_committed_update(transaction_id, &socket_path, &paused_terminal_ids)?;
                return Err(io::Error::other(format!(
                    "update replacement did not prove ownership: {error}"
                )));
            }
        }
        for (terminal_id, runtime) in self.app.terminal_runtimes.drain_for_handoff() {
            if !pane_by_terminal.contains_key(&terminal_id) {
                continue;
            }
            debug!(terminal = %terminal_id, "preserving pane runtime for handoff");
            runtime.preserve_for_handoff();
        }
        if update_transaction_id.is_none() {
            crate::server::handoff::wait_owned_ack(&mut stream);
        }
        drop(retained_update_executable);

        self.app.no_session = true;
        info!("live handoff completed; old server exiting");
        Ok(())
    }

    #[cfg(not(unix))]
    fn perform_live_handoff(
        &mut self,
        _params: crate::api::schema::ServerLiveHandoffParams,
    ) -> io::Result<()> {
        Err(io::Error::other("live handoff is only supported on Unix"))
    }

    fn sync_visible_server_config_diagnostic(&mut self, uses_local_keybindings: bool) {
        let visible = if uses_local_keybindings {
            &self.server_config_diagnostic_without_keybindings
        } else {
            &self.server_config_diagnostic
        };
        if self.app.state.config_diagnostic == self.server_config_diagnostic
            || self.app.state.config_diagnostic == self.server_config_diagnostic_without_keybindings
        {
            self.app.state.config_diagnostic = visible.clone();
        }
    }

    #[cfg(unix)]
    fn reopen_update_coordinator(&mut self) -> io::Result<()> {
        if self.update_coordinator.is_none() {
            let root = crate::session::data_dir_for(
                (self.reconnect_session != crate::session::DEFAULT_SESSION_NAME)
                    .then_some(self.reconnect_session.as_str()),
            )
            .join("axis-link-update");
            self.update_coordinator = Some(
                crate::server::update::UpdateCoordinator::open(root).map_err(io::Error::other)?,
            );
        }
        Ok(())
    }

    #[cfg(unix)]
    fn restore_update_before_commit_failure(&mut self, transaction_id: &str) -> io::Result<()> {
        self.reopen_update_coordinator()?;
        let coordinator = self
            .update_coordinator_mut()
            .ok_or_else(|| io::Error::other("update coordinator unavailable during recovery"))?;
        let active = coordinator
            .status()
            .active
            .ok_or_else(|| io::Error::other("update recovery transaction missing"))?;
        if active.transaction_id != transaction_id {
            return Err(io::Error::other("update recovery transaction mismatch"));
        }
        coordinator.fail(transaction_id).map_err(io::Error::other)
    }

    #[cfg(unix)]
    fn rollback_committed_update(
        &mut self,
        transaction_id: &str,
        socket_path: &Path,
        paused_terminal_ids: &[crate::terminal::TerminalId],
    ) -> io::Result<()> {
        wait_for_old_link_socket_to_close(Duration::from_secs(2))?;
        let root = crate::session::data_dir_for(
            (self.reconnect_session != crate::session::DEFAULT_SESSION_NAME)
                .then_some(self.reconnect_session.as_str()),
        )
        .join("axis-link-update");
        let mut coordinator =
            crate::server::update::UpdateCoordinator::open(root).map_err(io::Error::other)?;
        let active = coordinator
            .status()
            .active
            .ok_or_else(|| io::Error::other("rollback transaction missing"))?;
        if active.transaction_id != transaction_id {
            return Err(io::Error::other("rollback transaction mismatch"));
        }
        coordinator
            .begin_pointer_rollback(transaction_id)
            .and_then(|()| coordinator.finish_pointer_rollback(transaction_id))
            .map_err(io::Error::other)?;
        self.update_coordinator = Some(coordinator);
        self.restore_public_socket_after_failed_handoff()?;
        self.rollback_handoff_before_commit(socket_path, paused_terminal_ids);
        self.publish_update_status()
    }

    #[cfg(unix)]
    fn restore_public_socket_after_failed_handoff(&mut self) -> io::Result<()> {
        let listener = LocalEndpoint::bind()?;
        listener.set_nonblocking_accept()?;
        self.client_listener = listener;
        Ok(())
    }

    #[cfg(unix)]
    fn wait_then_restore_public_sockets_after_failed_handoff(&mut self) -> io::Result<()> {
        let timeout = crate::server::handoff::COMMIT_TIMEOUT + Duration::from_secs(2);
        wait_for_old_link_socket_to_close(timeout)?;
        self.restore_public_socket_after_failed_handoff()
    }

    #[cfg(unix)]
    fn rollback_handoff_before_commit(
        &mut self,
        socket_path: &Path,
        paused_terminal_ids: &[crate::terminal::TerminalId],
    ) {
        for terminal_id in paused_terminal_ids {
            if let Some(runtime) = self.app.terminal_runtimes.get(terminal_id) {
                runtime.set_handoff_reader_paused(false);
            }
        }
        self.handoff_in_progress = false;
        self.reconnect_plans.clear();
        let _ = std::fs::remove_file(socket_path);
    }

    #[cfg(unix)]
    fn nudge_handoff_panes_on_first_client_attach(&mut self) {
        if !self.pending_handoff_repaint_nudge {
            return;
        }
        self.pending_handoff_repaint_nudge = false;
        self.app
            .terminal_runtimes
            .nudge_child_redraw_after_handoff();
    }

    #[cfg(not(unix))]
    fn nudge_handoff_panes_on_first_client_attach(&mut self) {}

    fn reload_server_config(&mut self, notify_success: bool) -> crate::config::ConfigReloadReport {
        let server_keybindings = self.server_keybindings.clone();
        apply_keybindings(&mut self.app, &server_keybindings);
        let report = self.app.apply_config_from_disk(notify_success);
        self.app.take_config_reloaded_from_disk();
        self.server_keybindings = app_keybindings(&self.app);
        let (server_config_diagnostic, server_config_diagnostic_without_keybindings) =
            server_config_diagnostic_summaries(&report.diagnostics);
        self.server_config_diagnostic = server_config_diagnostic;
        self.server_config_diagnostic_without_keybindings =
            server_config_diagnostic_without_keybindings;
        self.sync_foreground_client_state();
        report
    }

    fn workspace_client_outer_focus(&self, workspace_id: Option<&str>) -> Option<bool> {
        let client_id = workspace_id
            .and_then(|workspace_id| self.latest_app_client_viewing_workspace(workspace_id))
            .or(self.foreground_client_id)
            .or_else(|| latest_app_client(&self.clients))?;
        self.clients.get(&client_id)?.outer_terminal_focus
    }

    fn pane_is_in_workspace_active_tab(
        &self,
        ws_idx: usize,
        pane_id: crate::layout::PaneId,
    ) -> bool {
        self.app
            .state
            .workspaces
            .get(ws_idx)
            .and_then(|ws| {
                ws.find_tab_index_for_pane(pane_id)
                    .map(|tab_idx| (ws, tab_idx))
            })
            .is_some_and(|(ws, tab_idx)| ws.active_tab_index() == tab_idx)
    }

    fn active_tab_suppresses_notifications_for_workspace(
        &self,
        workspace_id: Option<&str>,
        is_active_tab: bool,
    ) -> bool {
        crate::app::actions::active_tab_suppresses_notifications(
            is_active_tab,
            self.workspace_client_outer_focus(workspace_id),
        )
    }

    fn promote_client_to_foreground(&mut self, client_id: u64) -> bool {
        let stamp = self.allocate_activity_stamp();
        let Some(client) = self.clients.get_mut(&client_id) else {
            return false;
        };
        client.last_activity = stamp;

        let changed = self.foreground_client_id != Some(client_id);
        self.foreground_client_id = Some(client_id);
        self.sync_foreground_client_state();
        self.stream_host_prefix_input_source();
        // A promoted client can immediately request a host effect from its first input batch.
        // Publish its attachment ownership before that batch is routed.
        let _ = self.publish_link_runtime_state_if_changed();
        changed
    }

    fn promote_latest_remaining_client(&mut self) -> bool {
        let next_foreground = latest_app_client(&self.clients);
        let changed = next_foreground != self.foreground_client_id;
        self.foreground_client_id = next_foreground;
        self.sync_foreground_client_state();
        self.stream_host_prefix_input_source();
        let _ = self.publish_link_runtime_state_if_changed();
        changed
    }

    fn app_client_count(&self) -> usize {
        self.clients
            .values()
            .filter(|client| client.is_full_app_client() && client.writer.is_some())
            .count()
    }

    fn has_app_client(&self) -> bool {
        self.app_client_count() > 0
    }

    fn remove_client(&mut self, client_id: u64) -> bool {
        let was_foreground = self.foreground_client_id == Some(client_id);
        self.send_client_graphics_cleanup(client_id);
        self.control_plane_discovery_pending.remove(&client_id);
        self.control_plane_discovery_jobs.remove(&client_id);
        if self.control_plane_catalog_client_id == Some(client_id) {
            self.control_plane_catalog_client_id = None;
            self.app.apply_control_plane_catalog(Default::default());
            self.app.state.control_plane.next_client_poll = Some(Instant::now());
        }
        if self
            .pending_control_plane_request
            .is_some_and(|pending| pending.client_id == client_id)
        {
            self.pending_control_plane_request = None;
            let state = &mut self.app.state.control_plane;
            state.queued_client_operation = None;
            state.loading = false;
            state.error = Some("control-plane client disconnected".into());
        }
        if self.control_plane_discovery_jobs.is_empty()
            && self.pending_control_plane_request.is_none()
        {
            self.app.state.control_plane.loading = false;
        }
        let removed = self.clients.remove(&client_id);
        if let Some(removed) = removed {
            if removed.is_full_app_client() {
                let workspace_id = removed
                    .surface
                    .as_ref()
                    .and_then(ClientSurfaceState::active_workspace_id)
                    .map(str::to_owned)
                    .or_else(|| self.app_state_active_workspace_id());
                if let Some(workspace_id) = workspace_id {
                    self.workspace_geometries.entry(workspace_id).or_insert(
                        WorkspaceClientGeometry {
                            owner_client_id: client_id,
                            terminal_size: removed.terminal_size,
                            cell_size: removed.cell_size,
                        },
                    );
                }
            }
            remove_staged_clipboard_files(removed.staged_clipboard_files);
            if let ClientConnectionMode::TerminalAttach { terminal_id } = removed.mode {
                self.terminal_attach_owners.remove(&terminal_id);
                if let Some(terminal_id) = self.terminal_id_by_string(&terminal_id) {
                    self.app
                        .state
                        .direct_attach_resize_locks
                        .remove(&terminal_id);
                }
            }
        }
        self.notify_workspace_geometry_owner_disconnect(client_id);
        if was_foreground {
            self.promote_latest_remaining_client()
        } else {
            false
        }
    }

    fn client_removal_needs_shared_resize(&self, client_id: u64) -> bool {
        if self.foreground_client_id == Some(client_id) {
            return true;
        }
        matches!(
            self.clients.get(&client_id).map(|client| &client.mode),
            Some(
                ClientConnectionMode::TerminalAttach { .. }
                    | ClientConnectionMode::TerminalObserve { .. }
            )
        ) && self.foreground_client_id.is_some()
    }

    fn remove_client_and_resize_if_needed(&mut self, client_id: u64) {
        let needs_shared_resize = self.client_removal_needs_shared_resize(client_id);
        let foreground_changed = self.remove_client(client_id);
        if needs_shared_resize || foreground_changed {
            self.resize_shared_runtime_to_effective_size();
        }
    }

    fn remove_link_client(&mut self, client_id: u64) {
        if let Some(attachment_id) = self.link_attachments.remove(&client_id) {
            self.port_relay.remove_attachment(attachment_id);
        }
        self.remove_client_and_resize_if_needed(client_id);
    }

    fn cleanup_expired_link_attachments(&mut self, expired: Vec<[u8; 16]>) {
        let expired = expired.into_iter().collect::<BTreeSet<_>>();
        if expired.is_empty() {
            return;
        }
        let client_ids = self
            .link_attachments
            .iter()
            .filter_map(|(client_id, attachment_id)| {
                expired.contains(attachment_id).then_some(*client_id)
            })
            .collect::<Vec<_>>();
        for client_id in client_ids {
            if let Some(writer) = self
                .clients
                .get(&client_id)
                .and_then(|client| client.writer.as_ref())
            {
                writer.stop_link_outbound();
            }
            self.remove_link_client(client_id);
        }
        for attachment_id in expired {
            if let Some((_, wake)) = self.automation_writers.remove(&attachment_id) {
                wake.stop();
                self.port_relay.remove_attachment(attachment_id);
            }
        }
    }

    fn send_client_graphics_cleanup(&mut self, client_id: u64) {
        let Some(client) = self.clients.get_mut(&client_id) else {
            return;
        };
        let cleanup = crate::kitty_graphics::collect_link_graphics_cleanup(&client.graphics_cache);
        client.pending_graphics = Some(cleanup.clone());
        let Some(writer) = client.writer.as_ref().cloned() else {
            return;
        };
        let Some(frame) = client.render_state.last_frame().cloned() else {
            client.request_full_redraw();
            client.render_pending = true;
            return;
        };
        let Some(prepared) = client.render_state.prepare_full_frame(frame) else {
            client.render_pending = true;
            return;
        };
        let Some(presentation) = client
            .render_state
            .axis_link_presentation(&prepared, Vec::new())
        else {
            client.render_pending = true;
            return;
        };
        let blobs = cleanup
            .blobs
            .iter()
            .cloned()
            .map(
                |blob| crate::protocol::axis_link_v1::runtime::GraphicsBlob {
                    purpose: blob.purpose,
                    bytes: blob.bytes,
                },
            )
            .collect();
        match writer.render.try_publish_graphics(blobs, presentation) {
            Ok(()) => {
                client.graphics_cache = cleanup.next_cache;
                client.pending_graphics = None;
                client.render_state.commit_sent_frame(prepared);
            }
            Err(_) => {
                client.pending_graphics = Some(cleanup);
                client.render_pending = true;
            }
        }
    }

    fn send_all_clients_graphics_cleanup(&mut self) {
        let client_ids = self.clients.keys().copied().collect::<Vec<_>>();
        for client_id in client_ids {
            self.send_client_graphics_cleanup(client_id);
        }
    }

    fn update_client_host_theme_from_events(
        &mut self,
        client_id: u64,
        events: &[crate::raw_input::RawInputEvent],
    ) -> bool {
        let Some(client) = self.clients.get_mut(&client_id) else {
            return false;
        };

        if !client.update_host_theme_from_events(events) {
            return false;
        }

        if self.foreground_client_id == Some(client_id) {
            let mut changed = self.app.set_host_terminal_appearance_state(
                client.host_terminal_appearance,
                client.host_terminal_appearance_explicit,
            );
            changed |= self.app.set_host_terminal_theme(client.host_terminal_theme);
            if changed {
                self.resize_shared_runtime_to_effective_size_before_input();
            }
            changed
        } else {
            false
        }
    }

    fn update_client_outer_focus_from_events(
        &mut self,
        client_id: u64,
        events: &[crate::raw_input::RawInputEvent],
    ) {
        let Some(client) = self.clients.get_mut(&client_id) else {
            return;
        };
        let Some(next_focus) = client.update_outer_focus_from_events(events) else {
            return;
        };
        if self.foreground_client_id == Some(client_id) {
            self.app.state.outer_terminal_focus = Some(next_focus);
        }
    }

    /// Accepts pending client connections from the non-blocking listener.
    #[cfg(unix)]
    fn accept_client_connections(&mut self) -> io::Result<()> {
        if self.handoff_in_progress {
            return reject_pending_client_connections(&self.client_listener);
        }
        accept_pending_client_connections(
            &self.client_listener,
            &mut self.next_client_id,
            &self.link_runtime,
            &self.should_quit,
            &self.server_event_tx,
            &self.handshakes_in_flight,
        )
    }

    /// Windows named-pipe clients can block in connect unless the server has a
    /// pending blocking accept. The dedicated accept thread handles that path.
    #[cfg(windows)]
    fn accept_client_connections(&mut self) -> io::Result<()> {
        Ok(())
    }

    /// Drains server events from the dedicated channel.
    ///
    /// Returns true if any input was processed (requiring a re-render).
    fn drain_server_events(&mut self) -> bool {
        let mut changed = false;
        while let Ok(ev) = self.server_event_rx.try_recv() {
            changed |= self.handle_server_event(ev);
        }
        changed
    }

    fn terminal_id_by_string(&self, terminal_id: &str) -> Option<crate::terminal::TerminalId> {
        self.app
            .state
            .terminals
            .keys()
            .find(|id| id.to_string() == terminal_id)
            .cloned()
    }

    fn runtime_for_terminal_id_string(
        &self,
        terminal_id: &str,
    ) -> Option<&crate::terminal::TerminalRuntime> {
        let terminal_id = self.terminal_id_by_string(terminal_id)?;
        self.app.terminal_runtimes.get(&terminal_id)
    }

    fn resolve_terminal_target_id_string(&self, target: &str) -> Option<String> {
        if self.terminal_id_by_string(target).is_some() {
            return Some(target.to_owned());
        }
        self.app
            .resolve_terminal_target(target)
            .ok()
            .map(|resolved| resolved.terminal_id)
    }

    fn paste_client_clipboard_image_path(&mut self, client_id: u64, path: String) -> bool {
        if let Some(ClientConnection {
            mode: ClientConnectionMode::TerminalAttach { terminal_id },
            ..
        }) = self.clients.get(&client_id)
        {
            if let Some(runtime) = self.runtime_for_terminal_id_string(terminal_id) {
                let payload = paste_payload_for_runtime(runtime, &path);
                if let Err(err) = runtime.try_send_bytes(Bytes::from(payload)) {
                    warn!(client_id, terminal_id = %terminal_id, err = %err, "terminal attach clipboard image paste failed");
                }
            }
            return true;
        }

        let foreground_changed = self.promote_client_to_foreground(client_id);
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.request_semantic_redraw_after_input();
        }
        let routed_as_foreground = self.foreground_client_id == Some(client_id);
        let _ = self.with_shared_app_state(client_id, |this| {
            this.sync_client_host_state(Some(client_id));
            this.app.route_client_events(
                vec![crate::raw_input::RawInputEvent::Paste(path)],
                routed_as_foreground,
            );
        });
        if foreground_changed {
            self.resize_app_client_workspace_to_client(client_id, false);
        } else {
            self.sync_foreground_client_state();
        }
        true
    }

    fn resolve_terminal_session_target(
        &mut self,
        client_id: u64,
        target: &str,
        action: &str,
    ) -> Option<String> {
        if !self.client_is_pending_terminal_mode(client_id) {
            self.send_to_client(
                client_id,
                ServerOutput::ServerShutdown {
                    disposition: crate::protocol::ShutdownDisposition::Terminal,
                    reason: Some(
                        format!(
                            "terminal session {action} failed: connection is not pending terminal session"
                        ),
                    ),
                },
            );
            self.remove_client_and_resize_if_needed(client_id);
            return None;
        }

        let Some(terminal_id) = self.resolve_terminal_target_id_string(target) else {
            self.send_to_client(
                client_id,
                ServerOutput::ServerShutdown {
                    disposition: crate::protocol::ShutdownDisposition::Terminal,
                    reason: Some(format!(
                        "terminal session {action} failed: terminal target {target} not found"
                    )),
                },
            );
            self.remove_client_and_resize_if_needed(client_id);
            return None;
        };

        Some(terminal_id)
    }

    fn observe_terminal_client(&mut self, client_id: u64, target: String) -> bool {
        let Some((cols, rows, cell_size)) = self.clients.get(&client_id).map(|client| {
            (
                client.terminal_size.0,
                client.terminal_size.1,
                client.cell_size,
            )
        }) else {
            return false;
        };
        self.observe_terminal_client_with_dimensions(
            client_id,
            target,
            cols,
            rows,
            cell_size.width_px,
            cell_size.height_px,
        )
    }

    fn observe_terminal_client_with_dimensions(
        &mut self,
        client_id: u64,
        target: String,
        cols: u16,
        rows: u16,
        cell_width_px: u32,
        cell_height_px: u32,
    ) -> bool {
        if cols == 0 || rows == 0 {
            return false;
        }
        let Some(terminal_id) = self.resolve_terminal_session_target(client_id, &target, "observe")
        else {
            return false;
        };

        let stamp = self.allocate_activity_stamp();
        let Some(client) = self.clients.get_mut(&client_id) else {
            return false;
        };
        client.terminal_size = (cols, rows);
        client.cell_size = crate::kitty_graphics::HostCellSize {
            width_px: cell_width_px,
            height_px: cell_height_px,
        };
        let (cols, rows) = client.terminal_size;
        client.mode = ClientConnectionMode::TerminalObserve {
            terminal_id: terminal_id.clone(),
        };
        client.pending_terminal_attach = false;
        client.surface = None;
        client.render_state.reset_baseline();
        client.last_activity = stamp;
        let was_foreground = self.foreground_client_id == Some(client_id);
        if was_foreground {
            self.promote_latest_remaining_client();
        }

        info!(client_id, cols, rows, terminal_id = %terminal_id, "terminal observe client connected");
        true
    }

    fn control_terminal_client(&mut self, client_id: u64, target: String, takeover: bool) -> bool {
        let Some(terminal_id) = self.resolve_terminal_session_target(client_id, &target, "control")
        else {
            return false;
        };

        self.attach_terminal_client(client_id, terminal_id, takeover)
    }

    fn handle_terminal_attach_scroll(
        &mut self,
        client_id: u64,
        source: AttachScrollSource,
        direction: AttachScrollDirection,
        lines: u16,
        column: Option<u16>,
        row: Option<u16>,
        modifiers: u8,
    ) -> bool {
        let Some(ClientConnection {
            mode: ClientConnectionMode::TerminalAttach { terminal_id },
            ..
        }) = self.clients.get(&client_id)
        else {
            return false;
        };
        let Some(runtime) = self.runtime_for_terminal_id_string(terminal_id) else {
            return false;
        };

        if let Err(err) =
            apply_terminal_attach_scroll(runtime, source, direction, lines, column, row, modifiers)
        {
            warn!(client_id, terminal_id = %terminal_id, err = %err, "terminal attach scroll failed");
        }
        true
    }

    fn pane_effective_state(&self, pane_id: crate::layout::PaneId) -> crate::detect::AgentState {
        self.app
            .state
            .workspaces
            .iter()
            .find_map(|ws| {
                ws.tabs.iter().find_map(|tab| {
                    let pane = tab.panes.get(&pane_id)?;
                    self.app
                        .state
                        .terminals
                        .get(&pane.attached_terminal_id)
                        .map(|terminal| terminal.state)
                })
            })
            .unwrap_or(crate::detect::AgentState::Unknown)
    }

    fn pane_effective_agent_label(&self, pane_id: crate::layout::PaneId) -> Option<String> {
        self.app.state.workspaces.iter().find_map(|ws| {
            ws.tabs.iter().find_map(|tab| {
                let pane = tab.panes.get(&pane_id)?;
                self.app
                    .state
                    .terminals
                    .get(&pane.attached_terminal_id)
                    .and_then(|terminal| terminal.effective_agent_label())
                    .map(str::to_string)
            })
        })
    }

    fn forward_pane_state_update_notifications_to_clients(
        &mut self,
        update: &crate::app::actions::PaneStateUpdate,
    ) {
        if self.app.state.toast_config.delay_seconds != 0 {
            return;
        }

        let Some(ws) = self.app.state.workspaces.get(update.ws_idx) else {
            return;
        };
        let workspace_id = ws.id.clone();
        let is_active_tab = self.pane_is_in_workspace_active_tab(update.ws_idx, update.pane_id);
        let suppress_active_tab_notifications = self
            .active_tab_suppresses_notifications_for_workspace(Some(&workspace_id), is_active_tab);
        if self.app.state.sound.allows(update.known_agent) {
            if let Some(sound) =
                crate::app::actions::notification_sound_for_state_change_with_agent_labels(
                    suppress_active_tab_notifications,
                    update.previous_state,
                    update.state,
                    update.previous_agent_label.as_deref(),
                    update.agent_label.as_deref(),
                )
            {
                self.send_notify_to_workspace_owner(
                    &workspace_id,
                    protocol::NotifyKind::Sound,
                    sound_notify_message(sound),
                    None,
                );
            }
        }

        if !should_forward_toast_to_clients(self.app.state.toast_config.delivery) {
            return;
        }
        let Some(kind) = crate::app::actions::notification_toast_for_pane_state_update(
            suppress_active_tab_notifications,
            update,
        ) else {
            return;
        };
        let Some(ws) = self.app.state.workspaces.get(update.ws_idx) else {
            return;
        };
        let Some(agent_label) = update.agent_label.as_deref() else {
            return;
        };
        let event_text = match kind {
            crate::app::state::ToastKind::NeedsAttention => "needs attention",
            crate::app::state::ToastKind::Finished => "finished",
            crate::app::state::ToastKind::UpdateInstalled => "updated",
        };
        let workspace_label =
            ws.display_name_from(&self.app.state.terminals, &self.app.terminal_runtimes);
        let context = crate::app::actions::notification_context(
            ws,
            &workspace_label,
            update.ws_idx,
            update.pane_id,
        );
        self.send_notify_to_workspace_owner(
            &workspace_id,
            toast_notify_kind(self.app.state.toast_config.delivery)
                .expect("toast forwarding requires a client notification kind"),
            format!("{agent_label} {event_text}"),
            non_empty_body(&context),
        );
    }

    fn forward_agent_notification_delivery(
        &mut self,
        delivery: &crate::app::state::AgentNotificationDelivery,
    ) {
        if let Some(sound) = delivery.sound {
            self.send_notify_to_workspace_owner(
                &delivery.workspace_id,
                protocol::NotifyKind::Sound,
                sound_notify_message(sound),
                None,
            );
        }

        if should_forward_toast_to_clients(self.app.state.toast_config.delivery) {
            if let Some(toast) = &delivery.client_notification {
                self.send_notify_to_workspace_owner(
                    &delivery.workspace_id,
                    toast_notify_kind(self.app.state.toast_config.delivery)
                        .expect("toast forwarding requires a client notification kind"),
                    &toast.title,
                    non_empty_body(&toast.context),
                );
            }
        }
    }

    fn send_notify_to_foreground_client(
        &mut self,
        kind: protocol::NotifyKind,
        message: impl Into<String>,
        body: Option<String>,
    ) -> bool {
        self.send_to_current_owner(ServerOutput::Notify {
            kind,
            message: message.into(),
            body,
        })
    }

    fn send_flat_toast_to_foreground_client(
        &mut self,
        kind: protocol::NotifyKind,
        message: impl AsRef<str>,
    ) -> bool {
        let (title, body) = crate::terminal_notify::split_message(message.as_ref());
        self.send_notify_to_foreground_client(kind, title, body.map(str::to_string))
    }

    fn send_flat_toast_to_workspace_owner(
        &mut self,
        workspace_id: &str,
        kind: protocol::NotifyKind,
        message: impl AsRef<str>,
    ) -> bool {
        let (title, body) = crate::terminal_notify::split_message(message.as_ref());
        self.send_notify_to_workspace_owner(workspace_id, kind, title, body.map(str::to_string))
    }

    fn handle_notification_show_api(
        &mut self,
        id: String,
        params: api::schema::NotificationShowParams,
    ) -> String {
        use api::schema::{NotificationShowReason, ResponseResult};

        let Some(title) = sanitize_notification_text(&params.title, 80) else {
            return serde_json::to_string(&api::schema::ErrorResponse {
                id,
                error: api::schema::ErrorBody {
                    code: "invalid_params".into(),
                    message: "notification title is empty".into(),
                },
            })
            .unwrap_or_else(|_| "{}".to_string());
        };

        match self.app.state.toast_config.delivery {
            config::ToastDelivery::Off => {
                return serde_json::to_string(&api::schema::SuccessResponse {
                    id,
                    result: ResponseResult::NotificationShow {
                        shown: false,
                        reason: NotificationShowReason::Disabled,
                    },
                })
                .unwrap_or_else(|_| "{}".to_string());
            }
            config::ToastDelivery::Axis => {
                let sound = params.sound;
                let response = self.app.handle_api_request_after_internal_events_drained(
                    api::schema::Request {
                        id,
                        method: api::schema::Method::NotificationShow(params),
                    },
                );
                if notification_show_response_shown(&response) {
                    self.forward_api_notification_sound(sound);
                }
                return response;
            }
            config::ToastDelivery::Terminal | config::ToastDelivery::System => {}
        }

        let body = params
            .body
            .as_deref()
            .and_then(|body| sanitize_notification_text(body, 240));
        if self.app.api_notification_rate_limited(Instant::now()) {
            return serde_json::to_string(&api::schema::SuccessResponse {
                id,
                result: ResponseResult::NotificationShow {
                    shown: false,
                    reason: NotificationShowReason::RateLimited,
                },
            })
            .unwrap_or_else(|_| "{}".to_string());
        }
        let kind = toast_notify_kind(self.app.state.toast_config.delivery)
            .expect("terminal/system delivery has notify kind");
        let shown = self.send_notify_to_foreground_client(kind, title, body);
        if shown {
            self.app.mark_api_notification_shown(Instant::now());
            self.forward_api_notification_sound(params.sound);
        }
        let reason = if shown {
            NotificationShowReason::Shown
        } else {
            NotificationShowReason::NoForegroundClient
        };

        serde_json::to_string(&api::schema::SuccessResponse {
            id,
            result: ResponseResult::NotificationShow { shown, reason },
        })
        .unwrap_or_else(|_| "{}".to_string())
    }

    fn handle_client_window_title_api(&mut self, id: String, title: Option<String>) -> String {
        use api::schema::{ClientWindowTitleReason, ResponseResult};

        let title = match title {
            Some(title) => match sanitize_window_title_text(&title, 200) {
                Some(title) => Some(title),
                None => {
                    return serde_json::to_string(&api::schema::ErrorResponse {
                        id,
                        error: api::schema::ErrorBody {
                            code: "invalid_params".into(),
                            message: "window title is empty".into(),
                        },
                    })
                    .unwrap_or_else(|_| "{}".to_string());
                }
            },
            None => None,
        };
        let set_title = title.is_some();
        let changed = self.send_to_current_owner(ServerOutput::WindowTitle { title });
        let reason = match (changed, set_title) {
            (true, true) => ClientWindowTitleReason::Set,
            (true, false) => ClientWindowTitleReason::Cleared,
            (false, _) => ClientWindowTitleReason::NoForegroundClient,
        };
        serde_json::to_string(&api::schema::SuccessResponse {
            id,
            result: ResponseResult::ClientWindowTitle { changed, reason },
        })
        .unwrap_or_else(|_| "{}".to_string())
    }

    fn forward_api_notification_sound(&mut self, sound: api::schema::NotificationShowSound) {
        let Some(sound) = sound.to_sound() else {
            return;
        };
        self.send_notify_to_foreground_client(
            protocol::NotifyKind::Sound,
            sound_notify_message(sound),
            None,
        );
    }

    /// Handles a single internal event with forwarding logic for clipboard,
    /// sound, and toast notifications to connected clients.
    ///
    /// ALL internal events MUST be routed through this method to ensure
    /// clipboard/notify forwarding is never bypassed. Do not call
    /// `self.app.handle_internal_event()` directly for any internal event
    /// in the headless server — use this method instead.
    ///
    /// Returns true if the event changed visual state (requiring a re-render).
    fn handle_internal_event_with_forwarding(&mut self, ev: AppEvent) -> bool {
        match &ev {
            AppEvent::ClipboardWrite { content } => {
                // Clipboard writes are client-local side effects. Forward them only to
                // the foreground client instead of broadcasting to every attached client.
                let data = base64::engine::general_purpose::STANDARD.encode(content.as_slice());
                let client_id = self.foreground_full_app_client_id();
                if let Some(client_id) = client_id {
                    if self.send_to_client(client_id, ServerOutput::Clipboard { data }) {
                        self.app.show_clipboard_feedback();
                        self.move_copy_feedback_to_client(client_id);
                    }
                }
                true
            }
            AppEvent::PrefixInputSource { .. } => {
                // This host control is attachment-scoped: replay the current state to the new
                // foreground owner and restore only an old owner that previously received ASCII.
                self.stream_host_prefix_input_source();
                true
            }
            AppEvent::StateChanged { pane_id, agent, .. } => {
                // Capture toast before handling.
                let toast_before = self.app.state.toast.clone();
                let pane_id_val = *pane_id;
                let agent_val = *agent;

                // Find the previous effective state of this pane before the event
                // is processed. Notifications must follow effective state changes,
                // not raw fallback reports that may be masked by hook authority.
                let prev_state = self.pane_effective_state(pane_id_val);
                let prev_agent_label = self.pane_effective_agent_label(pane_id_val);
                let workspace_id = self.pane_workspace_id(pane_id_val);

                // Handle the state change (updates pane state, sets toast on AppState).
                // Headless mode disables local sound playback separately from the
                // sound policy so reloads can keep server-side notification policy live.
                self.sync_foreground_client_state();
                self.app.handle_internal_event(ev);

                // Forward sound notification to clients when server-side sound policy allows it.
                let is_active_tab = workspace_id
                    .as_deref()
                    .and_then(|workspace_id| {
                        self.app
                            .state
                            .workspaces
                            .iter()
                            .position(|ws| ws.id == workspace_id)
                    })
                    .is_some_and(|ws_idx| {
                        self.pane_is_in_workspace_active_tab(ws_idx, pane_id_val)
                    });

                let suppress_active_tab_notifications = self
                    .active_tab_suppresses_notifications_for_workspace(
                        workspace_id.as_deref(),
                        is_active_tab,
                    );

                let next_state = self.pane_effective_state(pane_id_val);
                let next_agent_label = self.pane_effective_agent_label(pane_id_val);

                if self.app.state.toast_config.delay_seconds == 0
                    && self.app.state.sound.allows(agent_val)
                {
                    if let Some(sound) =
                        crate::app::actions::notification_sound_for_state_change_with_agent_labels(
                            suppress_active_tab_notifications,
                            prev_state,
                            next_state,
                            prev_agent_label.as_deref(),
                            next_agent_label.as_deref(),
                        )
                    {
                        if let Some(workspace_id) = workspace_id.as_deref() {
                            self.send_notify_to_workspace_owner(
                                workspace_id,
                                protocol::NotifyKind::Sound,
                                sound_notify_message(sound),
                                None,
                            );
                        } else {
                            self.send_notify_to_foreground_client(
                                protocol::NotifyKind::Sound,
                                sound_notify_message(sound),
                                None,
                            );
                        }
                    }
                }

                let toast_msg = if self.app.state.toast_config.delay_seconds == 0
                    && should_forward_toast_to_clients(self.app.state.toast_config.delivery)
                {
                    if self.app.state.toast.is_some() && self.app.state.toast != toast_before {
                        self.app
                            .state
                            .toast
                            .as_ref()
                            .map(|toast| format!("{}: {}", toast.title, toast.context))
                    } else {
                        toast_message_from_state_change(
                            &self.app.state,
                            &self.app.terminal_runtimes,
                            pane_id_val,
                            suppress_active_tab_notifications,
                            prev_state,
                            next_state,
                            prev_agent_label.as_deref(),
                        )
                    }
                } else {
                    None
                };

                if let Some(msg) = toast_msg {
                    if let Some(workspace_id) = workspace_id.as_deref() {
                        self.send_flat_toast_to_workspace_owner(
                            workspace_id,
                            toast_notify_kind(self.app.state.toast_config.delivery)
                                .expect("toast forwarding requires a client notification kind"),
                            msg,
                        );
                    } else {
                        self.send_flat_toast_to_foreground_client(
                            toast_notify_kind(self.app.state.toast_config.delivery)
                                .expect("toast forwarding requires a client notification kind"),
                            msg,
                        );
                    }
                }
                if self.app.state.toast.is_some() && self.app.state.toast != toast_before {
                    self.mirror_global_toast_to_workspace_owner(workspace_id.as_deref());
                }

                true
            }
            AppEvent::HookStateReported {
                pane_id,
                agent_label,
                ..
            } => {
                // Hook reports can be stale or no-op after sequence rejection.
                // Forward only effective state changes observed after handling.
                let toast_before = self.app.state.toast.clone();
                let pane_id_val = *pane_id;
                let agent_val = crate::detect::parse_agent_label(agent_label);

                // Capture the previous effective state for this pane. Hook reports
                // are already folded into pane.state; raw hook transitions must not
                // produce a second notification path.
                let prev_state = self.pane_effective_state(pane_id_val);
                let prev_agent_label = self.pane_effective_agent_label(pane_id_val);
                let workspace_id = self.pane_workspace_id(pane_id_val);

                self.sync_foreground_client_state();
                self.app.handle_internal_event(ev);

                // Forward sound notification based on the effective transition when
                // server-side sound policy allows it.
                let is_active_tab = workspace_id
                    .as_deref()
                    .and_then(|workspace_id| {
                        self.app
                            .state
                            .workspaces
                            .iter()
                            .position(|ws| ws.id == workspace_id)
                    })
                    .is_some_and(|ws_idx| {
                        self.pane_is_in_workspace_active_tab(ws_idx, pane_id_val)
                    });

                let suppress_active_tab_notifications = self
                    .active_tab_suppresses_notifications_for_workspace(
                        workspace_id.as_deref(),
                        is_active_tab,
                    );

                let next_state = self.pane_effective_state(pane_id_val);
                let next_agent_label = self.pane_effective_agent_label(pane_id_val);

                if self.app.state.toast_config.delay_seconds == 0
                    && self.app.state.sound.allows(agent_val)
                {
                    if let Some(sound) =
                        crate::app::actions::notification_sound_for_state_change_with_agent_labels(
                            suppress_active_tab_notifications,
                            prev_state,
                            next_state,
                            prev_agent_label.as_deref(),
                            next_agent_label.as_deref(),
                        )
                    {
                        if let Some(workspace_id) = workspace_id.as_deref() {
                            self.send_notify_to_workspace_owner(
                                workspace_id,
                                protocol::NotifyKind::Sound,
                                sound_notify_message(sound),
                                None,
                            );
                        } else {
                            self.send_notify_to_foreground_client(
                                protocol::NotifyKind::Sound,
                                sound_notify_message(sound),
                                None,
                            );
                        }
                    }
                }

                let toast_msg = if self.app.state.toast_config.delay_seconds == 0
                    && should_forward_toast_to_clients(self.app.state.toast_config.delivery)
                {
                    if self.app.state.toast.is_some() && self.app.state.toast != toast_before {
                        self.app
                            .state
                            .toast
                            .as_ref()
                            .map(|toast| format!("{}: {}", toast.title, toast.context))
                    } else {
                        toast_message_from_state_change(
                            &self.app.state,
                            &self.app.terminal_runtimes,
                            pane_id_val,
                            suppress_active_tab_notifications,
                            prev_state,
                            next_state,
                            prev_agent_label.as_deref(),
                        )
                    }
                } else {
                    None
                };

                if let Some(msg) = toast_msg {
                    if let Some(workspace_id) = workspace_id.as_deref() {
                        self.send_flat_toast_to_workspace_owner(
                            workspace_id,
                            toast_notify_kind(self.app.state.toast_config.delivery)
                                .expect("toast forwarding requires a client notification kind"),
                            msg,
                        );
                    } else {
                        self.send_flat_toast_to_foreground_client(
                            toast_notify_kind(self.app.state.toast_config.delivery)
                                .expect("toast forwarding requires a client notification kind"),
                            msg,
                        );
                    }
                }
                if self.app.state.toast.is_some() && self.app.state.toast != toast_before {
                    self.mirror_global_toast_to_workspace_owner(workspace_id.as_deref());
                }

                true
            }
            AppEvent::UpdateReady {
                version,
                install_command,
            } => {
                let toast_before = self.app.state.toast.clone();
                let version = version.clone();
                let install_command = install_command.clone();

                self.app.handle_internal_event(ev);

                let toast_msg =
                    if should_forward_toast_to_clients(self.app.state.toast_config.delivery) {
                        if self.app.state.toast.is_some() && self.app.state.toast != toast_before {
                            self.app
                                .state
                                .toast
                                .as_ref()
                                .map(|toast| format!("{}: {}", toast.title, toast.context))
                        } else {
                            Some(format!(
                                "v{version} available: {}",
                                crate::update::update_install_instruction(&install_command)
                            ))
                        }
                    } else {
                        None
                    };

                if let Some(msg) = toast_msg {
                    self.send_flat_toast_to_foreground_client(
                        toast_notify_kind(self.app.state.toast_config.delivery)
                            .expect("toast forwarding requires a client notification kind"),
                        msg,
                    );
                }
                if self.app.state.toast.is_some() && self.app.state.toast != toast_before {
                    self.mirror_global_toast_to_workspace_owner(None);
                }

                true
            }
            AppEvent::PaneTcpListenerSnapshotsRefreshed { .. } => {
                self.app.handle_internal_event(ev);
                true
            }
            AppEvent::PaneDied { pane_id } => {
                let pane_id_val = *pane_id;
                let terminal_id = self.app.state.workspaces.iter().find_map(|ws| {
                    ws.tabs.iter().find_map(|tab| {
                        tab.panes
                            .get(pane_id)
                            .map(|pane| pane.attached_terminal_id.to_string())
                    })
                });
                if let Some(update) = self
                    .app
                    .state
                    .publish_pane_process_exit_if_agent(pane_id_val)
                {
                    self.app.emit_pane_state_update(&update);
                    self.forward_pane_state_update_notifications_to_clients(&update);
                }

                self.app.handle_internal_event(ev);

                if self.app.find_pane(pane_id_val).is_none() {
                    if let Some(terminal_id) = terminal_id {
                        self.shutdown_terminal_stream_clients(
                            &terminal_id,
                            format!("terminal {terminal_id} exited"),
                        );
                    }
                }

                true
            }
            _ => {
                self.app.handle_internal_event(ev);
                true
            }
        }
    }

    /// Drains internal events, forwarding clipboard, sound, and toast
    /// notifications to connected clients instead of processing them locally.
    ///
    /// In the monolithic mode:
    /// - `ClipboardWrite` events are written to stdout via `write_osc52_bytes`.
    /// - Sound notifications are played locally via `sound::play`.
    /// - Toast notifications are set on AppState and rendered into the frame.
    ///
    /// In the headless server, there is no stdout terminal or audio subsystem,
    /// so we:
    /// - Forward `ClipboardWrite` as `ServerOutput::Clipboard` to the
    ///   foreground client only.
    /// - Detect when a sound would be played and forward as
    ///   `ServerOutput::Notify { kind: Sound }` to the foreground client.
    /// - Detect when a toast is set on AppState and forward as
    ///   `ServerOutput::Notify` to the foreground client for terminal/system delivery.
    fn drain_internal_events_with_forwarding(&mut self) -> bool {
        self.drain_internal_events_with_forwarding_up_to(crate::app::APP_EVENT_DRAIN_LIMIT)
            .1
    }

    fn drain_all_internal_events_with_forwarding(&mut self) -> bool {
        let mut changed = false;
        loop {
            let (had_event, batch_changed) =
                self.drain_internal_events_with_forwarding_up_to(crate::app::APP_EVENT_DRAIN_LIMIT);
            changed |= batch_changed;
            if !had_event {
                break;
            }
        }
        changed
    }

    fn drain_internal_events_with_forwarding_up_to(&mut self, limit: usize) -> (bool, bool) {
        let mut had_event = false;
        let mut changed = false;
        for _ in 0..limit {
            let Ok(ev) = self.app.event_rx.try_recv() else {
                break;
            };
            had_event = true;
            changed |= self.handle_internal_event_with_forwarding(ev);
        }
        (had_event, changed)
    }

    fn drain_client_config_reload_request(&mut self) {
        if !self.app.state.request_client_config_reload {
            return;
        }
        self.app.state.request_client_config_reload = false;
        self.send_to_current_owner(ServerOutput::ReloadSoundConfig);
    }

    #[cfg(not(test))]
    fn outbound_for_writer(
        _writer: &ClientWriter,
        attachment_id: [u8; 16],
        message: &ServerOutput,
    ) -> Option<LinkOutbound> {
        link_server_message(attachment_id, message)
    }

    #[cfg(test)]
    fn outbound_for_writer(
        writer: &ClientWriter,
        attachment_id: [u8; 16],
        message: &ServerOutput,
    ) -> Option<LinkOutbound> {
        if writer.is_test_channel() {
            Some(crate::server::presentation_output::encode_test_output(message).into())
        } else {
            link_server_message(attachment_id, message)
        }
    }

    #[cfg(not(test))]
    fn render_outbound_for_writer(
        _writer: &ClientWriter,
        render_state: &crate::server::render_stream::ClientRenderState,
        prepared: &crate::server::render_stream::PreparedRender,
    ) -> Option<LinkOutbound> {
        render_state.axis_link_outbound(prepared)
    }

    #[cfg(test)]
    fn render_outbound_for_writer(
        writer: &ClientWriter,
        render_state: &crate::server::render_stream::ClientRenderState,
        prepared: &crate::server::render_stream::PreparedRender,
    ) -> Option<LinkOutbound> {
        if writer.is_test_channel() {
            Some(crate::server::presentation_output::encode_test_output(prepared.message()).into())
        } else {
            render_state.axis_link_outbound(prepared)
        }
    }

    /// Sends a message to all connected clients through the same exact-target path.
    fn send_to_all_clients(&mut self, msg: ServerOutput) {
        let client_ids = self.clients.keys().copied().collect::<Vec<_>>();
        for client_id in client_ids {
            self.send_to_client(client_id, msg.clone());
        }
    }

    fn foreground_full_app_client_id(&self) -> Option<u64> {
        self.foreground_client_id.filter(|client_id| {
            self.clients
                .get(client_id)
                .is_some_and(ClientConnection::is_full_app_client)
        })
    }

    fn workspace_owner_client_id(&self, workspace_id: &str) -> Option<u64> {
        let attachment_id = self.link_runtime.lock().ok().and_then(|runtime| {
            runtime
                .workspace_owner_attachment(workspace_id)
                .ok()
                .flatten()
        });
        attachment_id
            .and_then(|attachment_id| {
                self.link_attachments
                    .iter()
                    .find_map(|(client_id, candidate)| {
                        (*candidate == attachment_id
                            && self
                                .clients
                                .get(client_id)
                                .is_some_and(ClientConnection::is_full_app_client))
                        .then_some(*client_id)
                    })
            })
            .or_else(|| self.legacy_test_workspace_client_id(workspace_id))
    }

    #[cfg(test)]
    fn legacy_test_workspace_client_id(&self, workspace_id: &str) -> Option<u64> {
        self.latest_app_client_viewing_workspace(workspace_id)
            .filter(|client_id| {
                self.clients
                    .get(client_id)
                    .and_then(|client| client.writer.as_ref())
                    .is_some_and(ClientWriter::is_test_channel)
            })
    }

    #[cfg(not(test))]
    fn legacy_test_workspace_client_id(&self, _workspace_id: &str) -> Option<u64> {
        None
    }

    fn send_to_current_owner(&mut self, msg: ServerOutput) -> bool {
        let Some(client_id) = self.foreground_full_app_client_id() else {
            return false;
        };
        self.send_to_client(client_id, msg)
    }

    fn send_to_workspace_owner(&mut self, workspace_id: &str, msg: ServerOutput) -> bool {
        let Some(client_id) = self.workspace_owner_client_id(workspace_id) else {
            return false;
        };
        self.send_to_client(client_id, msg)
    }

    fn move_copy_feedback_to_client(&mut self, client_id: u64) {
        let feedback = self.app.state.copy_feedback.take();
        let deadline = self.app.copy_feedback_deadline.take();
        if let Some(surface) = self
            .clients
            .get_mut(&client_id)
            .and_then(|client| client.surface.as_mut())
        {
            surface.copy_feedback = feedback;
            surface.copy_feedback_deadline = deadline;
        } else {
            self.app.state.copy_feedback = feedback;
            self.app.copy_feedback_deadline = deadline;
        }
    }

    fn mirror_global_toast_to_client(&mut self, client_id: u64) {
        let toast = self.app.state.toast.clone();
        let deadline = self.app.toast_deadline;
        if let Some(surface) = self
            .clients
            .get_mut(&client_id)
            .and_then(|client| client.surface.as_mut())
        {
            surface.toast = toast;
            surface.toast_deadline = deadline;
        }
    }

    fn mirror_global_toast_to_workspace_owner(&mut self, workspace_id: Option<&str>) {
        let client_id = match workspace_id {
            Some(workspace_id) => self.workspace_owner_client_id(workspace_id),
            None => self.foreground_full_app_client_id(),
        };
        if let Some(client_id) = client_id {
            self.mirror_global_toast_to_client(client_id);
        }
    }

    fn send_notify_to_workspace_owner(
        &mut self,
        workspace_id: &str,
        kind: protocol::NotifyKind,
        message: impl Into<String>,
        body: Option<String>,
    ) -> bool {
        self.send_to_workspace_owner(
            workspace_id,
            ServerOutput::Notify {
                kind,
                message: message.into(),
                body,
            },
        )
    }

    #[cfg(test)]
    fn legacy_test_writer(writer: &ClientWriter) -> bool {
        writer.is_test_channel()
    }

    #[cfg(not(test))]
    fn legacy_test_writer(_writer: &ClientWriter) -> bool {
        false
    }

    fn begin_input_client_effect(
        &mut self,
        client_id: u64,
        intent: crate::app::ClientHostEffectIntent,
    ) {
        use crate::protocol::axis_link_v1::generated::{
            client_effect::Effect, BrowserTarget, Capability, ClipboardMediaClass, ClipboardRequest,
        };

        if self.foreground_client_id != Some(client_id)
            || !self
                .clients
                .get(&client_id)
                .is_some_and(|client| client.is_full_app_client())
        {
            return;
        }
        let Some(attachment_id) = self.link_attachments.get(&client_id).copied() else {
            return;
        };
        let Ok((workspace_id, pane_id, ownership_generation)) =
            self.client_effect_target(attachment_id)
        else {
            return;
        };
        let (effect, capability) = match intent {
            crate::app::ClientHostEffectIntent::BrowserOpen { url } => (
                Effect::BrowserOpen(BrowserTarget {
                    url,
                    workspace_id,
                    pane_id,
                    ownership_generation,
                    target_attachment_id: attachment_id.to_vec(),
                }),
                Capability::BrowserOpen,
            ),
            crate::app::ClientHostEffectIntent::ClipboardReadText => (
                Effect::Clipboard(ClipboardRequest {
                    media_class: ClipboardMediaClass::Text as i32,
                    ..Default::default()
                }),
                Capability::ClipboardReadText,
            ),
        };
        let started = self
            .link_runtime
            .lock()
            .ok()
            .and_then(|mut runtime| {
                runtime
                    .begin_server_client_effect(attachment_id, effect, capability)
                    .ok()
            })
            .is_some();
        if started {
            if let Some(writer) = self
                .clients
                .get(&client_id)
                .and_then(|client| client.writer.as_ref())
            {
                writer.wake_link_outbound();
            }
        }
    }

    fn begin_server_effect(&mut self, attachment_id: [u8; 16], msg: &ServerOutput) -> Option<bool> {
        use crate::protocol::axis_link_v1::generated::{
            client_effect::Effect, Capability, ClipboardMediaClass, ClipboardOffer,
            ClipboardRequest, Notification, WindowTitle,
        };
        let (effect, capability) = match msg {
            ServerOutput::WindowTitle { title } => (
                Effect::WindowTitle(WindowTitle {
                    title: title.clone(),
                }),
                Capability::RuntimeMutate,
            ),
            ServerOutput::Notify {
                message,
                body,
                kind,
            } => (
                Effect::Notification(Notification {
                    title: message.clone(),
                    body: body.clone().unwrap_or_default(),
                    level: format!("{kind:?}").to_lowercase(),
                }),
                Capability::RuntimeMutate,
            ),
            ServerOutput::Clipboard { data } => {
                let bytes = match base64::engine::general_purpose::STANDARD.decode(data) {
                    Ok(bytes) if bytes.len() <= 4096 => bytes,
                    _ => return Some(false),
                };
                let text = match String::from_utf8(bytes) {
                    Ok(text) => text,
                    Err(_) => return Some(false),
                };
                (
                    Effect::Clipboard(ClipboardRequest {
                        media_class: ClipboardMediaClass::Text as i32,
                        offer: Some(ClipboardOffer {
                            text: Some(text),
                            ..Default::default()
                        }),
                        ..Default::default()
                    }),
                    Capability::ClipboardWriteText,
                )
            }
            _ => return None,
        };
        Some(
            self.link_runtime
                .lock()
                .ok()
                .and_then(|mut runtime| {
                    runtime
                        .begin_server_client_effect(attachment_id, effect, capability)
                        .ok()
                })
                .is_some(),
        )
    }

    /// Sends a message to a specific client. Returns false if the client
    /// was not found or the send failed (client removed).
    fn send_to_client(&mut self, client_id: u64, msg: ServerOutput) -> bool {
        let attachment_id = self
            .link_attachments
            .get(&client_id)
            .copied()
            .unwrap_or_else(|| fallback_attachment_id(client_id));
        if let Some(client) = self.clients.get(&client_id) {
            if let Some(writer) = client.writer.clone() {
                if !Self::legacy_test_writer(&writer) {
                    if let Some(sent) = self.begin_server_effect(attachment_id, &msg) {
                        if sent {
                            writer.wake_link_outbound();
                        }
                        return sent;
                    }
                }
                let Some(outbound) = Self::outbound_for_writer(&writer, attachment_id, &msg) else {
                    return false;
                };
                if writer.control.send(outbound).is_err() {
                    debug!(
                        client_id,
                        "client writer channel closed during targeted send"
                    );
                    self.remove_client_and_resize_if_needed(client_id);
                    return false;
                }
            }
            true
        } else {
            false
        }
    }

    fn shutdown_terminal_stream_clients(&mut self, terminal_id: &str, reason: String) {
        let client_ids = terminal_stream_client_ids(&self.clients, terminal_id);

        for client_id in client_ids {
            self.send_to_client(
                client_id,
                ServerOutput::ServerShutdown {
                    disposition: crate::protocol::ShutdownDisposition::Terminal,
                    reason: Some(reason.clone()),
                },
            );
            self.remove_client_and_resize_if_needed(client_id);
        }
    }

    fn send_terminal_stream_detach_shutdown(&mut self, client_id: u64) {
        if matches!(
            self.clients.get(&client_id).map(|client| &client.mode),
            Some(
                ClientConnectionMode::TerminalAttach { .. }
                    | ClientConnectionMode::TerminalObserve { .. }
            )
        ) {
            self.send_to_client(
                client_id,
                ServerOutput::ServerShutdown {
                    disposition: crate::protocol::ShutdownDisposition::Terminal,
                    reason: Some("detached".to_owned()),
                },
            );
        }
    }

    #[cfg(all(unix, test))]
    fn handoff_disposition(mode: &ClientConnectionMode) -> crate::protocol::ShutdownDisposition {
        if matches!(
            mode,
            ClientConnectionMode::TerminalAttach { .. }
                | ClientConnectionMode::TerminalObserve { .. }
        ) {
            crate::protocol::ShutdownDisposition::Terminal
        } else {
            crate::protocol::ShutdownDisposition::LiveHandoff
        }
    }

    #[cfg(unix)]
    fn prepare_clients_for_handoff(
        &mut self,
        destination_lineage: Vec<u8>,
        target_context_id: String,
    ) -> io::Result<()> {
        let eligible = self
            .clients
            .iter()
            .filter_map(|(client_id, client)| {
                (client.mode == ClientConnectionMode::App)
                    .then(|| client.writer.clone().map(|writer| (*client_id, writer)))
                    .flatten()
            })
            .collect::<Vec<_>>();
        let mut waiting = Vec::with_capacity(eligible.len());
        for (client_id, writer) in eligible {
            match writer
                .prepare_reconnect_drain(destination_lineage.clone(), target_context_id.clone())
            {
                Ok(plan) => waiting.push((client_id, writer, plan)),
                Err(error) => {
                    warn!(client_id, %error, "closing client after reconnect preparation failure");
                    self.send_to_client(
                        client_id,
                        ServerOutput::ServerShutdown {
                            disposition: crate::protocol::ShutdownDisposition::Terminal,
                            reason: Some(format!("reconnect preparation failed: {error}")),
                        },
                    );
                    self.remove_client_and_resize_if_needed(client_id);
                }
            }
        }
        let mut prepared = Vec::with_capacity(waiting.len());
        for (client_id, writer, plan) in waiting {
            match writer.wait_reconnect_drain() {
                ReconnectDrainOutcome::Ready => prepared.push(plan),
                outcome => {
                    warn!(
                        client_id,
                        ?outcome,
                        "closing client after reconnect drain failure"
                    );
                    self.send_to_client(
                        client_id,
                        ServerOutput::ServerShutdown {
                            disposition: crate::protocol::ShutdownDisposition::Terminal,
                            reason: Some(format!("reconnect drain failed: {outcome:?}")),
                        },
                    );
                    self.remove_client_and_resize_if_needed(client_id);
                }
            }
        }
        self.reconnect_plans = prepared;
        Ok(())
    }

    #[cfg(unix)]
    fn disconnect_all_clients_for_handoff(&mut self) {
        let client_ids = self.clients.keys().copied().collect::<Vec<_>>();
        for client_id in client_ids {
            if self
                .clients
                .get(&client_id)
                .is_some_and(|client| client.mode != ClientConnectionMode::App)
            {
                self.send_to_client(
                    client_id,
                    ServerOutput::ServerShutdown {
                        disposition: crate::protocol::ShutdownDisposition::Terminal,
                        reason: Some("live update in progress".to_owned()),
                    },
                );
            }
            if let Some(client) = self.clients.get_mut(&client_id) {
                client.writer = None;
            }
            let _ = self.remove_client(client_id);
        }
        self.automation_writers.clear();
        self.foreground_client_id = None;
        self.sync_foreground_client_state();
        self.resize_shared_runtime_to_effective_size();
    }

    fn attach_terminal_client(
        &mut self,
        client_id: u64,
        terminal_id: String,
        takeover: bool,
    ) -> bool {
        if !self.client_is_pending_terminal_mode(client_id) {
            self.send_to_client(
                client_id,
                ServerOutput::ServerShutdown {
                    disposition: crate::protocol::ShutdownDisposition::Terminal,
                    reason: Some(
                        "terminal attach failed: connection is not pending terminal attach"
                            .to_owned(),
                    ),
                },
            );
            self.remove_client_and_resize_if_needed(client_id);
            return false;
        }

        let Some(real_terminal_id) = self.terminal_id_by_string(&terminal_id) else {
            self.send_to_client(
                client_id,
                ServerOutput::ServerShutdown {
                    disposition: crate::protocol::ShutdownDisposition::Terminal,
                    reason: Some(format!(
                        "terminal attach failed: terminal {terminal_id} not found"
                    )),
                },
            );
            self.remove_client_and_resize_if_needed(client_id);
            return false;
        };

        if let Some(existing_owner) = self.terminal_attach_owners.get(&terminal_id).copied() {
            if existing_owner != client_id && !takeover {
                self.send_to_client(
                    client_id,
                    ServerOutput::ServerShutdown {
                        disposition: crate::protocol::ShutdownDisposition::Terminal,
                        reason: Some(format!(
                            "terminal attach failed: terminal {terminal_id} already has an attached client; retry with --takeover"
                        )),
                    },
                );
                self.remove_client_and_resize_if_needed(client_id);
                return false;
            }
            if existing_owner != client_id {
                self.send_to_client(
                    existing_owner,
                    ServerOutput::ServerShutdown {
                        disposition: crate::protocol::ShutdownDisposition::Terminal,
                        reason: Some("terminal attach taken over".to_owned()),
                    },
                );
                self.remove_client_and_resize_if_needed(existing_owner);
            }
        }

        let stamp = self.allocate_activity_stamp();
        let Some(client) = self.clients.get_mut(&client_id) else {
            return false;
        };
        let (cols, rows) = client.terminal_size;
        let cell_size = client.cell_size;
        client.mode = ClientConnectionMode::TerminalAttach {
            terminal_id: terminal_id.clone(),
        };
        client.pending_terminal_attach = false;
        client.surface = None;
        client.render_state.reset_baseline();
        client.last_activity = stamp;
        let was_foreground = self.foreground_client_id == Some(client_id);
        if was_foreground {
            self.promote_latest_remaining_client();
        }

        info!(client_id, cols, rows, terminal_id = %terminal_id, "terminal attach client connected");
        self.terminal_attach_owners
            .insert(terminal_id.clone(), client_id);
        self.app
            .state
            .direct_attach_resize_locks
            .insert(real_terminal_id.clone());
        self.app
            .start_pending_agent_resume_for_terminal(&real_terminal_id, rows, cols, true);
        if let Some(runtime) = self.app.terminal_runtimes.get(&real_terminal_id) {
            runtime.resize(rows, cols, cell_size.width_px, cell_size.height_px);
        }
        true
    }

    fn client_is_pending_terminal_mode(&self, client_id: u64) -> bool {
        self.clients.get(&client_id).is_some_and(|client| {
            client.pending_terminal_attach && matches!(client.mode, ClientConnectionMode::App)
        })
    }

    /// Handles a server event. Returns true if the event requires a re-render.
    fn handle_client_input_events(
        &mut self,
        client_id: u64,
        events: Vec<crate::raw_input::RawInputEvent>,
    ) -> bool {
        let host_surface_redraw = crate::raw_input::events_require_host_surface_redraw(
            &events,
            self.app.state.redraw_on_focus_gained,
        );
        if let Some(client) = self.clients.get_mut(&client_id) {
            if host_surface_redraw {
                client.request_full_redraw();
                client.render_pending = true;
            } else {
                // Ensure semantic clients receive one post-input frame even if the
                // semantic buffer compares equal. Terminal-ANSI clients must keep their
                // server-side blit baseline; resetting it here forces a full redraw on
                // every keypress and makes remote sessions feel extremely slow.
                client.request_semantic_redraw_after_input();
            }
        }
        self.update_client_outer_focus_from_events(client_id, &events);
        let interaction = events_include_interaction(&events);
        let foreground_changed = if interaction {
            self.promote_client_to_foreground(client_id)
        } else {
            false
        };
        let theme_changed = self.update_client_host_theme_from_events(client_id, &events);
        let routed_as_foreground = self.foreground_client_id == Some(client_id);
        let workspace_before_input = self
            .clients
            .get(&client_id)
            .and_then(|client| client.surface.as_ref())
            .and_then(ClientSurfaceState::active_workspace_id)
            .map(str::to_owned);
        if let Some(job) = self.control_plane_discovery_jobs.remove(&client_id) {
            self.app.control_plane_discovery_job = Some(job);
        }
        let mut detached = false;
        let mut deferred_changed = false;
        let _ = self.with_shared_app_state(client_id, |this| {
            this.sync_client_host_state(Some(client_id));
            this.app.route_client_events(events, routed_as_foreground);
            for intent in this.app.take_client_host_effects() {
                this.begin_input_client_effect(client_id, intent);
            }
            deferred_changed |= this.drain_internal_events_with_forwarding();
            if this.app.take_config_reloaded_from_disk() {
                this.reload_server_config(false);
            } else {
                this.sync_client_host_state(Some(client_id));
            }
            if this.app.state.detach_requested {
                this.app.state.detach_requested = false;
                detached = true;
            }
            deferred_changed |= this.handle_deferred_requests_headless();
            this.send_pending_client_control_plane(client_id);
        });
        if let Some(job) = self.app.control_plane_discovery_job.take() {
            self.control_plane_discovery_jobs.insert(client_id, job);
        }
        if self.app.control_plane_discovery_pending {
            self.control_plane_discovery_pending.insert(client_id);
            self.app.control_plane_discovery_pending = false;
        }
        if let Some(target) = self.app.pending_client_reconnect.take() {
            let epoch = self
                .clients
                .get_mut(&client_id)
                .and_then(|client| client.surface.as_mut())
                .map(|surface| {
                    surface.control_plane.reconnect_epoch =
                        surface.control_plane.reconnect_epoch.wrapping_add(1);
                    surface.control_plane.pending_reconnect = Some(target.clone());
                    surface.control_plane.reconnect_epoch
                })
                .unwrap_or(0);
            self.send_to_client(
                client_id,
                ServerOutput::Reconnect {
                    client_id,
                    epoch,
                    target,
                },
            );
        }
        if interaction {
            if let Some(surface) = self
                .clients
                .get_mut(&client_id)
                .and_then(|client| client.surface.as_mut())
            {
                surface.workspace_claimed = true;
            }
        }
        if detached {
            info!(client_id, "client detach requested via keybind");
            self.send_client_graphics_cleanup(client_id);
            self.send_to_client(
                client_id,
                ServerOutput::ServerShutdown {
                    disposition: crate::protocol::ShutdownDisposition::Terminal,
                    reason: Some("detached".to_owned()),
                },
            );
            if let Some(client) = self.clients.get_mut(&client_id) {
                client.writer = None;
            }
            self.sync_foreground_client_state();
            return false;
        }
        let workspace_after_input = self
            .clients
            .get(&client_id)
            .and_then(|client| client.surface.as_ref())
            .and_then(ClientSurfaceState::active_workspace_id)
            .map(str::to_owned);
        if workspace_before_input != workspace_after_input {
            if let Some(workspace_id) = workspace_before_input.as_deref() {
                self.transfer_workspace_geometry_owner_if_owned_by(workspace_id, client_id);
            }
        }
        if foreground_changed || workspace_before_input != workspace_after_input {
            self.resize_app_client_workspace_to_client(client_id, false);
        } else {
            self.sync_foreground_client_state();
        }
        foreground_changed || theme_changed || interaction || deferred_changed
    }

    fn poll_client_control_plane_discoveries(&mut self) -> bool {
        let ready = self
            .control_plane_discovery_jobs
            .iter()
            .filter_map(|(client_id, job)| match job.result.try_recv() {
                Ok(candidates) => Some((*client_id, candidates)),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some((*client_id, Vec::new())),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
            })
            .collect::<Vec<_>>();
        let mut changed = false;
        for (client_id, candidates) in ready {
            if let Some(job) = self.control_plane_discovery_jobs.remove(&client_id) {
                let _ = job.worker.join();
            }
            if !self
                .clients
                .get(&client_id)
                .is_some_and(ClientConnection::has_app_surface)
            {
                continue;
            }
            let restart = self.control_plane_discovery_pending.remove(&client_id);
            changed |= self
                .with_shared_app_state(client_id, |this| {
                    this.app.state.control_plane.candidates = candidates;
                    let open = this.app.state.mode == crate::app::Mode::ControlPlane;
                    if open {
                        this.app.state.control_plane.loading = restart;
                        this.app.state.control_plane.clamp();
                    }
                    if restart && open {
                        this.app.start_control_plane_discovery();
                    }
                    open
                })
                .unwrap_or(false);
            if let Some(job) = self.app.control_plane_discovery_job.take() {
                self.control_plane_discovery_jobs.insert(client_id, job);
            }
        }
        changed
    }

    fn poll_client_control_planes(&mut self) {
        let now = Instant::now();
        let no_request_pending = self.pending_control_plane_request.is_none();
        let due = |client_id: &u64| {
            no_request_pending
                && self
                    .clients
                    .get(client_id)
                    .and_then(|client| client.surface.as_ref())
                    .is_some_and(|surface| {
                        surface.mode == crate::app::Mode::ControlPlane
                            && surface
                                .control_plane
                                .next_client_poll
                                .is_some_and(|deadline| deadline <= now)
                    })
        };
        let Some(client_id) = self
            .control_plane_catalog_client_id
            .filter(due)
            .or_else(|| self.foreground_client_id.filter(due))
            .or_else(|| {
                self.clients
                    .keys()
                    .filter(|client_id| due(client_id))
                    .max()
                    .copied()
            })
        else {
            return;
        };
        let _ = self.with_shared_app_state(client_id, |this| {
            this.app.state.control_plane.next_client_poll = None;
            this.app.pending_client_control_plane =
                Some(crate::protocol::ClientControlPlaneOperation::Refresh);
            this.send_pending_client_control_plane(client_id);
        });
    }

    fn client_supports_control_plane(&self, client_id: u64) -> bool {
        #[cfg(test)]
        if self
            .clients
            .get(&client_id)
            .and_then(|client| client.writer.as_ref())
            .is_some_and(ClientWriter::is_test_channel)
        {
            return true;
        }
        self.link_attachments
            .get(&client_id)
            .and_then(|attachment_id| {
                self.link_runtime.lock().ok().map(|runtime| {
                    runtime
                        .require_active_capability(
                            *attachment_id,
                            crate::protocol::axis_link_v1::generated::Capability::ClientControlPlane,
                        )
                        .is_ok()
                })
            })
            .unwrap_or(false)
    }

    fn send_pending_client_control_plane(&mut self, client_id: u64) {
        let Some(operation) = self.app.pending_client_control_plane.take() else {
            return;
        };
        let client_id = if matches!(
            &operation,
            crate::protocol::ClientControlPlaneOperation::Refresh
        ) {
            client_id
        } else {
            self.control_plane_catalog_client_id.unwrap_or(client_id)
        };
        if !self
            .clients
            .get(&client_id)
            .is_some_and(ClientConnection::has_app_surface)
        {
            let state = &mut self.app.state.control_plane;
            state.loading = false;
            state.error = Some("control-plane client is unavailable".into());
            return;
        }
        if !self.client_supports_control_plane(client_id) {
            let state = &mut self.app.state.control_plane;
            state.loading = false;
            state.error = Some("restart the Axis client to load Sessions after this update".into());
            return;
        }
        if matches!(
            &operation,
            crate::protocol::ClientControlPlaneOperation::Refresh
        ) && self.control_plane_catalog_client_id != Some(client_id)
        {
            self.control_plane_catalog_client_id = None;
            self.app.apply_control_plane_catalog(Default::default());
        }
        let epoch = self.app.state.control_plane.client_epoch.max(1);
        if let Some(pending) = self.pending_control_plane_request {
            if pending.client_id != client_id {
                self.app.state.control_plane.error =
                    Some("a Sessions action is running in another client".into());
                return;
            }
            if pending.epoch == epoch {
                let state = &mut self.app.state.control_plane;
                if state.queued_client_operation.is_none() {
                    state.queued_client_operation = Some(operation);
                } else {
                    state.error = Some("one Sessions action is already queued".into());
                }
                return;
            }
            // Reopening Sessions supersedes an in-flight result from its previous epoch.
            self.pending_control_plane_request = None;
        }
        let state = &mut self.app.state.control_plane;
        state.next_client_request_id = state.next_client_request_id.wrapping_add(1).max(1);
        let request_id = state.next_client_request_id;
        self.pending_control_plane_request = Some(ClientControlPlaneRequestKey {
            client_id,
            epoch,
            request_id,
        });
        if !self.send_to_client(
            client_id,
            ServerOutput::ControlPlaneRequest {
                client_id,
                epoch,
                request_id,
                operation,
            },
        ) {
            self.pending_control_plane_request = None;
            let state = &mut self.app.state.control_plane;
            state.loading = false;
            state.error = Some("control-plane client is unavailable".into());
        }
    }

    fn apply_client_control_plane_result(
        &mut self,
        client_id: u64,
        claimed_client_id: u64,
        epoch: u64,
        request_id: u64,
        catalog: Option<crate::control_plane_read::ControlPlaneCatalog>,
        reconnect: Option<crate::control_plane::SessionRef>,
        error: Option<String>,
    ) -> bool {
        let key = ClientControlPlaneRequestKey {
            client_id,
            epoch,
            request_id,
        };
        let accepted = claimed_client_id == client_id
            && self
                .clients
                .get(&client_id)
                .is_some_and(ClientConnection::has_app_surface)
            && self.pending_control_plane_request == Some(key)
            && self.app.state.control_plane.client_epoch.max(1) == epoch;
        if !accepted {
            warn!(
                client_id,
                claimed_client_id,
                epoch,
                request_id,
                expected_request = ?self.pending_control_plane_request,
                has_app_surface = self.clients.get(&client_id).is_some_and(ClientConnection::has_app_surface),
                "ignored stale or misrouted control-plane result"
            );
            return false;
        }
        self.pending_control_plane_request = None;
        {
            let state = &mut self.app.state.control_plane;
            state.next_client_poll = Some(Instant::now() + Duration::from_secs(1));
            state.loading = false;
            state.error = error;
            if state.error.is_some() {
                state.connection_input = state.pending_connection_input.take();
            } else {
                state.pending_connection_input = None;
            }
        }
        // Reuse the shared estate-assignment + reseed path so estate
        // connections/sessions survive while local Workspaces/Activities are
        // re-seeded from the server-owned runtime. Direct assignment would
        // wipe local runtime rows.
        if let Some(catalog) = catalog {
            self.control_plane_catalog_client_id = Some(client_id);
            self.app.apply_control_plane_catalog(catalog);
        }
        if let Some(session) = reconnect {
            let target = crate::control_plane::ReconnectTarget::session_only(session);
            let state = &mut self.app.state.control_plane;
            state.reconnect_epoch = state.reconnect_epoch.wrapping_add(1).max(1);
            state.pending_reconnect = Some(target.clone());
            let reconnect_epoch = state.reconnect_epoch;
            self.app.close_control_plane();
            self.send_to_client(
                client_id,
                ServerOutput::Reconnect {
                    client_id,
                    epoch: reconnect_epoch,
                    target,
                },
            );
        } else if let Some(operation) = self.app.state.control_plane.queued_client_operation.take()
        {
            self.app.pending_client_control_plane = Some(operation);
            self.send_pending_client_control_plane(client_id);
        }
        true
    }

    fn handle_server_event(&mut self, ev: ServerEvent) -> bool {
        if self.handoff_in_progress && Self::ignore_client_event_during_handoff(&ev) {
            return false;
        }
        let provisional_client_id = match &ev {
            ServerEvent::ClientInput { client_id, .. }
            | ServerEvent::ClientInputEvents { client_id, .. }
            | ServerEvent::ClientLinkInputEvents { client_id, .. }
            | ServerEvent::ClientObserveTerminal { client_id, .. }
            | ServerEvent::ClientObserveTerminalWithDimensions { client_id, .. }
            | ServerEvent::ClientControlTerminal { client_id, .. }
            | ServerEvent::ClientAttachScroll { client_id, .. }
            | ServerEvent::ClientResize { client_id, .. }
            | ServerEvent::ClientReconnectResult { client_id, .. }
            | ServerEvent::ClientControlPlaneResult { client_id, .. } => Some(*client_id),
            _ => None,
        };
        if provisional_client_id.is_some_and(|client_id| {
            self.clients
                .get(&client_id)
                .is_some_and(|client| client.provisional_reconnect)
        }) {
            return false;
        }

        match ev {
            ServerEvent::AutomationConnected {
                attachment_id,
                owner_id,
                wake,
                ack,
            } => {
                self.automation_writers
                    .insert(attachment_id, (owner_id, wake));
                let _ = ack.send(());
                false
            }
            ServerEvent::ResponseDrained => false,
            ServerEvent::LinkOutboundReadyAfterCleanup => {
                for writer in self
                    .clients
                    .values()
                    .filter_map(|client| client.writer.as_ref())
                {
                    writer.wake_link_outbound();
                }
                for (_, wake) in self.automation_writers.values() {
                    wake.wake();
                }
                false
            }
            ServerEvent::AutomationDisconnected {
                attachment_id,
                owner_id,
            } => {
                if self
                    .automation_writers
                    .get(&attachment_id)
                    .is_some_and(|(registered_owner, _)| *registered_owner == owner_id)
                    && self.automation_writers.remove(&attachment_id).is_some()
                {
                    self.port_relay.remove_attachment(attachment_id);
                }
                false
            }
            ServerEvent::ClientConnected {
                client_id,
                cols,
                rows,
                cell_width_px,
                cell_height_px,
                keybindings,
                writer,
                render_encoding,
                direct_attach_requested,
                provisional_reconnect,
            } => {
                let attachment_id = writer.attachment_id().unwrap_or_else(|| {
                    let mut id = [0_u8; 16];
                    id[8..].copy_from_slice(&client_id.to_be_bytes());
                    id
                });
                self.link_attachments.insert(client_id, attachment_id);
                if self.handoff_in_progress {
                    let message = ServerOutput::ServerShutdown {
                        disposition: if direct_attach_requested {
                            crate::protocol::ShutdownDisposition::Terminal
                        } else {
                            crate::protocol::ShutdownDisposition::LiveHandoff
                        },
                        reason: Some(
                            "live update in progress; reconnect after handoff completes".to_owned(),
                        ),
                    };
                    if let Some(outbound) =
                        Self::outbound_for_writer(&writer, attachment_id, &message)
                    {
                        let _ = writer.control.send(outbound);
                    }
                    return false;
                }
                let first_app_client = !direct_attach_requested
                    && !provisional_reconnect
                    && self.app_client_count() == 0;
                info!(
                    client_id,
                    cols,
                    rows,
                    cell_width_px,
                    cell_height_px,
                    ?render_encoding,
                    "Axis Link client connected"
                );
                let last_activity = if provisional_reconnect {
                    0
                } else {
                    self.allocate_activity_stamp()
                };
                let mut connection = ClientConnection::new_with_mode(
                    ClientConnectionMode::App,
                    keybindings,
                    (cols, rows),
                    crate::kitty_graphics::HostCellSize {
                        width_px: cell_width_px,
                        height_px: cell_height_px,
                    },
                    crate::terminal_theme::TerminalTheme::default(),
                    None,
                    last_activity,
                    render_encoding,
                    direct_attach_requested,
                    provisional_reconnect,
                    Some(writer),
                );
                connection.render_state.seed_axis_link_baseline(1);
                if !direct_attach_requested {
                    connection.surface = Some(ClientSurfaceState::new(&self.app.state));
                }
                self.clients.insert(client_id, connection);
                if provisional_reconnect {
                    return true;
                }
                if !direct_attach_requested {
                    if let Some(workspace_id) = self
                        .app
                        .state
                        .active
                        .and_then(|index| self.app.state.workspaces.get(index))
                        .map(|workspace| workspace.id.clone())
                    {
                        let _ = self.app.renew_workspace_lifecycle(
                            &workspace_id,
                            crate::workspace_lifecycle::unix_now(),
                            "client_attach",
                        );
                    }
                    self.foreground_client_id = Some(client_id);
                }
                if first_app_client {
                    self.app.mark_git_status_refresh_due(Instant::now());
                }
                self.sync_foreground_client_state();
                self.resize_shared_runtime_to_effective_size();
                self.stream_host_prefix_input_source();
                let _ = self.publish_link_runtime_state_if_changed();
                self.nudge_handoff_panes_on_first_client_attach();
                true
            }
            ServerEvent::ClientObserveTerminal { client_id, target } => {
                self.observe_terminal_client(client_id, target)
            }
            ServerEvent::ClientObserveTerminalWithDimensions {
                client_id,
                target,
                cols,
                rows,
                cell_width_px,
                cell_height_px,
            } => self.observe_terminal_client_with_dimensions(
                client_id,
                target,
                cols,
                rows,
                cell_width_px,
                cell_height_px,
            ),
            ServerEvent::ClientControlTerminal {
                client_id,
                target,
                takeover,
            } => self.control_terminal_client(client_id, target, takeover),
            ServerEvent::ClientScrollAttach { .. } => true,
            ServerEvent::ClientAttachScroll {
                client_id,
                source,
                direction,
                lines,
                column,
                row,
                modifiers,
            } => self.handle_terminal_attach_scroll(
                client_id, source, direction, lines, column, row, modifiers,
            ),
            ServerEvent::ClientInput { client_id, data } => {
                if self.handoff_in_progress {
                    debug!(
                        client_id,
                        len = data.len(),
                        "ignored client input during handoff"
                    );
                    return false;
                }
                debug!(client_id, len = data.len(), "client input received");
                if let Some(ClientConnection {
                    mode: ClientConnectionMode::TerminalAttach { terminal_id },
                    ..
                }) = self.clients.get(&client_id)
                {
                    if let Some(runtime) = self.runtime_for_terminal_id_string(terminal_id) {
                        if let Err(err) = apply_terminal_attach_input(runtime, data) {
                            warn!(client_id, terminal_id = %terminal_id, err = %err);
                        }
                    }
                    return true;
                }
                if matches!(
                    self.clients.get(&client_id).map(|client| &client.mode),
                    Some(ClientConnectionMode::TerminalObserve { .. })
                ) {
                    return false;
                }
                let events = if let Some(client) = self.clients.get_mut(&client_id) {
                    let mut events = client.raw_input.push(&data);
                    // The thin client only forwards a bare ESC after its local input timeout.
                    if data.as_slice() == b"\x1b" {
                        events.extend(client.raw_input.flush_timeout());
                    }
                    events
                } else {
                    Vec::new()
                };
                self.handle_client_input_events(client_id, events)
            }
            ServerEvent::ClientInputEvents { client_id, events } => {
                if self.handoff_in_progress {
                    return false;
                }
                if matches!(
                    self.clients.get(&client_id).map(|client| &client.mode),
                    Some(ClientConnectionMode::TerminalObserve { .. })
                ) {
                    return false;
                }
                let events = events
                    .iter()
                    .map(crate::protocol::ClientInputEvent::to_raw_input_event)
                    .collect();
                self.handle_client_input_events(client_id, events)
            }
            ServerEvent::ClientLinkInputEvents { client_id, events } => {
                if self.handoff_in_progress {
                    return false;
                }
                if let Some(ClientConnection {
                    mode: ClientConnectionMode::TerminalAttach { terminal_id },
                    ..
                }) = self.clients.get(&client_id)
                {
                    let bytes = events
                        .into_iter()
                        .filter_map(|event| match event.event {
                            Some(
                                crate::protocol::axis_link_v1::generated::input_event::Event::Raw(
                                    raw,
                                ),
                            ) => Some(raw.data),
                            _ => None,
                        })
                        .flatten()
                        .collect::<Vec<_>>();
                    if let Some(runtime) = self.runtime_for_terminal_id_string(terminal_id) {
                        if let Err(err) = apply_terminal_attach_input(runtime, bytes) {
                            warn!(client_id, terminal_id = %terminal_id, err = %err);
                        }
                    }
                    return true;
                }
                if matches!(
                    self.clients.get(&client_id).map(|client| &client.mode),
                    Some(ClientConnectionMode::TerminalObserve { .. })
                ) {
                    return false;
                }
                self.handle_client_input_events(
                    client_id,
                    events.into_iter().flat_map(link_input_events).collect(),
                )
            }
            ServerEvent::ClientResize {
                client_id,
                cols,
                rows,
                cell_width_px,
                cell_height_px,
            } => {
                info!(
                    client_id,
                    cols, rows, cell_width_px, cell_height_px, "client resize"
                );
                let direct_terminal_id = if let Some(ClientConnection {
                    mode: ClientConnectionMode::TerminalAttach { terminal_id },
                    terminal_size,
                    cell_size,
                    render_state,
                    ..
                }) = self.clients.get_mut(&client_id)
                {
                    *terminal_size = (cols, rows);
                    *cell_size = crate::kitty_graphics::HostCellSize {
                        width_px: cell_width_px,
                        height_px: cell_height_px,
                    };
                    render_state.reset_baseline();
                    Some(terminal_id.clone())
                } else {
                    None
                };
                if let Some(terminal_id) = direct_terminal_id {
                    if let Some(runtime) = self.runtime_for_terminal_id_string(&terminal_id) {
                        runtime.resize(rows, cols, cell_width_px, cell_height_px);
                    }
                    return true;
                }
                if let Some(ClientConnection {
                    mode: ClientConnectionMode::TerminalObserve { .. },
                    terminal_size,
                    cell_size,
                    render_state,
                    ..
                }) = self.clients.get_mut(&client_id)
                {
                    *terminal_size = (cols, rows);
                    *cell_size = crate::kitty_graphics::HostCellSize {
                        width_px: cell_width_px,
                        height_px: cell_height_px,
                    };
                    render_state.reset_baseline();
                    return true;
                }
                if let Some(client) = self.clients.get_mut(&client_id) {
                    client.terminal_size = (cols, rows);
                    client.cell_size = crate::kitty_graphics::HostCellSize {
                        width_px: cell_width_px,
                        height_px: cell_height_px,
                    };
                    client.render_state.reset_baseline();
                }
                self.promote_client_to_foreground(client_id);
                self.resize_app_client_workspace_to_client(client_id, true);
                let _ = self.publish_link_runtime_state_if_changed();
                true
            }
            ServerEvent::ClientReconnectArrived { client_id, target } => {
                let reject = |this: &mut Self, error: &str| {
                    this.send_to_client(
                        client_id,
                        ServerOutput::ReconnectAccepted {
                            error: Some(error.into()),
                        },
                    );
                };
                if !self
                    .clients
                    .get(&client_id)
                    .is_some_and(|client| client.provisional_reconnect)
                {
                    reject(self, "reconnect client was not provisional");
                    return true;
                }
                if target.validate().is_err() {
                    reject(self, "invalid reconnect target");
                    return true;
                }
                if self.reconnect_session != target.session.session {
                    reject(self, "reconnect target does not match destination session");
                    return true;
                }
                let workspace_id = target.workspace_id.clone();
                if workspace_id.is_none() {
                    let active_workspace_id = self.app_state_active_workspace_id();
                    let selected_workspace_id = self.selected_workspace_id();
                    if let Some(surface) = self
                        .clients
                        .get_mut(&client_id)
                        .and_then(|client| client.surface.as_mut())
                    {
                        surface.active_workspace_id = active_workspace_id;
                        surface.selected_workspace_id = selected_workspace_id;
                    }
                }
                let applied = self
                    .with_shared_app_state(client_id, |this| {
                        if let Some(workspace_id) = workspace_id.as_deref() {
                            this.app
                                .focus_workspace_by_id(workspace_id)
                                .map_err(|_| "reconnect workspace was not found")?;
                        } else if let Some(workspace_id) = this
                            .app
                            .state
                            .active
                            .and_then(|index| this.app.state.workspaces.get(index))
                            .map(|workspace| workspace.id.clone())
                        {
                            let _ = this.app.renew_workspace_lifecycle(
                                &workspace_id,
                                crate::workspace_lifecycle::unix_now(),
                                "client_attach",
                            );
                        }
                        this.app.state.control_plane.current_connection =
                            Some(target.session.connection.clone());
                        this.app.state.control_plane.current_session = Some(target.session.clone());
                        this.app.state.control_plane.reconnect_retry_target = None;
                        this.app.state.control_plane.error = None;
                        Ok(())
                    })
                    .unwrap_or(Err("reconnect client surface is unavailable"));
                if let Err(error) = applied {
                    reject(self, error);
                    return true;
                }
                if let Some(client) = self.clients.get_mut(&client_id) {
                    client.provisional_reconnect = false;
                    if workspace_id.is_some() {
                        if let Some(surface) = client.surface.as_mut() {
                            surface.workspace_claimed = true;
                        }
                    }
                }
                self.promote_client_to_foreground(client_id);
                self.resize_app_client_workspace_to_client(client_id, true);
                let _ = self.publish_link_runtime_state_if_changed();
                info!(
                    client_id,
                    connection = target.session.connection,
                    session = target.session.session,
                    workspace_id = target.workspace_id.as_deref().unwrap_or(""),
                    "client reconnect arrived"
                );
                self.send_to_client(client_id, ServerOutput::ReconnectAccepted { error: None });
                true
            }
            ServerEvent::ClientReconnectResult {
                client_id,
                claimed_client_id,
                epoch,
                target,
                error,
            } => {
                if target.validate().is_err() {
                    warn!(client_id, "ignored invalid reconnect result target");
                    return false;
                }
                let accepted = claimed_client_id == client_id
                    && self.clients.get(&client_id).is_some_and(|client| {
                        client.surface.as_ref().is_some_and(|surface| {
                            surface.control_plane.reconnect_epoch == epoch
                                && surface.control_plane.pending_reconnect.as_ref() == Some(&target)
                        })
                    });
                if !accepted {
                    warn!(
                        client_id,
                        claimed_client_id, epoch, "ignored stale or misrouted reconnect result"
                    );
                    return false;
                }
                info!(
                    client_id,
                    connection = target.session.connection,
                    session = target.session.session,
                    ?error,
                    "client reconnect result received"
                );
                let _ = self.with_shared_app_state(client_id, |this| {
                    this.app.state.control_plane.pending_reconnect = None;
                    if let Some(error) = error {
                        this.app.state.control_plane.reconnect_retry_target = Some(target);
                        this.app.state.control_plane.error = Some(error.clone());
                        this.app.state.toast = Some(crate::app::state::ToastNotification {
                            kind: crate::app::state::ToastKind::NeedsAttention,
                            title: "Session switch failed".into(),
                            context: error,
                            position: None,
                            target: None,
                        });
                    } else {
                        this.app.state.control_plane.current_connection =
                            Some(target.session.connection.clone());
                        this.app.state.control_plane.current_session = Some(target.session);
                        this.app.state.control_plane.reconnect_retry_target = None;
                        this.app.state.control_plane.error = None;
                    }
                });
                true
            }
            ServerEvent::ClientControlPlaneResult {
                client_id,
                claimed_client_id,
                epoch,
                request_id,
                catalog,
                reconnect,
                error,
            } => self
                .with_shared_app_state(client_id, |this| {
                    this.apply_client_control_plane_result(
                        client_id,
                        claimed_client_id,
                        epoch,
                        request_id,
                        catalog,
                        reconnect,
                        error,
                    )
                })
                .unwrap_or(false),
            ServerEvent::ClientDetach { client_id } => {
                info!(client_id, "client detached");
                self.send_terminal_stream_detach_shutdown(client_id);
                self.remove_client_and_resize_if_needed(client_id);
                true
            }
            ServerEvent::ClientDisconnected { client_id } => {
                info!(client_id, "Axis Link client disconnected");
                self.remove_link_client(client_id);
                true
            }
            ServerEvent::ClientDrainReady { client_id, ready } => {
                debug!(
                    client_id,
                    active_requests = ready.active_request_ids.len(),
                    active_streams = ready.active_stream_ids.len(),
                    "client reconnect drain ready recorded"
                );
                false
            }
            ServerEvent::ClientWriterDrained { client_id } => {
                let Some(client) = self.clients.get_mut(&client_id) else {
                    return false;
                };
                if client.render_pending {
                    client.render_pending = false;
                    true
                } else {
                    false
                }
            }
            ServerEvent::ShutdownSignal(signal) => {
                self.request_shutdown(ShutdownCause::Signal(signal));
                false
            }
        }
    }

    fn ignore_client_event_during_handoff(ev: &ServerEvent) -> bool {
        !matches!(
            ev,
            ServerEvent::AutomationConnected { .. }
                | ServerEvent::AutomationDisconnected { .. }
                | ServerEvent::LinkOutboundReadyAfterCleanup
                | ServerEvent::ClientConnected { .. }
                | ServerEvent::ClientReconnectArrived { .. }
                | ServerEvent::ClientReconnectResult { .. }
                | ServerEvent::ClientControlPlaneResult { .. }
                | ServerEvent::ClientDisconnected { .. }
                | ServerEvent::ClientWriterDrained { .. }
                | ServerEvent::ClientDrainReady { .. }
                | ServerEvent::ShutdownSignal(_)
        )
    }

    /// Drains API requests with shutdown awareness.
    ///
    /// During shutdown, remaining requests get a `server_unavailable` error.
    fn drain_api_requests_with_shutdown_check(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.app.api_rx.try_recv() {
            changed |= self.handle_api_request_with_shutdown_check(msg);
        }
        changed
    }

    /// Handles a single API request with shutdown awareness.
    ///
    /// Also forwards any toast/sound notifications that result from the API
    /// request to connected clients. API methods like `pane.report_agent`
    /// trigger internal events that may set toast state or would normally
    /// play sounds — in headless mode we forward these to clients instead.
    fn handle_api_request_with_shutdown_check(&mut self, msg: api::ApiRequestMessage) -> bool {
        self.handle_api_request_with_shutdown_check_inner(msg, false)
    }

    fn poll_link_stop_response_ack(&mut self) {
        let Some(pending) = &self.pending_link_stop_response_ack else {
            return;
        };
        match pending.receiver.try_recv() {
            Ok(Ok(())) => {}
            Ok(Err(error)) => warn!(%error, "server stop response writer failed; shutting down"),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                warn!("server stop response writer disconnected; shutting down")
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
        }
        let cause = self
            .pending_link_stop_response_ack
            .take()
            .expect("pending stop response acknowledgment")
            .cause;
        self.request_shutdown(cause);
    }

    fn poll_update_activation_response_ack(&mut self) {
        let Some(pending) = &self.pending_update_activation else {
            return;
        };
        let Some(receiver) = pending.receiver.as_ref() else {
            return;
        };
        let failure = match receiver.try_recv() {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(format!("activation response write failed: {error}")),
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                Some("activation response writer disconnected".into())
            }
            Err(std::sync::mpsc::TryRecvError::Empty) if Instant::now() >= pending.deadline => {
                Some("activation response drain acknowledgment timed out".into())
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
        };
        if let Some(failure) = failure {
            self.fail_pending_update_activation(&failure);
            return;
        }
        let pending = self
            .pending_update_activation
            .take()
            .expect("pending update activation");
        let transaction_id = pending.transaction_id;
        if let Err(error) =
            self.perform_update_activation(&transaction_id, pending.owner_attachment_id)
        {
            warn!(%error, %transaction_id, "transactional update activation failed");
            if let Some(coordinator) = self.update_coordinator_mut() {
                let _ = coordinator.fail(&transaction_id);
            }
            let _ = self.publish_update_status();
        } else {
            self.request_shutdown(ShutdownCause::Handoff);
        }
    }

    fn fail_pending_update_activation(&mut self, reason: &str) {
        let Some(pending) = self.pending_update_activation.take() else {
            return;
        };
        warn!(transaction_id = %pending.transaction_id, %reason, "update activation response fence failed");
        if let Some(coordinator) = self.update_coordinator_mut() {
            let _ = coordinator.fail(&pending.transaction_id);
        }
        let _ = self.publish_update_status();
    }

    fn handle_api_request_with_shutdown_check_inner(
        &mut self,
        msg: api::ApiRequestMessage,
        skip_default_workspace_for_request: bool,
    ) -> bool {
        if self.shutting_down {
            // During shutdown, respond with server_unavailable.
            let response = serde_json::to_string(&api::schema::ErrorResponse {
                id: msg.request.id,
                error: api::schema::ErrorBody {
                    code: "server_unavailable".into(),
                    message: "server is shutting down".into(),
                },
            })
            .unwrap_or_else(|_| {
                r#"{"id":"","error":{"code":"server_unavailable","message":"server is shutting down"}}"#
                    .to_string()
            });
            let _ = msg.respond_to.send(response);
            return false;
        }

        if let api::schema::Method::ServerLiveHandoff(params) = &msg.request.method {
            let result = self.perform_live_handoff(params.clone());
            let handoff_succeeded = result.is_ok();
            let response = match result {
                Ok(()) => serde_json::to_string(&api::schema::SuccessResponse {
                    id: msg.request.id,
                    result: api::schema::ResponseResult::Ok {},
                }),
                Err(err) => serde_json::to_string(&api::schema::ErrorResponse {
                    id: msg.request.id,
                    error: api::schema::ErrorBody {
                        code: "handoff_failed".into(),
                        message: err.to_string(),
                    },
                }),
            }
            .unwrap_or_else(|_| "{}".to_string());
            let _ = msg.respond_to.send(response);
            if handoff_succeeded {
                self.request_shutdown(ShutdownCause::Handoff);
            }
            return true;
        }

        if matches!(&msg.request.method, api::schema::Method::ServerStop(_)) {
            let response = serde_json::to_string(&api::schema::SuccessResponse {
                id: msg.request.id.clone(),
                result: api::schema::ResponseResult::Ok {},
            })
            .unwrap_or_else(|_| "{}".to_string());
            let _ = msg.respond_to.send(response);
            let cause = ShutdownCause::Api {
                request_id: msg.request.id,
            };
            if let Some(receiver) = msg.response_written {
                self.pending_link_stop_response_ack =
                    Some(PendingStopResponseAck { receiver, cause });
            } else {
                self.request_shutdown(cause);
            }
            return true;
        }

        if let api::schema::Method::NotificationShow(params) = &msg.request.method {
            let response =
                self.handle_notification_show_api(msg.request.id.clone(), params.clone());
            let _ = msg.respond_to.send(response);
            return true;
        }

        // Integration tests need to drive the real client reconnect loop without
        // automating the control-plane overlay. Release builds do not compile
        // this test-only request path.
        #[cfg(debug_assertions)]
        if std::env::var_os("AXIS_TEST_RECONNECT_API").is_some() {
            if let api::schema::Method::PaneSendInput(params) = &msg.request.method {
                if params.pane_id == "__axis_test_reconnect__" {
                    let mut target = params.text.splitn(2, ':');
                    let connection = target.next().unwrap_or_default();
                    let session = target.next().unwrap_or_default();
                    let response = if connection.is_empty() || session.is_empty() {
                        serde_json::to_string(&api::schema::ErrorResponse {
                            id: msg.request.id.clone(),
                            error: api::schema::ErrorBody {
                                code: "invalid_params".into(),
                                message: "test reconnect target must be connection:session".into(),
                            },
                        })
                        .unwrap_or_else(|_| "{}".into())
                    } else if let Some(client_id) = self.foreground_client_id {
                        info!(client_id, connection, session, "test reconnect requested");
                        let target = crate::control_plane::ReconnectTarget::session_only(
                            crate::control_plane::SessionRef {
                                connection: connection.to_owned(),
                                session: session.to_owned(),
                            },
                        );
                        let epoch = self
                            .clients
                            .get_mut(&client_id)
                            .and_then(|client| client.surface.as_mut())
                            .map(|surface| {
                                surface.control_plane.reconnect_epoch =
                                    surface.control_plane.reconnect_epoch.wrapping_add(1);
                                surface.control_plane.pending_reconnect = Some(target.clone());
                                surface.control_plane.reconnect_epoch
                            })
                            .unwrap_or(0);
                        self.send_to_client(
                            client_id,
                            ServerOutput::Reconnect {
                                client_id,
                                epoch,
                                target,
                            },
                        );
                        serde_json::to_string(&api::schema::SuccessResponse {
                            id: msg.request.id.clone(),
                            result: api::schema::ResponseResult::Ok {},
                        })
                        .unwrap_or_else(|_| "{}".into())
                    } else {
                        serde_json::to_string(&api::schema::ErrorResponse {
                            id: msg.request.id.clone(),
                            error: api::schema::ErrorBody {
                                code: "client_not_found".into(),
                                message: "no foreground client is connected".into(),
                            },
                        })
                        .unwrap_or_else(|_| "{}".into())
                    };
                    let _ = msg.respond_to.send(response);
                    return true;
                }
            }
        }

        if matches!(&msg.request.method, api::schema::Method::BrowserOpen(_)) {
            let response = serde_json::to_string(&api::schema::ErrorResponse {
                id: msg.request.id,
                error: api::schema::ErrorBody {
                    code: "unsupported_operation".into(),
                    message: "browser.open requires an initiating Axis Link attachment".into(),
                },
            })
            .unwrap_or_else(|_| "{}".into());
            let _ = msg.respond_to.send(response);
            return false;
        }

        match &msg.request.method {
            api::schema::Method::ClientWindowTitleSet(params) => {
                let response = self.handle_client_window_title_api(
                    msg.request.id.clone(),
                    Some(params.title.clone()),
                );
                let _ = msg.respond_to.send(response);
                return true;
            }
            api::schema::Method::ClientWindowTitleClear(_) => {
                let response = self.handle_client_window_title_api(msg.request.id.clone(), None);
                let _ = msg.respond_to.send(response);
                return true;
            }
            _ => {}
        }

        let mut changed = api::request_changes_ui(&msg.request);
        let skip_default_workspace = skip_default_workspace_for_request
            || matches!(
                &msg.request.method,
                api::schema::Method::ServerStop(_) | api::schema::Method::ServerLiveHandoff(_)
            );
        changed |= self.drain_all_internal_events_with_forwarding();

        // Capture toast and effective pane states before the API call so we can
        // forward resulting client-local notifications. API requests like
        // pane.report_agent trigger handle_internal_event internally, which
        // bypasses drain_internal_events_with_forwarding. Headless mode disables
        // local sound playback, so sound notifications need to be forwarded here.
        let toast_before = self.app.state.toast.clone();
        let pane_states_before: Vec<(
            usize,
            crate::layout::PaneId,
            crate::detect::AgentState,
            Option<String>,
        )> = {
            let terminals = &self.app.state.terminals;
            self.app
                .state
                .workspaces
                .iter()
                .enumerate()
                .flat_map(|(ws_idx, ws)| {
                    ws.tabs.iter().flat_map(move |tab| {
                        tab.panes.iter().filter_map(move |(&pane_id, pane)| {
                            terminals.get(&pane.attached_terminal_id).map(|terminal| {
                                (
                                    ws_idx,
                                    pane_id,
                                    terminal.state,
                                    terminal.effective_agent_label().map(str::to_string),
                                )
                            })
                        })
                    })
                })
                .collect()
        };

        self.sync_foreground_client_state();
        if let api::schema::Method::WorkspaceCollect(target) = msg.request.method.clone() {
            let _ = self.app.start_workspace_collection(
                Some(msg.request.id),
                Some(msg.respond_to),
                target,
                "manual_collect",
            );
            return true;
        }
        if matches!(
            &msg.request.method,
            api::schema::Method::WorktreeCreate(_) | api::schema::Method::WorktreeRemove(_)
        ) {
            let deferred_changed = self
                .app
                .handle_deferred_worktree_api_request(msg.request, msg.respond_to);
            return changed | deferred_changed;
        }
        let response = if matches!(
            &msg.request.method,
            api::schema::Method::ServerReloadConfig(_)
        ) {
            let report = self.reload_server_config(true);
            serde_json::to_string(&api::schema::SuccessResponse {
                id: msg.request.id.clone(),
                result: api::schema::ResponseResult::ConfigReload {
                    status: report.status,
                    diagnostics: report.diagnostics,
                },
            })
            .unwrap_or_else(|err| {
                serde_json::to_string(&api::schema::ErrorResponse {
                    id: String::new(),
                    error: api::schema::ErrorBody {
                        code: "serialization_error".into(),
                        message: err.to_string(),
                    },
                })
                .unwrap_or_else(|_| "{}".to_string())
            })
        } else {
            self.app
                .handle_api_request_after_internal_events_drained(msg.request)
        };
        let _ = msg.respond_to.send(response);

        // Forward new toast state only when a client-local delivery mode is selected.
        // Axis delivery renders the toast in-frame and must not ask clients to
        // show a terminal or system notification.
        let toast_after = self.app.state.toast.clone();
        let forwarded_toast_from_state = if should_forward_toast_to_clients(
            self.app.state.toast_config.delivery,
        ) && toast_after.is_some()
            && toast_after != toast_before
        {
            if let Some(toast) = &toast_after {
                debug!(title = %toast.title, body = %toast.context, "forwarding toast notification from API request");
                self.send_notify_to_foreground_client(
                    toast_notify_kind(self.app.state.toast_config.delivery)
                        .expect("toast forwarding requires a client notification kind"),
                    &toast.title,
                    non_empty_body(&toast.context),
                );
                true
            } else {
                false
            }
        } else {
            false
        };

        // Forward notifications for effective pane state changes that occurred
        // during the API request. Hook authority is already folded into
        // pane.state, so raw hook transitions must not produce separate sounds.
        for (ws_idx, pane_id, prev_state, prev_agent_label) in &pane_states_before {
            let pane_after = self
                .app
                .state
                .workspaces
                .get(*ws_idx)
                .and_then(|ws| ws.tabs.iter().find_map(|tab| tab.panes.get(pane_id)));

            let Some(pane_after) = pane_after else {
                continue;
            };

            let Some(terminal_after) = self
                .app
                .state
                .terminals
                .get(&pane_after.attached_terminal_id)
            else {
                continue;
            };

            let new_state = terminal_after.state;
            if new_state == *prev_state {
                continue;
            }

            let workspace_id = self
                .app
                .state
                .workspaces
                .get(*ws_idx)
                .map(|ws| ws.id.clone());
            let is_active_tab = self.pane_is_in_workspace_active_tab(*ws_idx, *pane_id);
            let suppress_active_tab_notifications = self
                .active_tab_suppresses_notifications_for_workspace(
                    workspace_id.as_deref(),
                    is_active_tab,
                );

            let agent = terminal_after.effective_known_agent();
            let agent_label = terminal_after.effective_agent_label().map(str::to_string);

            debug!(
                ws_idx,
                pane_id = pane_id.raw(),
                prev_state = ?prev_state,
                new_state = ?new_state,
                agent = ?agent,
                "pane effective state changed during API request, checking notification"
            );

            if !forwarded_toast_from_state
                && self.app.state.toast_config.delay_seconds == 0
                && should_forward_toast_to_clients(self.app.state.toast_config.delivery)
            {
                if let Some(kind) =
                    crate::app::actions::notification_toast_for_state_change_with_agent_labels(
                        suppress_active_tab_notifications,
                        *prev_state,
                        new_state,
                        prev_agent_label.as_deref(),
                        agent_label.as_deref(),
                    )
                {
                    if let Some(agent_label) = self
                        .app
                        .state
                        .terminals
                        .get(&pane_after.attached_terminal_id)
                        .and_then(|terminal| terminal.effective_agent_label())
                    {
                        let event_text = match kind {
                            crate::app::state::ToastKind::NeedsAttention => "needs attention",
                            crate::app::state::ToastKind::Finished => "finished",
                            crate::app::state::ToastKind::UpdateInstalled => "updated",
                        };
                        let workspace_label = self.app.state.workspaces[*ws_idx].display_name_from(
                            &self.app.state.terminals,
                            &self.app.terminal_runtimes,
                        );
                        let context = crate::app::actions::notification_context(
                            &self.app.state.workspaces[*ws_idx],
                            &workspace_label,
                            *ws_idx,
                            *pane_id,
                        );
                        if let Some(workspace_id) = workspace_id.as_deref() {
                            self.send_notify_to_workspace_owner(
                                workspace_id,
                                toast_notify_kind(self.app.state.toast_config.delivery)
                                    .expect("toast forwarding requires a client notification kind"),
                                format!("{agent_label} {event_text}"),
                                non_empty_body(&context),
                            );
                        } else {
                            self.send_notify_to_foreground_client(
                                toast_notify_kind(self.app.state.toast_config.delivery)
                                    .expect("toast forwarding requires a client notification kind"),
                                format!("{agent_label} {event_text}"),
                                non_empty_body(&context),
                            );
                        }
                    }
                }
            }

            // Forward sound notification when server-side sound policy allows it.
            // Clients still decide locally whether they can execute the side effect.
            if self.app.state.toast_config.delay_seconds == 0 && self.app.state.sound.allows(agent)
            {
                if let Some(sound) =
                    crate::app::actions::notification_sound_for_state_change_with_agent_labels(
                        suppress_active_tab_notifications,
                        *prev_state,
                        new_state,
                        prev_agent_label.as_deref(),
                        agent_label.as_deref(),
                    )
                {
                    debug!(sound = ?sound, "forwarding sound notification from API request");
                    if let Some(workspace_id) = workspace_id.as_deref() {
                        self.send_notify_to_workspace_owner(
                            workspace_id,
                            protocol::NotifyKind::Sound,
                            sound_notify_message(sound),
                            None,
                        );
                    } else {
                        self.send_notify_to_foreground_client(
                            protocol::NotifyKind::Sound,
                            sound_notify_message(sound),
                            None,
                        );
                    }
                }
            }
        }

        if !skip_default_workspace
            && latest_app_client(&self.clients).is_some()
            && self.app.ensure_default_workspace()
        {
            changed = true;
        }
        if changed {
            changed |= self.adopt_server_workspace_for_unclaimed_clients();
        }

        changed
    }

    fn stream_host_mouse_capture_mode(&mut self) {
        let client_ids = self
            .clients
            .iter()
            .filter_map(|(&client_id, client)| client.is_full_app_client().then_some(client_id))
            .collect::<Vec<_>>();
        let mut broken_clients: Vec<u64> = Vec::new();
        for client_id in client_ids {
            let Some(enabled) = self.with_shared_app_state(client_id, |this| {
                this.app
                    .state
                    .should_capture_host_mouse_from(&this.app.terminal_runtimes)
            }) else {
                continue;
            };
            let attachment_id = self
                .link_attachments
                .get(&client_id)
                .copied()
                .unwrap_or_else(|| fallback_attachment_id(client_id));
            let Some(client) = self.clients.get_mut(&client_id) else {
                continue;
            };
            if client.host_mouse_capture_active == Some(enabled) {
                continue;
            }
            let Some(writer) = &client.writer else {
                continue;
            };
            let Some(outbound) = Self::outbound_for_writer(
                writer,
                attachment_id,
                &ServerOutput::MouseCapture { enabled },
            ) else {
                continue;
            };
            if writer.control.send(outbound).is_err() {
                debug!(
                    client_id,
                    "client writer channel closed during mouse capture update"
                );
                broken_clients.push(client_id);
                continue;
            }
            client.host_mouse_capture_active = Some(enabled);
        }

        for client_id in broken_clients {
            self.remove_client_and_resize_if_needed(client_id);
        }
        self.sync_foreground_client_state();
    }

    fn stream_host_prefix_input_source(&mut self) {
        let owner = self.foreground_full_app_client_id();
        let active = self.app.state.switch_ascii_input_source_in_prefix
            && self.app.state.mode.wants_ascii_input();
        let client_ids = self.clients.keys().copied().collect::<Vec<_>>();
        let mut broken_clients = Vec::new();

        for client_id in client_ids {
            let Some(client) = self.clients.get(&client_id) else {
                continue;
            };
            if !client.is_full_app_client() {
                continue;
            }
            let is_owner = owner == Some(client_id);
            let desired = is_owner && active;
            // Fresh background attachments never receive stale host controls. The current owner
            // always receives current state, including a restore after reconnect.
            if client.host_prefix_input_source_active == Some(desired)
                || (!is_owner && client.host_prefix_input_source_active.is_none())
            {
                continue;
            }
            let Some(writer) = client.writer.as_ref() else {
                continue;
            };
            let attachment_id = self
                .link_attachments
                .get(&client_id)
                .copied()
                .unwrap_or_else(|| fallback_attachment_id(client_id));
            let Some(outbound) = Self::outbound_for_writer(
                writer,
                attachment_id,
                &ServerOutput::PrefixInputSource { active: desired },
            ) else {
                continue;
            };
            if writer.control.send(outbound).is_err() {
                broken_clients.push(client_id);
                continue;
            }
            if let Some(client) = self.clients.get_mut(&client_id) {
                client.host_prefix_input_source_active = Some(desired);
            }
        }

        for client_id in broken_clients {
            self.remove_client_and_resize_if_needed(client_id);
        }
    }

    /// Renders the current state to client-sized virtual buffers and streams
    /// frames to all connected clients.
    fn render_retained_pty_update_and_stream(&mut self) -> bool {
        crate::render_prof::event("retained.attempt");
        let retained_started = crate::render_prof::timer();
        macro_rules! retained_fallback {
            ($reason:literal) => {{
                crate::render_prof::event(concat!("retained_fallback.", $reason));
                crate::render_prof::duration_since("retained.total", retained_started);
                return false;
            }};
        }

        let render_targets = render_targets(&self.clients, self.foreground_client_id);
        let [(client_id, (cols, rows), cell_size, _is_foreground, mode)] =
            render_targets.as_slice()
        else {
            retained_fallback!("multiple_or_no_target");
        };
        if !matches!(mode, ClientConnectionMode::App) {
            retained_fallback!("not_app_client");
        }
        let client_id = *client_id;
        let (cols, rows) = (*cols, *rows);
        let cell_size = *cell_size;

        self.with_shared_app_state(client_id, |this| {
            macro_rules! retained_fallback {
                ($reason:literal) => {{
                    crate::render_prof::event(concat!("retained_fallback.", $reason));
                    crate::render_prof::duration_since("retained.total", retained_started);
                    return false;
                }};
            }
            macro_rules! retained_success {
                ($reason:literal) => {{
                    crate::render_prof::event("retained.success");
                    crate::render_prof::event(concat!("retained_success.", $reason));
                    crate::render_prof::duration_since("retained.total", retained_started);
                    return true;
                }};
            }

            if !this.retained_pty_update_allowed_by_app_state() {
                retained_fallback!("unsafe_app_state");
            }

            let Some(client) = this.clients.get(&client_id) else {
                retained_fallback!("client_missing");
            };
            if client.render_pending {
                retained_fallback!("render_pending");
            }
            if this.app.state.kitty_graphics_enabled && !client.graphics_cache.is_empty() {
                retained_fallback!("graphics_cache_active");
            }
            if client.graphics_surface_reset_pending {
                retained_fallback!("graphics_surface_reset");
            }
            if this.app.state.kitty_graphics_enabled
                && cell_size.is_known()
                && crate::kitty_graphics::has_visible_pane_graphics(
                    &this.app.state,
                    &this.app.terminal_runtimes,
                    cell_size,
                )
            {
                retained_fallback!("visible_kitty_graphics");
            }
            let Some(mut frame) = client.render_state.last_frame().cloned() else {
                retained_fallback!("no_last_frame");
            };
            if frame.width != cols || frame.height != rows {
                retained_fallback!("frame_size_mismatch");
            }
            frame.graphics.clear();

            let Some(ws_idx) = this.app.state.active else {
                retained_fallback!("no_active_workspace");
            };
            let pane_infos = this.app.state.view.pane_infos.clone();
            if pane_infos.is_empty() {
                retained_fallback!("no_pane_info");
            }

            let mut touched = false;
            for info in pane_infos {
                if !rect_fits_frame(info.inner_rect, &frame) {
                    retained_fallback!("pane_rect_outside_frame");
                }
                let Some(runtime) = this.app.state.runtime_for_pane_in_workspace(
                    &this.app.terminal_runtimes,
                    ws_idx,
                    info.id,
                ) else {
                    retained_fallback!("missing_runtime");
                };
                match runtime.collect_dirty_patch(info.inner_rect.width, info.inner_rect.height) {
                    crate::pane::TerminalDirtyPatchOutcome::Clean => {
                        crate::render_prof::event("retained.pane_clean");
                    }
                    crate::pane::TerminalDirtyPatchOutcome::Fallback => {
                        retained_fallback!("dirty_patch_fallback");
                    }
                    crate::pane::TerminalDirtyPatchOutcome::Patch(patch) => {
                        crate::render_prof::event("retained.pane_patch");
                        crate::render_prof::counter("retained.patch_rows", patch.rows.len() as u64);
                        if dirty_patch_intersects_hyperlinks(&frame, info.inner_rect, &patch) {
                            retained_fallback!("hyperlink_intersection");
                        }
                        if !apply_terminal_dirty_patch(&mut frame, info.inner_rect, patch) {
                            retained_fallback!("patch_apply_failed");
                        }
                        touched = true;
                    }
                }
            }

            let previous_cursor = frame.cursor.clone();
            frame.cursor = crate::server::render_stream::focused_terminal_cursor(
                &this.app.state,
                &this.app.terminal_runtimes,
            );
            let cursor_changed = frame.cursor != previous_cursor;

            if !touched && !cursor_changed {
                retained_success!("clean_no_cursor_change");
            }

            let mut broken_clients = Vec::new();
            let sent = this.send_retained_frame_to_client(client_id, frame, &mut broken_clients);
            for broken_client in broken_clients {
                this.remove_client_and_resize_if_needed(broken_client);
            }
            if sent {
                retained_success!("sent");
            }
            retained_fallback!("send_failed");
        })
        .unwrap_or(false)
    }

    fn retained_pty_update_allowed_by_app_state(&self) -> bool {
        self.app.state.mode == app::Mode::Terminal
            && self.app.state.selection.is_none()
            && self.app.state.copy_mode.is_none()
            && self.app.state.context_menu.is_none()
            && self.app.state.toast.is_none()
            && self.app.state.copy_feedback.is_none()
            && !self.app.full_redraw_pending
    }

    fn render_app_frame_for_client(
        &mut self,
        client_id: u64,
        area: Rect,
        cell_size: crate::kitty_graphics::HostCellSize,
        resize_panes: bool,
    ) -> Option<FrameData> {
        self.with_shared_app_state(client_id, |this| {
            this.sync_client_host_state(Some(client_id));
            let render_started = crate::render_prof::timer();
            let (buffer, cursor) = if this.app.state.kitty_graphics_enabled && cell_size.is_known()
            {
                crate::server::render_stream::render_virtual_with_runtime_registry(
                    &mut this.app.state,
                    &this.app.terminal_runtimes,
                    area,
                    resize_panes,
                    cell_size,
                )
            } else {
                crate::server::render_stream::render_virtual_with_runtime_registry(
                    &mut this.app.state,
                    &this.app.terminal_runtimes,
                    area,
                    resize_panes,
                    crate::kitty_graphics::HostCellSize::default(),
                )
            };
            crate::render_prof::duration_since("full_render.render_virtual", render_started);
            let hyperlinks_started = crate::render_prof::timer();
            let hyperlinks = crate::server::render_stream::visible_hyperlinks(
                &this.app.state,
                &this.app.terminal_runtimes,
            );
            crate::render_prof::duration_since(
                "full_render.visible_hyperlinks",
                hyperlinks_started,
            );
            let frame_started = crate::render_prof::timer();
            let frame =
                FrameData::from_ratatui_buffer_with_hyperlinks(&buffer, cursor, &hyperlinks);
            crate::render_prof::duration_since("full_render.frame_build", frame_started);
            frame
        })
    }

    fn send_retained_frame_to_client(
        &mut self,
        client_id: u64,
        frame: FrameData,
        broken_clients: &mut Vec<u64>,
    ) -> bool {
        let Some(client) = self.clients.get_mut(&client_id) else {
            crate::render_prof::event("retained_send_fallback.client_missing");
            return false;
        };
        let Some(writer) = client.writer.as_ref().cloned() else {
            crate::render_prof::event("retained_send_fallback.writer_missing");
            return false;
        };
        let prepare_started = crate::render_prof::timer();
        let Some(prepared) = client.render_state.prepare_frame(frame) else {
            client.render_pending = false;
            crate::render_prof::event("retained_send.skip_identical");
            crate::render_prof::duration_since("retained_send.prepare_frame", prepare_started);
            return true;
        };
        crate::render_prof::duration_since("retained_send.prepare_frame", prepare_started);
        let serialize_started = crate::render_prof::timer();
        let Some(serialized) =
            Self::render_outbound_for_writer(&writer, &client.render_state, &prepared)
        else {
            return false;
        };
        crate::render_prof::duration_since("retained_send.serialize", serialize_started);

        let send_started = crate::render_prof::timer();
        match writer.render.try_send(serialized) {
            Ok(()) => {
                client.render_pending = false;
                client.render_state.commit_sent_frame(prepared);
                crate::render_prof::event("retained_send.sent");
                crate::render_prof::duration_since("retained_send.try_send", send_started);
                true
            }
            Err(std::sync::mpsc::TrySendError::Full(_)) => {
                client.render_pending = true;
                crate::render_prof::event("retained_send_fallback.queue_full");
                crate::render_prof::duration_since("retained_send.try_send", send_started);
                debug!(
                    client_id,
                    "render queue full, deferring latest retained frame"
                );
                false
            }
            Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                debug!(client_id, "client writer channel closed, marking as broken");
                broken_clients.push(client_id);
                crate::render_prof::event("retained_send_fallback.writer_disconnected");
                crate::render_prof::duration_since("retained_send.try_send", send_started);
                false
            }
        }
    }

    pub(crate) fn begin_client_effect(
        &self,
        key: crate::protocol::axis_link_v1::runtime::OperationKey,
        effect: crate::protocol::axis_link_v1::generated::ClientEffect,
        success: crate::protocol::axis_link_v1::runtime::ServiceCompletion,
    ) -> Result<(), crate::protocol::axis_link_v1::generated::ErrorCode> {
        self.link_runtime
            .lock()
            .map_err(|_| crate::protocol::axis_link_v1::generated::ErrorCode::Unavailable)?
            .begin_client_effect(key, effect, success)
    }

    pub(crate) fn owner_effect_target(
        &self,
        key: crate::protocol::axis_link_v1::runtime::OperationKey,
        workspace_id: &str,
        pane_id: &str,
        ownership_generation: u64,
        explicit_target: Option<[u8; 16]>,
    ) -> Result<Option<([u8; 16], u64)>, crate::protocol::axis_link_v1::generated::ErrorCode> {
        self.link_runtime
            .lock()
            .map_err(|_| crate::protocol::axis_link_v1::generated::ErrorCode::Unavailable)?
            .owner_effect_target(
                key,
                workspace_id,
                pane_id,
                ownership_generation,
                explicit_target,
            )
    }

    pub(crate) fn client_effect_target(
        &self,
        attachment_id: [u8; 16],
    ) -> Result<(String, String, u64), crate::protocol::axis_link_v1::generated::ErrorCode> {
        let is_full_app = self.link_attachments.iter().any(|(client_id, candidate)| {
            *candidate == attachment_id
                && self
                    .clients
                    .get(client_id)
                    .is_some_and(|client| client.is_full_app_client())
        });
        if !is_full_app {
            return Err(crate::protocol::axis_link_v1::generated::ErrorCode::PermissionDenied);
        }
        self.link_runtime
            .lock()
            .map_err(|_| crate::protocol::axis_link_v1::generated::ErrorCode::Unavailable)?
            .client_effect_target(attachment_id)
            .map_err(|_| crate::protocol::axis_link_v1::generated::ErrorCode::Unavailable)?
            .ok_or(crate::protocol::axis_link_v1::generated::ErrorCode::PermissionDenied)
    }

    fn handle_link_operation(
        &mut self,
        operation: crate::server::link_operations::ScheduledOperation,
    ) {
        let key = operation.key;
        let cancellation = operation.context.cancellation.clone();
        let valid = self
            .link_runtime
            .lock()
            .map_err(|_| crate::protocol::axis_link_v1::generated::ErrorCode::Unavailable)
            .and_then(|runtime| runtime.validate_scheduled_operation(key));
        let dispatch = match valid {
            Ok(()) if !operation.context.cancellation.is_cancelled() => {
                crate::server::link_operations::dispatch(self, operation)
            }
            Ok(()) => crate::server::link_operations::OperationDispatch::Complete(Box::new(Err(
                crate::protocol::axis_link_v1::generated::ErrorCode::Cancelled,
            ))),
            Err(error) => {
                crate::server::link_operations::OperationDispatch::Complete(Box::new(Err(error)))
            }
        };
        match dispatch {
            crate::server::link_operations::OperationDispatch::Complete(completion) => {
                self.complete_link_operation(key, *completion);
            }
            crate::server::link_operations::OperationDispatch::Deferred(operation) => {
                self.deferred_link_operations
                    .push((key, operation, cancellation));
            }
            crate::server::link_operations::OperationDispatch::AwaitingClientEffect => {
                let target = self
                    .link_runtime
                    .lock()
                    .ok()
                    .and_then(|runtime| runtime.pending_client_effect_target(key));
                if let Some(target) = target {
                    for writer in self
                        .clients
                        .values()
                        .filter_map(|client| client.writer.as_ref())
                    {
                        if writer.attachment_id() == Some(target) {
                            writer.wake_link_outbound();
                            break;
                        }
                    }
                }
            }
        }
    }

    fn complete_deferred_link_operations(&mut self) {
        let mut index = 0;
        while index < self.deferred_link_operations.len() {
            let response = self.deferred_link_operations[index].1.try_recv();
            let completion = match response {
                Ok(completion) => completion,
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    index += 1;
                    continue;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    Err(crate::protocol::axis_link_v1::generated::ErrorCode::Unavailable)
                }
            };
            let key = self.deferred_link_operations.swap_remove(index).0;
            self.complete_link_operation(key, completion);
        }
    }

    fn complete_link_operation(
        &mut self,
        key: crate::protocol::axis_link_v1::runtime::OperationKey,
        completion: crate::protocol::axis_link_v1::runtime::ServiceResult,
    ) {
        // Domain handlers run above on the sole App/PTY owner without the runtime mutex.
        let completion = if completion
            .as_ref()
            .is_ok_and(|completion| completion.is_owner_reconciled())
        {
            match self.publish_link_runtime_state_if_changed() {
                Ok(()) => completion,
                Err(crate::protocol::axis_link_v1::runtime::RuntimeError::Unavailable) => {
                    Err(crate::protocol::axis_link_v1::generated::ErrorCode::Unavailable)
                }
                Err(_) => Err(crate::protocol::axis_link_v1::generated::ErrorCode::Internal),
            }
        } else {
            let _ = self.publish_link_runtime_state_if_changed();
            completion
        };
        let delivered = self
            .link_runtime
            .lock()
            .map(|mut runtime| runtime.complete_operation(key, completion))
            .unwrap_or(0);
        if self
            .pending_update_activation
            .as_ref()
            .is_some_and(|pending| pending.key == key && pending.receiver.is_none())
        {
            let receiver = if delivered == 0 {
                None
            } else if let Some((_, wake)) = self.automation_writers.get(&key.attachment_id) {
                Some(wake.drain_ack())
            } else {
                self.clients
                    .values()
                    .filter_map(|client| client.writer.as_ref())
                    .find(|writer| writer.attachment_id() == Some(key.attachment_id))
                    .map(ClientWriter::drain_ack)
            };
            if let Some(receiver) = receiver {
                if let Some(pending) = self.pending_update_activation.as_mut() {
                    pending.receiver = Some(receiver);
                }
            } else {
                self.fail_pending_update_activation("activation response was not delivered");
            }
        }
        if self.pending_link_stop_shutdown {
            self.pending_link_stop_shutdown = false;
            if delivered > 0 {
                if let Some((_, wake)) = self.automation_writers.get(&key.attachment_id) {
                    self.pending_link_stop_response_ack = Some(PendingStopResponseAck {
                        receiver: wake.drain_ack(),
                        cause: ShutdownCause::Internal(InternalShutdownReason::AppState),
                    });
                } else {
                    self.request_shutdown(ShutdownCause::Internal(
                        InternalShutdownReason::AppState,
                    ));
                }
            } else {
                self.request_shutdown(ShutdownCause::Internal(InternalShutdownReason::AppState));
            }
        }
        if delivered > 0 {
            if let Some((_, wake)) = self.automation_writers.get(&key.attachment_id) {
                wake.wake();
            } else {
                for writer in self
                    .clients
                    .values()
                    .filter_map(|client| client.writer.as_ref())
                {
                    if writer.attachment_id() == Some(key.attachment_id) {
                        writer.wake_link_outbound();
                    }
                }
            }
        }
    }

    pub(crate) fn link_stop_after_response(
        &mut self,
    ) -> Result<(), crate::protocol::axis_link_v1::generated::ErrorCode> {
        if self.pending_link_stop_shutdown || self.pending_link_stop_response_ack.is_some() {
            return Err(crate::protocol::axis_link_v1::generated::ErrorCode::Conflict);
        }
        self.pending_link_stop_shutdown = true;
        Ok(())
    }

    pub(crate) fn publish_link_runtime_state_if_changed(
        &mut self,
    ) -> Result<(), crate::protocol::axis_link_v1::runtime::RuntimeError> {
        let ownership_candidate = self.foreground_client_id.and_then(|client_id| {
            self.clients
                .get(&client_id)
                .filter(|client| client.is_full_app_client())?;
            self.link_attachments.get(&client_id).copied()
        });
        let full_app_attachments = self
            .link_attachments
            .iter()
            .filter_map(|(client_id, attachment_id)| {
                self.clients
                    .get(client_id)
                    .filter(|client| client.is_full_app_client())
                    .map(|_| *attachment_id)
            })
            .collect::<Vec<_>>();
        let result = self
            .link_runtime
            .lock()
            .map_err(|_| crate::protocol::axis_link_v1::runtime::RuntimeError::Unavailable)
            .and_then(|mut runtime| {
                let changed = crate::server::link_runtime_state::reconcile(
                    &mut runtime,
                    &mut self.verified_link_snapshots,
                    &self.app.state,
                    &self.app.terminal_runtimes,
                    &self.reconnect_session,
                    &self.reconnect_session,
                    self.link_generations,
                )?;
                let ownership_claimed = match ownership_candidate {
                    Some(attachment_id) => {
                        let current_owner = match runtime.focused_input_target()? {
                            Some((workspace_id, _, _)) => {
                                runtime.workspace_owner_attachment(&workspace_id)?
                            }
                            None => None,
                        };
                        if let Some(owner) = current_owner.filter(|owner| {
                            *owner != attachment_id && full_app_attachments.contains(owner)
                        }) {
                            runtime.release_attachment_ownership(owner)?;
                        }
                        runtime.claim_focused_target_if_available(attachment_id)?
                    }
                    None => false,
                };
                Ok((changed, ownership_claimed, Vec::<u64>::new()))
            });
        match result {
            Ok((changed, ownership_claimed, relay_wake))
                if !changed.is_empty() || ownership_claimed || !relay_wake.is_empty() =>
            {
                debug!(
                    ?changed,
                    ownership_claimed, "published authoritative Axis Link state"
                );
                for writer in self
                    .clients
                    .values()
                    .filter_map(|client| client.writer.as_ref())
                {
                    writer.wake_link_outbound();
                }
                for client_id in relay_wake {
                    if let Some(writer) = self
                        .clients
                        .get(&client_id)
                        .and_then(|client| client.writer.as_ref())
                    {
                        writer.wake_link_outbound();
                    }
                }
                for (_, wake) in self.automation_writers.values() {
                    wake.wake();
                }
                Ok(())
            }
            Ok(_) => Ok(()),
            Err(error) => {
                error!(?error, "failed to reconcile authoritative Axis Link state");
                Err(error)
            }
        }
    }

    fn render_and_stream(&mut self) {
        let full_started = crate::render_prof::timer();
        let render_targets = render_targets(&self.clients, self.foreground_client_id);

        if render_targets.is_empty() {
            let geometry = self.active_or_last_workspace_geometry();
            let (cols, rows) = geometry
                .map(|geometry| geometry.terminal_size)
                .unwrap_or(self.effective_size);
            let cell_size = geometry
                .map(|geometry| geometry.cell_size)
                .unwrap_or_default();
            let area = Rect::new(0, 0, cols, rows);
            let resize_panes = geometry.is_some() || self.app.state.view.pane_infos.is_empty();
            let render_started = crate::render_prof::timer();
            let _ = crate::server::render_stream::render_virtual_with_runtime_registry(
                &mut self.app.state,
                &self.app.terminal_runtimes,
                area,
                resize_panes,
                cell_size,
            );
            crate::render_prof::duration_since("full_render.render_virtual", render_started);
            self.app.full_redraw_pending = false;
            crate::render_prof::duration_since("full_render.total", full_started);
            debug!(
                cols,
                rows, resize_panes, "rendered virtual frame with no attached clients"
            );
            return;
        }

        let mut broken_clients: Vec<u64> = Vec::new();
        let mut deferred_frame = false;
        for (client_id, (cols, rows), cell_size, is_foreground, mode) in render_targets {
            let area = Rect::new(0, 0, cols, rows);
            let is_app_client = matches!(mode, ClientConnectionMode::App);
            let mut frame = match mode {
                ClientConnectionMode::App => {
                    let resize_panes = self
                        .clients
                        .get(&client_id)
                        .and_then(|client| client.surface.as_ref())
                        .and_then(ClientSurfaceState::active_workspace_id)
                        .and_then(|workspace_id| self.workspace_geometries.get(workspace_id))
                        .map_or(is_foreground, |geometry| {
                            geometry.owner_client_id == client_id
                        });
                    let Some(frame) =
                        self.render_app_frame_for_client(client_id, area, cell_size, resize_panes)
                    else {
                        continue;
                    };
                    frame
                }
                ClientConnectionMode::TerminalAttach { terminal_id }
                | ClientConnectionMode::TerminalObserve { terminal_id } => {
                    let Some(runtime) = self.runtime_for_terminal_id_string(&terminal_id) else {
                        self.send_to_client(
                            client_id,
                            ServerOutput::ServerShutdown {
                                disposition: crate::protocol::ShutdownDisposition::Terminal,
                                reason: Some(format!(
                                    "terminal attach ended: terminal {terminal_id} not found"
                                )),
                            },
                        );
                        broken_clients.push(client_id);
                        continue;
                    };
                    let render_started = crate::render_prof::timer();
                    let (buffer, cursor) =
                        crate::server::render_stream::render_terminal_virtual(runtime, area);
                    crate::render_prof::duration_since(
                        "full_render.render_terminal_virtual",
                        render_started,
                    );
                    let hyperlinks_started = crate::render_prof::timer();
                    let hyperlinks = runtime.visible_hyperlinks(area);
                    crate::render_prof::duration_since(
                        "full_render.visible_hyperlinks",
                        hyperlinks_started,
                    );
                    let frame_started = crate::render_prof::timer();
                    let frame = FrameData::from_ratatui_buffer_with_hyperlinks(
                        &buffer,
                        cursor,
                        &hyperlinks,
                    );
                    crate::render_prof::duration_since("full_render.frame_build", frame_started);
                    frame
                }
            };

            frame.graphics.clear();
            let graphics_started = crate::render_prof::timer();
            let collected = if is_app_client && self.app.state.kitty_graphics_enabled {
                let cache = self
                    .clients
                    .get(&client_id)
                    .map(|client| {
                        if client.graphics_surface_reset_pending {
                            crate::kitty_graphics::HostGraphicsCache::default()
                        } else {
                            client.graphics_cache.clone()
                        }
                    })
                    .unwrap_or_default();
                self.with_shared_app_state(client_id, |this| {
                    crate::kitty_graphics::collect_link_pane_graphics(
                        &this.app.state,
                        &this.app.terminal_runtimes,
                        cell_size,
                        &cache,
                    )
                })
                .unwrap_or_default()
            } else {
                self.clients
                    .get(&client_id)
                    .map(|client| {
                        crate::kitty_graphics::collect_link_graphics_cleanup(&client.graphics_cache)
                    })
                    .unwrap_or_default()
            };
            crate::render_prof::duration_since("full_render.graphics_collect", graphics_started);

            let Some(client) = self.clients.get_mut(&client_id) else {
                continue;
            };
            if client.pending_graphics.is_none() && !collected.blobs.is_empty() {
                client.pending_graphics = Some(collected);
                client.render_state.reset_baseline();
            }
            let Some(writer) = client.writer.as_ref().cloned() else {
                crate::render_prof::event("full_render.writer_missing");
                continue;
            };
            let prepare_started = crate::render_prof::timer();
            let Some(prepared) = client.render_state.prepare_frame(frame) else {
                client.render_pending = false;
                crate::render_prof::event("full_render.skip_identical");
                crate::render_prof::duration_since("full_render.prepare_frame", prepare_started);
                continue;
            };
            crate::render_prof::duration_since("full_render.prepare_frame", prepare_started);

            let serialize_started = crate::render_prof::timer();
            let pending_graphics = client.pending_graphics.clone();
            let send_started = crate::render_prof::timer();
            let send_result = if let Some(graphics) = pending_graphics.as_ref() {
                let Some(presentation) = client
                    .render_state
                    .axis_link_presentation(&prepared, graphics.placements.clone())
                else {
                    continue;
                };
                let blobs = graphics
                    .blobs
                    .iter()
                    .cloned()
                    .map(
                        |blob| crate::protocol::axis_link_v1::runtime::GraphicsBlob {
                            purpose: blob.purpose,
                            bytes: blob.bytes,
                        },
                    )
                    .collect();
                writer.render.try_publish_graphics(blobs, presentation)
            } else {
                let Some(serialized) =
                    Self::render_outbound_for_writer(&writer, &client.render_state, &prepared)
                else {
                    continue;
                };
                writer.render.try_send(serialized)
            };
            crate::render_prof::duration_since("full_render.serialize", serialize_started);

            match send_result {
                Ok(()) => {
                    client.render_pending = false;
                    if let Some(graphics) = pending_graphics {
                        client.graphics_cache = graphics.next_cache;
                        client.graphics_surface_reset_pending = false;
                        client.pending_graphics = None;
                    }
                    client.render_state.commit_sent_frame(prepared);
                    crate::render_prof::event("full_render.sent");
                    crate::render_prof::duration_since("full_render.try_send", send_started);
                }
                Err(std::sync::mpsc::TrySendError::Full(_)) => {
                    client.render_pending = true;
                    deferred_frame = true;
                    crate::render_prof::event("full_render.queue_full");
                    crate::render_prof::duration_since("full_render.try_send", send_started);
                    debug!(client_id, "render queue full, deferring latest frame");
                    continue;
                }
                Err(std::sync::mpsc::TrySendError::Disconnected(_)) => {
                    debug!(client_id, "client writer channel closed, marking as broken");
                    broken_clients.push(client_id);
                    crate::render_prof::event("full_render.writer_disconnected");
                    crate::render_prof::duration_since("full_render.try_send", send_started);
                    continue;
                }
            }
        }

        if !broken_clients.is_empty() {
            for client_id in broken_clients {
                self.remove_client_and_resize_if_needed(client_id);
            }
        }

        self.sync_foreground_client_state();
        let (cols, rows) = self.effective_size;
        if !deferred_frame {
            self.app.full_redraw_pending = false;
        }
        crate::render_prof::duration_since("full_render.total", full_started);
        debug!(cols, rows, foreground_client_id = ?self.foreground_client_id, "rendered virtual frame(s)");
    }

    /// Handle scheduled tasks for the headless server.
    ///
    /// Similar to `App::handle_scheduled_tasks` but without resize polling
    /// (the server doesn't have a terminal to resize).
    fn handle_scheduled_tasks_headless(&mut self, now: Instant, geometry_dirty: bool) -> bool {
        let mut changed = false;

        self.cleanup_expired_staged_clipboard_files();
        self.app.sync_headless_animation_timer(now);

        // No resize polling needed — server has no terminal.
        // Client resize messages drive size changes instead.

        if self
            .app
            .config_diagnostic_deadline
            .is_some_and(|deadline| now >= deadline)
        {
            self.app.config_diagnostic_deadline = None;
            self.app.state.config_diagnostic = None;
            changed = true;
        }

        if self
            .app
            .toast_deadline
            .is_some_and(|deadline| now >= deadline)
        {
            self.app.toast_deadline = None;
            self.app.state.toast = None;
            changed = true;
        }

        if self
            .app
            .state
            .next_pending_agent_notification_deadline()
            .is_some_and(|deadline| now >= deadline)
        {
            let previous_toast = self.app.state.toast.clone();
            let mut deliveries = self.app.state.drain_due_agent_notifications(now);
            if !deliveries.is_empty() {
                self.app
                    .refresh_agent_notification_delivery_contexts(&mut deliveries);
                self.app.sync_toast_deadline(previous_toast);
                for delivery in &deliveries {
                    self.forward_agent_notification_delivery(delivery);
                }
                changed = true;
            }
        }

        if self
            .app
            .copy_feedback_deadline
            .is_some_and(|deadline| now >= deadline)
        {
            self.app.copy_feedback_deadline = None;
            self.app.state.copy_feedback = None;
            changed = true;
        }

        if self
            .app
            .next_animation_tick
            .is_some_and(|deadline| now >= deadline)
        {
            self.app.state.spinner_tick = self
                .app
                .state
                .spinner_tick
                .wrapping_add(app::HEADLESS_ANIMATION_TICK_STEP);
            self.app.next_animation_tick = Some(now + app::HEADLESS_ANIMATION_INTERVAL);
            changed = true;
        }

        let app_client_ids = self
            .clients
            .iter()
            .filter_map(|(&client_id, client)| client.is_full_app_client().then_some(client_id))
            .collect::<Vec<_>>();
        if app_client_ids.is_empty() {
            if self
                .app
                .selection_autoscroll_deadline
                .is_some_and(|deadline| now >= deadline)
            {
                self.app.tick_selection_autoscroll(now);
                changed = true;
            }
            changed |= self.app.clear_due_selection_highlight(now);
        } else {
            for client_id in app_client_ids {
                changed |= self
                    .with_shared_app_state(client_id, |this| {
                        let mut client_changed = false;
                        if this
                            .app
                            .toast_deadline
                            .is_some_and(|deadline| now >= deadline)
                        {
                            this.app.toast_deadline = None;
                            this.app.state.toast = None;
                            client_changed = true;
                        }
                        if this
                            .app
                            .copy_feedback_deadline
                            .is_some_and(|deadline| now >= deadline)
                        {
                            this.app.copy_feedback_deadline = None;
                            this.app.state.copy_feedback = None;
                            client_changed = true;
                        }
                        if this
                            .app
                            .selection_autoscroll_deadline
                            .is_some_and(|deadline| now >= deadline)
                        {
                            this.app.tick_selection_autoscroll(now);
                            client_changed = true;
                        }
                        client_changed | this.app.clear_due_selection_highlight(now)
                    })
                    .unwrap_or(false);
            }
        }

        if self.has_app_client() {
            self.app.start_git_status_refresh_if_due(now);
            self.app.start_process_snapshot_refresh_if_due(now);
        }
        let lifecycle_now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |value| value.as_secs());
        if crate::workspace_lifecycle::next_deadline()
            .is_some_and(|deadline| lifecycle_now >= deadline)
        {
            changed |= self.app.tick_workspace_lifecycle(lifecycle_now);
        }

        if self
            .app
            .next_auto_update_check
            .is_some_and(|deadline| now >= deadline)
        {
            self.app.run_auto_update_check();
        }

        if self
            .app
            .next_agent_manifest_update_check
            .is_some_and(|deadline| now >= deadline)
        {
            self.app.run_agent_manifest_update_check();
        }

        if self
            .app
            .session_save_deadline
            .is_some_and(|deadline| now >= deadline)
        {
            self.app.start_background_session_save();
        }

        if let Some(deadline) = self
            .app
            .agent_metadata_deadline
            .filter(|deadline| now >= *deadline)
        {
            let previous_toast = self.app.state.toast.clone();
            for update in self.app.state.expire_agent_metadata_at(deadline, now) {
                self.app
                    .refresh_new_axis_toast_context_for_update(&update, &previous_toast);
                self.app.emit_pane_state_update(&update);
            }
            self.app.sync_agent_metadata_deadline();
            changed = true;
        }

        if geometry_dirty || self.foreground_client_id.is_none() {
            self.app.pending_agent_resume_deadline = None;
        } else {
            self.app.sync_pending_agent_resume_deadline(now);
            changed |= self
                .app
                .start_pending_agent_resumes(self.app.pending_agent_resume_due(now));
        }
        self.app.sync_headless_animation_timer(now);
        changed
    }

    fn request_shutdown(&mut self, cause: ShutdownCause) -> bool {
        if self.shutdown_cause.is_some() {
            return false;
        }
        match &cause {
            ShutdownCause::Api { request_id } => info!(
                event = "shutdown_request",
                cause = "api",
                method = "server.stop",
                request_id,
                "server shutdown requested"
            ),
            ShutdownCause::Signal(signal) => info!(
                event = "shutdown_request",
                cause = "signal",
                signal_number = ?signal.number,
                signal_name = signal.name,
                sender_pid = ?signal.sender_pid,
                sender_uid = ?signal.sender_uid,
                "server shutdown requested"
            ),
            ShutdownCause::Handoff => info!(
                event = "shutdown_request",
                cause = "handoff",
                "server shutdown requested"
            ),
            ShutdownCause::Internal(InternalShutdownReason::AppState) => info!(
                event = "shutdown_request",
                cause = "internal",
                reason = "app_state",
                "server shutdown requested"
            ),
        }
        self.shutdown_cause = Some(cause);
        self.initiate_shutdown();
        true
    }

    /// Initiates graceful shutdown after a cause has been accepted.
    fn initiate_shutdown(&mut self) {
        if self.shutting_down {
            return;
        }
        self.shutting_down = true;

        // Clear client-local host graphics, then send ServerShutdown to all connected clients.
        self.send_all_clients_graphics_cleanup();
        let shutdown_msg = ServerOutput::ServerShutdown {
            disposition: crate::protocol::ShutdownDisposition::Terminal,
            reason: Some("server is shutting down".to_owned()),
        };
        self.send_to_all_clients(shutdown_msg);

        // Give client writer threads a moment to flush the shutdown message.
        // A short sleep ensures the message is written to the socket before
        // we close the connections.
        std::thread::sleep(Duration::from_millis(50));

        // Signal the main loop to exit.
        self.should_quit.store(true, Ordering::Release);
        self.app.state.should_quit = true;
    }

    /// Completes the shutdown sequence: send ServerShutdown to clients,
    /// close client connections, remove socket files, and clean up.
    fn complete_shutdown(&mut self) -> io::Result<()> {
        info!("completing server shutdown");
        self.port_relay.shutdown();

        // Send ServerShutdown to all remaining clients.
        if !self.clients.is_empty() {
            self.send_all_clients_graphics_cleanup();
            let shutdown_msg = ServerOutput::ServerShutdown {
                disposition: crate::protocol::ShutdownDisposition::Terminal,
                reason: Some("server is shutting down".to_owned()),
            };
            self.send_to_all_clients(shutdown_msg);

            // Give writer threads a moment to flush before closing.
            std::thread::sleep(Duration::from_millis(50));
        }

        // Drain remaining API requests with server_unavailable.
        self.drain_api_requests_with_shutdown_check();

        // Close all client connections and release non-TUI writer ownership.
        self.automation_writers.clear();
        let staged_files = self
            .clients
            .drain()
            .flat_map(|(_, client)| client.staged_clipboard_files)
            .collect::<Vec<_>>();
        remove_staged_clipboard_files(staged_files);

        // Remove socket files.
        self.cleanup_sockets()?;

        Ok(())
    }

    /// Removes socket files created by the server.
    #[cfg(unix)]
    fn cleanup_sockets(&self) -> io::Result<()> {
        if let Err(err) = self.client_listener.remove_socket_if_owned() {
            if err.kind() != io::ErrorKind::NotFound {
                warn!(
                    path = %self.client_listener.path().display(),
                    err = %err,
                    "failed to remove Axis Link endpoint on shutdown"
                );
            }
        }
        Ok(())
    }

    #[cfg(windows)]
    fn cleanup_sockets(&self) -> io::Result<()> {
        // The Windows accept thread owns and removes its named endpoint.
        Ok(())
    }
}

impl Drop for HeadlessServer {
    fn drop(&mut self) {
        let staged_files = self
            .clients
            .drain()
            .flat_map(|(_, client)| client.staged_clipboard_files)
            .collect::<Vec<_>>();
        remove_staged_clipboard_files(staged_files);
        let _ = self.cleanup_sockets();
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------


fn remove_staged_clipboard_files(files: Vec<StagedClipboardFile>) {
    for file in files {
        let _ = std::fs::remove_file(file.path);
    }
}

/// Sleep until a deadline, or return pending if none.
async fn sleep_until_or_pending(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)).await,
        None => std::future::pending().await,
    }
}

fn sanitize_notification_text(value: &str, max_chars: usize) -> Option<String> {
    let mut sanitized = String::new();
    let mut previous_space = false;
    for ch in value.chars() {
        let replacement = if ch == '\n' || ch == '\r' || ch == '\t' {
            Some(' ')
        } else if ch.is_control() {
            None
        } else {
            Some(ch)
        };
        let Some(ch) = replacement else {
            continue;
        };
        if ch.is_whitespace() {
            if previous_space {
                continue;
            }
            previous_space = true;
            sanitized.push(' ');
        } else {
            previous_space = false;
            sanitized.push(ch);
        }
        if sanitized.chars().count() >= max_chars {
            break;
        }
    }
    let sanitized = sanitized.trim().to_string();
    (!sanitized.is_empty()).then_some(sanitized)
}

fn sanitize_window_title_text(value: &str, max_chars: usize) -> Option<String> {
    let sanitized = value
        .chars()
        .filter(|ch| !matches!(*ch, '\u{1b}' | '\u{7}' | '\u{9c}') && !ch.is_control())
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_string();
    (!sanitized.is_empty()).then_some(sanitized)
}

fn server_config_diagnostic_summaries(diagnostics: &[String]) -> (Option<String>, Option<String>) {
    let without_keybindings = diagnostics
        .iter()
        .filter(|diagnostic| !is_keybinding_config_diagnostic(diagnostic))
        .cloned()
        .collect::<Vec<_>>();
    (
        config::config_diagnostic_summary(diagnostics),
        config::config_diagnostic_summary(&without_keybindings),
    )
}

fn is_keybinding_config_diagnostic(diagnostic: &str) -> bool {
    diagnostic.contains("keybinding") || diagnostic.contains("keys.")
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// Run the headless server. This is the entry point called from main.rs.
pub fn run_server() -> io::Result<()> {
    init_logging();
    #[cfg(debug_assertions)]
    if std::env::var_os("AXIS_TEST_MANAGED_ATTESTATION_DELAY").is_some() {
        std::thread::sleep(Duration::from_millis(1200));
    }
    crate::platform::raise_server_nofile_limit();

    let args: Vec<String> = std::env::args().collect();
    if let Some(index) = args.iter().position(|arg| arg == "--handoff-import") {
        match args.get(index + 1..) {
            Some([socket_path, token]) => {
                #[cfg(unix)]
                {
                    crate::server::handoff::spawn_handoff_import(Path::new(socket_path), token)?;
                    return Ok(());
                }
                #[cfg(not(unix))]
                {
                    let _ = (socket_path, token);
                    return Err(io::Error::other("live handoff is only supported on Unix"));
                }
            }
            Some([socket_path, token, ownership_identity]) => {
                let owner =
                    crate::platform::attest_managed_server_child(Path::new(ownership_identity))?
                        .ok_or_else(|| {
                            io::Error::new(
                                io::ErrorKind::PermissionDenied,
                                "handoff import requires managed ownership attestation",
                            )
                        })?;
                info!(pid = std::process::id(), owner = ?owner, "managed server ownership attested");
                return run_handoff_import_server(Path::new(socket_path), token);
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid handoff import arguments",
                ));
            }
        }
    }

    if let Some(owner) = crate::platform::attest_managed_server_child(&api::link_socket_path())? {
        info!(pid = std::process::id(), owner = ?owner, "managed server ownership attested");
    }
    #[cfg(debug_assertions)]
    match std::env::var("AXIS_TEST_MANAGED_POST_ATTESTATION").as_deref() {
        Ok("fail-before-bind") => {
            return Err(io::Error::other(
                "test managed server failure after attestation before Link bind",
            ));
        }
        Ok("delay-before-bind") => std::thread::sleep(Duration::from_millis(300)),
        _ => {}
    }

    let loaded_config = config::Config::load();
    let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
    let event_hub = api::EventHub::default();

    // Axis Link is the only public command endpoint. Keep the internal receiver until the
    // typed app-dispatch channel replaces it; no JSON listener is bound or started.
    let no_session = false; // Server always does session persistence.

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(io::Error::other)?;

    let result = rt.block_on(async {
        // Create the App (with AppState, event channels, etc.).
        let mut app = app::App::new(
            &loaded_config.config,
            no_session,
            config::config_diagnostic_summary(&loaded_config.diagnostics),
            api_rx,
            event_hub.clone(),
        );
        seed_startup_workspace_if_empty(&mut app, &loaded_config.config);
        if let Err(err) = crate::session::remember_root_if_missing(
            crate::session::active_name().as_deref(),
            &app.state.session_root,
        ) {
            warn!(err = %err, "failed to persist session root metadata");
        }

        // The server runs headless — disable local notification side effects.
        // Sound and terminal notifications are forwarded to connected clients
        // as ServerOutput::Notify instead of emitted by the server process.
        // The prefix input-source switch is likewise forwarded to the foreground
        // client (ServerOutput::PrefixInputSource), never applied in-process.
        app.state.local_sound_playback = false;
        app.local_terminal_notifications = false;
        app.local_input_source_switch = false;

        // Create the headless server.
        let mut server = match HeadlessServer::new(app, &loaded_config.diagnostics) {
            Ok(server) => server,
            Err(err) if err.kind() == io::ErrorKind::AddrInUse => {
                eprintln!("error: axis server is already running");
                eprintln!("Link socket: {}", api::link_socket_path().display());
                std::process::exit(1);
            }
            Err(err) => return Err(err),
        };

        info!(
            link_socket = %api::link_socket_path().display(),
            "Axis Link server started"
        );
        print_ready_message(&api::link_socket_path());

        server.run().await
    });

    rt.shutdown_timeout(Duration::from_millis(100));
    crate::logging::shutdown("server");
    result
}

fn seed_startup_workspace_if_empty(app: &mut app::App, config: &config::Config) {
    let startup_cwd = take_startup_cwd();
    let active_session = crate::session::active_name();
    let session_name = active_session
        .as_deref()
        .unwrap_or(crate::session::DEFAULT_SESSION_NAME);
    let cwd = crate::session::stored_root(active_session.as_deref())
        .or_else(|| {
            config
                .sessions
                .get(session_name)
                .and_then(|configured| crate::session::resolve_root(&configured.root).ok())
        })
        .or(startup_cwd);
    let Some(cwd) = cwd else {
        return;
    };

    if !app.state.workspaces.is_empty() {
        info!(
            cwd = %cwd.display(),
            "restored session already has workspaces; ignoring startup cwd"
        );
        return;
    }

    app.state.session_root.clone_from(&cwd);
    let (roots, max_depth) =
        app::resolved_workspace_discovery(config, session_name, &app.state.session_root);
    app.state.workspace_discovery_roots = roots;
    app.state.control_plane_max_depth = max_depth;
    match app.create_workspace_with_options(cwd.clone(), true) {
        Ok(_) => {
            info!(cwd = %cwd.display(), "created startup workspace");
        }
        Err(err) => {
            warn!(cwd = %cwd.display(), err = %err, "failed to create startup workspace");
            app.state.mode = app::Mode::Navigate;
        }
    }
}

fn take_startup_cwd() -> Option<PathBuf> {
    let cwd = std::env::var_os(crate::server::autodetect::STARTUP_CWD_ENV_VAR)?;
    std::env::remove_var(crate::server::autodetect::STARTUP_CWD_ENV_VAR);
    (!cwd.is_empty()).then(|| PathBuf::from(cwd))
}

#[cfg(unix)]
fn run_handoff_import_server(socket_path: &Path, token: &str) -> io::Result<()> {
    let loaded_config = config::Config::load();
    let mut received = crate::server::handoff::receive(socket_path, token)?;
    crate::server::handoff::log_import_result(received.manifest.panes.len());

    let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
    let event_hub = api::EventHub::default();

    let host_terminal_theme = received.manifest.host_terminal_theme;
    let link_server_instance_id = received.manifest.link_server_instance_id;
    let link_process_epoch = received.manifest.link_process_epoch;
    let link_reconnect_context_id = received.manifest.link_reconnect_context_id.clone();
    let link_transfers = received
        .manifest
        .link_transferable_nonces
        .iter()
        .map(|bytes| {
            <crate::protocol::axis_link_v1::generated::TransferableReconnectNonce as prost::Message>::decode(
                bytes.as_slice(),
            )
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
        })
        .collect::<io::Result<Vec<_>>>()?;
    info!(
        transfer_count = link_transfers.len(),
        "Axis Link handoff reconnect transfers imported"
    );
    let mut imports = HashMap::new();
    for (pane, fd) in received.manifest.panes.into_iter().zip(received.fds) {
        let pane_id = pane.pane_id;
        imports.insert(
            pane_id,
            crate::handoff_runtime::ImportedHandoffRuntime {
                master_fd: fd,
                state: pane,
            },
        );
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(io::Error::other)?;

    let result = rt.block_on(async {
        let mut app = app::App::new_from_handoff(
            &loaded_config.config,
            config::config_diagnostic_summary(&loaded_config.diagnostics),
            api_rx,
            event_hub.clone(),
            &received.manifest.snapshot,
            host_terminal_theme,
            &mut imports,
        )?;
        app.state.local_sound_playback = false;
        app.local_terminal_notifications = false;
        app.local_input_source_switch = false;
        crate::server::handoff::report_restored(&mut received.stream)?;
        if std::env::var("AXIS_TEST_HANDOFF_IMPORT_FAIL").as_deref() == Ok("after_restored") {
            return Err(io::Error::other(
                "test handoff import failure after restored",
            ));
        }
        let update = received.manifest.update.clone();
        wait_for_old_link_socket_to_close(Duration::from_secs(5))?;

        let mut server = HeadlessServer::new_with_link_handoff(
            app,
            &loaded_config.diagnostics,
            Some((
                link_server_instance_id,
                link_process_epoch,
                link_reconnect_context_id,
                link_transfers,
                update.clone(),
            )),
        )?;
        if std::env::var("AXIS_TEST_HANDOFF_IMPORT_FAIL").as_deref() == Ok("after_link_bind") {
            return Err(io::Error::other(
                "test handoff import failure after Link bind",
            ));
        }
        if let Some(update) = update.as_ref() {
            let coordinator = server
                .update_coordinator()
                .ok_or_else(|| io::Error::other("update coordinator unavailable after handoff"))?;
            let active = coordinator
                .status()
                .active
                .ok_or_else(|| io::Error::other("update transaction missing after handoff"))?;
            if active.transaction_id != update.transaction_id
                || active.ownership_epoch != update.ownership_epoch
                || coordinator.recovery_action().map_err(io::Error::other)?
                    != crate::server::update::UpdateRecoveryAction::ResumeReady
            {
                return Err(io::Error::other(
                    "update handoff journal readiness mismatch",
                ));
            }
            drop(server.update_coordinator.take());
        }
        crate::server::handoff::report_ready(&mut received.stream)?;
        crate::server::handoff::wait_committed(&mut received.stream)?;
        if let Some(update) = update {
            server.reopen_update_coordinator()?;
            let coordinator = server
                .update_coordinator_mut()
                .ok_or_else(|| io::Error::other("update coordinator unavailable after handoff"))?;
            let active = coordinator
                .status()
                .active
                .ok_or_else(|| io::Error::other("update transaction missing after handoff"))?;
            if active.transaction_id != update.transaction_id
                || active.ownership_epoch != update.ownership_epoch
                || coordinator.recovery_action().map_err(io::Error::other)?
                    != crate::server::update::UpdateRecoveryAction::CommitPointerNew
            {
                return Err(io::Error::other(
                    "update handoff journal ownership mismatch",
                ));
            }
        }
        server.app.assume_handoff_ownership();
        server.app.unpause_handoff_readers();
        server.pending_handoff_repaint_nudge = true;
        if let Some(update) = received.manifest.update.as_ref() {
            server
                .update_coordinator_mut()
                .ok_or_else(|| io::Error::other("update coordinator unavailable"))?
                .finish_activation_owned(&update.transaction_id, true, true)
                .map_err(io::Error::other)?;
            let verifier = server
                .update_coordinator()
                .ok_or_else(|| io::Error::other("update coordinator unavailable"))?
                .manifest_verifier()
                .map_err(io::Error::other)?;
            server
                .link_runtime
                .lock()
                .map_err(|_| io::Error::other("Axis Link runtime lock poisoned"))?
                .install_update_manifest_verifier(verifier)
                .map_err(|error| io::Error::other(format!("{error:?}")))?;
            server.publish_update_status()?;
        }
        crate::server::handoff::report_owned(&mut received.stream)?;
        info!("handoff import Axis Link server started");
        print_ready_message(&api::link_socket_path());
        server.run().await
    });

    rt.shutdown_timeout(Duration::from_millis(100));
    crate::logging::shutdown("server");
    result
}

#[cfg(unix)]
fn wait_for_old_link_socket_to_close(timeout: Duration) -> io::Result<()> {
    let deadline = Instant::now() + timeout;
    let socket = api::link_socket_path();
    while Instant::now() < deadline {
        if !socket.exists() || crate::ipc::connect_local_stream(&socket).is_err() {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "old Axis Link endpoint did not close before handoff import bind",
    ))
}

#[cfg(not(unix))]
fn run_handoff_import_server(_socket_path: &Path, _token: &str) -> io::Result<()> {
    Err(io::Error::other("live handoff is only supported on Unix"))
}

fn print_ready_message(link_socket: &Path) {
    eprintln!(
        "axis candidate Link server running; legacy CLI/API surfaces are disabled on this migration branch."
    );
    eprintln!("Axis Link socket: {}", link_socket.display());
    eprintln!(
        "logs: {}",
        crate::session::data_dir().join("axis-server.log").display()
    );
    eprintln!("did you mean to open the Axis TUI? run `axis`; you do not need `axis server`.");
}

/// Initialize logging for the server process.
fn init_logging() {
    crate::logging::init_file_logging("axis-server.log");
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    use crate::app::AppState;
    use crate::protocol::CursorState;

    #[test]
    fn update_initialization_fails_closed_when_entropy_fails_or_is_zero() {
        let unavailable = update_transaction_identity_with(|| {
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                "injected entropy failure",
            ))
        });
        assert_eq!(unavailable.unwrap_err().kind(), io::ErrorKind::NotFound);

        let mut identities = [[1; 16], [0; 16]].into_iter();
        assert!(update_transaction_identity_with(|| Ok(identities.next().unwrap())).is_err());
        assert!(update_transaction_identity_with(|| Ok([0; 16])).is_err());
    }

    #[test]
    fn windows_update_activation_is_always_precommit_disabled() {
        assert!(!windows_update_activation_supported());
    }

    #[test]
    fn link_normalized_input_maps_to_real_raw_input_events() {
        use crate::protocol::axis_link_v1::generated::{
            self, input_event, FocusEvent, KeyEvent, MouseEvent, PasteEvent, ResizeEvent,
            ScrollEvent,
        };
        use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};

        let key = link_input_events(generated::InputEvent {
            event: Some(input_event::Event::Key(KeyEvent {
                key: "char:k".into(),
                modifiers: u32::from((KeyModifiers::CONTROL | KeyModifiers::SHIFT).bits()),
                repeat: true,
            })),
        });
        assert!(
            matches!(key.as_slice(), [crate::raw_input::RawInputEvent::Key(key)]
            if key.code == KeyCode::Char('k')
                && key.modifiers == (KeyModifiers::CONTROL | KeyModifiers::SHIFT)
                && key.kind == KeyEventKind::Repeat)
        );

        let mouse = link_input_events(generated::InputEvent {
            event: Some(input_event::Event::Mouse(MouseEvent {
                column: 12,
                row: 7,
                button: 3,
                modifiers: u32::from(KeyModifiers::ALT.bits()),
                action: "drag".into(),
            })),
        });
        assert!(
            matches!(mouse.as_slice(), [crate::raw_input::RawInputEvent::Mouse(mouse)]
            if mouse.kind == MouseEventKind::Drag(MouseButton::Right)
                && (mouse.column, mouse.row) == (12, 7)
                && mouse.modifiers == KeyModifiers::ALT)
        );

        let scroll = link_input_events(generated::InputEvent {
            event: Some(input_event::Event::Scroll(ScrollEvent {
                lines: -2,
                attach_to_bottom: false,
            })),
        });
        assert_eq!(scroll.len(), 2);
        assert!(scroll.iter().all(|event| matches!(event,
            crate::raw_input::RawInputEvent::Mouse(mouse) if mouse.kind == MouseEventKind::ScrollUp)));

        assert!(matches!(link_input_events(generated::InputEvent {
            event: Some(input_event::Event::Paste(PasteEvent { text: "paste".into() })),
        }).as_slice(), [crate::raw_input::RawInputEvent::Paste(text)] if text == "paste"));
        assert!(matches!(
            link_input_events(generated::InputEvent {
                event: Some(input_event::Event::Focus(FocusEvent { focused: false })),
            })
            .as_slice(),
            [crate::raw_input::RawInputEvent::OuterFocusLost]
        ));
        assert!(link_input_events(generated::InputEvent {
            event: Some(input_event::Event::Resize(ResizeEvent { dimensions: None })),
        })
        .is_empty());
    }

    #[test]
    fn internal_browser_open_is_synchronously_unsupported() {
        let mut server = test_headless_server();
        let (respond_to, response) = std::sync::mpsc::channel();

        assert!(
            !server.handle_api_request_with_shutdown_check(api::ApiRequestMessage {
                request: api::schema::Request {
                    id: "browser-test".into(),
                    method: api::schema::Method::BrowserOpen(api::schema::BrowserOpenParams {
                        pane_id: "pane".into(),
                        url: "https://example.com".into(),
                    }),
                },
                respond_to,
                response_written: None,
            })
        );

        let response: serde_json::Value = serde_json::from_str(&response.recv().unwrap()).unwrap();
        assert_eq!(response["id"], "browser-test");
        assert_eq!(response["error"]["code"], "unsupported_operation");
    }

    fn test_headless_server() -> HeadlessServer {
        test_headless_server_with_event_hub(api::EventHub::default())
    }

    fn test_headless_server_with_event_hub(event_hub: api::EventHub) -> HeadlessServer {
        let config = crate::config::Config::default();
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = crate::app::App::new(&config, true, None, api_rx, event_hub);
        app.state.local_sound_playback = false;
        app.local_terminal_notifications = false;
        app.local_input_source_switch = false;

        let dir = std::env::temp_dir().join(format!(
            "hh-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = fs::create_dir_all(&dir);
        let socket_path = dir.join("client.sock");
        let _ = fs::remove_file(&socket_path);
        let listener =
            LocalEndpoint::bind_at(socket_path.clone()).expect("bind test Link endpoint");
        #[cfg(unix)]
        listener
            .set_nonblocking_accept()
            .expect("set listener nonblocking");
        let link_runtime = crate::server::client_transport::new_shared_runtime(
            crate::session::DEFAULT_SESSION_NAME.to_owned(),
        )
        .expect("test Link runtime");
        let (verified_link_snapshots, link_generations) =
            crate::server::client_transport::seed_runtime(
                &link_runtime,
                &app.state,
                &app.terminal_runtimes,
                crate::session::DEFAULT_SESSION_NAME,
                crate::session::DEFAULT_SESSION_NAME,
            )
            .expect("seed test Link runtime");
        let (server_event_tx, server_event_rx) = mpsc::channel(64);
        let handshakes_in_flight = Arc::new(AtomicUsize::new(0));
        let (operation_tx, operation_rx) = mpsc::channel(64);
        link_runtime.lock().unwrap().register_operation_service(
            crate::server::link_operations::HeadlessOperationService::new(operation_tx),
        );
        #[cfg(windows)]
        let should_quit = Arc::new(AtomicBool::new(false));
        #[cfg(windows)]
        spawn_windows_client_accept_thread(
            listener,
            link_runtime.clone(),
            should_quit.clone(),
            server_event_tx.clone(),
            handshakes_in_flight.clone(),
        );
        let server_keybindings = app_keybindings(&app);

        HeadlessServer {
            app,
            #[cfg(unix)]
            client_listener: listener,
            link_runtime,
            verified_link_snapshots,
            link_generations,
            link_attachments: HashMap::new(),
            automation_writers: HashMap::new(),
            reconnect_session: crate::session::DEFAULT_SESSION_NAME.to_owned(),
            #[cfg(unix)]
            reconnect_plans: Vec::new(),
            clients: HashMap::new(),
            control_plane_discovery_jobs: HashMap::new(),
            control_plane_discovery_pending: std::collections::HashSet::new(),
            pending_control_plane_request: None,
            control_plane_catalog_client_id: None,
            #[cfg(unix)]
            next_client_id: 1,
            foreground_client_id: None,
            server_keybindings,
            server_config_diagnostic: None,
            server_config_diagnostic_without_keybindings: None,
            terminal_attach_owners: HashMap::new(),
            workspace_geometries: HashMap::new(),
            next_activity_stamp: 1,
            effective_size: (MIN_COLS, MIN_ROWS),
            shutting_down: false,
            shutdown_cause: None,
            handoff_in_progress: false,
            pending_link_stop_shutdown: false,
            pending_link_stop_response_ack: None,
            pending_update_activation: None,
            #[cfg(unix)]
            update_handoff_context: None,
            #[cfg(unix)]
            pending_handoff_repaint_nudge: false,
            #[cfg(unix)]
            should_quit: Arc::new(AtomicBool::new(false)),
            #[cfg(windows)]
            should_quit,
            handshakes_in_flight,
            server_event_rx,
            server_event_tx,
            operation_rx,
            deferred_link_operations: Vec::new(),
            link_port_mappings: BTreeMap::new(),
            update_coordinator: None,
            port_relay: Default::default(),
        }
    }

    fn shutdown_test_runtimes(server: &mut HeadlessServer) {
        for (_, runtime) in server.app.terminal_runtimes.drain() {
            runtime.shutdown();
        }
    }

    fn activate_test_link_attachment(server: &HeadlessServer, attachment_id: [u8; 16]) {
        use crate::protocol::axis_link_v1::{
            attachment::VerifiedPrincipal,
            client_runtime::{production_limits, ClientLinkRuntime},
            generated::{envelope, PresentationEncoding, Role},
        };

        let principal = VerifiedPrincipal::test_unix(1000);
        let mut client = ClientLinkRuntime::new(
            attachment_id,
            attachment_id,
            Role::Automation,
            vec![PresentationEncoding::AnsiBytes],
        )
        .unwrap();
        let Some(envelope::Body::ClientHello(hello)) = client.hello_envelope(None).body else {
            panic!("automation hello")
        };
        let mut runtime = server.link_runtime.lock().unwrap();
        runtime
            .admit_attachment(attachment_id, principal.clone())
            .unwrap();
        runtime
            .negotiate_attachment(attachment_id, &hello, &principal, production_limits())
            .unwrap();
        runtime.activate_attachment(attachment_id, &[]).unwrap();
    }

    fn register_test_link_port_mapping(
        server: &mut HeadlessServer,
        key: crate::protocol::axis_link_v1::runtime::OperationKey,
        port: u16,
    ) -> Vec<u8> {
        use crate::protocol::axis_link_v1::generated::{BindScope, IpFamily, PortPublish};

        let lineage = server.link_server_instance_id().unwrap();
        let listener_id = crate::server::link_runtime_state::publish_port(
            lineage,
            &PortPublish {
                port: u32::from(port),
                family: IpFamily::V4 as i32,
                bind_scope: BindScope::Loopback as i32,
                local_address: "127.0.0.1".into(),
            },
        )
        .unwrap()
        .to_vec();
        server
            .link_register_port_mapping(key, listener_id.clone())
            .unwrap();
        listener_id
    }

    #[test]
    fn production_link_cleanup_removes_all_owner_resources_for_exact_attachment_once() {
        use crate::protocol::axis_link_v1::{
            attachment::LifecycleError,
            generated::Domain,
            runtime::{CancellationToken, OperationKey, RuntimeError},
        };
        use crate::server::client_transport::LinkCleanupEvent;
        use crate::server::link_operations::DeferredOperation;

        let mut server = test_headless_server();
        let target = [0x41; 16];
        let other = [0x42; 16];
        activate_test_link_attachment(&server, target);
        activate_test_link_attachment(&server, other);

        let (target_revision, other_revision) = {
            let mut runtime = server.link_runtime.lock().unwrap();
            (
                runtime
                    .subscribe_state(target, Domain::Session)
                    .unwrap()
                    .revision,
                runtime
                    .subscribe_state(other, Domain::Session)
                    .unwrap()
                    .revision,
            )
        };
        server.port_relay.insert_test_dial(target);
        server.port_relay.insert_test_dial(other);

        let target_mapping = OperationKey {
            attachment_id: target,
            request_id: 7,
        };
        let other_mapping = OperationKey {
            attachment_id: other,
            request_id: 7,
        };
        let target_listener = register_test_link_port_mapping(&mut server, target_mapping, 43141);
        let other_listener = register_test_link_port_mapping(&mut server, other_mapping, 43142);

        let target_job = OperationKey {
            attachment_id: target,
            request_id: 9,
        };
        let other_job = OperationKey {
            attachment_id: other,
            request_id: 9,
        };
        let target_cancellation = CancellationToken::default();
        let other_cancellation = CancellationToken::default();
        let (_target_tx, target_rx) = std::sync::mpsc::channel();
        let (_other_tx, other_rx) = std::sync::mpsc::channel();
        server.deferred_link_operations.push((
            target_job,
            DeferredOperation::Link(target_rx),
            target_cancellation.clone(),
        ));
        server.deferred_link_operations.push((
            other_job,
            DeferredOperation::Link(other_rx),
            other_cancellation.clone(),
        ));

        let events = [
            LinkCleanupEvent::AbortStream {
                attachment_id: target,
                stream_id: 0,
            },
            LinkCleanupEvent::Unsubscribe {
                attachment_id: target,
                domain: Domain::Session as i32,
            },
            LinkCleanupEvent::UnmapPort {
                attachment_id: target,
                mapping_id: target_mapping.request_id,
            },
            LinkCleanupEvent::CancelJob {
                attachment_id: target,
                request_id: target_job.request_id,
            },
        ];
        for event in events {
            assert_eq!(
                server.link_runtime.request_cleanup_for_test(event),
                Err(LifecycleError::Unavailable)
            );
        }
        server.apply_link_cleanup_events();

        assert_eq!(server.port_relay.test_attachment_resource_count(target), 0);
        assert_eq!(server.port_relay.test_attachment_resource_count(other), 1);
        {
            let mut runtime = server.link_runtime.lock().unwrap();
            assert_eq!(
                runtime.resume_state(target, Domain::Session, target_revision),
                Err(RuntimeError::FailedPrecondition)
            );
            assert!(runtime
                .resume_state(other, Domain::Session, other_revision)
                .is_ok());
        }
        assert!(!server.link_port_mappings.contains_key(&target_mapping));
        assert_eq!(server.link_port_mappings[&other_mapping], other_listener);
        assert!(target_cancellation.is_cancelled());
        assert!(!other_cancellation.is_cancelled());
        assert_eq!(server.deferred_link_operations.len(), 1);
        assert_eq!(server.deferred_link_operations[0].0, other_job);

        let lineage = server.link_server_instance_id().unwrap();
        assert_eq!(
            crate::server::link_runtime_state::unpublish_port(lineage, &target_listener),
            Err(crate::protocol::axis_link_v1::generated::ErrorCode::NotFound)
        );
        for event in events {
            assert_eq!(server.link_runtime.request_cleanup_for_test(event), Ok(()));
        }
        assert!(server.link_runtime.take_cleanup_events().is_empty());
        assert_eq!(server.link_port_mappings[&other_mapping], other_listener);
        crate::server::link_runtime_state::unpublish_port(lineage, &other_listener).unwrap();
    }

    #[test]
    fn production_link_cleanup_retries_queue_and_owner_effect_failures() {
        use crate::protocol::axis_link_v1::attachment::LifecycleError;
        use crate::server::client_transport::LinkCleanupEvent;

        let mut server = test_headless_server();
        let queue_attachment = [0x43; 16];
        let effect_attachment = [0x44; 16];
        server.port_relay.insert_test_dial(queue_attachment);
        server.port_relay.insert_test_dial(effect_attachment);
        let queue_event = LinkCleanupEvent::AbortStream {
            attachment_id: queue_attachment,
            stream_id: 0,
        };
        let effect_event = LinkCleanupEvent::AbortStream {
            attachment_id: effect_attachment,
            stream_id: 0,
        };

        server.link_runtime.fail_cleanup_request_once(queue_event);
        assert_eq!(
            server.link_runtime.request_cleanup_for_test(queue_event),
            Err(LifecycleError::Unavailable)
        );
        server.apply_link_cleanup_events();
        assert_eq!(
            server
                .port_relay
                .test_attachment_resource_count(queue_attachment),
            1
        );
        assert_eq!(
            server.link_runtime.request_cleanup_for_test(queue_event),
            Err(LifecycleError::Unavailable)
        );
        server.apply_link_cleanup_events();
        assert_eq!(
            server
                .port_relay
                .test_attachment_resource_count(queue_attachment),
            0
        );
        assert_eq!(
            server.link_runtime.request_cleanup_for_test(queue_event),
            Ok(())
        );

        assert_eq!(
            server.link_runtime.request_cleanup_for_test(effect_event),
            Err(LifecycleError::Unavailable)
        );
        server.link_runtime.fail_cleanup_once(effect_event);
        server.apply_link_cleanup_events();
        assert_eq!(
            server
                .port_relay
                .test_attachment_resource_count(effect_attachment),
            1
        );
        server.apply_link_cleanup_events();
        assert_eq!(
            server
                .port_relay
                .test_attachment_resource_count(effect_attachment),
            0
        );
        assert_eq!(
            server.link_runtime.request_cleanup_for_test(effect_event),
            Ok(())
        );
    }

    #[test]
    fn production_link_cleanup_forced_runtime_release_preserves_owner_effect() {
        use crate::protocol::axis_link_v1::runtime::OperationKey;
        use crate::server::client_transport::LinkCleanupEvent;

        let mut server = test_headless_server();
        let attachment_id = [0x45; 16];
        activate_test_link_attachment(&server, attachment_id);
        let key = OperationKey {
            attachment_id,
            request_id: 11,
        };
        let listener_id = register_test_link_port_mapping(&mut server, key, 43145);
        let event = LinkCleanupEvent::UnmapPort {
            attachment_id,
            mapping_id: key.request_id,
        };

        {
            let mut runtime = server.link_runtime.lock().unwrap();
            assert_eq!(runtime.disconnect(attachment_id), 0);
            runtime.force_pending_attachment_cleanup_for_test();
            assert!(!runtime.attachment_is_open(attachment_id));
        }
        assert!(server.link_port_mappings.contains_key(&key));

        server.apply_link_cleanup_events();

        assert!(!server.link_port_mappings.contains_key(&key));
        assert_eq!(server.link_runtime.request_cleanup_for_test(event), Ok(()));
        let lineage = server.link_server_instance_id().unwrap();
        assert_eq!(
            crate::server::link_runtime_state::unpublish_port(lineage, &listener_id),
            Err(crate::protocol::axis_link_v1::generated::ErrorCode::NotFound)
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn link_client_reconnect_cleanup_full_app_uses_fresh_attachment() {
        use crate::protocol::axis_link_v1::carrier::LocalConnection;
        use crate::protocol::axis_link_v1::client_runtime::ClientLinkRuntime;
        use crate::protocol::axis_link_v1::generated::{
            envelope, input_event, presentation_control, snapshot, Domain, InputEvent,
            KeybindingConfig, PresentationControl, PresentationEncoding, RawInput, Role,
        };

        fn connect_full_app(
            server: &mut HeadlessServer,
            identity: u8,
        ) -> (LocalConnection, ClientLinkRuntime) {
            let mut connection =
                LocalConnection::connect_at(server.client_listener.path()).unwrap();
            connection
                .set_read_timeout(Some(Duration::from_millis(10)))
                .unwrap();
            server.accept_client_connections().unwrap();
            let attachment = [identity; 16];
            let mut client = ClientLinkRuntime::new(
                attachment,
                attachment,
                Role::FullApp,
                vec![PresentationEncoding::AnsiBytes],
            )
            .unwrap();
            let hello = client.hello_envelope(None);
            assert!(
                matches!(hello.body, Some(envelope::Body::ClientHello(ref hello)) if hello.reconnect.is_none())
            );
            connection.write_envelope(&hello).unwrap();
            for _ in 0..128 {
                server.drain_server_events();
                match connection.read_envelope() {
                    Ok(Some(envelope)) => {
                        client.accept_server_envelope(envelope).unwrap();
                        while let Some(outbound) = client.take_stream_outbound() {
                            connection.write_envelope(&outbound).unwrap();
                        }
                    }
                    Ok(None) => panic!("Axis Link closed during FullApp baseline"),
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                        ) =>
                    {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(error) => panic!("failed to read FullApp baseline: {error}"),
                }
                if !client.presentation.baseline_required() {
                    break;
                }
            }
            assert!(!client.presentation.baseline_required());
            connection
                .write_envelope(
                    &client
                        .presentation_control(PresentationControl {
                            control: Some(presentation_control::Control::KeybindingConfig(
                                KeybindingConfig {
                                    revision: String::new(),
                                },
                            )),
                        })
                        .unwrap(),
                )
                .unwrap();
            for _ in 0..128 {
                server.drain_server_events();
                if server.clients.len() == usize::from(identity != 0) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            (connection, client)
        }

        let mut server = test_headless_server();
        server.app.state.mode = crate::app::Mode::Navigate;
        assert!(server.app.ensure_default_workspace());
        let _ = server.publish_link_runtime_state_if_changed();
        let pane_count = server.app.state.terminals.len();
        let session = server.reconnect_session.clone();
        let (old_connection, old_client) = connect_full_app(&mut server, 0x41);
        assert_eq!(server.clients.len(), 1);
        let old_attachment = [0x41; 16];
        drop(old_connection);
        drop(old_client);
        for _ in 0..128 {
            server.drain_server_events();
            if server.clients.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(server.clients.is_empty());
        assert_eq!(server.app.state.terminals.len(), pane_count);
        assert_eq!(server.reconnect_session, session);
        assert!(matches!(
            server.link_runtime.lock().unwrap().snapshot(Domain::PeerCatalog).unwrap().value,
            Some(snapshot::Value::PeerCatalog(ref peers)) if peers.peers.iter().all(|peer| peer.attachment_id != old_attachment)
        ));

        let (mut connection, mut client) = connect_full_app(&mut server, 0x42);
        assert_ne!([0x42; 16], old_attachment);
        assert_eq!(server.clients.len(), 1);
        let (_, target, generation) = server
            .link_runtime
            .lock()
            .unwrap()
            .focused_input_target()
            .unwrap()
            .unwrap();
        connection
            .write_envelope(
                &client
                    .input_batch(
                        target,
                        generation,
                        vec![InputEvent {
                            event: Some(input_event::Event::Raw(RawInput {
                                data: b"x".to_vec(),
                            })),
                        }],
                    )
                    .unwrap(),
            )
            .unwrap();
        for _ in 0..128 {
            if server.drain_server_events() {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(server.app.state.terminals.len(), pane_count);
        drop(connection);
        drop(client);
        shutdown_test_runtimes(&mut server);
    }

    #[test]
    fn link_port_relay_backpressure_removal_automation_writer_owner_wakes_on_reconcile() {
        let mut server = test_headless_server();
        let attachment_id = [7; 16];
        let first = AutomationWriterWake::test_new(server.link_runtime.clone(), attachment_id);
        let replacement =
            AutomationWriterWake::test_new(server.link_runtime.clone(), attachment_id);

        for (owner_id, wake) in [(11, first.clone()), (12, replacement.clone())] {
            let (ack, registered) = std::sync::mpsc::sync_channel(1);
            server.handle_server_event(ServerEvent::AutomationConnected {
                attachment_id,
                owner_id,
                wake,
                ack,
            });
            registered.recv().expect("Automation registration ack");
        }
        server.port_relay.insert_test_dial(attachment_id);
        assert_eq!(
            server
                .port_relay
                .test_attachment_resource_count(attachment_id),
            1
        );
        server.handle_server_event(ServerEvent::AutomationDisconnected {
            attachment_id,
            owner_id: 11,
        });
        assert_eq!(server.automation_writers[&attachment_id].0, 12);
        assert_eq!(
            server
                .port_relay
                .test_attachment_resource_count(attachment_id),
            1
        );

        server
            .app
            .state
            .workspaces
            .push(crate::workspace::Workspace::test_new("reconciled"));
        let _ = server.publish_link_runtime_state_if_changed();
        assert!(!first.was_woken());
        assert!(replacement.was_woken());

        server.handle_server_event(ServerEvent::AutomationDisconnected {
            attachment_id,
            owner_id: 12,
        });
        assert!(!server.automation_writers.contains_key(&attachment_id));
        assert_eq!(
            server
                .port_relay
                .test_attachment_resource_count(attachment_id),
            0
        );
        shutdown_test_runtimes(&mut server);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn link_full_app_product_parity_render_input_resize_link_full_app_mouse_graphics() {
        use crate::protocol::axis_link_v1::carrier::LocalConnection;
        use crate::protocol::axis_link_v1::client_runtime::ClientLinkRuntime;
        use crate::protocol::axis_link_v1::generated::{
            envelope, input_event, presentation_control, snapshot, Domain, KeybindingConfig,
            MouseEvent, PresentationControl, PresentationEncoding, Role,
        };

        let mut server = test_headless_server();
        let mut connection = LocalConnection::connect_at(server.client_listener.path()).unwrap();
        connection
            .set_read_timeout(Some(Duration::from_millis(25)))
            .unwrap();
        server.accept_client_connections().unwrap();

        let attachment = [0x41; 16];
        let mut client = ClientLinkRuntime::new(
            attachment,
            attachment,
            Role::FullApp,
            vec![PresentationEncoding::AnsiBytes],
        )
        .unwrap();
        connection
            .write_envelope(&client.hello_envelope(None))
            .unwrap();
        let mut connected_handled = false;
        for _ in 0..64 {
            if !client.presentation.baseline_required() {
                break;
            }
            let envelope = match connection.read_envelope() {
                Ok(Some(envelope)) => envelope,
                Ok(None) => panic!("Axis Link closed before baseline completed"),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    while let Ok(event) = server.server_event_rx.try_recv() {
                        connected_handled |= matches!(event, ServerEvent::ClientConnected { .. });
                        server.handle_server_event(event);
                    }
                    let _ = server.publish_link_runtime_state_if_changed();
                    continue;
                }
                Err(error) => panic!("failed to read baseline: {error}"),
            };
            client.accept_server_envelope(envelope).unwrap();
            while let Some(outbound) = client.take_stream_outbound() {
                connection.write_envelope(&outbound).unwrap();
            }
        }
        assert!(!client.presentation.baseline_required());
        connection
            .write_envelope(
                &client
                    .presentation_control(PresentationControl {
                        control: Some(presentation_control::Control::KeybindingConfig(
                            KeybindingConfig {
                                revision: String::new(),
                            },
                        )),
                    })
                    .unwrap(),
            )
            .unwrap();
        if !connected_handled {
            let connected = server.server_event_rx.recv().await.unwrap();
            assert!(matches!(connected, ServerEvent::ClientConnected { .. }));
            server.handle_server_event(connected);
        }

        let projected_target = |client: &ClientLinkRuntime| {
            let snapshot::Value::Session(session) = client.runtime_state.value(Domain::Session)?
            else {
                return None;
            };
            let workspace_id = session.focused_workspace_id.as_deref()?;
            let snapshot::Value::Workspaces(workspaces) =
                client.runtime_state.value(Domain::Workspaces)?
            else {
                return None;
            };
            let tab_id = workspaces
                .workspaces
                .iter()
                .find(|workspace| workspace.workspace_id == workspace_id)?
                .focused_tab_id
                .as_deref()?;
            let snapshot::Value::Tabs(tabs) = client.runtime_state.value(Domain::Tabs)? else {
                return None;
            };
            let pane_id = tabs
                .tabs
                .iter()
                .find(|tab| tab.tab_id == tab_id)?
                .focused_pane_id
                .as_deref()?;
            let snapshot::Value::Panes(panes) = client.runtime_state.value(Domain::Panes)? else {
                return None;
            };
            panes
                .panes
                .iter()
                .find(|pane| pane.pane_id == pane_id)
                .map(|pane| (pane.pane_id.clone(), pane.ownership_generation))
        };
        assert!(projected_target(&client).is_none());

        server.app.state.mode = crate::app::Mode::Navigate;
        assert!(server.app.ensure_default_workspace());
        server.adopt_server_workspace_for_unclaimed_clients();
        let _ = crate::server::render_stream::render_virtual_with_runtime_registry(
            &mut server.app.state,
            &server.app.terminal_runtimes,
            Rect::new(0, 0, 80, 24),
            true,
            crate::kitty_graphics::HostCellSize::default(),
        );
        let _ = server.publish_link_runtime_state_if_changed();

        let mut revisions = [0_u64; 5];
        let mut ready_transitions = 0;
        let mut was_ready = false;
        for _ in 0..64 {
            while let Ok(event) = server.server_event_rx.try_recv() {
                server.handle_server_event(event);
            }
            let _ = server.publish_link_runtime_state_if_changed();
            let envelope = match connection.read_envelope() {
                Ok(Some(envelope)) => envelope,
                Ok(None) => panic!("Axis Link closed before startup projection completed"),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                Err(error) => panic!("failed to read startup projection: {error}"),
            };
            if let Some(envelope::Body::Delta(delta)) = &envelope.body {
                let domain = Domain::try_from(delta.domain).unwrap();
                let index = domain as usize - Domain::Session as usize;
                assert!(delta.revision > revisions[index]);
                revisions[index] = delta.revision;
            }
            client.accept_server_envelope(envelope).unwrap();
            let ready = projected_target(&client).is_some();
            ready_transitions += usize::from(ready && !was_ready);
            was_ready = ready;
            while let Some(outbound) = client.take_stream_outbound() {
                connection.write_envelope(&outbound).unwrap();
            }
            let ready = matches!(
                client.runtime_state.value(Domain::Panes),
                Some(snapshot::Value::Panes(panes)) if panes.panes.len() == 1
            ) && matches!(
                client.runtime_state.value(Domain::Terminals),
                Some(snapshot::Value::Terminals(terminals)) if terminals.terminals.len() == 1
            );
            if ready {
                break;
            }
        }

        let snapshot::Value::Panes(panes) = client.runtime_state.value(Domain::Panes).unwrap()
        else {
            panic!("missing pane projection")
        };
        assert_eq!(panes.panes.len(), 1);
        let pane = &panes.panes[0];
        let projected_pane_id = pane.pane_id.clone();
        let projected_workspace_id = pane.workspace_id.clone();
        assert!(!projected_pane_id.is_empty());
        assert!(!projected_workspace_id.is_empty());
        assert!(pane.dimensions.is_some());
        assert_eq!(ready_transitions, 1);
        assert!(revisions.iter().all(|revision| *revision > 0));

        let (pane_id, generation) = projected_target(&client).unwrap();
        assert_eq!(pane_id, projected_pane_id);
        let foreground_client_id = server.foreground_client_id.expect("foreground FullApp");
        assert_eq!(server.link_attachments[&foreground_client_id], attachment);
        let ownership = server
            .link_runtime
            .lock()
            .unwrap()
            .target_ownership_for_test(&projected_workspace_id, &pane_id)
            .unwrap()
            .expect("server-assigned focused target ownership");
        assert_eq!(ownership.active_attachment_id, attachment);
        assert_eq!(ownership.generation, generation);
        assert!(ownership.foreground);

        let paste = "link-full-app-paste";
        let activity_before_mouse = server.next_activity_stamp;
        connection
            .write_envelope(
                &client
                    .input_batch(
                        pane_id,
                        generation,
                        vec![
                            crate::protocol::axis_link_v1::generated::InputEvent {
                                event: Some(crate::protocol::axis_link_v1::generated::input_event::Event::Key(
                                    crate::protocol::axis_link_v1::generated::KeyEvent {
                                        key: "char:m".into(),
                                        modifiers: 0,
                                        repeat: false,
                                    },
                                )),
                            },
                            crate::protocol::axis_link_v1::generated::InputEvent {
                                event: Some(crate::protocol::axis_link_v1::generated::input_event::Event::Key(
                                    crate::protocol::axis_link_v1::generated::KeyEvent {
                                        key: "enter".into(),
                                        modifiers: 0,
                                        repeat: false,
                                    },
                                )),
                            },
                            crate::protocol::axis_link_v1::generated::InputEvent {
                                event: Some(crate::protocol::axis_link_v1::generated::input_event::Event::Paste(
                                    crate::protocol::axis_link_v1::generated::PasteEvent {
                                        text: paste.into(),
                                    },
                                )),
                            },
                            crate::protocol::axis_link_v1::generated::InputEvent {
                                event: Some(input_event::Event::Mouse(MouseEvent {
                                    column: 10,
                                    row: 10,
                                    button: 1,
                                    modifiers: 0,
                                    action: "down".into(),
                                })),
                            },
                        ],
                    )
                    .unwrap(),
            )
            .unwrap();
        let input = tokio::time::timeout(Duration::from_secs(2), server.server_event_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            &input,
            ServerEvent::ClientLinkInputEvents { client_id, events }
                if *client_id == foreground_client_id && matches!(
                    events.as_slice(),
                    [
                        crate::protocol::axis_link_v1::generated::InputEvent {
                            event: Some(crate::protocol::axis_link_v1::generated::input_event::Event::Key(marker)),
                        },
                        crate::protocol::axis_link_v1::generated::InputEvent {
                            event: Some(crate::protocol::axis_link_v1::generated::input_event::Event::Key(enter)),
                        },
                        crate::protocol::axis_link_v1::generated::InputEvent {
                            event: Some(crate::protocol::axis_link_v1::generated::input_event::Event::Paste(paste_event)),
                        },
                        crate::protocol::axis_link_v1::generated::InputEvent {
                            event: Some(input_event::Event::Mouse(mouse)),
                        },
                    ] if marker.key == "char:m" && enter.key == "enter" && paste_event.text == paste
                        && mouse.action == "down" && mouse.button == 1
                )
        ));
        assert!(server.handle_server_event(input));
        assert!(
            server.next_activity_stamp > activity_before_mouse,
            "the typed Link mouse click reaches normal app interaction handling"
        );

        connection
            .write_envelope(
                &client
                    .input_batch(
                        projected_pane_id,
                        generation,
                        vec![crate::protocol::axis_link_v1::generated::InputEvent {
                            event: Some(crate::protocol::axis_link_v1::generated::input_event::Event::Resize(
                                crate::protocol::axis_link_v1::generated::ResizeEvent {
                                    dimensions: Some(crate::protocol::axis_link_v1::generated::Dimensions {
                                        columns: 101,
                                        rows: 37,
                                        pixel_width: 808,
                                        pixel_height: 592,
                                    }),
                                },
                            )),
                        }],
                    )
                    .unwrap(),
            )
            .unwrap();
        let resize = tokio::time::timeout(Duration::from_secs(2), server.server_event_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            &resize,
            ServerEvent::ClientResize {
                client_id,
                cols: 101,
                rows: 37,
                cell_width_px: 8,
                cell_height_px: 16,
            } if *client_id == foreground_client_id
        ));
        assert!(server.handle_server_event(resize));
        assert_eq!(
            server.clients[&foreground_client_id].terminal_size,
            (101, 37)
        );

        server.render_and_stream();
        let mut rendered = false;
        for _ in 0..64 {
            match connection.read_envelope() {
                Ok(Some(envelope)) => {
                    rendered |= matches!(
                        &envelope.body,
                        Some(envelope::Body::PresentationBaseline(baseline))
                            if baseline.dimensions.as_ref().is_some_and(|dimensions|
                                dimensions.columns == 101 && dimensions.rows == 37)
                    );
                    client.accept_server_envelope(envelope).unwrap();
                    if rendered {
                        break;
                    }
                }
                Ok(None) => panic!("Axis Link closed before full-app redraw"),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                Err(error) => panic!("failed to read full-app redraw: {error}"),
            }
        }
        assert!(
            rendered,
            "full-app resize must redraw through an Axis Link baseline"
        );

        let graphics_client = server.clients.get_mut(&foreground_client_id).unwrap();
        graphics_client.pending_graphics = Some(test_graphics_collection());
        graphics_client.render_state.reset_baseline();
        server.render_and_stream();
        let mut graphics_purposes = 0;
        let mut graphics_data = 0;
        let mut graphics_finishes = 0;
        let mut graphics_presentations = 0;
        for _ in 0..128 {
            match connection.read_envelope() {
                Ok(Some(envelope)) => {
                    if let Some(envelope::Body::StreamOpen(open)) = &envelope.body {
                        graphics_purposes += usize::from(matches!(
                            open.purpose,
                            Some(crate::protocol::axis_link_v1::generated::stream_open::Purpose::GraphicsBlob(ref purpose))
                                if purpose.object_id == "graphic"
                                    && purpose.declared_size == 4
                                    && purpose.sha256 == <sha2::Sha256 as sha2::Digest>::digest(b"blob").to_vec()
                        ));
                    }
                    graphics_data += usize::from(matches!(
                        &envelope.body,
                        Some(envelope::Body::StreamData(data)) if data.data == b"blob"
                    ));
                    graphics_finishes += usize::from(matches!(
                        &envelope.body,
                        Some(envelope::Body::StreamFinish(_))
                    ));
                    graphics_presentations += usize::from(
                        matches!(
                            &envelope.body,
                            Some(envelope::Body::PresentationBaseline(baseline))
                                if matches!(baseline.graphics.as_slice(), [placement]
                                    if placement.object_id == "graphic"
                                        && placement.width_cells == 1
                                        && placement.height_cells == 1)
                        ) || matches!(
                            &envelope.body,
                            Some(envelope::Body::PresentationFrame(frame))
                                if matches!(frame.graphics.as_slice(), [placement]
                                    if placement.object_id == "graphic"
                                        && placement.width_cells == 1
                                        && placement.height_cells == 1)
                        ),
                    );
                    client.accept_server_envelope(envelope).unwrap();
                    while let Some(outbound) = client.take_stream_outbound() {
                        connection.write_envelope(&outbound).unwrap();
                    }
                    server.poll_link_runtime();
                }
                Ok(None) => panic!("Axis Link closed before graphics render"),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    server.poll_link_runtime();
                }
                Err(error) => panic!("failed to read graphics render: {error}"),
            }
            if client.graphics_blob("graphic") == Some(b"blob") && graphics_presentations == 1 {
                break;
            }
        }
        assert_eq!(
            graphics_purposes, 1,
            "one graphics blob stream has its exact purpose"
        );
        assert_eq!(
            graphics_presentations, 1,
            "one graphics placement reaches the client"
        );
        assert_eq!(
            graphics_data, 1,
            "one graphics blob payload reaches the client"
        );
        assert_eq!(graphics_finishes, 1, "one graphics blob stream finishes");
        assert_eq!(client.graphics_blob("graphic"), Some(b"blob".as_slice()));
        drop(connection);
        server.should_quit.store(true, Ordering::Release);
        shutdown_test_runtimes(&mut server);
    }

    #[test]
    fn first_shutdown_request_wins_over_later_competing_causes() {
        let mut server = test_headless_server();
        let signal = crate::platform::ServerShutdownSignal {
            number: Some(2),
            name: "SIGINT",
            sender_pid: Some(41),
            sender_uid: Some(42),
        };

        assert!(server.request_shutdown(ShutdownCause::Signal(signal.clone())));
        assert!(!server.request_shutdown(ShutdownCause::Api {
            request_id: "later-api".into(),
        }));
        assert!(!server.request_shutdown(ShutdownCause::Handoff));
        assert!(
            !server.request_shutdown(ShutdownCause::Internal(InternalShutdownReason::AppState,))
        );
        assert_eq!(server.shutdown_cause, Some(ShutdownCause::Signal(signal)));
        shutdown_test_runtimes(&mut server);
    }

    fn read_server_message(bytes: Vec<u8>) -> ServerOutput {
        serde_json::from_slice(&bytes).expect("decode test server output")
    }

    fn drain_server_messages(receiver: &std::sync::mpsc::Receiver<Vec<u8>>) {
        while receiver.try_recv().is_ok() {}
    }

    fn recv_server_message_matching(
        receiver: &std::sync::mpsc::Receiver<Vec<u8>>,
        expected: impl Fn(&ServerOutput) -> bool,
    ) -> ServerOutput {
        (0..8)
            .map(|_| {
                read_server_message(
                    receiver
                        .recv_timeout(Duration::from_millis(100))
                        .expect("server message"),
                )
            })
            .find(expected)
            .expect("expected server message")
    }

    fn read_server_frame(bytes: Vec<u8>) -> FrameData {
        match read_server_message(bytes) {
            ServerOutput::Frame(frame) => frame,
            other => panic!("expected frame, got {other:?}"),
        }
    }

    fn frame_text(frame: &FrameData) -> String {
        frame
            .cells
            .chunks(usize::from(frame.width))
            .map(|row| {
                row.iter()
                    .map(|cell| cell.symbol.as_str())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn read_server_shutdown_reason(bytes: Vec<u8>) -> Option<String> {
        match read_server_message(bytes) {
            ServerOutput::ServerShutdown { reason, .. } => reason,
            other => panic!("expected shutdown, got {other:?}"),
        }
    }

    #[test]
    fn headless_api_request_drains_all_pending_internal_events_before_reading_state() {
        let mut server = test_headless_server();
        for i in 0..=crate::app::APP_EVENT_DRAIN_LIMIT {
            server
                .app
                .event_tx
                .try_send(AppEvent::PrefixInputSource { active: i % 2 == 0 })
                .unwrap();
        }

        let (respond_to, response_rx) = std::sync::mpsc::channel();
        assert!(
            server.handle_api_request_with_shutdown_check(api::ApiRequestMessage {
                request: api::schema::Request {
                    id: "headless_attention_after_events".into(),
                    method: api::schema::Method::AttentionList(
                        api::schema::EmptyParams::default(),
                    ),
                },
                respond_to,
                response_written: None,
            })
        );
        let response = response_rx
            .recv_timeout(Duration::from_millis(100))
            .unwrap();
        let response: serde_json::Value = serde_json::from_str(&response).unwrap();

        assert_eq!(response["result"]["type"], "attention_list");
        assert!(server.app.event_rx.try_recv().is_err());
    }

    #[test]
    fn link_server_stop_arms_response_ack_only_after_completion() {
        let mut server = test_headless_server();

        assert_eq!(server.link_stop_after_response(), Ok(()));
        assert!(server.pending_link_stop_shutdown);
        assert!(server.pending_link_stop_response_ack.is_none());
        assert_eq!(
            server.link_stop_after_response(),
            Err(crate::protocol::axis_link_v1::generated::ErrorCode::Conflict)
        );
    }

    #[test]
    fn server_stop_waits_for_response_write_ack_before_shutdown() {
        let mut server = test_headless_server();
        let (respond_to, response_rx) = std::sync::mpsc::channel();
        let (written, response_written) = std::sync::mpsc::channel();

        assert!(
            server.handle_api_request_with_shutdown_check(api::ApiRequestMessage {
                request: api::schema::Request {
                    id: "response-first-stop".into(),
                    method: api::schema::Method::ServerStop(api::schema::EmptyParams::default()),
                },
                respond_to,
                response_written: Some(response_written),
            })
        );
        assert!(response_rx.recv().unwrap().contains("response-first-stop"));
        server.poll_link_stop_response_ack();
        assert!(!server.shutting_down);

        written.send(Ok(())).unwrap();
        server.poll_link_stop_response_ack();
        assert!(server.shutting_down);
    }

    #[tokio::test]
    async fn headless_deferred_workspace_create_uses_runtime_events() {
        let event_hub = api::EventHub::default();
        let mut server = test_headless_server_with_event_hub(event_hub.clone());

        server.app.state.request_new_workspace = true;

        assert!(server.handle_deferred_requests_headless());
        assert!(!server.app.state.request_new_workspace);
        assert_eq!(
            event_hub
                .events_after(0)
                .into_iter()
                .map(|(_, event)| event.event)
                .collect::<Vec<_>>(),
            vec![
                api::schema::EventKind::WorkspaceCreated,
                api::schema::EventKind::TabCreated,
                api::schema::EventKind::PaneCreated,
                api::schema::EventKind::LayoutUpdated,
            ]
        );
        shutdown_test_runtimes(&mut server);
    }

    #[tokio::test]
    async fn headless_deferred_named_tab_create_uses_runtime_events() {
        let event_hub = api::EventHub::default();
        let mut server = test_headless_server_with_event_hub(event_hub.clone());
        server
            .app
            .create_workspace_with_options(std::env::temp_dir(), true)
            .unwrap();
        let after_setup = event_hub.current_sequence();

        server.app.state.request_new_tab = true;
        server.app.state.requested_new_tab_name = Some("ops".into());

        assert!(server.handle_deferred_requests_headless());
        assert!(!server.app.state.request_new_tab);
        assert_eq!(server.app.state.requested_new_tab_name, None);
        let events = event_hub.events_after(after_setup);
        assert_eq!(
            events
                .iter()
                .map(|(_, event)| event.event)
                .collect::<Vec<_>>(),
            vec![
                api::schema::EventKind::TabCreated,
                api::schema::EventKind::PaneCreated,
                api::schema::EventKind::LayoutUpdated,
            ]
        );
        let tab_created = events
            .iter()
            .find_map(|(_, event)| match &event.data {
                api::schema::EventData::TabCreated { tab } => Some(tab),
                _ => None,
            })
            .expect("tab created event");
        assert_eq!(tab_created.label, "ops");
        shutdown_test_runtimes(&mut server);
    }

    fn test_client_writer() -> (
        ClientWriter,
        std::sync::mpsc::Receiver<Vec<u8>>,
        std::sync::mpsc::Receiver<Vec<u8>>,
    ) {
        let (control_tx, control_rx) = std::sync::mpsc::channel();
        let (render_tx, render_rx) = std::sync::mpsc::sync_channel(1);
        (
            ClientWriter::test_channel(control_tx, render_tx),
            control_rx,
            render_rx,
        )
    }

    #[test]
    fn link_runtime_deadline_cleanup_headless_scheduler_removes_expired_client_once() {
        use crate::protocol::axis_link_v1::attachment::VerifiedPrincipal;
        use crate::protocol::axis_link_v1::client_runtime::ClientLinkRuntime;
        use crate::protocol::axis_link_v1::generated::{envelope, PresentationEncoding, Role};

        let mut server = test_headless_server();
        let attachment_id = fallback_attachment_id(1);
        let mut client = ClientLinkRuntime::new(
            attachment_id,
            attachment_id,
            Role::FullApp,
            vec![PresentationEncoding::SemanticCells],
        )
        .unwrap();
        let Some(envelope::Body::ClientHello(hello)) = client.hello_envelope(None).body else {
            panic!("client hello");
        };
        {
            let verified = VerifiedPrincipal::test_unix(1000);
            let mut runtime = server.link_runtime.lock().unwrap();
            runtime
                .admit_attachment(attachment_id, verified.clone())
                .unwrap();
            runtime
                .negotiate_attachment(
                    attachment_id,
                    &hello,
                    &verified,
                    crate::protocol::axis_link_v1::generated::LinkLimits::default(),
                )
                .unwrap();
            runtime.activate_attachment(attachment_id, &[]).unwrap();
        }
        let _ = connect_test_app_client(&mut server, 1, 80, 24);
        server
            .link_runtime
            .lock()
            .unwrap()
            .disconnect(attachment_id);

        server.poll_link_runtime();
        assert!(!server.link_attachments.contains_key(&1));
        assert!(!server.clients.contains_key(&1));
        assert!(!server
            .link_runtime
            .lock()
            .unwrap()
            .attachment_is_open(attachment_id));
        shutdown_test_runtimes(&mut server);
    }

    #[test]
    fn reconnect_is_sent_only_to_the_requesting_ui_client() {
        let mut server = test_headless_server();
        let (first_control, _) = connect_test_app_client(&mut server, 1, 80, 24);
        let (second_control, _) = connect_test_app_client(&mut server, 2, 80, 24);
        drain_server_messages(&first_control);
        drain_server_messages(&second_control);
        server.app.pending_client_reconnect = Some(
            crate::control_plane::ReconnectTarget::session_only(crate::control_plane::SessionRef {
                connection: "remote".into(),
                session: "work".into(),
            }),
        );

        server.handle_client_input_events(1, Vec::new());

        let message = read_server_message(first_control.recv().expect("reconnect message"));
        assert_eq!(
            message,
            ServerOutput::Reconnect {
                client_id: 1,
                epoch: 1,
                target: crate::control_plane::ReconnectTarget::session_only(
                    crate::control_plane::SessionRef {
                        connection: "remote".into(),
                        session: "work".into(),
                    },
                ),
            }
        );
        assert!(second_control.try_recv().is_err());
        shutdown_test_runtimes(&mut server);
    }

    #[test]
    fn control_plane_discovery_result_reaches_shared_app_state() {
        let mut server = test_headless_server();
        connect_test_app_client(&mut server, 1, 80, 24);
        let candidate = crate::api::schema::WorkspaceCandidate {
            path: "/tmp/project".into(),
            suggested_name: "project".into(),
        };
        let (sender, result) = std::sync::mpsc::sync_channel(1);
        let output = candidate.clone();
        let worker = std::thread::spawn(move || sender.send(vec![output]).unwrap());
        server.control_plane_discovery_jobs.insert(
            1,
            crate::app::control_plane_runtime::ControlPlaneDiscoveryJob { result, worker },
        );
        let surface = server
            .clients
            .get_mut(&1)
            .unwrap()
            .surface
            .as_mut()
            .unwrap();
        surface.mode = crate::app::Mode::ControlPlane;
        surface.control_plane.loading = true;

        while !server.poll_client_control_plane_discoveries() {
            std::thread::yield_now();
        }
        let control_plane = &server.clients[&1].surface.as_ref().unwrap().control_plane;
        assert_eq!(control_plane.candidates, vec![candidate]);
        assert!(!control_plane.loading);
        shutdown_test_runtimes(&mut server);
    }

    #[test]
    fn queued_control_plane_refresh_restarts_client_discovery() {
        let mut server = test_headless_server();
        connect_test_app_client(&mut server, 1, 80, 24);
        let root =
            std::env::temp_dir().join(format!("axis-refresh-discovery-{}", std::process::id()));
        let project = root.join("moved-project");
        std::fs::create_dir_all(project.join(".git")).unwrap();
        server.app.state.workspace_discovery_roots = vec![root.clone()];
        server.app.state.control_plane_max_depth = 1;

        let (sender, result) = std::sync::mpsc::sync_channel(1);
        let worker = std::thread::spawn(move || sender.send(Vec::new()).unwrap());
        server.control_plane_discovery_jobs.insert(
            1,
            crate::app::control_plane_runtime::ControlPlaneDiscoveryJob { result, worker },
        );
        server.app.state.mode = crate::app::Mode::ControlPlane;
        server.app.state.control_plane.section =
            crate::app::control_plane::ControlPlaneSection::Workspaces;
        server.app.state.control_plane.loading = true;
        // The legacy test-channel harness still swaps its compatibility surface.
        let surface = server
            .clients
            .get_mut(&1)
            .unwrap()
            .surface
            .as_mut()
            .unwrap();
        surface.mode = crate::app::Mode::ControlPlane;
        surface.control_plane.section = crate::app::control_plane::ControlPlaneSection::Workspaces;
        surface.control_plane.loading = true;
        server.handle_client_input_events(
            1,
            vec![crate::raw_input::RawInputEvent::Key(
                crate::input::TerminalKey::new(
                    crossterm::event::KeyCode::Char('r'),
                    crossterm::event::KeyModifiers::CONTROL,
                ),
            )],
        );
        assert!(server.control_plane_discovery_pending.contains(&1));

        while !server.poll_client_control_plane_discoveries() {
            std::thread::yield_now();
        }
        assert!(server.control_plane_discovery_jobs.contains_key(&1));
        assert!(
            server.clients[&1]
                .surface
                .as_ref()
                .unwrap()
                .control_plane
                .loading
        );

        while !server.poll_client_control_plane_discoveries() {
            std::thread::yield_now();
        }
        let control_plane = &server.clients[&1].surface.as_ref().unwrap().control_plane;
        assert!(control_plane
            .candidates
            .iter()
            .any(|candidate| candidate.path == project.to_string_lossy()));
        assert!(!control_plane.loading);
        std::fs::remove_dir_all(root).unwrap();
        shutdown_test_runtimes(&mut server);
    }


    #[test]
    fn control_plane_result_updates_shared_app_state() {
        let mut server = test_headless_server();
        connect_test_app_client(&mut server, 1, 80, 24);
        connect_test_app_client(&mut server, 2, 80, 24);
        server
            .clients
            .get_mut(&1)
            .unwrap()
            .surface
            .as_mut()
            .unwrap()
            .control_plane
            .client_epoch = 5;
        server.pending_control_plane_request = Some(ClientControlPlaneRequestKey {
            client_id: 1,
            epoch: 5,
            request_id: 8,
        });

        assert!(
            server.handle_server_event(ServerEvent::ClientControlPlaneResult {
                client_id: 1,
                claimed_client_id: 1,
                epoch: 5,
                request_id: 8,
                catalog: Some(crate::control_plane_read::ControlPlaneCatalog::default()),
                reconnect: None,
                error: Some("host unavailable".into()),
            })
        );

        assert_eq!(
            server.clients[&1]
                .surface
                .as_ref()
                .unwrap()
                .control_plane
                .error
                .as_deref(),
            Some("host unavailable")
        );
        shutdown_test_runtimes(&mut server);
    }

    #[test]
    fn named_remote_full_app_catalog_result_updates_its_client_surface() {
        let mut server = test_headless_server();
        let (control, _) = connect_test_app_client(&mut server, 1, 80, 24);
        while control.try_recv().is_ok() {}
        let surface = server
            .clients
            .get_mut(&1)
            .unwrap()
            .surface
            .as_mut()
            .unwrap();
        surface.mode = crate::app::Mode::ControlPlane;
        surface.control_plane.loading = true;
        surface.control_plane.client_epoch = 5;
        server.app.pending_client_control_plane =
            Some(crate::protocol::ClientControlPlaneOperation::Refresh);

        server
            .with_shared_app_state(1, |server| server.send_pending_client_control_plane(1))
            .unwrap();
        let ServerOutput::ControlPlaneRequest {
            client_id,
            epoch,
            request_id,
            ..
        } = read_server_message(control.recv().expect("catalog request"))
        else {
            panic!("expected catalog request")
        };
        let mut catalog = crate::control_plane_read::ControlPlaneCatalog::default();
        catalog.disconnect("dev-prometheus");
        assert!(
            server.handle_server_event(ServerEvent::ClientControlPlaneResult {
                client_id,
                claimed_client_id: client_id,
                epoch,
                request_id,
                catalog: Some(catalog),
                reconnect: None,
                error: None,
            })
        );

        let control_plane = &server.clients[&1].surface.as_ref().unwrap().control_plane;
        assert!(!control_plane.loading);
        assert!(control_plane
            .catalog
            .connections
            .iter()
            .any(|connection| connection.id == "dev-prometheus"));
        shutdown_test_runtimes(&mut server);
    }

    #[test]
    fn same_client_activation_result_survives_surface_swaps_and_emits_exact_reconnect() {
        let mut server = test_headless_server();
        let (control, _) = connect_test_app_client(&mut server, 1, 80, 24);
        while control.try_recv().is_ok() {}
        let target = crate::control_plane::SessionRef {
            connection: "remote".into(),
            session: "persisted".into(),
        };
        {
            let surface = server
                .clients
                .get_mut(&1)
                .unwrap()
                .surface
                .as_mut()
                .unwrap();
            surface.mode = crate::app::Mode::ControlPlane;
            surface.control_plane.client_epoch = 7;
        }
        server.app.pending_client_control_plane = Some(
            crate::protocol::ClientControlPlaneOperation::StartSession(target.clone()),
        );
        server
            .with_shared_app_state(1, |server| server.send_pending_client_control_plane(1))
            .unwrap();
        let ServerOutput::ControlPlaneRequest {
            client_id,
            epoch,
            request_id,
            ..
        } = read_server_message(control.recv().expect("activation request"))
        else {
            panic!("expected activation request")
        };

        server.with_shared_app_state(1, |_| ()).unwrap();
        assert!(
            server.handle_server_event(ServerEvent::ClientControlPlaneResult {
                client_id,
                claimed_client_id: client_id,
                epoch,
                request_id,
                catalog: None,
                reconnect: Some(target.clone()),
                error: None,
            })
        );

        let expected = crate::control_plane::ReconnectTarget::session_only(target);
        assert!(matches!(
            read_server_message(control.recv().expect("exact reconnect")),
            ServerOutput::Reconnect {
                client_id: 1,
                epoch: 1,
                target
            } if target == expected
        ));
        assert!(
            control.try_recv().is_err(),
            "activation emitted more than one reconnect"
        );
        let surface = server.clients[&1].surface.as_ref().unwrap();
        assert_eq!(
            surface.control_plane.pending_reconnect.as_ref(),
            Some(&expected)
        );
        assert_eq!(surface.mode, crate::app::Mode::Terminal);
        shutdown_test_runtimes(&mut server);
    }

    #[test]
    fn client_control_plane_result_preserves_local_runtime_rows() {
        let mut server = workspace_test_server(&["local-ws"]);
        connect_test_app_client(&mut server, 1, 80, 24);

        // Simulate opening the control plane: seed local runtime rows before
        // the client-owned estate catalog arrives.
        let seeded = server
            .with_shared_app_state(1, |server| {
                server.app.state.control_plane.current_session =
                    Some(crate::control_plane::SessionRef {
                        connection: "local".into(),
                        session: "default".into(),
                    });
                server.app.apply_control_plane_catalog(
                    crate::control_plane_read::ControlPlaneCatalog::default(),
                );
                server.app.state.mode = crate::app::Mode::ControlPlane;
                server.app.state.control_plane.client_epoch = 5;
                server.app.state.control_plane.catalog.workspaces.len()
            })
            .unwrap();
        assert!(seeded > 0, "open must seed local runtime workspaces");
        server.pending_control_plane_request = Some(ClientControlPlaneRequestKey {
            client_id: 1,
            epoch: 5,
            request_id: 8,
        });

        let mut estate = crate::control_plane_read::ControlPlaneCatalog::default();
        estate.disconnect("remote-host");
        assert!(
            server.handle_server_event(ServerEvent::ClientControlPlaneResult {
                client_id: 1,
                claimed_client_id: 1,
                epoch: 5,
                request_id: 8,
                catalog: Some(estate),
                reconnect: None,
                error: None,
            })
        );

        let catalog = &server.clients[&1]
            .surface
            .as_ref()
            .unwrap()
            .control_plane
            .catalog;
        assert!(
            catalog
                .connections
                .iter()
                .any(|connection| connection.id == "remote-host"),
            "estate connections must survive the client-owned refresh"
        );
        assert_eq!(
            catalog.workspaces.len(),
            seeded,
            "local runtime workspaces must be re-seeded after client-owned estate refresh"
        );
        shutdown_test_runtimes(&mut server);
    }

    #[test]
    fn control_plane_requests_queue_without_losing_the_first_result() {
        let mut server = test_headless_server();
        let (control, _) = connect_test_app_client(&mut server, 1, 80, 24);
        while control.try_recv().is_ok() {}
        server.app.state.control_plane.client_epoch = 5;
        server.pending_control_plane_request = Some(ClientControlPlaneRequestKey {
            client_id: 1,
            epoch: 5,
            request_id: 8,
        });
        server.app.pending_client_control_plane =
            Some(crate::protocol::ClientControlPlaneOperation::Refresh);

        server.send_pending_client_control_plane(1);
        assert!(control.try_recv().is_err());
        assert!(server
            .app
            .state
            .control_plane
            .queued_client_operation
            .is_some());

        assert!(
            server.handle_server_event(ServerEvent::ClientControlPlaneResult {
                client_id: 1,
                claimed_client_id: 1,
                epoch: 5,
                request_id: 8,
                catalog: Some(crate::control_plane_read::ControlPlaneCatalog::default()),
                reconnect: None,
                error: None,
            })
        );
        assert!(matches!(
            read_server_message(control.recv().expect("queued request")),
            ServerOutput::ControlPlaneRequest {
                request_id: 1,
                operation: crate::protocol::ClientControlPlaneOperation::Refresh,
                ..
            }
        ));
        shutdown_test_runtimes(&mut server);
    }

    #[test]
    fn control_plane_result_rejects_wrong_client_and_stale_epoch() {
        let mut server = test_headless_server();
        connect_test_app_client(&mut server, 1, 80, 24);
        connect_test_app_client(&mut server, 2, 80, 24);
        server.app.state.control_plane.client_epoch = 5;
        server.pending_control_plane_request = Some(ClientControlPlaneRequestKey {
            client_id: 1,
            epoch: 5,
            request_id: 8,
        });

        for (client_id, claimed_client_id, epoch) in [(1, 2, 5), (1, 1, 4), (2, 2, 5)] {
            assert!(
                !server.handle_server_event(ServerEvent::ClientControlPlaneResult {
                    client_id,
                    claimed_client_id,
                    epoch,
                    request_id: 8,
                    catalog: None,
                    reconnect: None,
                    error: Some("wrong result".into()),
                })
            );
        }

        assert_eq!(
            server.pending_control_plane_request,
            Some(ClientControlPlaneRequestKey {
                client_id: 1,
                epoch: 5,
                request_id: 8,
            })
        );
        assert!(server.app.state.control_plane.error.is_none());
        shutdown_test_runtimes(&mut server);
    }

    #[test]
    fn switching_catalog_clients_quarantines_stale_catalog_on_refresh_failure() {
        let mut server = test_headless_server();
        let (_first_control, _first_frames) = connect_test_app_client(&mut server, 1, 80, 24);
        let (_second_control, _second_frames) = connect_test_app_client(&mut server, 2, 80, 24);
        let mut catalog = crate::control_plane_read::ControlPlaneCatalog::default();
        catalog.disconnect("first-client");
        server.app.apply_control_plane_catalog(catalog);
        server.control_plane_catalog_client_id = Some(1);
        server.app.pending_client_control_plane =
            Some(crate::protocol::ClientControlPlaneOperation::Refresh);

        server.send_pending_client_control_plane(2);
        assert_eq!(
            server
                .pending_control_plane_request
                .map(|pending| pending.client_id),
            Some(2)
        );
        assert!(server.control_plane_catalog_client_id.is_none());
        assert!(server
            .app
            .state
            .control_plane
            .catalog
            .connections
            .iter()
            .all(|connection| connection.id != "first-client"));

        assert!(
            server.handle_server_event(ServerEvent::ClientControlPlaneResult {
                client_id: 2,
                claimed_client_id: 2,
                epoch: 1,
                request_id: 1,
                catalog: None,
                reconnect: None,
                error: Some("refresh failed".into()),
            })
        );
        assert!(server.control_plane_catalog_client_id.is_none());
        shutdown_test_runtimes(&mut server);
    }

    #[test]
    fn reconnect_failure_is_visible_and_retryable() {
        let mut server = test_headless_server();
        connect_test_app_client(&mut server, 1, 80, 24);
        let target = crate::control_plane::ReconnectTarget {
            session: crate::control_plane::SessionRef {
                connection: "remote".into(),
                session: "work".into(),
            },
            workspace_id: Some("workspace-1".into()),
        };
        let surface = server
            .clients
            .get_mut(&1)
            .unwrap()
            .surface
            .as_mut()
            .unwrap();
        surface.control_plane.reconnect_epoch = 4;
        surface.control_plane.pending_reconnect = Some(target.clone());

        assert!(
            server.handle_server_event(ServerEvent::ClientReconnectResult {
                client_id: 1,
                claimed_client_id: 1,
                epoch: 4,
                target: target.clone(),
                error: Some("connection refused".into()),
            })
        );

        let state = &server.clients[&1].surface.as_ref().unwrap().control_plane;
        assert_eq!(state.error.as_deref(), Some("connection refused"));
        assert_eq!(state.reconnect_retry_target, Some(target));
        shutdown_test_runtimes(&mut server);
    }

    #[test]
    fn reconnect_success_updates_only_requesting_client() {
        let mut server = test_headless_server();
        connect_test_app_client(&mut server, 1, 80, 24);
        connect_test_app_client(&mut server, 2, 80, 24);
        let target = crate::control_plane::ReconnectTarget {
            session: crate::control_plane::SessionRef {
                connection: "remote".into(),
                session: "work".into(),
            },
            workspace_id: Some("workspace-1".into()),
        };
        let surface = server
            .clients
            .get_mut(&1)
            .unwrap()
            .surface
            .as_mut()
            .unwrap();
        surface.control_plane.reconnect_epoch = 2;
        surface.control_plane.pending_reconnect = Some(target.clone());
        let other_session_before = server.clients[&2]
            .surface
            .as_ref()
            .unwrap()
            .control_plane
            .current_session
            .clone();

        assert!(
            server.handle_server_event(ServerEvent::ClientReconnectResult {
                client_id: 1,
                claimed_client_id: 1,
                epoch: 2,
                target: target.clone(),
                error: None,
            })
        );

        assert_eq!(
            server.clients[&1]
                .surface
                .as_ref()
                .unwrap()
                .control_plane
                .current_session,
            Some(target.session)
        );
        let other = server.clients[&2]
            .surface
            .as_ref()
            .unwrap()
            .control_plane
            .current_session
            .as_ref()
            .expect("local session context");
        assert_eq!(Some(other.clone()), other_session_before);
        shutdown_test_runtimes(&mut server);
    }

    #[test]
    fn provisional_reconnect_connection_and_drop_leave_destination_state_unchanged() {
        let mut server = workspace_test_server(&["w1", "w2"]);
        let workspace_id = server.app.state.workspaces[0].id.clone();
        connect_test_app_client(&mut server, 1, 80, 24);
        let foreground = server.foreground_client_id;
        let active = server.app.state.active;
        let selected = server.app.state.selected;
        let existing_surface = {
            let surface = server.clients[&1].surface.as_ref().unwrap();
            (
                surface.active_workspace_id.clone(),
                surface.selected_workspace_id.clone(),
                surface.workspace_claimed,
            )
        };
        let lifecycle = crate::workspace_lifecycle::state(
            &workspace_id,
            crate::workspace_lifecycle::unix_now(),
        );
        let geometry = server
            .workspace_geometries
            .get(&workspace_id)
            .map(|geometry| {
                (
                    geometry.owner_client_id,
                    geometry.terminal_size,
                    geometry.cell_size,
                )
            });
        let next_activity_stamp = server.next_activity_stamp;

        connect_test_provisional_client(&mut server, 2, 120, 50);
        assert!(!server.handle_server_event(ServerEvent::ClientResize {
            client_id: 2,
            cols: 140,
            rows: 60,
            cell_width_px: 10,
            cell_height_px: 20,
        }));

        assert_eq!(server.foreground_client_id, foreground);
        assert_eq!(
            (server.app.state.active, server.app.state.selected),
            (active, selected)
        );
        assert_eq!(
            {
                let surface = server.clients[&1].surface.as_ref().unwrap();
                (
                    surface.active_workspace_id.clone(),
                    surface.selected_workspace_id.clone(),
                    surface.workspace_claimed,
                )
            },
            existing_surface
        );
        assert_eq!(
            crate::workspace_lifecycle::state(
                &workspace_id,
                crate::workspace_lifecycle::unix_now(),
            ),
            lifecycle
        );
        assert_eq!(
            server
                .workspace_geometries
                .get(&workspace_id)
                .map(|geometry| {
                    (
                        geometry.owner_client_id,
                        geometry.terminal_size,
                        geometry.cell_size,
                    )
                }),
            geometry
        );
        assert_eq!(server.next_activity_stamp, next_activity_stamp);
        assert_eq!(
            render_targets(&server.clients, server.foreground_client_id).len(),
            1
        );

        assert!(server.handle_server_event(ServerEvent::ClientDisconnected { client_id: 2 }));
        assert_eq!(server.foreground_client_id, foreground);
        assert_eq!(
            (server.app.state.active, server.app.state.selected),
            (active, selected)
        );
        assert_eq!(server.next_activity_stamp, next_activity_stamp);
        assert_eq!(
            server
                .workspace_geometries
                .get(&workspace_id)
                .map(|geometry| {
                    (
                        geometry.owner_client_id,
                        geometry.terminal_size,
                        geometry.cell_size,
                    )
                }),
            geometry
        );
        crate::workspace_lifecycle::remove(&workspace_id);
        shutdown_test_runtimes(&mut server);
    }

    #[test]
    fn session_only_reconnect_acceptance_promotes_renews_and_resizes_once() {
        let mut server = workspace_test_server(&["w1", "w2"]);
        connect_test_app_client(&mut server, 1, 80, 24);
        let (control, _) = connect_test_provisional_client(&mut server, 2, 120, 40);
        drain_server_messages(&control);
        server.app.state.switch_workspace(1);
        let workspace_id = server.app.state.workspaces[1].id.clone();
        let now = crate::workspace_lifecycle::unix_now();
        let mut lifecycle = crate::workspace_lifecycle::WorkspaceLifecycle::new(
            now.saturating_sub(100),
            crate::workspace_lifecycle::LifecyclePolicy::default(),
        );
        lifecycle.phase = crate::workspace_lifecycle::LifecyclePhase::Idle;
        crate::workspace_lifecycle::restore(&workspace_id, lifecycle);
        let next_activity_stamp = server.next_activity_stamp;
        let target =
            crate::control_plane::ReconnectTarget::session_only(crate::control_plane::SessionRef {
                connection: "presentation-alias".into(),
                session: server.reconnect_session.clone(),
            });

        assert!(
            server.handle_server_event(ServerEvent::ClientReconnectArrived {
                client_id: 2,
                target,
            })
        );

        assert_eq!(
            recv_server_message_matching(&control, |message| {
                matches!(message, ServerOutput::ReconnectAccepted { .. })
            }),
            ServerOutput::ReconnectAccepted { error: None }
        );
        assert_eq!(server.foreground_client_id, Some(2));
        assert!(!server.clients[&2].provisional_reconnect);
        assert_eq!(server.next_activity_stamp, next_activity_stamp + 1);
        assert_eq!(
            client_active_workspace_id(&server, 2),
            Some(workspace_id.clone())
        );
        assert_eq!(
            server
                .workspace_geometries
                .get(&workspace_id)
                .map(|geometry| (geometry.owner_client_id, geometry.terminal_size)),
            Some((2, (120, 40)))
        );
        let renewed = crate::workspace_lifecycle::state(&workspace_id, now);
        assert_eq!(
            renewed.phase,
            crate::workspace_lifecycle::LifecyclePhase::Active
        );
        assert!(renewed.last_activity_unix >= now);
        crate::workspace_lifecycle::remove(&workspace_id);
        shutdown_test_runtimes(&mut server);
    }

    #[test]
    fn reconnect_arrival_focuses_exact_workspace_only_for_arriving_client() {
        let mut server = workspace_test_server(&["w1", "w2"]);
        let w1 = server.app.state.workspaces[0].id.clone();
        let w2 = server.app.state.workspaces[1].id.clone();
        let (first_control, _) = connect_test_provisional_client(&mut server, 1, 80, 24);
        connect_test_app_client(&mut server, 2, 90, 30);
        drain_server_messages(&first_control);
        let runtime_session = server.reconnect_session.clone();
        let target = crate::control_plane::ReconnectTarget {
            session: crate::control_plane::SessionRef {
                connection: "presentation-alias".into(),
                session: runtime_session,
            },
            workspace_id: Some(w2.clone()),
        };

        assert!(
            server.handle_server_event(ServerEvent::ClientReconnectArrived {
                client_id: 1,
                target: target.clone(),
            })
        );
        assert_eq!(
            recv_server_message_matching(&first_control, |message| {
                matches!(message, ServerOutput::ReconnectAccepted { .. })
            }),
            ServerOutput::ReconnectAccepted { error: None }
        );
        assert_eq!(client_active_workspace_id(&server, 1), Some(w2));
        assert_eq!(client_active_workspace_id(&server, 2), Some(w1.clone()));
        assert_eq!(server.app_state_active_workspace_id(), Some(w1));
        assert!(
            server.clients[&1]
                .surface
                .as_ref()
                .unwrap()
                .workspace_claimed
        );
        assert_eq!(
            server.clients[&1]
                .surface
                .as_ref()
                .unwrap()
                .control_plane
                .current_session,
            Some(target.session)
        );
        shutdown_test_runtimes(&mut server);
    }

    #[test]
    fn reconnect_arrival_rejections_preserve_client_and_global_state() {
        let mut server = workspace_test_server(&["w1", "w2"]);
        let w2 = server.app.state.workspaces[1].id.clone();
        let (control, _) = connect_test_provisional_client(&mut server, 1, 80, 24);
        connect_test_app_client(&mut server, 2, 90, 30);
        server.app.state.switch_workspace(1);
        server.app.state.control_plane.current_connection = Some("global-before".into());
        server.app.state.control_plane.current_session = Some(crate::control_plane::SessionRef {
            connection: "global-before".into(),
            session: "global-before".into(),
        });
        let runtime_session = server.reconnect_session.clone();
        let session = crate::control_plane::SessionRef {
            connection: "presentation-alias".into(),
            session: runtime_session,
        };
        let snapshot = {
            let surface = server.clients[&1].surface.as_ref().unwrap();
            (
                surface.active_workspace_id.clone(),
                surface.selected_workspace_id.clone(),
                surface.workspace_claimed,
                surface.control_plane.current_connection.clone(),
                surface.control_plane.current_session.clone(),
                server.app.state.active,
                server.app.state.selected,
                server.app.state.session_dirty,
                server.app.state.control_plane.current_connection.clone(),
                server.app.state.control_plane.current_session.clone(),
            )
        };

        let rejections = [
            (
                crate::control_plane::ReconnectTarget::session_only(
                    crate::control_plane::SessionRef {
                        connection: "alias".into(),
                        session: "bad/session".into(),
                    },
                ),
                "invalid reconnect target",
            ),
            (
                crate::control_plane::ReconnectTarget::session_only(
                    crate::control_plane::SessionRef {
                        connection: "alias".into(),
                        session: "different".into(),
                    },
                ),
                "reconnect target does not match destination session",
            ),
            (
                crate::control_plane::ReconnectTarget {
                    session: session.clone(),
                    workspace_id: Some("missing".into()),
                },
                "reconnect workspace was not found",
            ),
        ];
        for (target, expected_error) in rejections {
            assert!(
                server.handle_server_event(ServerEvent::ClientReconnectArrived {
                    client_id: 1,
                    target,
                })
            );
            assert_eq!(
                read_server_message(control.recv().expect("destination rejection")),
                ServerOutput::ReconnectAccepted {
                    error: Some(expected_error.into())
                }
            );
            let surface = server.clients[&1].surface.as_ref().unwrap();
            assert_eq!(
                (
                    surface.active_workspace_id.clone(),
                    surface.selected_workspace_id.clone(),
                    surface.workspace_claimed,
                    surface.control_plane.current_connection.clone(),
                    surface.control_plane.current_session.clone(),
                    server.app.state.active,
                    server.app.state.selected,
                    server.app.state.session_dirty,
                    server.app.state.control_plane.current_connection.clone(),
                    server.app.state.control_plane.current_session.clone(),
                ),
                snapshot
            );
        }

        let now = crate::workspace_lifecycle::unix_now();
        let lifecycle = crate::workspace_lifecycle::WorkspaceLifecycle {
            phase: crate::workspace_lifecycle::LifecyclePhase::Collecting,
            last_activity_unix: now,
            deadline_unix: Some(now),
            pinned: false,
            explicit_pin: None,
            preservation_reason: None,
            retry_count: 0,
        };
        crate::workspace_lifecycle::restore(&w2, lifecycle.clone());
        let permit = std::sync::Arc::new(crate::workspace_lifecycle::CollectionPermit::pending());
        assert!(crate::workspace_lifecycle::claim_collection(
            &w2, &permit, &lifecycle, now,
        ));
        server
            .app
            .workspace_collections_in_flight
            .insert(w2.clone(), permit);

        assert!(
            server.handle_server_event(ServerEvent::ClientReconnectArrived {
                client_id: 1,
                target: crate::control_plane::ReconnectTarget {
                    session,
                    workspace_id: Some(w2.clone()),
                },
            })
        );
        assert_eq!(
            read_server_message(control.recv().expect("collection rejection")),
            ServerOutput::ReconnectAccepted {
                error: Some("reconnect workspace was not found".into())
            }
        );
        let surface = server.clients[&1].surface.as_ref().unwrap();
        assert_eq!(
            (
                surface.active_workspace_id.clone(),
                surface.selected_workspace_id.clone(),
                surface.workspace_claimed,
                surface.control_plane.current_connection.clone(),
                surface.control_plane.current_session.clone(),
                server.app.state.active,
                server.app.state.selected,
                server.app.state.session_dirty,
                server.app.state.control_plane.current_connection.clone(),
                server.app.state.control_plane.current_session.clone(),
            ),
            snapshot
        );
        assert_eq!(crate::workspace_lifecycle::state(&w2, now), lifecycle);
        crate::workspace_lifecycle::remove(&w2);
        shutdown_test_runtimes(&mut server);
    }

    fn connect_test_app_client(
        server: &mut HeadlessServer,
        client_id: u64,
        cols: u16,
        rows: u16,
    ) -> (
        std::sync::mpsc::Receiver<Vec<u8>>,
        std::sync::mpsc::Receiver<Vec<u8>>,
    ) {
        connect_test_client(server, client_id, cols, rows, false)
    }

    fn connect_test_provisional_client(
        server: &mut HeadlessServer,
        client_id: u64,
        cols: u16,
        rows: u16,
    ) -> (
        std::sync::mpsc::Receiver<Vec<u8>>,
        std::sync::mpsc::Receiver<Vec<u8>>,
    ) {
        connect_test_client(server, client_id, cols, rows, true)
    }

    fn connect_test_client(
        server: &mut HeadlessServer,
        client_id: u64,
        cols: u16,
        rows: u16,
        provisional_reconnect: bool,
    ) -> (
        std::sync::mpsc::Receiver<Vec<u8>>,
        std::sync::mpsc::Receiver<Vec<u8>>,
    ) {
        let (writer, control_rx, render_rx) = test_client_writer();
        assert!(server.handle_server_event(ServerEvent::ClientConnected {
            client_id,
            cols,
            rows,
            cell_width_px: 0,
            cell_height_px: 0,
            render_encoding: RenderEncoding::SemanticFrame,
            keybindings: None,
            direct_attach_requested: false,
            provisional_reconnect,
            writer,
        }));
        (control_rx, render_rx)
    }

    fn client_active_workspace_id(server: &HeadlessServer, client_id: u64) -> Option<String> {
        server
            .clients
            .get(&client_id)
            .and_then(|client| client.surface.as_ref())
            .and_then(ClientSurfaceState::active_workspace_id)
            .map(str::to_owned)
    }

    fn workspace_test_server(names: &[&str]) -> HeadlessServer {
        let mut server = test_headless_server();
        server.app.state.workspaces = names
            .iter()
            .map(|name| crate::workspace::Workspace::test_new(name))
            .collect();
        server.app.state.ensure_test_terminals();
        server.app.state.active = (!server.app.state.workspaces.is_empty()).then_some(0);
        server.app.state.selected = 0;
        server.app.state.mode = crate::app::Mode::Terminal;
        server
    }

    #[test]
    fn app_clients_keep_independent_workspaces_across_input_and_render() {
        let mut server = workspace_test_server(&["w1", "w2"]);
        let w1 = server.app.state.workspaces[0].id.clone();
        let w2 = server.app.state.workspaces[1].id.clone();
        let _client1 = connect_test_app_client(&mut server, 1, 80, 24);
        let _client2 = connect_test_app_client(&mut server, 2, 90, 30);

        let _ = server.with_shared_app_state(2, |server| server.app.state.switch_workspace(1));
        assert_eq!(
            client_active_workspace_id(&server, 1).as_deref(),
            Some(w1.as_str())
        );
        assert_eq!(
            client_active_workspace_id(&server, 2).as_deref(),
            Some(w2.as_str())
        );

        assert!(server.handle_server_event(ServerEvent::ClientInputEvents {
            client_id: 2,
            events: vec![protocol::ClientInputEvent::FocusGained],
        }));
        server.render_and_stream();

        assert_eq!(
            client_active_workspace_id(&server, 1).as_deref(),
            Some(w1.as_str())
        );
        assert_eq!(
            client_active_workspace_id(&server, 2).as_deref(),
            Some(w2.as_str())
        );
    }

    #[test]
    fn full_app_clients_isolate_presentation_while_sharing_canonical_runtime() {
        let mut server = workspace_test_server(&["w1", "w2"]);
        let first_workspace = server.app.state.workspaces[0].id.clone();
        let second_workspace = server.app.state.workspaces[1].id.clone();
        let first_pane = server.app.state.workspaces[0].tabs[0].root_pane;
        let second_pane = server.app.state.workspaces[1].tabs[0].root_pane;
        let canonical_mode = server.app.state.mode;
        let canonical_active = server.app.state.active;
        let canonical_sidebar_width = server.app.state.sidebar_width;
        let first_click = Instant::now();
        let _client1 = connect_test_app_client(&mut server, 11, 80, 24);
        let _client2 = connect_test_app_client(&mut server, 22, 120, 40);

        server
            .with_shared_app_state(11, |server| {
                server.app.state.mode = crate::app::Mode::ControlPlane;
                server.app.state.control_plane.query = "first palette".into();
                server.app.state.control_plane.selected = 0;
                server.app.state.sidebar_width = 31;
                server.app.state.sidebar_width_auto = false;
                server.app.state.explorer_scroll = 5;
                server.app.state.selection = Some(crate::selection::Selection::range(
                    first_pane, 0, 0, 2, None,
                ));
                server.app.last_sidebar_divider_click = Some(first_click);
                server.app.suppressed_repeat_keys.insert((
                    crossterm::event::KeyCode::Char('x'),
                    crossterm::event::KeyModifiers::CONTROL,
                ));
            })
            .expect("first FullApp surface");
        server
            .with_shared_app_state(22, |server| {
                server.app.state.switch_workspace(1);
                server.app.state.mode = crate::app::Mode::Settings;
                server.app.state.control_plane.query = "second palette".into();
                server.app.state.control_plane.selected = 0;
                server.app.state.sidebar_width = 43;
                server.app.state.sidebar_width_auto = false;
                server.app.state.explorer_scroll = 1;
                assert!(server.app.state.selection.is_none());
                assert!(server.app.last_sidebar_divider_click.is_none());
                assert!(server.app.suppressed_repeat_keys.is_empty());
            })
            .expect("second FullApp surface");

        assert_eq!(
            server.clients[&11]
                .surface
                .as_ref()
                .unwrap()
                .explorer_scroll,
            5
        );
        assert_eq!(
            server.clients[&22]
                .surface
                .as_ref()
                .unwrap()
                .explorer_scroll,
            1
        );

        assert!(server
            .render_app_frame_for_client(
                11,
                Rect::new(0, 0, 80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                true,
            )
            .is_some());
        assert!(server
            .render_app_frame_for_client(
                22,
                Rect::new(0, 0, 120, 40),
                crate::kitty_graphics::HostCellSize::default(),
                true,
            )
            .is_some());

        let first = server.clients[&11].surface.as_ref().unwrap();
        let second = server.clients[&22].surface.as_ref().unwrap();
        assert_eq!(
            first.active_workspace_id.as_deref(),
            Some(first_workspace.as_str())
        );
        assert_eq!(
            second.active_workspace_id.as_deref(),
            Some(second_workspace.as_str())
        );
        assert_eq!(first.mode, crate::app::Mode::ControlPlane);
        assert_eq!(second.mode, crate::app::Mode::Settings);
        assert_eq!(
            (
                first.control_plane.query.as_str(),
                first.control_plane.selected
            ),
            ("first palette", 0)
        );
        assert_eq!(
            (
                second.control_plane.query.as_str(),
                second.control_plane.selected
            ),
            ("second palette", 0)
        );
        assert_eq!(first.sidebar_width, 31);
        assert_eq!(second.sidebar_width, 43);
        assert!(first.selection.is_some());
        assert!(second.selection.is_none());
        assert_eq!(first.last_sidebar_divider_click, Some(first_click));
        assert!(second.last_sidebar_divider_click.is_none());
        assert_eq!(first.suppressed_repeat_keys.len(), 1);
        assert!(second.suppressed_repeat_keys.is_empty());
        assert_ne!(first.view.terminal_area, second.view.terminal_area);

        let now = Instant::now();
        server
            .with_shared_app_state(11, |server| {
                assert!(server.app.state.selection.as_mut().unwrap().finish());
                server.app.selection_highlight_clear_deadline = Some(now);
            })
            .unwrap();
        server
            .with_shared_app_state(22, |server| {
                let mut selection = crate::selection::Selection::range(second_pane, 0, 0, 2, None);
                assert!(selection.finish());
                server.app.state.selection = Some(selection);
                server.app.selection_highlight_clear_deadline = Some(now + Duration::from_secs(60));
            })
            .unwrap();
        assert!(server.handle_scheduled_tasks_headless(now, false));
        assert!(server.clients[&11]
            .surface
            .as_ref()
            .unwrap()
            .selection
            .is_none());
        assert!(server.clients[&22]
            .surface
            .as_ref()
            .unwrap()
            .selection
            .is_some());

        assert_eq!(server.app.state.mode, canonical_mode);
        assert_eq!(server.app.state.active, canonical_active);
        assert_eq!(server.app.state.sidebar_width, canonical_sidebar_width);
        assert!(server.app.state.selection.is_none());
        assert!(server.app.last_sidebar_divider_click.is_none());
        assert!(server.app.suppressed_repeat_keys.is_empty());
        assert_eq!(server.app.state.workspaces[0].tabs[0].root_pane, first_pane);
        server.app.state.assert_invariants_for_test();
    }

    #[test]
    fn full_app_presentation_deadlines_expire_per_client() {
        let mut server = workspace_test_server(&["shared"]);
        let _client1 = connect_test_app_client(&mut server, 11, 80, 24);
        let _client2 = connect_test_app_client(&mut server, 22, 100, 40);
        let now = Instant::now();

        for (client_id, deadline) in [(11, now), (22, now + Duration::from_secs(60))] {
            server
                .with_shared_app_state(client_id, |server| {
                    server.app.state.toast = Some(crate::app::state::ToastNotification {
                        kind: crate::app::state::ToastKind::Finished,
                        title: format!("client {client_id}"),
                        context: String::new(),
                        position: None,
                        target: None,
                    });
                    server.app.toast_deadline = Some(deadline);
                    server.app.state.copy_feedback = Some(crate::app::state::CopyFeedback {
                        message: format!("client {client_id}"),
                    });
                    server.app.copy_feedback_deadline = Some(deadline);
                })
                .expect("FullApp surface");
        }
        server.app.state.toast = Some(crate::app::state::ToastNotification {
            kind: crate::app::state::ToastKind::Finished,
            title: "canonical fallback".into(),
            context: String::new(),
            position: None,
            target: None,
        });
        server.app.toast_deadline = Some(now);
        server.app.state.copy_feedback = Some(crate::app::state::CopyFeedback {
            message: "canonical fallback".into(),
        });
        server.app.copy_feedback_deadline = Some(now);

        assert!(server.handle_scheduled_tasks_headless(now, false));

        let first = server.clients[&11].surface.as_ref().expect("first surface");
        assert!(first.toast.is_none());
        assert!(first.toast_deadline.is_none());
        assert!(first.copy_feedback.is_none());
        assert!(first.copy_feedback_deadline.is_none());
        let second = server.clients[&22]
            .surface
            .as_ref()
            .expect("second surface");
        assert!(second.toast.is_some());
        assert_eq!(second.toast_deadline, Some(now + Duration::from_secs(60)));
        assert!(second.copy_feedback.is_some());
        assert_eq!(
            second.copy_feedback_deadline,
            Some(now + Duration::from_secs(60))
        );
        assert!(server.app.state.toast.is_none());
        assert!(server.app.toast_deadline.is_none());
        assert!(server.app.state.copy_feedback.is_none());
        assert!(server.app.copy_feedback_deadline.is_none());
    }

    #[test]
    fn full_app_disconnect_preserves_other_surface_and_transfers_exact_ownership() {
        let mut server = test_headless_server();
        server.app.state = crate::app::state::AppState::test_with_adversarial_identity_state();
        server.app.state.ensure_test_terminals();
        server.app.state.mode = crate::app::Mode::Terminal;
        let workspace_id = server.app.state.workspaces[0].id.clone();
        let first_attachment = fallback_attachment_id(7);
        let second_attachment = fallback_attachment_id(42);
        let _client1 = connect_test_app_client(&mut server, 7, 80, 24);
        let _client2 = connect_test_app_client(&mut server, 42, 100, 40);

        assert_eq!(server.link_attachments[&7], first_attachment);
        assert_eq!(server.link_attachments[&42], second_attachment);
        server.promote_client_to_foreground(7);
        server.resize_app_client_workspace_to_client(7, false);
        server
            .with_shared_app_state(42, |server| {
                server.app.state.mode = crate::app::Mode::Navigator;
                server.app.state.navigator.query = "still attached".into();
                server.app.state.sidebar_collapsed = true;
            })
            .expect("remaining FullApp surface");
        server.app.state.assert_invariants_for_test();

        assert!(server.handle_server_event(ServerEvent::ClientDisconnected { client_id: 7 }));

        assert!(!server.clients.contains_key(&7));
        assert!(!server.link_attachments.contains_key(&7));
        assert_eq!(server.link_attachments[&42], second_attachment);
        assert_eq!(server.foreground_client_id, Some(42));
        assert_eq!(
            server
                .workspace_geometries
                .get(&workspace_id)
                .map(|geometry| (geometry.owner_client_id, geometry.terminal_size)),
            Some((42, (100, 40)))
        );
        assert_eq!(server.foreground_full_app_client_id(), Some(42));
        assert!(server.handle_server_event(ServerEvent::ClientInputEvents {
            client_id: 42,
            events: vec![protocol::ClientInputEvent::FocusGained],
        }));
        assert!(server
            .render_app_frame_for_client(
                42,
                Rect::new(0, 0, 100, 40),
                crate::kitty_graphics::HostCellSize::default(),
                true,
            )
            .is_some());
        let remaining = server.clients[&42].surface.as_ref().unwrap();
        assert_eq!(remaining.mode, crate::app::Mode::Navigator);
        assert_eq!(remaining.navigator.query, "still attached");
        assert!(remaining.sidebar_collapsed);
        server.app.state.assert_invariants_for_test();
        shutdown_test_runtimes(&mut server);
    }

    #[test]
    fn claimed_single_app_client_ignores_default_workspace_focus() {
        let mut server = workspace_test_server(&["client", "api"]);
        let client_workspace = server.app.state.workspaces[0].id.clone();
        let api_workspace = server.app.state.workspaces[1].id.clone();
        let _client = connect_test_app_client(&mut server, 1, 80, 24);
        server
            .clients
            .get_mut(&1)
            .unwrap()
            .surface
            .as_mut()
            .unwrap()
            .workspace_claimed = true;

        let (respond_to, response_rx) = std::sync::mpsc::channel();
        assert!(
            server.handle_api_request_with_shutdown_check(api::ApiRequestMessage {
                request: api::schema::Request {
                    id: "focus_api_workspace".into(),
                    method: api::schema::Method::WorkspaceFocus(api::schema::WorkspaceTarget {
                        workspace_id: api_workspace,
                    }),
                },
                respond_to,
                response_written: None,
            })
        );
        let response: serde_json::Value = serde_json::from_str(
            &response_rx
                .recv_timeout(Duration::from_millis(100))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(response["result"]["workspace"]["focused"], true);

        server.render_and_stream();

        assert_eq!(
            client_active_workspace_id(&server, 1).as_deref(),
            Some(client_workspace.as_str())
        );
    }

    #[test]
    fn same_workspace_clients_share_tab_and_pane_focus() {
        let mut server = workspace_test_server(&["shared"]);
        let second_pane =
            server.app.state.workspaces[0].test_split(ratatui::layout::Direction::Horizontal);
        server.app.state.workspaces[0].test_add_tab(Some("two"));
        let _client1 = connect_test_app_client(&mut server, 1, 80, 24);
        let _client2 = connect_test_app_client(&mut server, 2, 80, 24);

        let _ = server.with_shared_app_state(1, |server| {
            server.app.state.workspaces[0].switch_tab(1);
            server.app.state.workspaces[0].switch_tab(0);
            server.app.state.focus_pane_in_workspace(0, second_pane);
        });

        let _ = server.with_shared_app_state(2, |server| {
            assert_eq!(server.app.state.workspaces[0].active_tab, 0);
            assert_eq!(
                server.app.state.workspaces[0].focused_pane_id(),
                Some(second_pane)
            );
        });
    }

    #[test]
    fn app_client_resize_scopes_geometry_to_viewed_workspace() {
        let mut server = workspace_test_server(&["w1", "w2"]);
        let w1 = server.app.state.workspaces[0].id.clone();
        let w2 = server.app.state.workspaces[1].id.clone();
        let _client1 = connect_test_app_client(&mut server, 1, 80, 24);
        let _client2 = connect_test_app_client(&mut server, 2, 100, 40);
        let _ = server.with_shared_app_state(2, |server| server.app.state.switch_workspace(1));
        server.resize_app_client_workspace_to_client(2, false);
        let w2_before = server.workspace_geometries.get(&w2).copied();

        assert!(server.handle_server_event(ServerEvent::ClientResize {
            client_id: 1,
            cols: 120,
            rows: 50,
            cell_width_px: 0,
            cell_height_px: 0,
        }));

        assert_eq!(
            server
                .workspace_geometries
                .get(&w1)
                .map(|geometry| geometry.terminal_size),
            Some((120, 50))
        );
        assert_eq!(
            server
                .workspace_geometries
                .get(&w2)
                .map(|geometry| geometry.terminal_size),
            w2_before.map(|geometry| geometry.terminal_size)
        );
    }

    #[test]
    fn resizing_one_client_does_not_resize_another_owned_workspace() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        let _runtime_guard = rt.enter();
        let mut server = workspace_test_server(&["w1", "w2"]);
        let w2_pane = server.app.state.workspaces[1].tabs[0].root_pane;
        server.app.state.workspaces[1].tabs[0].runtimes.insert(
            w2_pane,
            crate::terminal::TerminalRuntime::test_with_screen_bytes(80, 24, b""),
        );
        let _client1 = connect_test_app_client(&mut server, 1, 80, 24);
        let _client2 = connect_test_app_client(&mut server, 2, 100, 40);
        let _ = server.with_shared_app_state(2, |server| server.app.state.switch_workspace(1));
        server.resize_app_client_workspace_to_client(2, false);
        let owner_size = server
            .app
            .state
            .runtime_for_pane(&server.app.terminal_runtimes, w2_pane)
            .expect("workspace 2 runtime")
            .current_size();

        server.resize_app_client_workspace_to_client(1, false);

        assert_eq!(
            server
                .app
                .state
                .runtime_for_pane(&server.app.terminal_runtimes, w2_pane)
                .expect("workspace 2 runtime")
                .current_size(),
            owner_size,
            "resizing workspace 1 must not resize workspace 2 away from its owner's geometry"
        );
    }

    #[test]
    fn workspace_geometry_owner_disconnect_transfers_and_redraws() {
        let mut server = workspace_test_server(&["shared"]);
        let workspace_id = server.app.state.workspaces[0].id.clone();
        let _client1 = connect_test_app_client(&mut server, 1, 80, 24);
        let _client2 = connect_test_app_client(&mut server, 2, 100, 40);
        server.resize_app_client_workspace_to_client(1, false);
        server
            .clients
            .get_mut(&2)
            .expect("client 2")
            .graphics_surface_reset_pending = false;

        server.remove_client_and_resize_if_needed(1);

        assert_eq!(
            server
                .workspace_geometries
                .get(&workspace_id)
                .map(|geometry| (geometry.owner_client_id, geometry.terminal_size)),
            Some((2, (100, 40)))
        );
        assert!(
            server
                .clients
                .get(&2)
                .expect("client 2")
                .graphics_surface_reset_pending,
            "transferred owner needs a fresh full redraw"
        );
    }

    #[test]
    fn workspace_geometry_owner_disconnect_without_viewer_removes_ownership() {
        let mut server = workspace_test_server(&["private"]);
        let workspace_id = server.app.state.workspaces[0].id.clone();
        let _client = connect_test_app_client(&mut server, 1, 80, 24);
        server.resize_app_client_workspace_to_client(1, false);

        server.remove_client_and_resize_if_needed(1);

        assert!(!server.workspace_geometries.contains_key(&workspace_id));
    }

    #[test]
    fn workspace_geometry_owner_switch_transfers_old_workspace() {
        let mut server = workspace_test_server(&["w1", "w2"]);
        let w1 = server.app.state.workspaces[0].id.clone();
        let _client1 = connect_test_app_client(&mut server, 1, 80, 24);
        let _client2 = connect_test_app_client(&mut server, 2, 100, 40);
        server.resize_app_client_workspace_to_client(1, false);
        let _ = server.with_shared_app_state(1, |server| server.app.state.switch_workspace(1));

        assert!(server.transfer_workspace_geometry_owner_if_owned_by(&w1, 1));

        assert_eq!(
            server
                .workspace_geometries
                .get(&w1)
                .map(|geometry| (geometry.owner_client_id, geometry.terminal_size)),
            Some((2, (100, 40)))
        );
    }

    #[test]
    fn foreground_render_does_not_resize_workspace_owned_by_another_client() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        let _runtime_guard = rt.enter();
        let mut server = test_headless_server();
        let mut workspace = crate::workspace::Workspace::test_new("shared");
        let pane_id = workspace.tabs[0].root_pane;
        workspace.tabs[0].runtimes.insert(
            pane_id,
            crate::terminal::TerminalRuntime::test_with_screen_bytes(80, 24, b""),
        );
        server.app.state.workspaces = vec![workspace];
        server.app.state.ensure_test_terminals();
        server.app.state.active = Some(0);
        server.app.state.selected = 0;
        server.app.state.mode = crate::app::Mode::Terminal;

        let _client1 = connect_test_app_client(&mut server, 1, 80, 24);
        let _client2 = connect_test_app_client(&mut server, 2, 100, 40);
        server.resize_app_client_workspace_to_client(1, false);
        let owner_size = server
            .app
            .state
            .runtime_for_pane(&server.app.terminal_runtimes, pane_id)
            .expect("pane runtime")
            .current_size();
        server.foreground_client_id = Some(2);
        server.sync_foreground_client_state();

        server.render_and_stream();

        assert_eq!(
            server
                .app
                .state
                .runtime_for_pane(&server.app.terminal_runtimes, pane_id)
                .expect("pane runtime")
                .current_size(),
            owner_size
        );
    }

    #[test]
    fn terminal_observe_is_multi_client_but_control_has_one_owner() {
        let mut server = workspace_test_server(&["term"]);
        let terminal_id = server.app.state.workspaces[0].tabs[0]
            .panes
            .values()
            .next()
            .expect("pane")
            .attached_terminal_id
            .to_string();
        for client_id in [1, 2, 3] {
            let (writer, _control_rx, _render_rx) = test_client_writer();
            assert!(server.handle_server_event(ServerEvent::ClientConnected {
                client_id,
                cols: 80,
                rows: 24,
                cell_width_px: 0,
                cell_height_px: 0,
                render_encoding: RenderEncoding::SemanticFrame,
                keybindings: None,
                direct_attach_requested: true,
                provisional_reconnect: false,
                writer,
            }));
        }

        assert!(
            server.handle_server_event(ServerEvent::ClientObserveTerminal {
                client_id: 1,
                target: terminal_id.clone(),
            })
        );
        assert!(
            server.handle_server_event(ServerEvent::ClientObserveTerminal {
                client_id: 2,
                target: terminal_id.clone(),
            })
        );
        assert!(server.terminal_attach_owners.is_empty());
        assert!(
            server.handle_server_event(ServerEvent::ClientControlTerminal {
                client_id: 3,
                target: terminal_id.clone(),
                takeover: false,
            })
        );
        assert_eq!(server.terminal_attach_owners.get(&terminal_id), Some(&3));

        let (writer, _control_rx, _render_rx) = test_client_writer();
        assert!(server.handle_server_event(ServerEvent::ClientConnected {
            client_id: 4,
            cols: 80,
            rows: 24,
            cell_width_px: 0,
            cell_height_px: 0,
            render_encoding: RenderEncoding::SemanticFrame,
            keybindings: None,
            direct_attach_requested: true,
            provisional_reconnect: false,
            writer,
        }));
        assert!(
            !server.handle_server_event(ServerEvent::ClientControlTerminal {
                client_id: 4,
                target: terminal_id.clone(),
                takeover: false,
            })
        );
        assert_eq!(server.terminal_attach_owners.get(&terminal_id), Some(&3));
    }

    fn retained_test_server(
        initial_screen: &[u8],
    ) -> (
        HeadlessServer,
        std::sync::mpsc::Receiver<Vec<u8>>,
        crate::layout::PaneId,
    ) {
        let mut server = test_headless_server();
        let mut workspace = crate::workspace::Workspace::test_new("test");
        let pane_id = workspace.focused_pane_id().expect("focused pane");
        workspace.insert_test_runtime(
            pane_id,
            crate::terminal::TerminalRuntime::test_with_screen_bytes(80, 24, initial_screen),
        );
        server.app.state.workspaces = vec![workspace];
        server.app.state.active = Some(0);
        server.app.state.selected = 0;
        server.app.state.mode = crate::app::Mode::Terminal;

        let (client_tx, _client_control_rx, client_rx) = test_client_writer();
        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::SemanticFrame,
                Some(client_tx),
            ),
        );
        server.foreground_client_id = Some(1);

        (server, client_rx, pane_id)
    }

    fn assert_frame_data_eq(actual: &FrameData, expected: &FrameData) {
        assert_eq!(
            (actual.width, actual.height),
            (expected.width, expected.height)
        );
        assert_eq!(actual.cursor, expected.cursor, "cursor mismatch");
        assert_eq!(actual.hyperlinks, expected.hyperlinks, "hyperlink mismatch");
        assert_eq!(actual.graphics, expected.graphics, "graphics mismatch");
        assert_eq!(
            actual.cells.len(),
            expected.cells.len(),
            "cell length mismatch"
        );
        for (idx, (actual_cell, expected_cell)) in
            actual.cells.iter().zip(expected.cells.iter()).enumerate()
        {
            assert_eq!(
                actual_cell,
                expected_cell,
                "cell mismatch at index {idx} (x={}, y={})",
                idx % usize::from(actual.width),
                idx / usize::from(actual.width),
            );
        }
    }

    #[test]
    fn foreground_client_applies_client_keybindings() {
        let mut server = test_headless_server();
        let local_config: crate::config::Config = toml::from_str(
            r#"
[keys]
prefix = "ctrl+a"
new_tab = "prefix+t"
"#,
        )
        .unwrap();
        let local_keybindings = local_config.live_keybinds().unwrap();
        let (writer_a, _control_a, _render_a) = test_client_writer();
        let (writer_b, _control_b, _render_b) = test_client_writer();

        assert!(server.handle_server_event(ServerEvent::ClientConnected {
            client_id: 1,
            cols: 80,
            rows: 24,
            cell_width_px: 0,
            cell_height_px: 0,
            render_encoding: RenderEncoding::SemanticFrame,
            keybindings: Some(Box::new(local_keybindings)),
            direct_attach_requested: false,
            provisional_reconnect: false,
            writer: writer_a,
        }));
        assert_eq!(
            server.app.state.prefix_code,
            crossterm::event::KeyCode::Char('a')
        );
        assert!(server
            .app
            .state
            .keybinds
            .new_tab
            .bindings
            .iter()
            .any(|binding| binding.label == "prefix+t"));

        assert!(server.handle_server_event(ServerEvent::ClientConnected {
            client_id: 2,
            cols: 80,
            rows: 24,
            cell_width_px: 0,
            cell_height_px: 0,
            render_encoding: RenderEncoding::SemanticFrame,
            keybindings: None,
            direct_attach_requested: false,
            provisional_reconnect: false,
            writer: writer_b,
        }));
        assert_eq!(
            server.app.state.prefix_code,
            crossterm::event::KeyCode::Char('b')
        );
        assert!(server
            .app
            .state
            .keybinds
            .new_tab
            .bindings
            .iter()
            .any(|binding| binding.label == "prefix+c"));
    }

    #[test]
    fn local_keybinding_client_hides_server_keybinding_warnings() {
        let mut server = test_headless_server();
        let diagnostics = vec![
            "unsafe direct keybinding: keys.close_pane = \"x\" would intercept typing".to_owned(),
            "theme warning".to_owned(),
        ];
        let (full, without_keybindings) = server_config_diagnostic_summaries(&diagnostics);
        server.server_config_diagnostic = full.clone();
        server.server_config_diagnostic_without_keybindings = without_keybindings.clone();
        server.app.state.config_diagnostic = full;
        let local_keybindings = crate::config::Config::default().live_keybinds().unwrap();
        let (writer_a, _control_a, _render_a) = test_client_writer();
        let (writer_b, _control_b, _render_b) = test_client_writer();

        assert!(server.handle_server_event(ServerEvent::ClientConnected {
            client_id: 1,
            cols: 80,
            rows: 24,
            cell_width_px: 0,
            cell_height_px: 0,
            render_encoding: RenderEncoding::SemanticFrame,
            keybindings: Some(Box::new(local_keybindings)),
            direct_attach_requested: false,
            provisional_reconnect: false,
            writer: writer_a,
        }));
        assert_eq!(server.app.state.config_diagnostic, without_keybindings);

        assert!(server.handle_server_event(ServerEvent::ClientConnected {
            client_id: 2,
            cols: 80,
            rows: 24,
            cell_width_px: 0,
            cell_height_px: 0,
            render_encoding: RenderEncoding::SemanticFrame,
            keybindings: None,
            direct_attach_requested: false,
            provisional_reconnect: false,
            writer: writer_b,
        }));
        assert_eq!(
            server.app.state.config_diagnostic,
            server.server_config_diagnostic
        );
    }

    #[test]
    fn local_keybinding_client_keeps_local_keybindings_after_settings_save() {
        let path = std::env::temp_dir().join(format!(
            "axis-headless-settings-{}-{}.toml",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::write(&path, "onboarding = false\n").unwrap();
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        std::env::set_var(crate::config::CONFIG_PATH_ENV_VAR, &path);

        let mut server = test_headless_server();
        let local_config: crate::config::Config = toml::from_str(
            r#"
[keys]
prefix = "ctrl+a"
new_workspace = "prefix+n"
next_tab = ""
"#,
        )
        .unwrap();
        let local_keybindings = local_config.live_keybinds().unwrap();
        let (writer, _control, _render) = test_client_writer();
        assert!(server.handle_server_event(ServerEvent::ClientConnected {
            client_id: 1,
            cols: 80,
            rows: 24,
            cell_width_px: 0,
            cell_height_px: 0,
            render_encoding: RenderEncoding::SemanticFrame,
            keybindings: Some(Box::new(local_keybindings)),
            direct_attach_requested: false,
            provisional_reconnect: false,
            writer,
        }));
        let _ = server.with_shared_app_state(1, |server| {
            server.app.state.mode = crate::app::Mode::Settings;
            server.app.state.settings.section = crate::app::state::SettingsSection::Toast;
            server.app.state.settings.list.selected = 1;
        });

        assert!(server.handle_server_event(ServerEvent::ClientInput {
            client_id: 1,
            data: b"\r".to_vec(),
        }));

        let _ = server.with_shared_app_state(1, |server| {
            assert_eq!(
                server.app.state.prefix_code,
                crossterm::event::KeyCode::Char('a')
            );
            assert!(server
                .app
                .state
                .keybinds
                .new_workspace
                .bindings
                .iter()
                .any(|binding| binding.label == "prefix+n"));
            assert!(server.app.state.toast.is_none());
        });
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("delivery = \"axis\""));

        std::env::remove_var(crate::config::CONFIG_PATH_ENV_VAR);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn invalid_server_keybindings_apply_valid_subset_after_settings_save_without_caching_local_keybindings(
    ) {
        let path = std::env::temp_dir().join(format!(
            "axis-headless-invalid-settings-{}-{}.toml",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::write(
            &path,
            "onboarding = false\n[keys]\nnew_workspace = \"x\"\n[ui.toast]\ndelivery = \"off\"\n",
        )
        .unwrap();
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        std::env::set_var(crate::config::CONFIG_PATH_ENV_VAR, &path);

        let mut server = test_headless_server();
        let previous_server_config: crate::config::Config =
            toml::from_str("[keys]\nprefix = \"ctrl+c\"\nnew_workspace = \"prefix+m\"\n").unwrap();
        server.server_keybindings = previous_server_config.live_keybinds().unwrap();
        let local_config: crate::config::Config = toml::from_str(
            r#"
[keys]
prefix = "ctrl+a"
new_workspace = "prefix+n"
next_tab = ""
"#,
        )
        .unwrap();
        let (writer_a, _control_a, _render_a) = test_client_writer();
        let (writer_b, _control_b, _render_b) = test_client_writer();

        assert!(server.handle_server_event(ServerEvent::ClientConnected {
            client_id: 1,
            cols: 80,
            rows: 24,
            cell_width_px: 0,
            cell_height_px: 0,
            render_encoding: RenderEncoding::SemanticFrame,
            keybindings: Some(Box::new(local_config.live_keybinds().unwrap())),
            direct_attach_requested: false,
            provisional_reconnect: false,
            writer: writer_a,
        }));
        let _ = server.with_shared_app_state(1, |server| {
            server.app.state.mode = crate::app::Mode::Settings;
            server.app.state.settings.section = crate::app::state::SettingsSection::Toast;
            server.app.state.settings.list.selected = 1;
        });

        assert!(server.handle_server_event(ServerEvent::ClientInput {
            client_id: 1,
            data: b"\r".to_vec(),
        }));

        assert!(server.handle_server_event(ServerEvent::ClientConnected {
            client_id: 2,
            cols: 80,
            rows: 24,
            cell_width_px: 0,
            cell_height_px: 0,
            render_encoding: RenderEncoding::SemanticFrame,
            keybindings: None,
            direct_attach_requested: false,
            provisional_reconnect: false,
            writer: writer_b,
        }));
        assert_eq!(
            server.app.state.prefix_code,
            crossterm::event::KeyCode::Char('b')
        );
        assert!(!server
            .app
            .state
            .keybinds
            .new_workspace
            .bindings
            .iter()
            .any(|binding| binding.label == "prefix+n"));
        assert!(server.app.state.keybinds.new_workspace.bindings.is_empty());

        std::env::remove_var(crate::config::CONFIG_PATH_ENV_VAR);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn terminal_attach_rejects_missing_terminal_and_removes_client() {
        let mut server = test_headless_server();
        let (writer, control_rx, _render_rx) = test_client_writer();

        assert!(server.handle_server_event(ServerEvent::ClientConnected {
            client_id: 7,
            cols: 80,
            rows: 24,
            cell_width_px: 0,
            cell_height_px: 0,
            render_encoding: RenderEncoding::TerminalAnsi,
            keybindings: None,
            direct_attach_requested: true,
            provisional_reconnect: false,
            writer,
        }));
        assert!(server.clients.contains_key(&7));

        assert!(
            !server.handle_server_event(ServerEvent::ClientControlTerminal {
                client_id: 7,
                target: "term_missing".to_owned(),
                takeover: false,
            })
        );
        assert!(!server.clients.contains_key(&7));
        let reason = read_server_shutdown_reason(control_rx.recv().expect("shutdown message"));
        assert_eq!(
            reason,
            Some(
                "terminal session control failed: terminal target term_missing not found"
                    .to_owned()
            )
        );
    }

    fn with_terminal_session_test_server(
        test: impl FnOnce(&mut HeadlessServer, crate::terminal::TerminalId, String, String),
    ) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        let _runtime_guard = rt.enter();
        let mut server = test_headless_server();
        let workspace = crate::workspace::Workspace::test_new("test");
        let pane_id = workspace.tabs[0].root_pane;
        let terminal_id = workspace.terminal_id(pane_id).expect("terminal id").clone();
        let terminal_id_string = terminal_id.to_string();
        let public_pane_id = format!("{}:p1", workspace.id);
        server.app.state.workspaces = vec![workspace];
        server.app.state.ensure_test_terminals();
        server.app.terminal_runtimes.insert(
            terminal_id.clone(),
            crate::terminal::TerminalRuntime::test_with_screen_bytes(80, 24, b""),
        );

        test(&mut server, terminal_id, terminal_id_string, public_pane_id);

        drop(server);
        drop(_runtime_guard);
        rt.shutdown_timeout(Duration::from_millis(100));
    }

    #[cfg(unix)]
    #[test]
    fn link_full_app_product_parity_terminal_control_startup_and_authority() {
        use crate::protocol::axis_link_v1::carrier::LocalConnection;
        use crate::protocol::axis_link_v1::client_runtime::ClientLinkRuntime;
        use crate::protocol::axis_link_v1::generated::{
            self, envelope, input_event, presentation_control, Domain, InputEvent,
            KeybindingConfig, PresentationControl, PresentationEncoding, RawInput, Role,
        };
        use crate::protocol::axis_link_v1::runtime::RuntimeError;

        with_terminal_session_test_server(|server, terminal_id, _, pane_id| {
            let (terminal_runtime, mut pty_rx) =
                crate::terminal::TerminalRuntime::test_with_channel_capacity(80, 24, 1);
            server
                .app
                .terminal_runtimes
                .insert(terminal_id, terminal_runtime);
            crate::server::client_transport::seed_runtime(
                &server.link_runtime,
                &server.app.state,
                &server.app.terminal_runtimes,
                &server.reconnect_session,
                &server.reconnect_session,
            )
            .unwrap();

            let mut connection =
                LocalConnection::connect_at(server.client_listener.path()).unwrap();
            connection
                .set_read_timeout(Some(Duration::from_millis(10)))
                .unwrap();
            server.accept_client_connections().unwrap();
            let attachment = [0x54; 16];
            let mut client = ClientLinkRuntime::new(
                attachment,
                attachment,
                Role::TerminalControl,
                vec![PresentationEncoding::AnsiBytes],
            )
            .unwrap();
            connection
                .write_envelope(&client.hello_envelope(None))
                .unwrap();

            let mut saw_hello = false;
            let mut snapshots = Vec::new();
            for _ in 0..128 {
                match connection.read_envelope() {
                    Ok(Some(envelope)) => {
                        saw_hello |= matches!(
                            &envelope.body,
                            Some(envelope::Body::ServerHello(hello))
                                if hello.role == Role::TerminalControl as i32
                        );
                        if let Some(envelope::Body::Snapshot(snapshot)) = &envelope.body {
                            snapshots.push(Domain::try_from(snapshot.domain).unwrap());
                        }
                        client.accept_server_envelope(envelope).unwrap();
                    }
                    Ok(None) => panic!("TerminalControl closed before baseline"),
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) =>
                    {
                        std::thread::sleep(Duration::from_millis(1))
                    }
                    Err(error) => panic!("TerminalControl handshake failed: {error}"),
                }
                if saw_hello && !client.presentation.baseline_required() {
                    break;
                }
            }
            assert!(saw_hello, "TerminalControl received ServerHello");
            assert!(
                !client.presentation.baseline_required(),
                "TerminalControl received its presentation baseline"
            );
            assert_eq!(
                snapshots,
                [
                    Domain::Session,
                    Domain::Workspaces,
                    Domain::Tabs,
                    Domain::Panes,
                    Domain::Terminals,
                ],
                "initial domains are the exact TerminalControl contract intersection"
            );

            connection
                .write_envelope(
                    &client
                        .presentation_control(PresentationControl {
                            control: Some(presentation_control::Control::KeybindingConfig(
                                KeybindingConfig {
                                    revision: String::new(),
                                },
                            )),
                        })
                        .unwrap(),
                )
                .unwrap();
            let client_id = loop {
                match server.server_event_rx.try_recv() {
                    Ok(event @ ServerEvent::ClientConnected { client_id, .. }) => {
                        assert!(server.handle_server_event(event));
                        break client_id;
                    }
                    Ok(event) => {
                        server.handle_server_event(event);
                    }
                    Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(error) => panic!("TerminalControl event channel closed: {error}"),
                }
            };

            connection
                .write_envelope(
                    &client
                        .presentation_control(PresentationControl {
                            control: Some(presentation_control::Control::TerminalAttach(
                                generated::TerminalAttach {
                                    pane_id: pane_id.clone(),
                                },
                            )),
                        })
                        .unwrap(),
                )
                .unwrap();
            loop {
                match server.server_event_rx.try_recv() {
                    Ok(event) => {
                        if let ServerEvent::ClientControlTerminal {
                            target, takeover, ..
                        } = &event
                        {
                            assert_eq!(target, &pane_id);
                            assert!(!takeover);
                            assert!(server.handle_server_event(event));
                            break;
                        }
                        server.handle_server_event(event);
                    }
                    Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(error) => panic!("TerminalControl attach channel closed: {error}"),
                }
            }

            connection
                .write_envelope(
                    &client
                        .input_batch(
                            pane_id,
                            1,
                            vec![InputEvent {
                                event: Some(input_event::Event::Raw(RawInput {
                                    data: b"terminal-control-product-parity".to_vec(),
                                })),
                            }],
                        )
                        .unwrap(),
                )
                .unwrap();
            loop {
                match server.server_event_rx.try_recv() {
                    Ok(
                        event @ ServerEvent::ClientLinkInputEvents {
                            client_id: input_client,
                            ..
                        },
                    ) => {
                        assert_eq!(input_client, client_id);
                        assert!(server.handle_server_event(event));
                        break;
                    }
                    Ok(event) => {
                        server.handle_server_event(event);
                    }
                    Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(error) => panic!("TerminalControl input channel closed: {error}"),
                }
            }
            assert_eq!(
                pty_rx
                    .try_recv()
                    .expect("TerminalControl PTY input")
                    .as_ref(),
                b"terminal-control-product-parity"
            );
            assert_eq!(
                server
                    .link_runtime
                    .lock()
                    .unwrap()
                    .subscribe_state(attachment, Domain::PortCatalog),
                Err(RuntimeError::PermissionDenied),
                "TerminalControl cannot subscribe outside ROLE_DOMAINS"
            );
            drop(connection);
            shutdown_test_runtimes(server);
        });
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn link_full_app_product_parity_link_full_app_transition_replay_transport() {
        use crate::protocol::axis_link_v1::carrier::LocalConnection;
        use crate::protocol::axis_link_v1::client_runtime::ClientLinkRuntime;
        use crate::protocol::axis_link_v1::generated::{
            client_effect, envelope, input_event, presentation_control, snapshot, Dimensions,
            Domain, InputEvent, KeybindingConfig, PresentationControl, PresentationEncoding,
            RawInput, ResizeEvent, Role,
        };

        fn connect_full_app(
            server: &mut HeadlessServer,
            attachment: [u8; 16],
        ) -> (LocalConnection, ClientLinkRuntime, u64) {
            let mut connection =
                LocalConnection::connect_at(server.client_listener.path()).unwrap();
            connection
                .set_read_timeout(Some(Duration::from_millis(10)))
                .unwrap();
            server.accept_client_connections().unwrap();
            let mut client = ClientLinkRuntime::new(
                attachment,
                attachment,
                Role::FullApp,
                vec![PresentationEncoding::AnsiBytes],
            )
            .unwrap();
            connection
                .write_envelope(&client.hello_envelope(None))
                .unwrap();
            for _ in 0..128 {
                match connection.read_envelope() {
                    Ok(Some(envelope)) => {
                        client.accept_server_envelope(envelope).unwrap();
                        while let Some(outbound) = client.take_stream_outbound() {
                            connection.write_envelope(&outbound).unwrap();
                        }
                    }
                    Ok(None) => panic!("Axis Link closed before FullApp baseline"),
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                        ) =>
                    {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(error) => panic!("failed to read FullApp baseline: {error}"),
                }
                if !client.presentation.baseline_required() {
                    break;
                }
            }
            assert!(!client.presentation.baseline_required());
            connection
                .write_envelope(
                    &client
                        .presentation_control(PresentationControl {
                            control: Some(presentation_control::Control::KeybindingConfig(
                                KeybindingConfig {
                                    revision: String::new(),
                                },
                            )),
                        })
                        .unwrap(),
                )
                .unwrap();
            for _ in 0..128 {
                match server.server_event_rx.try_recv() {
                    Ok(event @ ServerEvent::ClientConnected { client_id, .. }) => {
                        assert!(server.handle_server_event(event));
                        return (connection, client, client_id);
                    }
                    Ok(event) => {
                        server.handle_server_event(event);
                    }
                    Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                    Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                        panic!("Axis Link server event channel closed")
                    }
                }
            }
            panic!("FullApp ClientConnected was not delivered")
        }

        fn input_source_controls(
            connection: &mut LocalConnection,
            client: &mut ClientLinkRuntime,
        ) -> Vec<String> {
            let mut names = Vec::new();
            for _ in 0..32 {
                match connection.read_envelope() {
                    Ok(Some(envelope)) => {
                        if let Some(envelope::Body::PresentationControl(PresentationControl {
                            control: Some(presentation_control::Control::InputSource(input_source)),
                        })) = &envelope.body
                        {
                            names.push(input_source.name.clone());
                        }
                        client.accept_server_envelope(envelope).unwrap();
                        while let Some(outbound) = client.take_stream_outbound() {
                            connection.write_envelope(&outbound).unwrap();
                        }
                    }
                    Ok(None) => panic!("Axis Link closed while reading host controls"),
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                        ) => {}
                    Err(error) => panic!("failed to read host control: {error}"),
                }
            }
            names
        }

        let mut server = test_headless_server();
        server.app.state.mode = crate::app::Mode::Navigate;
        assert!(server.app.ensure_default_workspace());
        server.app.state.mode = crate::app::Mode::Prefix;
        server.app.state.switch_ascii_input_source_in_prefix = true;
        let _ = crate::server::render_stream::render_virtual_with_runtime_registry(
            &mut server.app.state,
            &server.app.terminal_runtimes,
            Rect::new(0, 0, 120, 40),
            true,
            crate::kitty_graphics::HostCellSize::default(),
        );
        let _ = server.publish_link_runtime_state_if_changed();

        let first_attachment = [0x41; 16];
        let second_attachment = [0x42; 16];
        let (mut first_connection, mut first_client, first_client_id) =
            connect_full_app(&mut server, first_attachment);
        assert_eq!(server.link_attachments[&first_client_id], first_attachment);
        assert_eq!(
            input_source_controls(&mut first_connection, &mut first_client),
            ["ascii"]
        );

        let (mut second_connection, mut second_client, second_client_id) =
            connect_full_app(&mut server, second_attachment);
        assert_ne!(first_attachment, second_attachment);
        assert_eq!(
            server.link_attachments[&second_client_id],
            second_attachment
        );
        assert_eq!(server.foreground_client_id, Some(second_client_id));
        assert_eq!(
            input_source_controls(&mut first_connection, &mut first_client),
            ["restore"],
            "the old owner is restored exactly once"
        );
        assert_eq!(
            input_source_controls(&mut second_connection, &mut second_client),
            ["ascii"],
            "the fresh owner receives the current prefix state exactly once"
        );

        let snapshot::Value::Session(session) =
            second_client.runtime_state.value(Domain::Session).unwrap()
        else {
            panic!("missing session projection")
        };
        let workspace_id = session
            .focused_workspace_id
            .clone()
            .expect("focused workspace");
        let snapshot::Value::Workspaces(workspaces) = second_client
            .runtime_state
            .value(Domain::Workspaces)
            .unwrap()
        else {
            panic!("missing workspace projection")
        };
        let tab_id = workspaces
            .workspaces
            .iter()
            .find(|workspace| workspace.workspace_id == workspace_id)
            .and_then(|workspace| workspace.focused_tab_id.clone())
            .expect("focused tab");
        let snapshot::Value::Tabs(tabs) = second_client.runtime_state.value(Domain::Tabs).unwrap()
        else {
            panic!("missing tab projection")
        };
        let pane_id = tabs
            .tabs
            .iter()
            .find(|tab| tab.tab_id == tab_id)
            .and_then(|tab| tab.focused_pane_id.clone())
            .expect("focused pane");
        let snapshot::Value::Panes(panes) =
            second_client.runtime_state.value(Domain::Panes).unwrap()
        else {
            panic!("missing pane projection")
        };
        let generation = panes
            .panes
            .iter()
            .find(|pane| pane.pane_id == pane_id)
            .map(|pane| pane.ownership_generation)
            .expect("focused pane ownership");

        // InputBatch is the production Link envelope for terminal-size changes; PresentationControl
        // deliberately has no Resize variant.
        second_connection
            .write_envelope(
                &second_client
                    .input_batch(
                        pane_id.clone(),
                        generation,
                        vec![InputEvent {
                            event: Some(input_event::Event::Resize(ResizeEvent {
                                dimensions: Some(Dimensions {
                                    columns: 187,
                                    rows: 44,
                                    pixel_width: 0,
                                    pixel_height: 0,
                                }),
                            })),
                        }],
                    )
                    .unwrap(),
            )
            .unwrap();
        let resize = loop {
            let event = tokio::time::timeout(Duration::from_secs(2), server.server_event_rx.recv())
                .await
                .unwrap()
                .expect("Axis Link event channel closed");
            if matches!(event, ServerEvent::ClientResize { client_id, cols: 187, rows: 44, .. } if client_id == second_client_id)
            {
                break event;
            }
            server.handle_server_event(event);
        };
        assert!(server.handle_server_event(resize));
        assert_eq!(server.clients[&second_client_id].terminal_size, (187, 44));
        server.render_and_stream();
        let mut transition_renders = 0;
        for _ in 0..64 {
            match second_connection.read_envelope() {
                Ok(Some(envelope)) => {
                    transition_renders += usize::from(
                        matches!(
                            &envelope.body,
                            Some(envelope::Body::PresentationBaseline(baseline))
                                if baseline.dimensions.as_ref().is_some_and(|dimensions|
                                    dimensions.columns == 187 && dimensions.rows == 44)
                        ) || matches!(
                            &envelope.body,
                            Some(envelope::Body::PresentationFrame(frame))
                                if frame.dimensions.as_ref().is_some_and(|dimensions|
                                    dimensions.columns == 187 && dimensions.rows == 44)
                        ),
                    );
                    second_client.accept_server_envelope(envelope).unwrap();
                }
                Ok(None) => panic!("Axis Link closed before resized render"),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                Err(error) => panic!("failed to read resized render: {error}"),
            }
        }
        assert_eq!(
            transition_renders, 1,
            "one 187x44 baseline or frame resumes rendering"
        );
        assert!(input_source_controls(&mut first_connection, &mut first_client).is_empty());
        assert!(input_source_controls(&mut second_connection, &mut second_client).is_empty());

        server.app.state.mode = crate::app::Mode::RenameTab;
        server
            .clients
            .get_mut(&second_client_id)
            .expect("FullApp client")
            .surface
            .as_mut()
            .expect("FullApp surface")
            .mode = crate::app::Mode::RenameTab;
        let marker = b"\x16"; // Ctrl-V queues ClipboardReadText through normal app input routing.
        second_connection
            .write_envelope(
                &second_client
                    .input_batch(
                        pane_id,
                        generation,
                        vec![InputEvent {
                            event: Some(input_event::Event::Raw(RawInput {
                                data: marker.to_vec(),
                            })),
                        }],
                    )
                    .unwrap(),
            )
            .unwrap();
        let mut marker_events = 0;
        let input = loop {
            let event = tokio::time::timeout(Duration::from_secs(2), server.server_event_rx.recv())
                .await
                .unwrap()
                .expect("Axis Link event channel closed");
            if matches!(
                &event,
                ServerEvent::ClientLinkInputEvents { client_id, events }
                    if *client_id == second_client_id && matches!(events.as_slice(), [InputEvent {
                        event: Some(input_event::Event::Raw(raw)),
                    }] if raw.data == marker)
            ) {
                marker_events += 1;
                break event;
            }
            server.handle_server_event(event);
        };
        assert!(server.handle_server_event(input));
        for _ in 0..16 {
            tokio::time::sleep(Duration::from_millis(1)).await;
            while let Ok(event) = server.server_event_rx.try_recv() {
                marker_events += usize::from(matches!(
                    &event,
                    ServerEvent::ClientLinkInputEvents { client_id, events }
                        if *client_id == second_client_id && matches!(events.as_slice(), [InputEvent {
                            event: Some(input_event::Event::Raw(raw)),
                        }] if raw.data == marker)
                ));
                server.handle_server_event(event);
            }
        }
        assert_eq!(
            marker_events, 1,
            "the LocalConnection emitted one marker event"
        );
        let mut effects = 0;
        for _ in 0..64 {
            match second_connection.read_envelope() {
                Ok(Some(envelope)) => {
                    if let Some(envelope::Body::ClientEffect(effect)) = &envelope.body {
                        assert_eq!(effect.target_attachment_id, second_attachment);
                        assert!(matches!(
                            effect.effect,
                            Some(client_effect::Effect::Clipboard(_))
                        ));
                        effects += 1;
                    }
                    second_client.accept_server_envelope(envelope).unwrap();
                }
                Ok(None) => panic!("Axis Link closed before client effect"),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                Err(error) => panic!("failed to read client effect: {error}"),
            }
        }
        assert_eq!(
            effects, 1,
            "the fresh foreground receives one decoded ClientEffect"
        );
        let mut old_effects = 0;
        for _ in 0..32 {
            match first_connection.read_envelope() {
                Ok(Some(envelope)) => {
                    old_effects += usize::from(matches!(
                        envelope.body,
                        Some(envelope::Body::ClientEffect(_))
                    ));
                    first_client.accept_server_envelope(envelope).unwrap();
                }
                Ok(None) => panic!("Axis Link closed while checking old owner"),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) => {}
                Err(error) => panic!("failed to read old owner: {error}"),
            }
        }
        assert_eq!(old_effects, 0, "the old owner receives no client effect");

        drop(first_connection);
        drop(second_connection);
        shutdown_test_runtimes(&mut server);
    }

    #[test]
    fn link_full_app_product_parity_link_full_app_transition_replay_state() {
        use crate::protocol::axis_link_v1::attachment::VerifiedPrincipal;
        use crate::protocol::axis_link_v1::client_runtime::{production_limits, ClientLinkRuntime};
        use crate::protocol::axis_link_v1::generated::{self, envelope, Role};
        use prost::Message;

        fn activate(server: &HeadlessServer, attachment_id: [u8; 16]) {
            let verified = VerifiedPrincipal::test_unix(1000);
            let mut client = ClientLinkRuntime::new(
                attachment_id,
                attachment_id,
                Role::FullApp,
                vec![generated::PresentationEncoding::SemanticCells],
            )
            .unwrap();
            let Some(envelope::Body::ClientHello(hello)) = client.hello_envelope(None).body else {
                panic!("client hello");
            };
            let mut runtime = server.link_runtime.lock().unwrap();
            runtime
                .admit_attachment(attachment_id, verified.clone())
                .unwrap();
            runtime
                .negotiate_attachment(attachment_id, &hello, &verified, production_limits())
                .unwrap();
            runtime
                .activate_attachment_with_presentation(
                    attachment_id,
                    &[],
                    generated::PresentationBaseline {
                        sequence: 1,
                        dimensions: Some(generated::Dimensions {
                            columns: 1,
                            rows: 1,
                            pixel_width: 0,
                            pixel_height: 0,
                        }),
                        encoding: generated::PresentationEncoding::SemanticCells as i32,
                        content: Some(generated::presentation_baseline::Content::Semantic(
                            generated::SemanticGrid {
                                cells: vec![generated::Cell::default()],
                                cursor: None,
                            },
                        )),
                        graphics: Vec::new(),
                    },
                )
                .unwrap();
        }

        with_terminal_session_test_server(|server, _, _, _| {
            server.app.state.active = Some(0);
            server.app.state.selected = 0;
            server.app.state.mode = crate::app::Mode::Prefix;
            server.app.state.switch_ascii_input_source_in_prefix = true;
            let _ = crate::server::render_stream::render_virtual_with_runtime_registry(
                &mut server.app.state,
                &server.app.terminal_runtimes,
                Rect::new(0, 0, 120, 40),
                true,
                crate::kitty_graphics::HostCellSize::default(),
            );
            crate::server::client_transport::seed_runtime(
                &server.link_runtime,
                &server.app.state,
                &server.app.terminal_runtimes,
                &server.reconnect_session,
                &server.reconnect_session,
            )
            .unwrap();
            assert!(
                server
                    .link_runtime
                    .lock()
                    .unwrap()
                    .focused_input_target()
                    .unwrap()
                    .is_some(),
                "seeded Link state must expose a focused target"
            );

            let first_attachment = fallback_attachment_id(1);
            let second_attachment = fallback_attachment_id(2);
            let reconnect_attachment = fallback_attachment_id(3);
            activate(server, first_attachment);
            activate(server, second_attachment);
            activate(server, reconnect_attachment);

            let (first_control, _) = connect_test_app_client(server, 1, 120, 40);
            assert!(matches!(
                read_server_message(first_control.recv().unwrap()),
                ServerOutput::PrefixInputSource { active: true }
            ));
            let (second_control, _) = connect_test_app_client(server, 2, 187, 44);
            assert!(matches!(
                read_server_message(first_control.recv().unwrap()),
                ServerOutput::PrefixInputSource { active: false }
            ));
            assert!(matches!(
                read_server_message(second_control.recv().unwrap()),
                ServerOutput::PrefixInputSource { active: true }
            ));
            assert!(first_control
                .recv_timeout(Duration::from_millis(20))
                .is_err());
            assert!(second_control
                .recv_timeout(Duration::from_millis(20))
                .is_err());
            assert_eq!(server.foreground_client_id, Some(2));
            assert_eq!(server.effective_size, (187, 44));

            assert_eq!(server.link_attachments[&2], second_attachment);
            assert!(
                server.client_effect_target(second_attachment).is_ok(),
                "second foreground attachment must own the focused target: {:?}",
                server.client_effect_target(second_attachment)
            );
            {
                let mut runtime = server.link_runtime.lock().unwrap();
                while runtime.writer_dequeue(first_attachment).is_some() {}
                while runtime.writer_dequeue(second_attachment).is_some() {}
            }
            server.begin_input_client_effect(
                2,
                crate::app::ClientHostEffectIntent::BrowserOpen {
                    url: "https://axis.dev/".into(),
                },
            );
            let effect = {
                let mut runtime = server.link_runtime.lock().unwrap();
                assert!(runtime.writer_dequeue(first_attachment).is_none());
                let effect = runtime
                    .writer_dequeue(second_attachment)
                    .expect("second foreground owner receives its first effect");
                assert!(runtime.writer_dequeue(second_attachment).is_none());
                effect
            };
            let effect = generated::Envelope::decode(effect.as_slice()).unwrap();
            assert!(matches!(
                effect.body,
                Some(envelope::Body::ClientEffect(ref effect))
                    if effect.target_attachment_id == second_attachment
            ));

            let (reconnect_control, reconnect_render) =
                connect_test_provisional_client(server, 3, 187, 44);
            assert!(
                server.handle_server_event(ServerEvent::ClientReconnectArrived {
                    client_id: 3,
                    target: crate::control_plane::ReconnectTarget::session_only(
                        crate::control_plane::SessionRef {
                            connection: "local".into(),
                            session: server.reconnect_session.clone(),
                        },
                    ),
                })
            );
            assert!(matches!(
                read_server_message(second_control.recv().unwrap()),
                ServerOutput::PrefixInputSource { active: false }
            ));
            assert!(matches!(
                read_server_message(reconnect_control.recv().unwrap()),
                ServerOutput::PrefixInputSource { active: true }
            ));
            assert!(matches!(
                read_server_message(reconnect_control.recv().unwrap()),
                ServerOutput::ReconnectAccepted { error: None }
            ));
            assert_eq!(server.foreground_client_id, Some(3));
            assert_eq!(server.effective_size, (187, 44));
            assert_eq!(server.link_attachments[&3], reconnect_attachment);
            assert_ne!(server.link_attachments[&3], second_attachment);
            server.app.state.mode = crate::app::Mode::Terminal;
            server.stream_host_prefix_input_source();
            assert!(matches!(
                read_server_message(reconnect_control.recv().unwrap()),
                ServerOutput::PrefixInputSource { active: false }
            ));
            assert!(reconnect_control
                .recv_timeout(Duration::from_millis(20))
                .is_err());

            assert_eq!(server.clients[&3].outer_terminal_focus, None);
            assert!(server.handle_server_event(ServerEvent::ClientInput {
                client_id: 3,
                data: b"\x1b[I".to_vec(),
            }));
            assert_eq!(server.clients[&3].outer_terminal_focus, Some(true));
            server.render_and_stream();
            assert!(reconnect_render
                .recv_timeout(Duration::from_millis(100))
                .is_ok());
        });
    }

    fn connect_pending_terminal_client(server: &mut HeadlessServer, client_id: u64) {
        let _control_rx = connect_pending_terminal_client_with_control_rx(server, client_id);
    }

    fn connect_pending_terminal_client_with_control_rx(
        server: &mut HeadlessServer,
        client_id: u64,
    ) -> std::sync::mpsc::Receiver<Vec<u8>> {
        let (writer, control_rx, _render_rx) = test_client_writer();
        assert!(server.handle_server_event(ServerEvent::ClientConnected {
            client_id,
            cols: 100,
            rows: 30,
            cell_width_px: 0,
            cell_height_px: 0,
            render_encoding: RenderEncoding::TerminalAnsi,
            keybindings: None,
            direct_attach_requested: true,
            provisional_reconnect: false,
            writer,
        }));
        control_rx
    }

    #[test]
    fn link_terminal_observer_frames() {
        with_terminal_session_test_server(|server, terminal_id, _, public_pane_id| {
            let rejected = connect_pending_terminal_client_with_control_rx(server, 6);
            assert!(
                !server.handle_server_event(ServerEvent::ClientObserveTerminal {
                    client_id: 6,
                    target: "missing:p1".into(),
                })
            );
            assert!(!server.clients.contains_key(&6));
            assert!(read_server_shutdown_reason(rejected.recv().expect("rejection")).is_some());

            let (outbound_tx, outbound_rx) = std::sync::mpsc::sync_channel(1);
            let writer = ClientWriter::test_outbound_channel(outbound_tx);
            let slow_writer = writer.clone();
            assert!(server.handle_server_event(ServerEvent::ClientConnected {
                client_id: 7,
                cols: 80,
                rows: 24,
                cell_width_px: 0,
                cell_height_px: 0,
                render_encoding: RenderEncoding::TerminalAnsi,
                keybindings: None,
                direct_attach_requested: true,
                provisional_reconnect: false,
                writer,
            }));
            let runtime_size = server
                .app
                .terminal_runtimes
                .get(&terminal_id)
                .expect("runtime")
                .current_size();
            assert!(
                server.handle_server_event(ServerEvent::ClientObserveTerminalWithDimensions {
                    client_id: 7,
                    target: public_pane_id,
                    cols: 80,
                    rows: 24,
                    cell_width_px: 0,
                    cell_height_px: 0,
                })
            );
            assert_eq!(server.clients[&7].terminal_size, (80, 24));
            assert_eq!(
                server
                    .app
                    .terminal_runtimes
                    .get(&terminal_id)
                    .expect("runtime")
                    .current_size(),
                runtime_size,
            );

            server.render_and_stream();
            let LinkOutbound::Baseline(baseline) = outbound_rx.recv().expect("Link baseline")
            else {
                panic!("observer output must use an Axis Link presentation envelope");
            };
            assert_eq!(baseline.dimensions.expect("dimensions").columns, 80);

            let frame = || {
                LinkOutbound::frame(crate::protocol::axis_link_v1::generated::PresentationFrame {
                sequence: 2,
                baseline_sequence: 1,
                dimensions: None,
                encoding: crate::protocol::axis_link_v1::generated::PresentationEncoding::AnsiBytes as i32,
                graphics: Vec::new(),
                content: Some(crate::protocol::axis_link_v1::generated::presentation_frame::Content::Ansi(
                    b"link-terminal-observer-marker".to_vec(),
                )),
            })
            };
            slow_writer
                .render
                .try_send(frame())
                .expect("one queued frame");
            assert!(matches!(
                slow_writer.render.try_send(frame()),
                Err(std::sync::mpsc::TrySendError::Full(_))
            ));
            let LinkOutbound::Frame(frame) = outbound_rx.recv().expect("bounded observer frame")
            else {
                panic!("observer frame must remain a Link frame");
            };
            assert!(matches!(
                frame.content,
                Some(crate::protocol::axis_link_v1::generated::presentation_frame::Content::Ansi(bytes))
                    if bytes == b"link-terminal-observer-marker"
            ));

            assert!(!server.handle_server_event(ServerEvent::ClientInput {
                client_id: 7,
                data: b"must-not-reach-pane".to_vec(),
            }));
            assert!(server.handle_server_event(ServerEvent::ClientDisconnected { client_id: 7 }));
            assert!(server.app.terminal_runtimes.get(&terminal_id).is_some());
        });
    }

    #[test]
    fn link_terminal_control_input_resize() {
        use crate::protocol::axis_link_v1::attachment::VerifiedPrincipal;
        use crate::protocol::axis_link_v1::client_runtime::{production_limits, ClientLinkRuntime};
        use crate::protocol::axis_link_v1::generated::{
            self, envelope, input_event, presentation_control, Envelope, PresentationControl,
            PresentationEncoding, Role,
        };
        use crate::protocol::axis_link_v1::request::SystemClock;
        use crate::protocol::axis_link_v1::runtime::CanonicalRuntime;
        use crate::protocol::axis_link_v1::state::TargetOwnership;

        fn activate(
            runtime: &mut CanonicalRuntime<SystemClock>,
            attachment_id: [u8; 16],
            role: Role,
        ) -> ClientLinkRuntime {
            let verified = VerifiedPrincipal::test_unix(1000);
            let mut client = ClientLinkRuntime::new(
                attachment_id,
                attachment_id,
                role,
                vec![PresentationEncoding::AnsiBytes],
            )
            .unwrap();
            runtime
                .admit_attachment(attachment_id, verified.clone())
                .unwrap();
            let Some(envelope::Body::ClientHello(hello)) = client.hello_envelope(None).body else {
                panic!("client hello")
            };
            runtime
                .negotiate_attachment(attachment_id, &hello, &verified, production_limits())
                .unwrap();
            runtime.activate_attachment(attachment_id, &[]).unwrap();
            client
                .accept_server_envelope(Envelope {
                    protocol_major: 1,
                    protocol_minor: 0,
                    server_instance_id: vec![1; 16],
                    attachment_id: attachment_id.to_vec(),
                    message_id: 1,
                    priority: generated::Priority::ResponseState as i32,
                    body: Some(envelope::Body::ServerHello(
                        runtime
                            .server_hello(attachment_id, Default::default())
                            .unwrap(),
                    )),
                })
                .unwrap();
            client
        }

        with_terminal_session_test_server(|server, terminal_id, _, pane_id| {
            let (terminal_runtime, mut pty_rx) =
                crate::terminal::TerminalRuntime::test_with_channel_capacity(80, 24, 1);
            server
                .app
                .terminal_runtimes
                .insert(terminal_id.clone(), terminal_runtime);
            crate::server::client_transport::seed_runtime(
                &server.link_runtime,
                &server.app.state,
                &server.app.terminal_runtimes,
                &server.reconnect_session,
                &server.reconnect_session,
            )
            .unwrap();
            let link_runtime = server.link_runtime.clone();
            let mut runtime = link_runtime.lock().unwrap();
            let controller_id = [11; 16];
            let takeover_id = [12; 16];
            let observer_id = [13; 16];
            let mut controller = activate(&mut runtime, controller_id, Role::TerminalControl);
            let mut takeover = activate(&mut runtime, takeover_id, Role::TerminalControl);
            let mut observer = activate(&mut runtime, observer_id, Role::TerminalObserve);
            let snapshot = runtime.snapshot(generated::Domain::Panes).unwrap();
            let Some(generated::snapshot::Value::Panes(mut panes)) = snapshot.value else {
                panic!("pane snapshot")
            };
            panes
                .panes
                .iter_mut()
                .find(|pane| pane.pane_id == pane_id)
                .expect("target pane")
                .ownership_generation = 7;
            let server_instance_id = runtime.server_instance_id().unwrap();
            runtime
                .publish_state(
                    generated::Domain::Panes,
                    generated::snapshot::Value::Panes(panes.clone()),
                    generated::delta::Change::Panes(generated::PaneDelta {
                        upserted: panes.panes,
                        ..Default::default()
                    }),
                    server_instance_id,
                )
                .unwrap();
            runtime
                .set_target_ownership(TargetOwnership {
                    workspace_id: pane_id.trim_end_matches(":p1").into(),
                    pane_id: pane_id.clone(),
                    generation: 7,
                    principal: VerifiedPrincipal::test_unix(1000),
                    active_attachment_id: controller_id,
                    foreground: false,
                })
                .unwrap();

            drop(runtime);
            connect_pending_terminal_client(server, 1);
            let mut runtime = link_runtime.lock().unwrap();
            let attach = controller
                .presentation_control(PresentationControl {
                    control: Some(presentation_control::Control::TerminalAttach(
                        generated::TerminalAttach {
                            pane_id: pane_id.clone(),
                        },
                    )),
                })
                .unwrap();
            let Some(envelope::Body::PresentationControl(control)) = attach.body else {
                panic!("terminal attach control")
            };
            let dispatch = runtime
                .dispatch_presentation_control(controller_id, control)
                .unwrap();
            assert!(matches!(
                &dispatch,
                crate::protocol::axis_link_v1::terminal::TerminalDispatch::Attach {
                    ownership_generation: 7,
                    ..
                }
            ));
            let (event_tx, mut event_rx) = mpsc::channel(1);
            crate::server::client_transport::emit_terminal_dispatch(1, dispatch, &event_tx)
                .unwrap();
            let event = event_rx.try_recv().unwrap();
            assert!(matches!(
                &event,
                ServerEvent::ClientControlTerminal {
                    client_id: 1,
                    target,
                    takeover: false,
                } if target == &pane_id
            ));
            drop(runtime);
            assert!(server.handle_server_event(event));
            let mut runtime = link_runtime.lock().unwrap();

            let input = controller
                .input_batch(
                    pane_id.clone(),
                    7,
                    vec![generated::InputEvent {
                        event: Some(input_event::Event::Raw(generated::RawInput {
                            data: b"link-control-marker".to_vec(),
                        })),
                    }],
                )
                .unwrap();
            let Some(envelope::Body::InputBatch(batch)) = input.body else {
                panic!("terminal input batch")
            };
            let dispatch = runtime.dispatch_input_batch(controller_id, batch).unwrap();
            crate::server::client_transport::emit_terminal_dispatch(1, dispatch, &event_tx)
                .unwrap();
            drop(runtime);
            assert!(server.handle_server_event(event_rx.try_recv().unwrap()));
            let mut runtime = link_runtime.lock().unwrap();
            assert_eq!(
                pty_rx.try_recv().expect("controller PTY input"),
                b"link-control-marker".as_slice()
            );

            let resize = controller
                .input_batch(
                    pane_id.clone(),
                    7,
                    vec![generated::InputEvent {
                        event: Some(input_event::Event::Resize(generated::ResizeEvent {
                            dimensions: Some(generated::Dimensions {
                                columns: 100,
                                rows: 30,
                                pixel_width: 800,
                                pixel_height: 480,
                            }),
                        })),
                    }],
                )
                .unwrap();
            let Some(envelope::Body::InputBatch(batch)) = resize.body else {
                panic!("terminal resize batch")
            };
            let dispatch = runtime.dispatch_input_batch(controller_id, batch).unwrap();
            crate::server::client_transport::emit_terminal_dispatch(1, dispatch, &event_tx)
                .unwrap();
            drop(runtime);
            assert!(server.handle_server_event(event_rx.try_recv().unwrap()));
            let runtime = link_runtime.lock().unwrap();
            assert_eq!(
                server
                    .app
                    .terminal_runtimes
                    .get(&terminal_id)
                    .unwrap()
                    .current_size(),
                (30, 100)
            );
            assert_eq!(server.clients[&1].cell_size.width_px, 8);
            assert_eq!(server.clients[&1].cell_size.height_px, 16);

            assert_eq!(
                observer.input_batch(pane_id.clone(), 7, vec![generated::InputEvent::default()]),
                Err(crate::protocol::axis_link_v1::client_runtime::ClientRuntimeError::PermissionDenied)
            );
            drop(runtime);
            connect_pending_terminal_client(server, 3);
            assert!(
                server.handle_server_event(ServerEvent::ClientObserveTerminal {
                    client_id: 3,
                    target: pane_id.clone(),
                })
            );
            assert!(
                !server.handle_server_event(ServerEvent::ClientLinkInputEvents {
                    client_id: 3,
                    events: vec![],
                })
            );
            let mut runtime = link_runtime.lock().unwrap();

            let stale = takeover
                .presentation_control(PresentationControl {
                    control: Some(presentation_control::Control::TerminalTakeover(
                        generated::TerminalTakeover {
                            pane_id: pane_id.clone(),
                            expected_ownership_generation: 6,
                        },
                    )),
                })
                .unwrap();
            let Some(envelope::Body::PresentationControl(control)) = stale.body else {
                panic!("stale takeover control")
            };
            assert!(runtime
                .dispatch_presentation_control(takeover_id, control)
                .is_err());

            drop(runtime);
            connect_pending_terminal_client(server, 2);
            let mut runtime = link_runtime.lock().unwrap();
            let takeover_control = takeover
                .presentation_control(PresentationControl {
                    control: Some(presentation_control::Control::TerminalTakeover(
                        generated::TerminalTakeover {
                            pane_id: pane_id.clone(),
                            expected_ownership_generation: 7,
                        },
                    )),
                })
                .unwrap();
            let Some(envelope::Body::PresentationControl(control)) = takeover_control.body else {
                panic!("takeover control")
            };
            let dispatch = runtime
                .dispatch_presentation_control(takeover_id, control)
                .unwrap();
            assert!(matches!(
                dispatch,
                crate::protocol::axis_link_v1::terminal::TerminalDispatch::Takeover {
                    ownership_generation: 8,
                    ..
                }
            ));
            crate::server::client_transport::emit_terminal_dispatch(2, dispatch, &event_tx)
                .unwrap();
            let event = event_rx.try_recv().unwrap();
            assert!(matches!(
                &event,
                ServerEvent::ClientControlTerminal {
                    client_id: 2,
                    target,
                    takeover: true,
                } if target == &pane_id
            ));
            drop(runtime);
            assert!(server.handle_server_event(event));
            let mut runtime = link_runtime.lock().unwrap();
            assert!(!server.clients.contains_key(&1));

            let input = takeover
                .input_batch(
                    pane_id.clone(),
                    8,
                    vec![generated::InputEvent {
                        event: Some(input_event::Event::Raw(generated::RawInput {
                            data: b"link-takeover-marker".to_vec(),
                        })),
                    }],
                )
                .unwrap();
            let Some(envelope::Body::InputBatch(batch)) = input.body else {
                panic!("takeover input batch")
            };
            let dispatch = runtime.dispatch_input_batch(takeover_id, batch).unwrap();
            crate::server::client_transport::emit_terminal_dispatch(2, dispatch, &event_tx)
                .unwrap();
            drop(runtime);
            assert!(server.handle_server_event(event_rx.try_recv().unwrap()));
            let mut runtime = link_runtime.lock().unwrap();
            assert_eq!(
                pty_rx.try_recv().expect("takeover PTY input"),
                b"link-takeover-marker".as_slice()
            );

            let resize = takeover
                .input_batch(
                    pane_id.clone(),
                    8,
                    vec![generated::InputEvent {
                        event: Some(input_event::Event::Resize(generated::ResizeEvent {
                            dimensions: Some(generated::Dimensions {
                                columns: 100,
                                rows: 30,
                                pixel_width: 800,
                                pixel_height: 480,
                            }),
                        })),
                    }],
                )
                .unwrap();
            let Some(envelope::Body::InputBatch(batch)) = resize.body else {
                panic!("takeover resize batch")
            };
            let dispatch = runtime.dispatch_input_batch(takeover_id, batch).unwrap();
            crate::server::client_transport::emit_terminal_dispatch(2, dispatch, &event_tx)
                .unwrap();
            drop(runtime);
            assert!(server.handle_server_event(event_rx.try_recv().unwrap()));
            let mut runtime = link_runtime.lock().unwrap();
            assert_eq!(
                server
                    .app
                    .terminal_runtimes
                    .get(&terminal_id)
                    .unwrap()
                    .current_size(),
                (30, 100)
            );

            assert!(runtime
                .dispatch_input_batch(
                    controller_id,
                    generated::InputBatch {
                        pane_id: pane_id.clone(),
                        ownership_generation: 7,
                        events: vec![generated::InputEvent {
                            event: Some(input_event::Event::Raw(generated::RawInput {
                                data: b"stale".to_vec()
                            })),
                        }],
                    },
                )
                .is_err());

            assert!(matches!(
                takeover.detach("release").unwrap().body,
                Some(envelope::Body::Detach(_))
            ));
            drop(runtime);
            assert!(server.handle_server_event(ServerEvent::ClientDetach { client_id: 2 }));
            let mut runtime = link_runtime.lock().unwrap();
            runtime.disconnect(takeover_id);
            runtime.disconnect(observer_id);
            assert!(server.app.terminal_runtimes.get(&terminal_id).is_some());
            assert!(!server
                .terminal_attach_owners
                .contains_key(&terminal_id.to_string()));
        });
    }

    #[test]
    fn terminal_observe_allows_multiple_clients_without_attach_ownership() {
        with_terminal_session_test_server(|server, terminal_id, terminal_id_string, _| {
            let initial_size = server
                .app
                .terminal_runtimes
                .get(&terminal_id)
                .expect("runtime")
                .current_size();

            for client_id in [7, 8] {
                connect_pending_terminal_client(server, client_id);
                assert!(
                    server.handle_server_event(ServerEvent::ClientObserveTerminal {
                        client_id,
                        target: terminal_id_string.clone(),
                    })
                );
            }

            assert!(server.terminal_attach_owners.is_empty());
            assert!(!server
                .app
                .state
                .direct_attach_resize_locks
                .contains(&terminal_id));
            assert_eq!(
                server
                    .app
                    .terminal_runtimes
                    .get(&terminal_id)
                    .expect("runtime")
                    .current_size(),
                initial_size
            );
            assert_eq!(
                terminal_stream_client_ids(&server.clients, &terminal_id_string).len(),
                2
            );
        });
    }

    #[test]
    fn terminal_observe_resolves_public_pane_id() {
        with_terminal_session_test_server(|server, terminal_id, _, public_pane_id| {
            connect_pending_terminal_client(server, 7);
            assert!(
                server.handle_server_event(ServerEvent::ClientObserveTerminal {
                    client_id: 7,
                    target: public_pane_id,
                })
            );

            assert!(matches!(
                server.clients.get(&7).map(|client| &client.mode),
                Some(ClientConnectionMode::TerminalObserve { terminal_id: observed })
                    if observed == &terminal_id.to_string()
            ));
        });
    }

    #[test]
    fn terminal_control_resolves_public_pane_id_and_takes_ownership() {
        with_terminal_session_test_server(
            |server, terminal_id, terminal_id_string, public_pane_id| {
                connect_pending_terminal_client(server, 7);
                assert!(
                    server.handle_server_event(ServerEvent::ClientControlTerminal {
                        client_id: 7,
                        target: public_pane_id,
                        takeover: false,
                    })
                );

                assert!(matches!(
                    server.clients.get(&7).map(|client| &client.mode),
                    Some(ClientConnectionMode::TerminalAttach { terminal_id: attached })
                        if attached == &terminal_id_string
                ));
                assert_eq!(
                    server.terminal_attach_owners.get(&terminal_id_string),
                    Some(&7)
                );
                assert!(server
                    .app
                    .state
                    .direct_attach_resize_locks
                    .contains(&terminal_id));
            },
        );
    }

    #[test]
    fn terminal_control_rejects_second_controller_without_takeover() {
        with_terminal_session_test_server(|server, _terminal_id, terminal_id_string, _| {
            connect_pending_terminal_client(server, 7);
            assert!(
                server.handle_server_event(ServerEvent::ClientControlTerminal {
                    client_id: 7,
                    target: terminal_id_string.clone(),
                    takeover: false,
                })
            );

            connect_pending_terminal_client(server, 8);
            assert!(
                !server.handle_server_event(ServerEvent::ClientControlTerminal {
                    client_id: 8,
                    target: terminal_id_string.clone(),
                    takeover: false,
                })
            );

            assert!(server.clients.contains_key(&7));
            assert!(!server.clients.contains_key(&8));
            assert_eq!(
                server.terminal_attach_owners.get(&terminal_id_string),
                Some(&7)
            );
        });
    }

    #[test]
    fn terminal_control_takeover_replaces_existing_controller() {
        with_terminal_session_test_server(|server, _terminal_id, terminal_id_string, _| {
            connect_pending_terminal_client(server, 7);
            assert!(
                server.handle_server_event(ServerEvent::ClientControlTerminal {
                    client_id: 7,
                    target: terminal_id_string.clone(),
                    takeover: false,
                })
            );

            connect_pending_terminal_client(server, 8);
            assert!(
                server.handle_server_event(ServerEvent::ClientControlTerminal {
                    client_id: 8,
                    target: terminal_id_string.clone(),
                    takeover: true,
                })
            );

            assert!(!server.clients.contains_key(&7));
            assert!(server.clients.contains_key(&8));
            assert_eq!(
                server.terminal_attach_owners.get(&terminal_id_string),
                Some(&8)
            );
        });
    }

    #[test]
    fn terminal_observe_can_coexist_with_terminal_control() {
        with_terminal_session_test_server(|server, _terminal_id, terminal_id_string, _| {
            connect_pending_terminal_client(server, 7);
            assert!(
                server.handle_server_event(ServerEvent::ClientControlTerminal {
                    client_id: 7,
                    target: terminal_id_string.clone(),
                    takeover: false,
                })
            );

            connect_pending_terminal_client(server, 8);
            assert!(
                server.handle_server_event(ServerEvent::ClientObserveTerminal {
                    client_id: 8,
                    target: terminal_id_string.clone(),
                })
            );

            assert_eq!(
                server.terminal_attach_owners.get(&terminal_id_string),
                Some(&7)
            );
            assert!(matches!(
                server.clients.get(&8).map(|client| &client.mode),
                Some(ClientConnectionMode::TerminalObserve { terminal_id })
                    if terminal_id == &terminal_id_string
            ));
            assert_eq!(
                terminal_stream_client_ids(&server.clients, &terminal_id_string).len(),
                2
            );
        });
    }

    #[test]
    fn terminal_control_detach_sends_shutdown_before_removal() {
        with_terminal_session_test_server(|server, _terminal_id, terminal_id_string, _| {
            let control_rx = connect_pending_terminal_client_with_control_rx(server, 7);
            assert!(
                server.handle_server_event(ServerEvent::ClientControlTerminal {
                    client_id: 7,
                    target: terminal_id_string.clone(),
                    takeover: false,
                })
            );

            assert!(server.handle_server_event(ServerEvent::ClientDetach { client_id: 7 }));

            assert!(!server.clients.contains_key(&7));
            assert!(!server
                .terminal_attach_owners
                .contains_key(&terminal_id_string));
            let reason = read_server_shutdown_reason(control_rx.recv().expect("shutdown message"));
            assert_eq!(reason, Some("detached".to_owned()));
        });
    }

    #[test]
    fn terminal_observe_rejects_later_attach_upgrade() {
        with_terminal_session_test_server(|server, terminal_id, terminal_id_string, _| {
            connect_pending_terminal_client(server, 7);
            assert!(
                server.handle_server_event(ServerEvent::ClientObserveTerminal {
                    client_id: 7,
                    target: terminal_id_string.clone(),
                })
            );
            assert!(
                !server.handle_server_event(ServerEvent::ClientControlTerminal {
                    client_id: 7,
                    target: terminal_id_string,
                    takeover: true,
                })
            );

            assert!(!server.clients.contains_key(&7));
            assert!(server.terminal_attach_owners.is_empty());
            assert!(!server
                .app
                .state
                .direct_attach_resize_locks
                .contains(&terminal_id));
        });
    }

    #[test]
    fn terminal_attach_rejects_later_observe_and_clears_ownership() {
        with_terminal_session_test_server(|server, terminal_id, terminal_id_string, _| {
            connect_pending_terminal_client(server, 7);
            assert!(
                server.handle_server_event(ServerEvent::ClientControlTerminal {
                    client_id: 7,
                    target: terminal_id_string.clone(),
                    takeover: false,
                })
            );
            assert_eq!(
                server.terminal_attach_owners.get(&terminal_id_string),
                Some(&7)
            );
            assert!(server
                .app
                .state
                .direct_attach_resize_locks
                .contains(&terminal_id));

            assert!(
                !server.handle_server_event(ServerEvent::ClientObserveTerminal {
                    client_id: 7,
                    target: terminal_id_string.clone(),
                })
            );

            assert!(!server.clients.contains_key(&7));
            assert!(server.terminal_attach_owners.is_empty());
            assert!(!server
                .app
                .state
                .direct_attach_resize_locks
                .contains(&terminal_id));
        });
    }

    fn app_client_marks_git_refresh_due_on_first_attach(render_encoding: RenderEncoding) {
        let mut server = test_headless_server();
        server
            .app
            .state
            .workspaces
            .push(crate::workspace::Workspace::test_new("test"));
        let future = Instant::now() + Duration::from_secs(60);
        server.app.last_git_remote_status_refresh = future;
        let (writer, _control_rx, _render_rx) = test_client_writer();

        assert!(server.handle_server_event(ServerEvent::ClientConnected {
            client_id: 7,
            cols: 80,
            rows: 24,
            cell_width_px: 0,
            cell_height_px: 0,
            render_encoding,
            keybindings: None,
            direct_attach_requested: false,
            provisional_reconnect: false,
            writer,
        }));

        assert!(server.has_app_client());
        assert!(server
            .app
            .git_refresh_deadline()
            .is_some_and(|deadline| deadline <= Instant::now()));
    }

    #[test]
    fn terminal_ansi_app_client_enables_headless_git_refresh() {
        app_client_marks_git_refresh_due_on_first_attach(RenderEncoding::TerminalAnsi);
    }

    #[test]
    fn pending_terminal_attach_client_does_not_enable_headless_git_refresh() {
        let mut server = test_headless_server();
        server
            .app
            .state
            .workspaces
            .push(crate::workspace::Workspace::test_new("test"));
        let (writer, _control_rx, _render_rx) = test_client_writer();

        assert!(server.handle_server_event(ServerEvent::ClientConnected {
            client_id: 7,
            cols: 80,
            rows: 24,
            cell_width_px: 0,
            cell_height_px: 0,
            render_encoding: RenderEncoding::TerminalAnsi,
            keybindings: None,
            direct_attach_requested: true,
            provisional_reconnect: false,
            writer,
        }));

        assert!(!server.has_app_client());
        assert_eq!(
            server.app.next_headless_loop_deadline_with_git_refresh(
                Instant::now(),
                false,
                server.has_app_client()
            ),
            None
        );
    }

    #[test]
    fn writerless_app_client_does_not_enable_headless_git_refresh() {
        let mut server = test_headless_server();
        server
            .app
            .state
            .workspaces
            .push(crate::workspace::Workspace::test_new("test"));
        let (writer, _control_rx, _render_rx) = test_client_writer();

        assert!(server.handle_server_event(ServerEvent::ClientConnected {
            client_id: 7,
            cols: 80,
            rows: 24,
            cell_width_px: 0,
            cell_height_px: 0,
            render_encoding: RenderEncoding::SemanticFrame,
            keybindings: None,
            direct_attach_requested: false,
            provisional_reconnect: false,
            writer,
        }));
        assert!(server.has_app_client());

        server.clients.get_mut(&7).expect("client").writer = None;

        assert!(!server.has_app_client());
        assert_eq!(
            server.app.next_headless_loop_deadline_with_git_refresh(
                Instant::now(),
                false,
                server.has_app_client()
            ),
            None
        );
    }

    #[test]
    fn semantic_app_client_marks_git_refresh_due_on_first_attach() {
        app_client_marks_git_refresh_due_on_first_attach(RenderEncoding::SemanticFrame);
    }

    #[test]
    fn terminal_attach_client_exits_when_attached_pane_dies() {
        let mut server = test_headless_server();
        let workspace = crate::workspace::Workspace::test_new("attached");
        let pane_id = workspace.tabs[0].root_pane;
        server.app.state.workspaces = vec![workspace];
        server.app.state.ensure_test_terminals();
        let terminal_id = server.app.state.workspaces[0]
            .pane_state(pane_id)
            .expect("pane")
            .attached_terminal_id
            .to_string();
        let (writer, control_rx, _render_rx) = test_client_writer();

        assert!(server.handle_server_event(ServerEvent::ClientConnected {
            client_id: 7,
            cols: 80,
            rows: 24,
            cell_width_px: 0,
            cell_height_px: 0,
            render_encoding: RenderEncoding::TerminalAnsi,
            keybindings: None,
            direct_attach_requested: true,
            provisional_reconnect: false,
            writer,
        }));
        assert!(
            server.handle_server_event(ServerEvent::ClientControlTerminal {
                client_id: 7,
                target: terminal_id.clone(),
                takeover: false,
            })
        );
        assert_eq!(server.terminal_attach_owners.get(&terminal_id), Some(&7));

        assert!(server.handle_internal_event_with_forwarding(AppEvent::PaneDied { pane_id }));

        assert!(!server.clients.contains_key(&7));
        assert!(!server.terminal_attach_owners.contains_key(&terminal_id));
        let reason = read_server_shutdown_reason(control_rx.recv().expect("shutdown message"));
        assert_eq!(reason, Some(format!("terminal {terminal_id} exited")));
    }

    #[test]
    fn terminal_attach_scroll_moves_attached_runtime_viewport() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        let _runtime_guard = rt.enter();
        let mut bytes = Vec::new();
        for line in 0..80 {
            bytes.extend_from_slice(format!("line {line:02}\r\n").as_bytes());
        }
        let runtime =
            crate::terminal::TerminalRuntime::test_with_scrollback_bytes(20, 5, 4096, &bytes);

        apply_terminal_attach_scroll(
            &runtime,
            AttachScrollSource::Wheel,
            AttachScrollDirection::Up,
            3,
            None,
            None,
            0,
        )
        .expect("scroll up");
        let metrics = runtime.scroll_metrics().expect("scroll metrics");
        assert_eq!(metrics.offset_from_bottom, 3);

        apply_terminal_attach_scroll(
            &runtime,
            AttachScrollSource::Wheel,
            AttachScrollDirection::Down,
            2,
            None,
            None,
            0,
        )
        .expect("scroll down");
        let metrics = runtime.scroll_metrics().expect("scroll metrics");
        assert_eq!(metrics.offset_from_bottom, 1);
        drop(runtime);
        drop(_runtime_guard);
        rt.shutdown_timeout(Duration::from_millis(100));
    }

    #[test]
    fn terminal_attach_input_resets_scrolled_viewport() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        let _runtime_guard = rt.enter();
        let mut bytes = Vec::new();
        for line in 0..80 {
            bytes.extend_from_slice(format!("line {line:02}\r\n").as_bytes());
        }
        let (runtime, mut input_rx) =
            crate::terminal::TerminalRuntime::test_with_channel_and_scrollback_bytes(
                20, 5, 4096, &bytes, 4,
            );

        runtime.scroll_up(4);
        assert_eq!(
            runtime
                .scroll_metrics()
                .expect("scroll metrics")
                .offset_from_bottom,
            4
        );

        apply_terminal_attach_input(&runtime, b"x".to_vec()).expect("attach input");
        assert_eq!(
            runtime
                .scroll_metrics()
                .expect("scroll metrics")
                .offset_from_bottom,
            0
        );
        assert_eq!(
            input_rx.try_recv().expect("forwarded input"),
            Bytes::from("x")
        );

        drop(runtime);
        drop(_runtime_guard);
        rt.shutdown_timeout(Duration::from_millis(100));
    }

    fn with_terminal_attach_page_key_runtime(
        initial_bytes: &[u8],
        initial_scroll: usize,
        test: impl FnOnce(&crate::terminal::TerminalRuntime, &mut mpsc::Receiver<Bytes>),
    ) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        let _runtime_guard = rt.enter();
        let mut bytes = initial_bytes.to_vec();
        for line in 0..80 {
            bytes.extend_from_slice(format!("line {line:02}\r\n").as_bytes());
        }
        let (runtime, mut input_rx) =
            crate::terminal::TerminalRuntime::test_with_channel_and_scrollback_bytes(
                20, 5, 4096, &bytes, 4,
            );
        if initial_scroll > 0 {
            runtime.scroll_up(initial_scroll);
        }

        test(&runtime, &mut input_rx);

        drop(runtime);
        drop(_runtime_guard);
        rt.shutdown_timeout(Duration::from_millis(100));
    }

    fn apply_terminal_attach_page_up(runtime: &crate::terminal::TerminalRuntime) {
        apply_terminal_attach_scroll(
            runtime,
            AttachScrollSource::PageKey {
                input: b"\x1b[5~".to_vec(),
            },
            AttachScrollDirection::Up,
            4,
            None,
            None,
            0,
        )
        .expect("page key");
    }

    #[test]
    fn terminal_attach_page_key_host_scrolls_plain_terminal() {
        with_terminal_attach_page_key_runtime(b"", 0, |runtime, input_rx| {
            apply_terminal_attach_page_up(runtime);

            assert_eq!(
                runtime
                    .scroll_metrics()
                    .expect("scroll metrics")
                    .offset_from_bottom,
                4
            );
            assert!(input_rx.try_recv().is_err());
        });
    }

    #[test]
    fn terminal_attach_page_key_forwards_when_mouse_reporting() {
        with_terminal_attach_page_key_runtime(b"\x1b[?1000h", 3, |runtime, input_rx| {
            apply_terminal_attach_page_up(runtime);

            assert_eq!(
                runtime
                    .scroll_metrics()
                    .expect("scroll metrics")
                    .offset_from_bottom,
                0
            );
            assert_eq!(
                input_rx.try_recv().expect("forwarded page key"),
                Bytes::from_static(b"\x1b[5~")
            );
        });
    }

    #[test]
    fn terminal_attach_page_key_forwards_when_application_cursor() {
        with_terminal_attach_page_key_runtime(b"\x1b[?1h", 3, |runtime, input_rx| {
            apply_terminal_attach_page_up(runtime);

            assert_eq!(
                runtime
                    .scroll_metrics()
                    .expect("scroll metrics")
                    .offset_from_bottom,
                0
            );
            assert_eq!(
                input_rx.try_recv().expect("forwarded page key"),
                Bytes::from_static(b"\x1b[5~")
            );
        });
    }

    #[test]
    fn terminal_attach_page_key_forwards_in_alternate_screen_without_mouse_reporting() {
        with_terminal_attach_page_key_runtime(b"\x1b[?1049h", 3, |runtime, input_rx| {
            apply_terminal_attach_page_up(runtime);

            assert_eq!(
                runtime
                    .scroll_metrics()
                    .expect("scroll metrics")
                    .offset_from_bottom,
                0
            );
            assert_eq!(
                input_rx.try_recv().expect("forwarded page key"),
                Bytes::from_static(b"\x1b[5~")
            );
        });
    }

    #[test]
    fn headless_scheduled_tasks_expire_agent_metadata() {
        let mut server = test_headless_server();
        let workspace = crate::workspace::Workspace::test_new("metadata");
        let pane_id = workspace.tabs[0].root_pane;
        server.app.state.workspaces = vec![workspace];
        server.app.state.ensure_test_terminals();

        assert!(
            server.handle_internal_event_with_forwarding(AppEvent::HookStateReported {
                pane_id,
                source: "axis:pi".into(),
                agent_label: "pi".into(),
                state: crate::detect::AgentState::Working,
                message: None,
                custom_status: None,
                seq: None,
                session_ref: None,
            })
        );
        assert!(
            server.handle_internal_event_with_forwarding(AppEvent::HookMetadataReported {
                pane_id,
                source: "user:pi-display".into(),
                agent_label: Some("pi".into()),
                applies_to_source: Some("axis:pi".into()),
                title: None,
                display_agent: None,
                custom_status: Some("short lived".into()),
                state_labels: HashMap::new(),
                clear_title: false,
                clear_display_agent: false,
                clear_custom_status: false,
                clear_state_labels: false,
                seq: None,
                ttl: Some(Duration::from_millis(1)),
            })
        );

        let deadline = server
            .app
            .agent_metadata_deadline
            .expect("metadata deadline");
        let terminal_id = server.app.state.workspaces[0]
            .pane_state(pane_id)
            .expect("pane")
            .attached_terminal_id
            .clone();
        assert_eq!(
            server
                .app
                .state
                .terminals
                .get(&terminal_id)
                .expect("terminal")
                .effective_custom_status()
                .as_deref(),
            Some("short lived")
        );

        assert!(server.handle_scheduled_tasks_headless(deadline + Duration::from_millis(1), false));

        assert_eq!(server.app.agent_metadata_deadline, None);
        assert_eq!(
            server
                .app
                .state
                .terminals
                .get(&terminal_id)
                .expect("terminal")
                .effective_custom_status(),
            None
        );
        assert!(server
            .app
            .event_hub
            .events_after(0)
            .iter()
            .any(|(_, event)| {
                event.event == crate::api::schema::EventKind::PaneAgentStatusChanged
                    && matches!(
                        &event.data,
                        crate::api::schema::EventData::PaneAgentStatusChanged {
                            custom_status,
                            ..
                        } if custom_status.is_none()
                    )
            }));
    }

    #[test]
    fn headless_scheduled_tasks_clears_disabled_agent_manifest_update_deadline() {
        let mut server = test_headless_server();
        let now = Instant::now();
        server.app.next_agent_manifest_update_check = Some(now - Duration::from_millis(1));

        assert!(!server.handle_scheduled_tasks_headless(now, false));
        assert_eq!(server.app.next_agent_manifest_update_check, None);
    }

    #[tokio::test]
    async fn headless_scheduled_tasks_do_not_start_pending_agent_resume_when_geometry_dirty() {
        let mut server = test_headless_server();
        let workspace = crate::workspace::Workspace::test_new("restored");
        let pane_id = workspace.tabs[0].root_pane;
        let terminal_id = workspace.terminal_id(pane_id).cloned().unwrap();
        server.app.state.view.pane_infos = workspace.tabs[0]
            .layout
            .panes(ratatui::layout::Rect::new(0, 0, 100, 30));
        server.app.state.workspaces = vec![workspace];
        server.app.state.active = Some(0);
        server.app.state.ensure_test_terminals();
        server.clients.insert(
            1,
            ClientConnection::new(
                (100, 30),
                crate::kitty_graphics::HostCellSize::default(),
                server.app.state.host_terminal_theme,
                Some(true),
                1,
                RenderEncoding::SemanticFrame,
                None,
            ),
        );
        server.foreground_client_id = Some(1);
        server.effective_size = (100, 30);
        server.app.state.host_terminal_theme = crate::terminal_theme::TerminalTheme {
            foreground: Some(crate::terminal_theme::RgbColor {
                r: 220,
                g: 220,
                b: 220,
            }),
            background: Some(crate::terminal_theme::RgbColor {
                r: 20,
                g: 20,
                b: 20,
            }),
            palette: [None; 256],
        };
        server
            .app
            .state
            .terminals
            .get_mut(&terminal_id)
            .expect("test terminal should exist")
            .pending_agent_resume_plan = Some(crate::agent_resume::AgentResumePlan {
            agent: "codex".into(),
            argv: vec!["/bin/sh".into(), "-c".into(), "sleep 5".into()],
            dedupe_key: "axis:codex\0codex\0Id\0codex-session".into(),
        });
        server.app.pending_agent_resume_deadline = Some(Instant::now() - Duration::from_millis(1));

        assert!(!server.handle_scheduled_tasks_headless(Instant::now(), true));
        assert!(server.app.terminal_runtimes.get(&terminal_id).is_none());
        assert!(server
            .app
            .state
            .terminals
            .get(&terminal_id)
            .expect("test terminal should still exist")
            .pending_agent_resume_plan
            .is_some());
        assert!(server.app.pending_agent_resume_deadline.is_none());
    }

    #[tokio::test]
    async fn headless_scheduled_tasks_do_not_start_pending_agent_resume_without_foreground_client()
    {
        let mut server = test_headless_server();
        let workspace = crate::workspace::Workspace::test_new("restored");
        let pane_id = workspace.tabs[0].root_pane;
        let terminal_id = workspace.terminal_id(pane_id).cloned().unwrap();
        server.app.state.view.pane_infos = workspace.tabs[0]
            .layout
            .panes(ratatui::layout::Rect::new(0, 0, 80, 24));
        server.app.state.workspaces = vec![workspace];
        server.app.state.active = Some(0);
        server.app.state.ensure_test_terminals();
        server.foreground_client_id = None;
        server.effective_size = (80, 24);
        server.app.state.host_terminal_theme = crate::terminal_theme::TerminalTheme {
            foreground: Some(crate::terminal_theme::RgbColor {
                r: 220,
                g: 220,
                b: 220,
            }),
            background: Some(crate::terminal_theme::RgbColor {
                r: 20,
                g: 20,
                b: 20,
            }),
            palette: [None; 256],
        };
        server
            .app
            .state
            .terminals
            .get_mut(&terminal_id)
            .expect("test terminal should exist")
            .pending_agent_resume_plan = Some(crate::agent_resume::AgentResumePlan {
            agent: "codex".into(),
            argv: vec!["/bin/sh".into(), "-c".into(), "sleep 5".into()],
            dedupe_key: "axis:codex\0codex\0Id\0codex-session".into(),
        });
        server.app.pending_agent_resume_deadline = Some(Instant::now() - Duration::from_millis(1));

        assert!(!server.handle_scheduled_tasks_headless(Instant::now(), false));
        assert!(server.app.terminal_runtimes.get(&terminal_id).is_none());
        assert!(server
            .app
            .state
            .terminals
            .get(&terminal_id)
            .expect("test terminal should still exist")
            .pending_agent_resume_plan
            .is_some());
        assert!(server.app.pending_agent_resume_deadline.is_none());
    }

    #[tokio::test]
    async fn headless_pre_input_resize_does_not_start_pending_agent_resume() {
        let mut server = test_headless_server();
        let workspace = crate::workspace::Workspace::test_new("restored");
        let pane_id = workspace.tabs[0].root_pane;
        let terminal_id = workspace.terminal_id(pane_id).cloned().unwrap();
        server.app.state.view.pane_infos = workspace.tabs[0]
            .layout
            .panes(ratatui::layout::Rect::new(0, 0, 100, 30));
        server.app.state.workspaces = vec![workspace];
        server.app.state.active = Some(0);
        server.app.state.ensure_test_terminals();
        server.clients.insert(
            1,
            ClientConnection::new(
                (100, 30),
                crate::kitty_graphics::HostCellSize::default(),
                server.app.state.host_terminal_theme,
                Some(true),
                1,
                RenderEncoding::SemanticFrame,
                None,
            ),
        );
        server.foreground_client_id = Some(1);
        server.effective_size = (100, 30);
        server.app.state.host_terminal_theme = crate::terminal_theme::TerminalTheme {
            foreground: Some(crate::terminal_theme::RgbColor {
                r: 220,
                g: 220,
                b: 220,
            }),
            background: Some(crate::terminal_theme::RgbColor {
                r: 20,
                g: 20,
                b: 20,
            }),
            palette: [None; 256],
        };
        server
            .app
            .state
            .terminals
            .get_mut(&terminal_id)
            .expect("test terminal should exist")
            .pending_agent_resume_plan = Some(crate::agent_resume::AgentResumePlan {
            agent: "codex".into(),
            argv: vec!["/bin/sh".into(), "-c".into(), "sleep 5".into()],
            dedupe_key: "axis:codex\0codex\0Id\0codex-session".into(),
        });
        server.app.pending_agent_resume_deadline = Some(Instant::now() - Duration::from_millis(1));

        server.resize_shared_runtime_to_effective_size_before_input();

        assert!(server.app.terminal_runtimes.get(&terminal_id).is_none());
        assert!(server
            .app
            .state
            .terminals
            .get(&terminal_id)
            .expect("test terminal should still exist")
            .pending_agent_resume_plan
            .is_some());
        assert!(server.app.pending_agent_resume_deadline.is_none());
    }

    #[test]
    fn virtual_render_produces_nonempty_buffer() {
        let mut state = AppState::test_new();
        let area = Rect::new(0, 0, 80, 24);
        let (buffer, _cursor) =
            crate::server::render_stream::render_virtual(&mut state, area, true);
        assert_eq!(buffer.area.width, 80);
        assert_eq!(buffer.area.height, 24);
    }

    #[test]
    fn virtual_render_without_frame_cursor_keeps_cursor_hidden() {
        let mut state = AppState::test_new();
        let area = Rect::new(0, 0, 80, 24);
        let (_buffer, cursor) =
            crate::server::render_stream::render_virtual(&mut state, area, true);

        assert_eq!(cursor, None);
    }

    #[tokio::test]
    async fn virtual_render_preserves_explicit_frame_cursor_position() {
        let mut state = AppState::test_new();
        let mut ws = crate::workspace::Workspace::test_new("test");
        let pane_id = ws.tabs[0].root_pane;
        ws.insert_test_runtime(
            pane_id,
            crate::terminal::TerminalRuntime::test_with_screen_bytes(20, 5, b"left"),
        );

        state.workspaces = vec![ws];
        state.active = Some(0);
        state.selected = 0;
        state.mode = crate::app::Mode::Terminal;

        let area = Rect::new(0, 0, 80, 24);
        let (_buffer, cursor) =
            crate::server::render_stream::render_virtual(&mut state, area, true);
        let pane = state
            .view
            .pane_infos
            .iter()
            .find(|info| info.id == pane_id)
            .expect("focused pane info");

        assert_eq!(
            cursor,
            Some(CursorState {
                x: pane.inner_rect.x + 4,
                y: pane.inner_rect.y,
                visible: true,
                shape: cursor.as_ref().map(|c| c.shape).unwrap_or(0),
            })
        );
    }

    #[tokio::test]
    async fn virtual_render_preserves_hidden_focused_pane_cursor_position() {
        let mut state = AppState::test_new();
        let mut ws = crate::workspace::Workspace::test_new("test");
        let pane_id = ws.tabs[0].root_pane;
        ws.insert_test_runtime(
            pane_id,
            crate::terminal::TerminalRuntime::test_with_screen_bytes(20, 5, b"left\x1b[?25l"),
        );

        state.workspaces = vec![ws];
        state.active = Some(0);
        state.selected = 0;
        state.mode = crate::app::Mode::Terminal;

        let area = Rect::new(0, 0, 80, 24);
        let (_buffer, cursor) =
            crate::server::render_stream::render_virtual(&mut state, area, true);
        let pane = state
            .view
            .pane_infos
            .iter()
            .find(|info| info.id == pane_id)
            .expect("focused pane info");

        assert_eq!(
            cursor,
            Some(CursorState {
                x: pane.inner_rect.x + 4,
                y: pane.inner_rect.y,
                visible: false,
                shape: cursor.as_ref().map(|c| c.shape).unwrap_or(0),
            })
        );
    }

    #[tokio::test]
    async fn virtual_render_hides_focused_pane_cursor_during_synchronized_output() {
        let mut state = AppState::test_new();
        state.reveal_hidden_cursor_for_cjk_ime = true;
        let mut ws = crate::workspace::Workspace::test_new("test");
        let pane_id = ws.tabs[0].root_pane;
        let runtime = crate::terminal::TerminalRuntime::test_with_screen_bytes(20, 5, b"left");
        ws.insert_test_runtime(pane_id, runtime);

        state.workspaces = vec![ws];
        state.active = Some(0);
        state.selected = 0;
        state.mode = crate::app::Mode::Terminal;

        let area = Rect::new(0, 0, 80, 24);
        let _ = crate::server::render_stream::render_virtual(&mut state, area, true);
        let terminal_runtimes = crate::terminal::TerminalRuntimeRegistry::new();
        let runtime = state
            .runtime_for_pane(&terminal_runtimes, pane_id)
            .expect("pane runtime after initial render");
        runtime.test_process_pty_bytes(b"\x1b[?2026h\x1b[2;3H");
        assert!(runtime.synchronized_output_active());

        let (_buffer, cursor) =
            crate::server::render_stream::render_virtual(&mut state, area, false);

        assert_eq!(
            cursor, None,
            "child cursor positions are unstable while synchronized output is active"
        );
    }

    #[tokio::test]
    async fn virtual_render_hides_focused_pane_cursor_during_synchronized_output_resize() {
        let mut state = AppState::test_new();
        let mut ws = crate::workspace::Workspace::test_new("test");
        let pane_id = ws.tabs[0].root_pane;
        let runtime = crate::terminal::TerminalRuntime::test_with_screen_bytes(20, 5, b"left");
        ws.insert_test_runtime(pane_id, runtime);

        state.workspaces = vec![ws];
        state.active = Some(0);
        state.selected = 0;
        state.mode = crate::app::Mode::Terminal;

        let initial_area = Rect::new(0, 0, 80, 24);
        let _ = crate::server::render_stream::render_virtual(&mut state, initial_area, true);
        let terminal_runtimes = crate::terminal::TerminalRuntimeRegistry::new();
        let runtime = state
            .runtime_for_pane(&terminal_runtimes, pane_id)
            .expect("pane runtime after initial render");
        runtime.test_process_pty_bytes(b"\x1b[?2026h\x1b[2;3H");
        assert!(runtime.synchronized_output_active());

        let resized_area = Rect::new(0, 0, 100, 30);
        let (_buffer, cursor) =
            crate::server::render_stream::render_virtual(&mut state, resized_area, true);

        assert_eq!(
            cursor, None,
            "pre-resize synchronized output should suppress the cursor even if resize clears the mode"
        );
    }

    #[tokio::test]
    async fn virtual_render_exposes_hidden_pane_cursor_when_reveal_hidden_for_cjk_ime() {
        let mut state = AppState::test_new();
        state.reveal_hidden_cursor_for_cjk_ime = true;
        let mut ws = crate::workspace::Workspace::test_new("test");
        let pane_id = ws.tabs[0].root_pane;
        ws.insert_test_runtime(
            pane_id,
            crate::terminal::TerminalRuntime::test_with_screen_bytes(20, 5, b"left\x1b[?25l"),
        );

        state.workspaces = vec![ws];
        state.active = Some(0);
        state.selected = 0;
        state.mode = crate::app::Mode::Terminal;

        let area = Rect::new(0, 0, 80, 24);
        let (_buffer, cursor) =
            crate::server::render_stream::render_virtual(&mut state, area, true);
        let pane = state
            .view
            .pane_infos
            .iter()
            .find(|info| info.id == pane_id)
            .expect("focused pane info");

        assert_eq!(
            cursor,
            Some(CursorState {
                x: pane.inner_rect.x + 4,
                y: pane.inner_rect.y,
                visible: true,
                shape: state.cjk_ime_cursor_shape,
            })
        );
    }

    #[tokio::test]
    async fn virtual_render_keeps_cursor_hidden_when_scrolled_back_even_with_reveal_hidden_for_cjk_ime(
    ) {
        let mut state = AppState::test_new();
        state.reveal_hidden_cursor_for_cjk_ime = true;
        let mut ws = crate::workspace::Workspace::test_new("test");
        let pane_id = ws.tabs[0].root_pane;
        let mut bytes = Vec::new();
        for line in 0..80 {
            bytes.extend_from_slice(format!("line {line:02}\r\n").as_bytes());
        }
        let runtime =
            crate::terminal::TerminalRuntime::test_with_scrollback_bytes(20, 5, 4096, &bytes);
        ws.insert_test_runtime(pane_id, runtime);

        state.workspaces = vec![ws];
        state.active = Some(0);
        state.selected = 0;
        state.mode = crate::app::Mode::Terminal;

        let area = Rect::new(0, 0, 80, 24);
        let _ = crate::server::render_stream::render_virtual(&mut state, area, true);
        let terminal_runtimes = crate::terminal::TerminalRuntimeRegistry::new();
        let runtime = state
            .runtime_for_pane(&terminal_runtimes, pane_id)
            .expect("pane runtime after initial render");
        runtime.scroll_up(6);
        assert!(crate::ui::pane_is_scrolled_back(runtime));

        let (_buffer, cursor) =
            crate::server::render_stream::render_virtual(&mut state, area, true);

        assert!(
            cursor.as_ref().is_none_or(|cursor| !cursor.visible),
            "scrolled-back focused pane should keep the cursor hidden even when reveal_hidden_cursor_for_cjk_ime is true; got {cursor:?}",
        );
    }

    #[tokio::test]
    async fn virtual_render_fallback_cursor_when_viewport_none_and_reveal_hidden_for_cjk_ime() {
        let mut state = AppState::test_new();
        state.reveal_hidden_cursor_for_cjk_ime = true;
        let mut ws = crate::workspace::Workspace::test_new("test");
        let pane_id = ws.tabs[0].root_pane;
        // Feed only ?25l with no prior cursor movement — exercises the fallback
        // path for TUIs whose viewport has no cursor position.
        ws.insert_test_runtime(
            pane_id,
            crate::terminal::TerminalRuntime::test_with_screen_bytes(20, 5, b"\x1b[?25l"),
        );

        state.workspaces = vec![ws];
        state.active = Some(0);
        state.selected = 0;
        state.mode = crate::app::Mode::Terminal;

        let area = Rect::new(0, 0, 80, 24);
        let (_buffer, cursor) =
            crate::server::render_stream::render_virtual(&mut state, area, true);
        let pane = state
            .view
            .pane_infos
            .iter()
            .find(|info| info.id == pane_id)
            .expect("focused pane info");

        assert_eq!(
            cursor,
            Some(CursorState {
                x: pane.inner_rect.x,
                y: pane.inner_rect.y,
                visible: true,
                shape: state.cjk_ime_cursor_shape,
            }),
            "fallback should anchor at pane top-left with the configured shape",
        );
    }

    #[tokio::test]
    async fn virtual_render_skips_reveal_when_focused_pane_has_no_detected_agent() {
        let mut state = AppState::test_new();
        state.reveal_hidden_cursor_for_cjk_ime = true;
        // Filter only Claude, but the test pane has no detected agent, so the
        // reveal must not apply.
        state.cjk_ime_agent_filter_configured = true;
        state.cjk_ime_agents = vec![crate::detect::Agent::Claude];
        let mut ws = crate::workspace::Workspace::test_new("test");
        let pane_id = ws.tabs[0].root_pane;
        ws.insert_test_runtime(
            pane_id,
            crate::terminal::TerminalRuntime::test_with_screen_bytes(20, 5, b"left\x1b[?25l"),
        );

        state.workspaces = vec![ws];
        state.active = Some(0);
        state.selected = 0;
        state.mode = crate::app::Mode::Terminal;

        let area = Rect::new(0, 0, 80, 24);
        let (_buffer, cursor) =
            crate::server::render_stream::render_virtual(&mut state, area, true);

        assert!(
            cursor.as_ref().is_none_or(|cursor| !cursor.visible),
            "agent filter should suppress reveal when the focused pane's detected agent is not on the list; got {cursor:?}",
        );
    }

    #[tokio::test]
    async fn virtual_render_skips_reveal_when_agent_filter_has_no_valid_entries() {
        let mut state = AppState::test_new();
        state.reveal_hidden_cursor_for_cjk_ime = true;
        state.cjk_ime_agent_filter_configured = true;
        state.cjk_ime_agents = Vec::new();
        let mut ws = crate::workspace::Workspace::test_new("test");
        let pane_id = ws.tabs[0].root_pane;
        ws.insert_test_runtime(
            pane_id,
            crate::terminal::TerminalRuntime::test_with_screen_bytes(20, 5, b"left\x1b[?25l"),
        );

        state.workspaces = vec![ws];
        state.active = Some(0);
        state.selected = 0;
        state.mode = crate::app::Mode::Terminal;

        let area = Rect::new(0, 0, 80, 24);
        let (_buffer, cursor) =
            crate::server::render_stream::render_virtual(&mut state, area, true);

        assert!(
            cursor.as_ref().is_none_or(|cursor| !cursor.visible),
            "agent filter with no valid entries should suppress reveal; got {cursor:?}",
        );
    }

    #[tokio::test]
    async fn virtual_render_omits_focused_pane_cursor_while_mobile_switcher_open() {
        let mut state = AppState::test_new();
        let mut ws = crate::workspace::Workspace::test_new("test");
        let pane_id = ws.tabs[0].root_pane;
        ws.insert_test_runtime(
            pane_id,
            crate::terminal::TerminalRuntime::test_with_screen_bytes(20, 5, b"left"),
        );

        state.workspaces = vec![ws];
        state.active = Some(0);
        state.selected = 0;
        state.mode = crate::app::Mode::Navigate;

        let area = Rect::new(0, 0, 44, 24);
        let (_buffer, cursor) =
            crate::server::render_stream::render_virtual(&mut state, area, true);

        assert_eq!(cursor, None);
    }

    #[tokio::test]
    async fn virtual_render_hides_focused_pane_cursor_while_scrolled_back() {
        let mut state = AppState::test_new();
        let mut ws = crate::workspace::Workspace::test_new("test");
        let pane_id = ws.tabs[0].root_pane;
        let mut bytes = Vec::new();
        for line in 0..80 {
            bytes.extend_from_slice(format!("line {line:02}\r\n").as_bytes());
        }
        let runtime =
            crate::terminal::TerminalRuntime::test_with_scrollback_bytes(20, 5, 4096, &bytes);
        ws.insert_test_runtime(pane_id, runtime);

        state.workspaces = vec![ws];
        state.active = Some(0);
        state.selected = 0;
        state.mode = crate::app::Mode::Terminal;

        let area = Rect::new(0, 0, 80, 24);
        let _ = crate::server::render_stream::render_virtual(&mut state, area, true);
        let terminal_runtimes = crate::terminal::TerminalRuntimeRegistry::new();
        let runtime = state
            .runtime_for_pane(&terminal_runtimes, pane_id)
            .expect("pane runtime after initial render");
        runtime.scroll_up(6);
        assert!(crate::ui::pane_is_scrolled_back(runtime));

        let (_buffer, cursor) =
            crate::server::render_stream::render_virtual(&mut state, area, true);

        assert!(
            cursor.as_ref().is_none_or(|cursor| !cursor.visible),
            "cursor: {cursor:?}"
        );
    }

    #[test]
    fn latest_active_client_drives_shared_size_theme_and_fallback() {
        let mut server = test_headless_server();

        server.clients.insert(
            1,
            ClientConnection::new(
                (160, 45),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme {
                    foreground: Some(crate::terminal_theme::RgbColor {
                        r: 0xaa,
                        g: 0xbb,
                        b: 0xcc,
                    }),
                    background: Some(crate::terminal_theme::RgbColor {
                        r: 0x11,
                        g: 0x22,
                        b: 0x33,
                    }),
                    palette: [None; 256],
                },
                None,
                1,
                RenderEncoding::SemanticFrame,
                None,
            ),
        );
        server.clients.insert(
            2,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme {
                    foreground: Some(crate::terminal_theme::RgbColor {
                        r: 0x10,
                        g: 0x20,
                        b: 0x30,
                    }),
                    background: Some(crate::terminal_theme::RgbColor {
                        r: 0xdd,
                        g: 0xee,
                        b: 0xff,
                    }),
                    palette: [None; 256],
                },
                None,
                2,
                RenderEncoding::SemanticFrame,
                None,
            ),
        );

        assert!(server.promote_client_to_foreground(1));
        assert_eq!(server.foreground_client_id, Some(1));
        assert_eq!(server.effective_size, (160, 45));
        assert_eq!(
            server.app.state.host_terminal_theme,
            server.clients[&1].host_terminal_theme
        );

        assert!(server.promote_client_to_foreground(2));
        assert_eq!(server.foreground_client_id, Some(2));
        assert_eq!(server.effective_size, (80, 24));
        assert_eq!(
            server.app.state.host_terminal_theme,
            server.clients[&2].host_terminal_theme
        );

        assert!(server.remove_client(2));
        assert_eq!(server.foreground_client_id, Some(1));
        assert_eq!(server.effective_size, (160, 45));
        assert_eq!(
            server.app.state.host_terminal_theme,
            server.clients[&1].host_terminal_theme
        );
    }

    #[test]
    fn foreground_client_without_host_theme_clears_previous_host_theme() {
        let mut server = test_headless_server();
        let known_theme = crate::terminal_theme::TerminalTheme {
            foreground: Some(crate::terminal_theme::RgbColor {
                r: 0x10,
                g: 0x20,
                b: 0x30,
            }),
            background: Some(crate::terminal_theme::RgbColor {
                r: 0x40,
                g: 0x50,
                b: 0x60,
            }),
            palette: [None; 256],
        };
        server.clients.insert(
            1,
            ClientConnection::new(
                (120, 40),
                crate::kitty_graphics::HostCellSize::default(),
                known_theme,
                None,
                1,
                RenderEncoding::SemanticFrame,
                None,
            ),
        );
        server.clients.insert(
            2,
            ClientConnection::new(
                (120, 40),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                2,
                RenderEncoding::SemanticFrame,
                None,
            ),
        );

        assert!(server.promote_client_to_foreground(1));
        assert_eq!(server.app.state.host_terminal_theme, known_theme);

        assert!(server.promote_client_to_foreground(2));
        assert_eq!(
            server.app.state.host_terminal_theme,
            crate::terminal_theme::TerminalTheme::default()
        );
    }

    #[test]
    fn foreground_client_appearance_controls_auto_theme() {
        let mut server = test_headless_server();
        server.app.state.theme_runtime.auto_switch = true;
        server.app.state.theme_runtime.dark_name = "catppuccin".to_string();
        server.app.state.theme_runtime.light_name = "catppuccin-latte".to_string();
        server.clients.insert(
            1,
            ClientConnection::new(
                (120, 40),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme {
                    foreground: None,
                    background: Some(crate::terminal_theme::RgbColor { r: 0, g: 0, b: 0 }),
                    palette: [None; 256],
                },
                None,
                1,
                RenderEncoding::SemanticFrame,
                None,
            ),
        );
        server.clients.insert(
            2,
            ClientConnection::new(
                (120, 40),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme {
                    foreground: None,
                    background: Some(crate::terminal_theme::RgbColor {
                        r: 255,
                        g: 255,
                        b: 255,
                    }),
                    palette: [None; 256],
                },
                None,
                2,
                RenderEncoding::SemanticFrame,
                None,
            ),
        );

        assert!(server.promote_client_to_foreground(1));
        assert_eq!(server.app.state.theme_name, "catppuccin");

        assert!(server.promote_client_to_foreground(2));
        assert_eq!(server.app.state.theme_name, "catppuccin-latte");
    }

    #[test]
    fn color_scheme_change_event_is_inert_on_server() {
        let mut server = test_headless_server();
        let initial_theme = crate::terminal_theme::TerminalTheme {
            foreground: Some(crate::terminal_theme::RgbColor {
                r: 0x10,
                g: 0x20,
                b: 0x30,
            }),
            background: Some(crate::terminal_theme::RgbColor {
                r: 0x40,
                g: 0x50,
                b: 0x60,
            }),
            palette: [None; 256],
        };
        server.app.state.host_terminal_theme = initial_theme;
        server.clients.insert(
            1,
            ClientConnection::new(
                (120, 40),
                crate::kitty_graphics::HostCellSize::default(),
                initial_theme,
                None,
                1,
                RenderEncoding::SemanticFrame,
                None,
            ),
        );

        let changed = server.handle_server_event(ServerEvent::ClientInput {
            client_id: 1,
            data: crate::raw_input::GHOSTTY_COLOR_SCHEME_DARK_REPORT.to_vec(),
        });

        assert!(!changed);
        assert_eq!(server.foreground_client_id, None);
        assert_eq!(server.clients[&1].host_terminal_theme, initial_theme);
        assert_eq!(server.app.state.host_terminal_theme, initial_theme);
    }

    #[test]
    fn focus_lost_updates_client_without_promoting_foreground() {
        let mut server = test_headless_server();

        server.clients.insert(
            1,
            ClientConnection::new(
                (120, 40),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::SemanticFrame,
                None,
            ),
        );
        server.clients.insert(
            2,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                Some(true),
                2,
                RenderEncoding::SemanticFrame,
                None,
            ),
        );
        server.foreground_client_id = Some(2);
        server.sync_foreground_client_state();

        let changed = server.handle_server_event(ServerEvent::ClientInput {
            client_id: 1,
            data: b"\x1b[O".to_vec(),
        });

        assert!(!changed);
        assert_eq!(server.foreground_client_id, Some(2));
        assert_eq!(server.clients[&1].outer_terminal_focus, Some(false));
        assert_eq!(server.app.state.outer_terminal_focus, Some(true));
    }

    #[test]
    fn focus_gained_promotes_client_to_foreground() {
        let mut server = test_headless_server();

        server.clients.insert(
            1,
            ClientConnection::new(
                (120, 40),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::SemanticFrame,
                None,
            ),
        );
        server.clients.insert(
            2,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                Some(true),
                2,
                RenderEncoding::SemanticFrame,
                None,
            ),
        );
        server.foreground_client_id = Some(2);
        server.sync_foreground_client_state();

        let changed = server.handle_server_event(ServerEvent::ClientInput {
            client_id: 1,
            data: b"\x1b[I".to_vec(),
        });

        assert!(changed);
        assert_eq!(server.foreground_client_id, Some(1));
        assert_eq!(server.clients[&1].outer_terminal_focus, Some(true));
        assert_eq!(server.app.state.outer_terminal_focus, Some(true));
    }

    #[test]
    fn foreground_client_focus_event_updates_app_focus_state() {
        let mut server = test_headless_server();

        server.clients.insert(
            1,
            ClientConnection::new(
                (120, 40),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                Some(true),
                1,
                RenderEncoding::SemanticFrame,
                None,
            ),
        );
        server.foreground_client_id = Some(1);
        server.sync_foreground_client_state();

        let changed = server.handle_server_event(ServerEvent::ClientInput {
            client_id: 1,
            data: b"\x1b[O".to_vec(),
        });

        assert!(!changed);
        assert_eq!(server.clients[&1].outer_terminal_focus, Some(false));
        assert_eq!(server.app.state.outer_terminal_focus, Some(false));
    }

    #[test]
    fn app_client_lone_escape_closes_navigate_mode() {
        let mut server = test_headless_server();
        server.app.state.workspaces = vec![crate::workspace::Workspace::test_new("test")];
        server.app.state.active = Some(0);
        server.app.state.selected = 0;
        server.app.state.mode = crate::app::Mode::Navigate;
        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                Some(true),
                1,
                RenderEncoding::SemanticFrame,
                None,
            ),
        );
        server.foreground_client_id = Some(1);
        server.sync_foreground_client_state();

        assert!(server.handle_server_event(ServerEvent::ClientInput {
            client_id: 1,
            data: b"\x1b".to_vec(),
        }));

        let _ = server.with_shared_app_state(1, |server| {
            assert_eq!(server.app.state.mode, crate::app::Mode::Terminal);
        });
    }

    #[test]
    fn semantic_client_input_events_route_through_app_input() {
        let mut server = test_headless_server();
        server.app.state.mode = crate::app::Mode::Onboarding;
        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                Some(true),
                1,
                RenderEncoding::SemanticFrame,
                None,
            ),
        );
        server.foreground_client_id = Some(1);
        server.sync_foreground_client_state();

        assert!(server.handle_server_event(ServerEvent::ClientInputEvents {
            client_id: 1,
            events: vec![crate::protocol::ClientInputEvent::Key {
                code: crate::protocol::ClientKeyCode::Enter,
                modifiers: 0,
                kind: crate::protocol::ClientKeyKind::Press,
            }],
        }));

        let _ = server.with_shared_app_state(1, |server| {
            assert_eq!(server.app.state.mode, crate::app::Mode::Settings);
            assert_eq!(
                server.app.state.settings.section,
                crate::app::state::SettingsSection::Integrations
            );
        });
    }

    #[test]
    fn semantic_client_escape_closes_keybind_help() {
        let mut server = test_headless_server();
        server.app.state.mode = crate::app::Mode::KeybindHelp;
        server.clients.insert(
            1,
            ClientConnection::new(
                (100, 30),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                Some(true),
                1,
                RenderEncoding::SemanticFrame,
                None,
            ),
        );
        server.foreground_client_id = Some(1);
        server.sync_foreground_client_state();
        server.resize_shared_runtime_to_effective_size();

        assert!(server.handle_server_event(ServerEvent::ClientInputEvents {
            client_id: 1,
            events: vec![crate::protocol::ClientInputEvent::Key {
                code: crate::protocol::ClientKeyCode::Esc,
                modifiers: 0,
                kind: crate::protocol::ClientKeyKind::Press,
            }],
        }));

        let _ = server.with_shared_app_state(1, |server| {
            assert_eq!(server.app.state.mode, crate::app::Mode::Navigate);
        });
    }

    #[test]
    fn semantic_client_down_scrolls_keybind_help() {
        let mut server = test_headless_server();
        server.app.state.mode = crate::app::Mode::KeybindHelp;
        server.clients.insert(
            1,
            ClientConnection::new(
                (100, 10),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                Some(true),
                1,
                RenderEncoding::SemanticFrame,
                None,
            ),
        );
        server.foreground_client_id = Some(1);
        server.sync_foreground_client_state();
        server.resize_shared_runtime_to_effective_size();

        let _ = server.with_shared_app_state(1, |server| {
            assert!(server.app.state.keybind_help_max_scroll() > 0);
        });
        assert!(server.handle_server_event(ServerEvent::ClientInputEvents {
            client_id: 1,
            events: vec![crate::protocol::ClientInputEvent::Key {
                code: crate::protocol::ClientKeyCode::Down,
                modifiers: 0,
                kind: crate::protocol::ClientKeyKind::Press,
            }],
        }));

        let _ = server.with_shared_app_state(1, |server| {
            assert_eq!(server.app.state.mode, crate::app::Mode::KeybindHelp);
            assert_eq!(server.app.state.keybind_help.scroll, 1);
        });
    }

    #[tokio::test]
    async fn split_default_background_response_updates_theme_without_forwarding_tail() {
        let mut server = test_headless_server();
        let mut workspace = crate::workspace::Workspace::test_new("test");
        let focused = workspace.focused_pane_id().unwrap();
        let (runtime, mut rx) =
            crate::terminal::TerminalRuntime::test_with_channel_capacity(80, 24, 1);
        workspace.tabs[0].runtimes.insert(focused, runtime);
        server.app.state.workspaces = vec![workspace];
        server.app.state.active = Some(0);
        server.app.state.selected = 0;
        server.app.state.mode = crate::app::Mode::Terminal;
        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                Some(true),
                1,
                RenderEncoding::SemanticFrame,
                None,
            ),
        );
        server.foreground_client_id = Some(1);
        server.sync_foreground_client_state();

        let _ = server.handle_server_event(ServerEvent::ClientInput {
            client_id: 1,
            data: b"\x1b]".to_vec(),
        });
        assert!(rx.try_recv().is_err());

        assert!(server.handle_server_event(ServerEvent::ClientInput {
            client_id: 1,
            data: b"11;#123456\x07".to_vec(),
        }));

        assert!(rx.try_recv().is_err());
        assert_eq!(
            server.clients[&1].host_terminal_theme.background,
            Some(crate::terminal_theme::RgbColor {
                r: 0x12,
                g: 0x34,
                b: 0x56,
            })
        );
        assert_eq!(
            server.app.state.host_terminal_theme.background,
            Some(crate::terminal_theme::RgbColor {
                r: 0x12,
                g: 0x34,
                b: 0x56,
            })
        );
    }

    #[test]
    fn render_and_stream_uses_each_client_terminal_size() {
        let mut server = test_headless_server();
        server.app.state.workspaces = vec![crate::workspace::Workspace::test_new("test")];
        server.app.state.active = Some(0);
        server.app.state.selected = 0;
        server.app.state.mode = crate::app::Mode::Terminal;

        let (desktop_tx, _desktop_control_rx, desktop_rx) = test_client_writer();
        let (phone_tx, _phone_control_rx, phone_rx) = test_client_writer();

        server.clients.insert(
            1,
            ClientConnection::new(
                (120, 40),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::SemanticFrame,
                Some(desktop_tx),
            ),
        );
        server.clients.insert(
            2,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                2,
                RenderEncoding::SemanticFrame,
                Some(phone_tx),
            ),
        );
        server.foreground_client_id = Some(1);
        server.sync_foreground_client_state();
        server.resize_shared_runtime_to_effective_size();

        server.render_and_stream();

        let desktop_frame = read_server_frame(desktop_rx.recv().expect("desktop frame"));
        let phone_frame = read_server_frame(phone_rx.recv().expect("phone frame"));

        assert_eq!((desktop_frame.width, desktop_frame.height), (120, 40));
        assert_eq!((phone_frame.width, phone_frame.height), (80, 24));
    }

    #[tokio::test]
    async fn resize_shared_runtime_resizes_background_tabs() {
        let mut server = test_headless_server();
        let mut workspace = crate::workspace::Workspace::test_new("test");
        let background_tab = workspace.test_add_tab(Some("background"));
        let active_pane = workspace.tabs[0].root_pane;
        let background_pane = workspace.tabs[background_tab].root_pane;
        workspace.tabs[0].runtimes.insert(
            active_pane,
            crate::terminal::TerminalRuntime::test_with_screen_bytes(80, 24, b""),
        );
        workspace.tabs[background_tab].runtimes.insert(
            background_pane,
            crate::terminal::TerminalRuntime::test_with_screen_bytes(80, 24, b""),
        );
        server.app.state.workspaces = vec![workspace];
        server.app.state.active = Some(0);
        server.app.state.selected = 0;
        server.app.state.mode = crate::app::Mode::Terminal;

        server.clients.insert(
            1,
            ClientConnection::new(
                (120, 40),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::SemanticFrame,
                None,
            ),
        );
        server.foreground_client_id = Some(1);
        server.sync_foreground_client_state();
        server.resize_shared_runtime_to_effective_size();

        let _ = server.with_shared_app_state(1, |server| {
            let terminal_area = server.app.state.view.terminal_area;
            let expected = (terminal_area.height, terminal_area.width.saturating_sub(1));
            assert_eq!(
                server
                    .app
                    .state
                    .runtime_for_pane(&server.app.terminal_runtimes, active_pane)
                    .unwrap()
                    .current_size(),
                expected
            );
            assert_eq!(
                server
                    .app
                    .state
                    .runtime_for_pane(&server.app.terminal_runtimes, background_pane)
                    .unwrap()
                    .current_size(),
                expected
            );
        });
    }

    #[test]
    fn terminal_attach_disconnect_restores_app_pane_size() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        let _runtime_guard = rt.enter();
        let mut server = test_headless_server();
        let workspace = crate::workspace::Workspace::test_new("test");
        let pane_id = workspace.tabs[0].root_pane;
        let terminal_id = workspace.terminal_id(pane_id).expect("terminal id").clone();
        let terminal_id_string = terminal_id.to_string();
        server.app.state.workspaces = vec![workspace];
        server.app.state.ensure_test_terminals();
        server.app.state.active = Some(0);
        server.app.state.selected = 0;
        server.app.state.mode = crate::app::Mode::Terminal;
        server.app.terminal_runtimes.insert(
            terminal_id.clone(),
            crate::terminal::TerminalRuntime::test_with_screen_bytes(80, 24, b""),
        );
        server.clients.insert(
            1,
            ClientConnection::new(
                (120, 40),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::SemanticFrame,
                None,
            ),
        );
        server.foreground_client_id = Some(1);
        server.sync_foreground_client_state();
        server.resize_shared_runtime_to_effective_size();
        let expected_app_size = server
            .app
            .terminal_runtimes
            .get(&terminal_id)
            .expect("runtime")
            .current_size();
        assert_ne!(expected_app_size, (24, 80));

        let (writer, _control_rx, _render_rx) = test_client_writer();
        assert!(server.handle_server_event(ServerEvent::ClientConnected {
            client_id: 2,
            cols: 80,
            rows: 24,
            cell_width_px: 0,
            cell_height_px: 0,
            render_encoding: RenderEncoding::TerminalAnsi,
            keybindings: None,
            direct_attach_requested: true,
            provisional_reconnect: false,
            writer,
        }));
        assert!(
            server.handle_server_event(ServerEvent::ClientControlTerminal {
                client_id: 2,
                target: terminal_id_string.clone(),
                takeover: false,
            })
        );
        assert_eq!(server.foreground_client_id, Some(1));
        assert!(server
            .app
            .state
            .direct_attach_resize_locks
            .contains(&terminal_id));
        assert_eq!(
            server
                .app
                .terminal_runtimes
                .get(&terminal_id)
                .expect("runtime")
                .current_size(),
            (24, 80)
        );

        assert!(server.handle_server_event(ServerEvent::ClientDisconnected { client_id: 2 }));

        assert!(!server
            .app
            .state
            .direct_attach_resize_locks
            .contains(&terminal_id));
        assert_eq!(
            server
                .app
                .terminal_runtimes
                .get(&terminal_id)
                .expect("runtime")
                .current_size(),
            expected_app_size
        );
        drop(server);
        drop(_runtime_guard);
        rt.shutdown_timeout(Duration::from_millis(100));
    }

    #[test]
    fn render_and_stream_sends_terminal_frame_for_terminal_ansi_client() {
        let mut server = test_headless_server();
        let (client_tx, _client_control_rx, client_rx) = test_client_writer();

        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::TerminalAnsi,
                Some(client_tx),
            ),
        );
        server.foreground_client_id = Some(1);

        server.render_and_stream();

        match read_server_message(
            client_rx
                .recv_timeout(Duration::from_millis(100))
                .expect("terminal frame"),
        ) {
            ServerOutput::Terminal(frame) => {
                assert_eq!(frame.seq, 1);
                assert_eq!((frame.width, frame.height), (80, 24));
                assert!(frame.full);
                assert!(!frame.bytes.is_empty());
            }
            other => panic!("expected terminal frame, got {other:?}"),
        }
        assert_eq!(
            server
                .clients
                .get(&1)
                .unwrap()
                .render_state
                .terminal_seq()
                .unwrap(),
            1
        );
    }

    fn test_graphics_collection() -> crate::kitty_graphics::LinkGraphicsCollection {
        use crate::protocol::axis_link_v1::generated::{GraphicPlacement, GraphicsBlobPurpose};

        let mut next_cache = crate::kitty_graphics::HostGraphicsCache::default();
        next_cache.test_mark_non_empty();
        crate::kitty_graphics::LinkGraphicsCollection {
            placements: vec![GraphicPlacement {
                object_id: "graphic".into(),
                width_cells: 1,
                height_cells: 1,
                ..Default::default()
            }],
            blobs: vec![crate::kitty_graphics::LinkGraphicsBlob {
                purpose: GraphicsBlobPurpose {
                    object_id: "graphic".into(),
                    declared_size: 4,
                    sha256: <sha2::Sha256 as sha2::Digest>::digest(b"blob").to_vec(),
                },
                bytes: b"blob".to_vec(),
            }],
            next_cache,
        }
    }

    #[test]
    fn graphics_admission_commits_cache_and_backpressure_retains_latest_pending() {
        let mut server = test_headless_server();
        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        let writer = ClientWriter::test_outbound_channel(sender);
        let mut client = ClientConnection::new(
            (80, 24),
            crate::kitty_graphics::HostCellSize::default(),
            crate::terminal_theme::TerminalTheme::default(),
            None,
            1,
            RenderEncoding::TerminalAnsi,
            Some(writer),
        );
        client.pending_graphics = Some(test_graphics_collection());
        server.clients.insert(1, client);
        server.foreground_client_id = Some(1);

        server.render_and_stream();

        assert!(matches!(
            receiver.recv().unwrap(),
            LinkOutbound::Graphics { .. }
        ));
        let client = server.clients.get(&1).unwrap();
        assert!(!client.graphics_cache.is_empty());
        assert!(client.pending_graphics.is_none());

        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        sender.send(LinkOutbound::Legacy(Vec::new())).unwrap();
        let client = server.clients.get_mut(&1).unwrap();
        client.writer = Some(ClientWriter::test_outbound_channel(sender));
        client.graphics_cache = Default::default();
        client.pending_graphics = Some(test_graphics_collection());
        server.render_and_stream();
        let client = server.clients.get(&1).unwrap();
        assert!(client.graphics_cache.is_empty());
        assert_eq!(
            client.pending_graphics.as_ref().unwrap().blobs[0].bytes,
            b"blob"
        );
        drop(receiver);
        server.render_and_stream();
        assert!(server.clients.get(&1).unwrap().pending_graphics.is_some());
    }

    #[test]
    fn targeted_graphics_cleanup_commits_only_when_admitted() {
        let mut server = test_headless_server();
        let (legacy_writer, _control, legacy_rx) = test_client_writer();
        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                Default::default(),
                Default::default(),
                None,
                1,
                RenderEncoding::TerminalAnsi,
                Some(legacy_writer),
            ),
        );
        server.foreground_client_id = Some(1);
        server.render_and_stream();
        let _ = legacy_rx.recv().unwrap();
        server
            .clients
            .get_mut(&1)
            .unwrap()
            .graphics_cache
            .test_mark_non_empty();

        let (sender, receiver) = std::sync::mpsc::sync_channel(1);
        sender.send(LinkOutbound::Legacy(Vec::new())).unwrap();
        server.clients.get_mut(&1).unwrap().writer =
            Some(ClientWriter::test_outbound_channel(sender));
        server.send_client_graphics_cleanup(1);
        assert!(!server.clients.get(&1).unwrap().graphics_cache.is_empty());
        assert!(server.clients.get(&1).unwrap().pending_graphics.is_some());

        let _ = receiver.try_recv().unwrap();
        server.send_client_graphics_cleanup(1);
        assert!(matches!(
            receiver.try_recv().unwrap(),
            LinkOutbound::Graphics { .. }
        ));
        assert!(server.clients.get(&1).unwrap().graphics_cache.is_empty());
        assert!(server.clients.get(&1).unwrap().pending_graphics.is_none());

        server
            .clients
            .get_mut(&1)
            .unwrap()
            .graphics_cache
            .test_mark_non_empty();
        drop(receiver);
        server.send_client_graphics_cleanup(1);
        assert!(!server.clients.get(&1).unwrap().graphics_cache.is_empty());
        assert!(server.clients.get(&1).unwrap().pending_graphics.is_some());
    }

    #[test]
    fn terminal_control_and_observe_render_without_graphics_blobs() {
        with_terminal_session_test_server(|server, terminal_id, _, _| {
            for mode in [
                ClientConnectionMode::TerminalAttach {
                    terminal_id: terminal_id.to_string(),
                },
                ClientConnectionMode::TerminalObserve {
                    terminal_id: terminal_id.to_string(),
                },
            ] {
                let (sender, receiver) = std::sync::mpsc::sync_channel(1);
                let mut client = ClientConnection::new(
                    (80, 24),
                    Default::default(),
                    Default::default(),
                    None,
                    1,
                    RenderEncoding::TerminalAnsi,
                    Some(ClientWriter::test_outbound_channel(sender)),
                );
                client.mode = mode;
                server.clients.insert(1, client);
                server.foreground_client_id = Some(1);
                server.render_and_stream();
                let outbound = receiver.recv().expect("terminal presentation");
                assert!(!matches!(outbound, LinkOutbound::Graphics { .. }));
                assert!(server.clients.get(&1).unwrap().pending_graphics.is_none());
                server.clients.clear();
            }
        });
    }

    #[test]
    fn terminal_ansi_input_does_not_reset_blit_baseline() {
        let mut server = test_headless_server();
        let (client_tx, _client_control_rx, client_rx) = test_client_writer();

        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::TerminalAnsi,
                Some(client_tx),
            ),
        );
        server.foreground_client_id = Some(1);

        server.render_and_stream();
        let _ = client_rx
            .recv_timeout(Duration::from_millis(100))
            .expect("initial terminal frame");
        assert_eq!(
            server
                .clients
                .get(&1)
                .unwrap()
                .render_state
                .terminal_seq()
                .unwrap(),
            1
        );

        assert!(!server.handle_server_event(ServerEvent::ClientInput {
            client_id: 1,
            data: Vec::new(),
        }));
        server.render_and_stream();

        assert_eq!(
            server
                .clients
                .get(&1)
                .unwrap()
                .render_state
                .terminal_seq()
                .unwrap(),
            1
        );
        assert!(client_rx.recv_timeout(Duration::from_millis(50)).is_err());
    }

    #[test]
    fn outer_focus_gained_forces_terminal_ansi_full_redraw() {
        let mut server = test_headless_server();
        let (client_tx, _client_control_rx, client_rx) = test_client_writer();

        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::TerminalAnsi,
                Some(client_tx),
            ),
        );
        server.foreground_client_id = Some(1);

        server.render_and_stream();
        let _ = client_rx
            .recv_timeout(Duration::from_millis(100))
            .expect("initial terminal frame");

        assert!(server.handle_server_event(ServerEvent::ClientInput {
            client_id: 1,
            data: b"\x1b[I".to_vec(),
        }));
        server.render_and_stream();

        match read_server_message(client_rx.recv_timeout(Duration::from_millis(100)).unwrap()) {
            ServerOutput::Terminal(frame) => {
                assert_eq!(frame.seq, 2);
                assert!(frame.full);
            }
            other => panic!("expected terminal frame, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn outer_focus_gained_client_render_pending_survives_semantic_render_queue_full() {
        let (mut server, _, pane_id) = retained_test_server(b"aaaa");
        let (writer, _control_rx, client_rx) = test_client_writer();
        server.clients.get_mut(&1).unwrap().writer = Some(writer);

        server.render_and_stream();
        let _ = client_rx
            .recv_timeout(Duration::from_millis(100))
            .expect("initial semantic frame");

        let queued = crate::server::presentation_output::encode_test_output(
            &ServerOutput::ReloadSoundConfig,
        );
        server
            .clients
            .get(&1)
            .unwrap()
            .writer
            .as_ref()
            .unwrap()
            .render
            .try_send(queued)
            .expect("pre-fill render queue");

        assert!(server.handle_server_event(ServerEvent::ClientInput {
            client_id: 1,
            data: b"\x1b[I".to_vec(),
        }));
        assert!(server.clients.get(&1).unwrap().render_pending);

        server.render_and_stream();

        assert!(server.clients.get(&1).unwrap().render_pending);
        assert!(matches!(
            read_server_message(client_rx.recv_timeout(Duration::from_millis(100)).unwrap()),
            ServerOutput::ReloadSoundConfig
        ));

        let runtime = server
            .app
            .state
            .runtime_for_pane_in_workspace(&server.app.terminal_runtimes, 0, pane_id)
            .expect("runtime");
        runtime.test_process_pty_bytes(b"\rZ");

        assert!(!server.render_retained_pty_update_and_stream());
        assert!(client_rx.recv_timeout(Duration::from_millis(50)).is_err());

        assert!(server.handle_server_event(ServerEvent::ClientWriterDrained { client_id: 1 }));
        server.render_and_stream();

        assert!(!server.clients.get(&1).unwrap().render_pending);
        assert!(matches!(
            read_server_message(client_rx.recv_timeout(Duration::from_millis(100)).unwrap()),
            ServerOutput::Frame(_)
        ));
    }

    #[test]
    fn outer_focus_gained_does_not_force_terminal_ansi_full_redraw_when_disabled() {
        let mut server = test_headless_server();
        server.app.state.redraw_on_focus_gained = false;
        let (client_tx, _client_control_rx, client_rx) = test_client_writer();

        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::TerminalAnsi,
                Some(client_tx),
            ),
        );
        server.foreground_client_id = Some(1);

        server.render_and_stream();
        let _ = client_rx
            .recv_timeout(Duration::from_millis(100))
            .expect("initial terminal frame");

        server.handle_server_event(ServerEvent::ClientInput {
            client_id: 1,
            data: b"\x1b[I".to_vec(),
        });
        server.render_and_stream();

        assert!(client_rx.recv_timeout(Duration::from_millis(50)).is_err());
        assert_eq!(server.clients[&1].outer_terminal_focus, Some(true));
        assert_eq!(server.app.state.outer_terminal_focus, Some(true));
        assert_eq!(
            server
                .clients
                .get(&1)
                .unwrap()
                .render_state
                .terminal_seq()
                .unwrap(),
            1
        );
    }

    #[test]
    fn outer_focus_gained_does_not_mark_semantic_render_pending_when_disabled() {
        let mut server = test_headless_server();
        server.app.state.redraw_on_focus_gained = false;
        let (client_tx, _client_control_rx, _client_rx) = test_client_writer();

        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::SemanticFrame,
                Some(client_tx),
            ),
        );
        server.foreground_client_id = Some(1);

        assert!(server.handle_server_event(ServerEvent::ClientInput {
            client_id: 1,
            data: b"\x1b[I".to_vec(),
        }));

        assert!(!server.clients.get(&1).unwrap().render_pending);
        assert!(!server.app.full_redraw_pending);
        assert_eq!(server.clients[&1].outer_terminal_focus, Some(true));
        assert_eq!(server.app.state.outer_terminal_focus, Some(true));
    }

    #[test]
    fn full_render_queue_does_not_advance_terminal_ansi_baseline() {
        let mut server = test_headless_server();
        let (client_tx, _client_control_rx, client_rx) = test_client_writer();
        let queued = crate::server::presentation_output::encode_test_output(
            &ServerOutput::ReloadSoundConfig,
        );
        client_tx
            .render
            .try_send(queued)
            .expect("pre-fill render queue");

        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::TerminalAnsi,
                Some(client_tx),
            ),
        );
        server.foreground_client_id = Some(1);

        server.render_and_stream();

        assert_eq!(
            server
                .clients
                .get(&1)
                .unwrap()
                .render_state
                .terminal_seq()
                .unwrap(),
            0
        );
        assert!(matches!(
            read_server_message(client_rx.recv_timeout(Duration::from_millis(100)).unwrap()),
            ServerOutput::ReloadSoundConfig
        ));
        assert!(client_rx.recv_timeout(Duration::from_millis(50)).is_err());
    }

    #[test]
    fn writer_drained_retries_pending_terminal_ansi_render() {
        let mut server = test_headless_server();
        let (client_tx, _client_control_rx, client_rx) = test_client_writer();
        let queued = crate::server::presentation_output::encode_test_output(
            &ServerOutput::ReloadSoundConfig,
        );
        client_tx
            .render
            .try_send(queued)
            .expect("pre-fill render queue");

        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::TerminalAnsi,
                Some(client_tx),
            ),
        );
        server.foreground_client_id = Some(1);

        server.render_and_stream();
        assert!(server.clients.get(&1).unwrap().render_pending);
        assert!(matches!(
            read_server_message(client_rx.recv_timeout(Duration::from_millis(100)).unwrap()),
            ServerOutput::ReloadSoundConfig
        ));

        assert!(server.handle_server_event(ServerEvent::ClientWriterDrained { client_id: 1 }));
        server.render_and_stream();

        match read_server_message(client_rx.recv_timeout(Duration::from_millis(100)).unwrap()) {
            ServerOutput::Terminal(frame) => assert_eq!(frame.seq, 1),
            other => panic!("expected terminal frame, got {other:?}"),
        }
        assert_eq!(
            server
                .clients
                .get(&1)
                .unwrap()
                .render_state
                .terminal_seq()
                .unwrap(),
            1
        );
        assert!(!server.clients.get(&1).unwrap().render_pending);
    }

    #[test]
    fn link_full_app_render_input_resize_coalesces_identical_frames() {
        let mut server = test_headless_server();
        server.app.state.workspaces = vec![crate::workspace::Workspace::test_new("test")];
        server.app.state.active = Some(0);
        server.app.state.selected = 0;
        server.app.state.mode = crate::app::Mode::Terminal;

        let (client_tx, _client_control_rx, client_rx) = test_client_writer();

        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::SemanticFrame,
                Some(client_tx),
            ),
        );
        server.foreground_client_id = Some(1);
        server.sync_foreground_client_state();
        server.resize_shared_runtime_to_effective_size();

        server.render_and_stream();
        let first = client_rx.recv_timeout(Duration::from_millis(100));
        assert!(first.is_ok(), "expected first frame to be sent");

        server.render_and_stream();
        assert!(
            client_rx.recv_timeout(Duration::from_millis(50)).is_err(),
            "identical frame should not be sent twice"
        );
    }

    #[tokio::test]
    async fn retained_pty_update_streams_dirty_row_from_last_frame() {
        let (mut server, client_rx, pane_id) = retained_test_server(b"aaaa");
        server.render_and_stream();
        let first = read_server_frame(
            client_rx
                .recv_timeout(Duration::from_millis(100))
                .expect("initial frame"),
        );
        assert!(first.cells.iter().any(|cell| cell.symbol == "a"));

        let runtime = server
            .app
            .state
            .runtime_for_pane_in_workspace(&server.app.terminal_runtimes, 0, pane_id)
            .expect("runtime");
        runtime.test_process_pty_bytes(b"\rZ");

        assert!(server.render_retained_pty_update_and_stream());
        let patched = read_server_frame(
            client_rx
                .recv_timeout(Duration::from_millis(100))
                .expect("retained frame"),
        );
        assert!(patched.cells.iter().any(|cell| cell.symbol == "Z"));
        assert_eq!((patched.width, patched.height), (80, 24));
    }

    #[tokio::test]
    async fn retained_pty_update_declines_while_toast_is_visible() {
        let (mut server, client_rx, pane_id) = retained_test_server(b"aaaa");
        server.app.state.toast = Some(crate::app::state::ToastNotification {
            kind: crate::app::state::ToastKind::NeedsAttention,
            title: "pi needs attention".to_owned(),
            context: "background · 2".to_owned(),
            position: None,
            target: None,
        });
        server.render_and_stream();
        let initial = read_server_frame(
            client_rx
                .recv_timeout(Duration::from_millis(100))
                .expect("initial frame"),
        );
        assert!(
            frame_text(&initial).contains("pi needs attention"),
            "expected initial full frame to include toast text"
        );

        let (toast_row, inner_rect) = server
            .with_shared_app_state(1, |server| {
                (
                    server.app.state.view.toast_hit_area.y,
                    server.app.state.view.pane_infos[0].inner_rect,
                )
            })
            .unwrap();
        let pane_row = toast_row
            .checked_sub(inner_rect.y)
            .expect("toast should overlap the pane")
            + 1;
        assert!(pane_row <= inner_rect.height);
        let runtime = server
            .app
            .state
            .runtime_for_pane_in_workspace(&server.app.terminal_runtimes, 0, pane_id)
            .expect("runtime");
        runtime.test_process_pty_bytes(format!("\x1b[{pane_row};1Hzzzz").as_bytes());

        assert!(!server.render_retained_pty_update_and_stream());
        assert!(
            client_rx.recv_timeout(Duration::from_millis(50)).is_err(),
            "retained path should not stream a frame that can overwrite toast cells"
        );
    }

    #[tokio::test]
    async fn retained_pty_update_declines_while_copy_feedback_is_visible() {
        let (mut server, client_rx, pane_id) = retained_test_server(b"aaaa");
        server.app.state.copy_feedback = Some(crate::app::state::CopyFeedback {
            message: "copied to clipboard".to_owned(),
        });
        server.render_and_stream();
        let initial = read_server_frame(
            client_rx
                .recv_timeout(Duration::from_millis(100))
                .expect("initial frame"),
        );
        let initial_text = frame_text(&initial);
        assert!(
            initial_text.contains("copied to clipboard"),
            "expected initial full frame to include copy feedback"
        );

        let feedback_row = initial_text
            .lines()
            .position(|line| line.contains("copied to clipboard"))
            .expect("copy feedback row") as u16;
        let inner_rect = server
            .with_shared_app_state(1, |server| server.app.state.view.pane_infos[0].inner_rect)
            .unwrap();
        let pane_row = feedback_row
            .checked_sub(inner_rect.y)
            .expect("copy feedback should overlap the pane")
            + 1;
        assert!(pane_row <= inner_rect.height);
        let runtime = server
            .app
            .state
            .runtime_for_pane_in_workspace(&server.app.terminal_runtimes, 0, pane_id)
            .expect("runtime");
        runtime.test_process_pty_bytes(format!("\x1b[{pane_row};1Hzzzz").as_bytes());

        assert!(!server.render_retained_pty_update_and_stream());
        assert!(
            client_rx.recv_timeout(Duration::from_millis(50)).is_err(),
            "retained path should not stream a frame that can overwrite copy feedback cells"
        );
    }

    #[tokio::test]
    async fn retained_pty_update_matches_full_render_frame() {
        let initial = b"\x1b[6 qleft \xe4\xb8\xad";
        let update = b"\r\x1b[44mZ\x1b[0m";
        let (mut retained_server, retained_rx, retained_pane_id) = retained_test_server(initial);
        let (mut full_server, full_rx, full_pane_id) = retained_test_server(initial);

        retained_server.render_and_stream();
        let _ = retained_rx
            .recv_timeout(Duration::from_millis(100))
            .expect("initial retained baseline");
        full_server.render_and_stream();
        let _ = full_rx
            .recv_timeout(Duration::from_millis(100))
            .expect("initial full baseline");

        retained_server
            .app
            .state
            .runtime_for_pane_in_workspace(
                &retained_server.app.terminal_runtimes,
                0,
                retained_pane_id,
            )
            .expect("retained runtime")
            .test_process_pty_bytes(update);
        full_server
            .app
            .state
            .runtime_for_pane_in_workspace(&full_server.app.terminal_runtimes, 0, full_pane_id)
            .expect("full runtime")
            .test_process_pty_bytes(update);

        assert!(retained_server.render_retained_pty_update_and_stream());
        full_server.render_and_stream();

        let retained_frame = read_server_frame(
            retained_rx
                .recv_timeout(Duration::from_millis(100))
                .expect("retained frame"),
        );
        let full_frame = read_server_frame(
            full_rx
                .recv_timeout(Duration::from_millis(100))
                .expect("full frame"),
        );
        assert_frame_data_eq(&retained_frame, &full_frame);
    }

    #[tokio::test]
    async fn retained_pty_update_streams_cursor_only_change() {
        let initial = b"abcd";
        let update = b"\x1b[D";
        let (mut retained_server, retained_rx, retained_pane_id) = retained_test_server(initial);
        let (mut full_server, full_rx, full_pane_id) = retained_test_server(initial);

        retained_server.render_and_stream();
        let _ = retained_rx
            .recv_timeout(Duration::from_millis(100))
            .expect("initial retained baseline");
        full_server.render_and_stream();
        let _ = full_rx
            .recv_timeout(Duration::from_millis(100))
            .expect("initial full baseline");

        retained_server
            .app
            .state
            .runtime_for_pane_in_workspace(
                &retained_server.app.terminal_runtimes,
                0,
                retained_pane_id,
            )
            .expect("retained runtime")
            .test_process_pty_bytes(update);
        full_server
            .app
            .state
            .runtime_for_pane_in_workspace(&full_server.app.terminal_runtimes, 0, full_pane_id)
            .expect("full runtime")
            .test_process_pty_bytes(update);

        assert!(retained_server.render_retained_pty_update_and_stream());
        full_server.render_and_stream();

        let retained_frame = read_server_frame(
            retained_rx
                .recv_timeout(Duration::from_millis(100))
                .expect("retained cursor frame"),
        );
        let full_frame = read_server_frame(
            full_rx
                .recv_timeout(Duration::from_millis(100))
                .expect("full cursor frame"),
        );
        assert_frame_data_eq(&retained_frame, &full_frame);
    }

    #[tokio::test]
    async fn retained_pty_update_declines_unsafe_mode_without_consuming_dirty_rows() {
        let (mut server, client_rx, pane_id) = retained_test_server(b"aaaa");
        server.render_and_stream();
        let _ = client_rx
            .recv_timeout(Duration::from_millis(100))
            .expect("initial frame");

        let runtime = server
            .app
            .state
            .runtime_for_pane_in_workspace(&server.app.terminal_runtimes, 0, pane_id)
            .expect("runtime");
        runtime.test_process_pty_bytes(b"\rZ");

        let _ = server.with_shared_app_state(1, |server| {
            server.app.state.mode = crate::app::Mode::Navigate;
        });
        assert!(!server.render_retained_pty_update_and_stream());
        assert!(client_rx.recv_timeout(Duration::from_millis(50)).is_err());

        let _ = server.with_shared_app_state(1, |server| {
            server.app.state.mode = crate::app::Mode::Terminal;
        });
        assert!(server.render_retained_pty_update_and_stream());
        let patched = read_server_frame(
            client_rx
                .recv_timeout(Duration::from_millis(100))
                .expect("retained frame after safe mode"),
        );
        assert!(patched.cells.iter().any(|cell| cell.symbol == "Z"));
    }

    #[tokio::test]
    async fn headless_full_render_clears_full_redraw_pending_for_future_retained_updates() {
        let (mut server, client_rx, pane_id) = retained_test_server(b"aaaa");
        server.app.full_redraw_pending = true;

        server.render_and_stream();
        let _ = client_rx
            .recv_timeout(Duration::from_millis(100))
            .expect("full redraw frame");
        assert!(!server.app.full_redraw_pending);

        let runtime = server
            .app
            .state
            .runtime_for_pane_in_workspace(&server.app.terminal_runtimes, 0, pane_id)
            .expect("runtime");
        runtime.test_process_pty_bytes(b"\rZ");

        assert!(server.render_retained_pty_update_and_stream());
    }

    #[tokio::test]
    async fn retained_pty_update_declines_when_patch_would_stale_hyperlinks() {
        let (mut server, client_rx, pane_id) = retained_test_server(b"link");
        server.render_and_stream();
        let _ = client_rx
            .recv_timeout(Duration::from_millis(100))
            .expect("initial frame");
        let inner_rect = server
            .with_shared_app_state(1, |server| server.app.state.view.pane_infos[0].inner_rect)
            .unwrap();
        let client = server.clients.get_mut(&1).unwrap();
        let mut frame = client.render_state.last_frame().unwrap().clone();
        frame.hyperlinks = vec!["https://example.com".to_owned()];
        let hyperlink_idx =
            usize::from(inner_rect.y) * usize::from(frame.width) + usize::from(inner_rect.x);
        frame.cells[hyperlink_idx].hyperlink = Some(0);
        let prepared = client
            .render_state
            .prepare_frame(frame)
            .expect("hyperlink frame differs");
        client.render_state.commit_sent_frame(prepared);

        let runtime = server
            .app
            .state
            .runtime_for_pane_in_workspace(&server.app.terminal_runtimes, 0, pane_id)
            .expect("runtime");
        runtime.test_process_pty_bytes(b"\rplain");

        assert!(!server.render_retained_pty_update_and_stream());
        assert!(client_rx.recv_timeout(Duration::from_millis(50)).is_err());

        server.render_and_stream();
        let full = read_server_frame(
            client_rx
                .recv_timeout(Duration::from_millis(100))
                .expect("full frame after hyperlink overwrite"),
        );
        assert!(
            full.cells.iter().all(|cell| cell.hyperlink.is_none()),
            "full render should clear overwritten hyperlink cells"
        );
    }

    #[tokio::test]
    async fn retained_pty_update_allows_dirty_row_that_creates_plain_url() {
        let (mut server, client_rx, pane_id) = retained_test_server(b"plain");
        server.render_and_stream();
        let _ = client_rx
            .recv_timeout(Duration::from_millis(100))
            .expect("initial frame");

        let runtime = server
            .app
            .state
            .runtime_for_pane_in_workspace(&server.app.terminal_runtimes, 0, pane_id)
            .expect("runtime");
        runtime.test_process_pty_bytes(b"\rhttps://example.com/new");

        assert!(server.render_retained_pty_update_and_stream());
        let patched = read_server_frame(
            client_rx
                .recv_timeout(Duration::from_millis(100))
                .expect("retained frame after plain URL"),
        );
        assert!(
            patched.hyperlinks.is_empty(),
            "retained render should not synthesize plain URL hyperlink metadata"
        );
    }

    #[tokio::test]
    async fn retained_pty_update_allows_kitty_enabled_empty_graphics_cache() {
        let (mut server, client_rx, pane_id) = retained_test_server(b"aaaa");
        server.app.state.kitty_graphics_enabled = true;
        server.clients.get_mut(&1).unwrap().cell_size = crate::kitty_graphics::HostCellSize {
            width_px: 10,
            height_px: 20,
        };

        server.render_and_stream();
        let _ = client_rx
            .recv_timeout(Duration::from_millis(100))
            .expect("initial frame");

        let runtime = server
            .app
            .state
            .runtime_for_pane_in_workspace(&server.app.terminal_runtimes, 0, pane_id)
            .expect("runtime");
        runtime.test_process_pty_bytes(b"\rZ");

        assert!(server.render_retained_pty_update_and_stream());
        let retained = read_server_frame(
            client_rx
                .recv_timeout(Duration::from_millis(100))
                .expect("retained frame with kitty enabled"),
        );
        assert!(retained.cells.iter().any(|cell| cell.symbol == "Z"));
    }

    #[tokio::test]
    async fn retained_pty_update_declines_when_graphics_cache_has_content() {
        let (mut server, client_rx, pane_id) = retained_test_server(b"aaaa");
        server.app.state.kitty_graphics_enabled = true;
        let client = server.clients.get_mut(&1).unwrap();
        client.cell_size = crate::kitty_graphics::HostCellSize {
            width_px: 10,
            height_px: 20,
        };

        server.render_and_stream();
        let _ = client_rx
            .recv_timeout(Duration::from_millis(100))
            .expect("initial frame");
        server
            .clients
            .get_mut(&1)
            .unwrap()
            .graphics_cache
            .test_mark_non_empty();

        let runtime = server
            .app
            .state
            .runtime_for_pane_in_workspace(&server.app.terminal_runtimes, 0, pane_id)
            .expect("runtime");
        runtime.test_process_pty_bytes(b"\rZ");

        assert!(!server.render_retained_pty_update_and_stream());
        assert!(client_rx.recv_timeout(Duration::from_millis(50)).is_err());
    }

    #[tokio::test]
    async fn full_redraw_pending_survives_full_render_queue_full() {
        let (mut server, client_rx, pane_id) = retained_test_server(b"aaaa");
        let queued = crate::server::presentation_output::encode_test_output(
            &ServerOutput::ReloadSoundConfig,
        );
        server
            .clients
            .get(&1)
            .unwrap()
            .writer
            .as_ref()
            .unwrap()
            .render
            .try_send(queued)
            .expect("pre-fill render queue");
        server.app.full_redraw_pending = true;

        server.render_and_stream();

        assert!(server.app.full_redraw_pending);
        assert!(server.clients.get(&1).unwrap().render_pending);
        assert!(matches!(
            read_server_message(client_rx.recv_timeout(Duration::from_millis(100)).unwrap()),
            ServerOutput::ReloadSoundConfig
        ));

        let runtime = server
            .app
            .state
            .runtime_for_pane_in_workspace(&server.app.terminal_runtimes, 0, pane_id)
            .expect("runtime");
        runtime.test_process_pty_bytes(b"\rZ");

        assert!(!server.render_retained_pty_update_and_stream());
        assert!(client_rx.recv_timeout(Duration::from_millis(50)).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn link_client_reconnect_cleanup_automation_writer_failure_finalizes_owner() {
        use crate::protocol::axis_link_v1::{
            attachment::VerifiedPrincipal,
            client_runtime::{production_limits, ClientLinkRuntime},
            generated::{envelope, PresentationEncoding, Role},
        };

        let mut server = test_headless_server();
        let attachment_id = [0x53; 16];
        let principal = VerifiedPrincipal::test_unix(1000);
        {
            let mut runtime = server.link_runtime.lock().unwrap();
            runtime
                .admit_attachment(attachment_id, principal.clone())
                .unwrap();
            let mut client = ClientLinkRuntime::new(
                attachment_id,
                attachment_id,
                Role::Automation,
                vec![PresentationEncoding::AnsiBytes],
            )
            .unwrap();
            let Some(envelope::Body::ClientHello(hello)) = client.hello_envelope(None).body else {
                panic!("automation hello")
            };
            runtime
                .negotiate_attachment(attachment_id, &hello, &principal, production_limits())
                .unwrap();
            runtime.activate_attachment(attachment_id, &[]).unwrap();
        }
        let wake = AutomationWriterWake::test_new(server.link_runtime.clone(), attachment_id);
        let (ack, registered) = std::sync::mpsc::sync_channel(1);
        server.handle_server_event(ServerEvent::AutomationConnected {
            attachment_id,
            owner_id: 9,
            wake: wake.clone(),
            ack,
        });
        registered.recv().expect("Automation registration ack");

        crate::server::client_transport::finalize_automation_writer_failure_for_test(
            9,
            &wake,
            &server.server_event_tx,
        );
        assert!(matches!(
            server.server_event_rx.blocking_recv(),
            Some(ServerEvent::LinkOutboundReadyAfterCleanup)
        ));
        server.handle_server_event(ServerEvent::LinkOutboundReadyAfterCleanup);
        assert!(matches!(
            server.server_event_rx.blocking_recv(),
            Some(ServerEvent::AutomationDisconnected {
                attachment_id: event_attachment,
                owner_id: 9,
            }) if event_attachment == attachment_id
        ));
        server.handle_server_event(ServerEvent::AutomationDisconnected {
            attachment_id,
            owner_id: 9,
        });

        assert!(!server.automation_writers.contains_key(&attachment_id));
        assert!(wake.is_stopped());
        let mut runtime = server.link_runtime.lock().unwrap();
        assert!(runtime.attachment_role(attachment_id).is_err());
        assert!(runtime.writer_dequeue(attachment_id).is_none());
        drop(runtime);

        crate::server::client_transport::finalize_automation_writer_failure_for_test(
            9,
            &wake,
            &server.server_event_tx,
        );
        assert!(matches!(
            server.server_event_rx.blocking_recv(),
            Some(ServerEvent::LinkOutboundReadyAfterCleanup)
        ));
        assert!(matches!(
            server.server_event_rx.blocking_recv(),
            Some(ServerEvent::AutomationDisconnected { .. })
        ));
        assert!(server
            .link_runtime
            .lock()
            .unwrap()
            .writer_dequeue(attachment_id)
            .is_none());
    }

    #[cfg(unix)]
    #[test]
    fn link_client_reconnect_cleanup_wakes_distinct_automation_origin() {
        use crate::protocol::axis_link_v1::{
            attachment::VerifiedPrincipal,
            carrier::LocalConnection,
            client_runtime::{production_limits, ClientLinkRuntime},
            generated::{
                self, api_operation_arguments, delta, envelope, operation_arguments,
                presentation_control, snapshot, ApiOperationArguments, ApiOperationAuthority,
                ApiRequestBrowserOpenParams, Dimensions, Domain, KeybindingConfig,
                OperationArguments, OperationCode, PaneCatalogState, PaneDelta, PaneRectangle,
                PaneState, PresentationControl, PresentationEncoding, Request, Role,
            },
            runtime::RequestDispatch,
            state::TargetOwnership,
        };
        use prost::Message as _;

        let mut server = test_headless_server();
        let mut connection = LocalConnection::connect_at(server.client_listener.path()).unwrap();
        connection
            .set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        server.accept_client_connections().unwrap();
        let owner = [0x51; 16];
        let mut full_app = ClientLinkRuntime::new(
            owner,
            owner,
            Role::FullApp,
            vec![PresentationEncoding::AnsiBytes],
        )
        .unwrap();
        connection
            .write_envelope(&full_app.hello_envelope(None))
            .unwrap();
        let hello = connection
            .read_envelope()
            .unwrap()
            .expect("owner ServerHello");
        full_app.accept_server_envelope(hello).unwrap();
        connection
            .write_envelope(
                &full_app
                    .presentation_control(PresentationControl {
                        control: Some(presentation_control::Control::KeybindingConfig(
                            KeybindingConfig::default(),
                        )),
                    })
                    .unwrap(),
            )
            .unwrap();
        let connected = server
            .server_event_rx
            .blocking_recv()
            .expect("owner connected");
        server.handle_server_event(connected);

        let requester = [0x52; 16];
        let principal = VerifiedPrincipal::test_unix(1000);
        let key = {
            let mut runtime = server.link_runtime.lock().unwrap();
            runtime
                .admit_attachment(requester, principal.clone())
                .unwrap();
            let mut requester_client = ClientLinkRuntime::new(
                requester,
                requester,
                Role::Automation,
                vec![PresentationEncoding::AnsiBytes],
            )
            .unwrap();
            let Some(envelope::Body::ClientHello(hello)) =
                requester_client.hello_envelope(None).body
            else {
                panic!("automation hello")
            };
            runtime
                .negotiate_attachment(requester, &hello, &principal, production_limits())
                .unwrap();
            runtime.activate_attachment(requester, &[]).unwrap();
            let pane = PaneState {
                pane_id: "pane".into(),
                tab_id: "tab".into(),
                name: "pane".into(),
                dimensions: Some(Dimensions {
                    columns: 80,
                    rows: 24,
                    ..Default::default()
                }),
                status: "running".into(),
                ownership_generation: 7,
                outer_rectangle: Some(PaneRectangle {
                    width: 80,
                    height: 24,
                    ..Default::default()
                }),
                layout_order: 0,
                focused: true,
                workspace_id: "workspace".into(),
                layout_ownership_generation: 1,
                content_rectangle: Some(PaneRectangle {
                    width: 80,
                    height: 24,
                    ..Default::default()
                }),
                ..Default::default()
            };
            let server_instance_id = runtime.server_instance_id().unwrap();
            runtime
                .publish_state(
                    generated::Domain::Panes,
                    snapshot::Value::Panes(PaneCatalogState {
                        panes: vec![pane.clone()],
                    }),
                    delta::Change::Panes(PaneDelta {
                        upserted: vec![pane],
                        ..Default::default()
                    }),
                    server_instance_id,
                )
                .unwrap();
            runtime
                .set_target_ownership(TargetOwnership {
                    workspace_id: "workspace".into(),
                    pane_id: "pane".into(),
                    generation: 7,
                    principal,
                    active_attachment_id: owner,
                    foreground: true,
                })
                .unwrap();
            let request = Request {
                request_id: 91,
                operation: OperationCode::OperationBrowserOpen as i32,
                deadline_ms: 1_000,
                arguments: Some(OperationArguments {
                    value: Some(operation_arguments::Value::Api(ApiOperationArguments {
                        value: Some(api_operation_arguments::Value::BrowserOpen(
                            ApiRequestBrowserOpenParams {
                                pane_id: Some("pane".into()),
                                url: Some("https://example.invalid".into()),
                            },
                        )),
                        authority: Some(ApiOperationAuthority {
                            workspace_id: Some("workspace".into()),
                            pane_id: Some("pane".into()),
                            ownership_generation: Some(7),
                            ..Default::default()
                        }),
                    })),
                }),
                ..Default::default()
            };
            assert_eq!(
                runtime.handle_request(requester, request),
                RequestDispatch::Pending
            );
            crate::protocol::axis_link_v1::runtime::OperationKey {
                attachment_id: requester,
                request_id: 91,
            }
        };
        let automation_wake =
            AutomationWriterWake::test_new(server.link_runtime.clone(), requester);
        let (ack, registered) = std::sync::mpsc::sync_channel(1);
        server.handle_server_event(ServerEvent::AutomationConnected {
            attachment_id: requester,
            owner_id: 2,
            wake: automation_wake.clone(),
            ack,
        });
        registered.recv().expect("Automation registration ack");

        let operation = server
            .operation_rx
            .try_recv()
            .expect("scheduled browser operation");
        assert_eq!(operation.key, key);
        server.handle_link_operation(operation);
        assert_eq!(
            server
                .link_runtime
                .lock()
                .unwrap()
                .pending_client_effect_target(key),
            Some(owner),
            "operation must await the active FullApp owner"
        );

        let effect = (0..32)
            .find_map(|_| {
                let envelope = connection.read_envelope().ok().flatten()?;
                match envelope.body {
                    Some(envelope::Body::ClientEffect(effect)) => Some(effect),
                    _ => None,
                }
            })
            .expect("owner ClientEffect");
        assert_eq!(effect.target_attachment_id, owner);
        assert_ne!(effect.request_id, 0);
        crate::server::client_transport::cleanup_attachment(
            1,
            owner,
            &server.link_runtime,
            &server.server_event_tx,
        )
        .expect("target cleanup");
        server
            .server_event_tx
            .blocking_send(ServerEvent::ClientDisconnected { client_id: 1 })
            .expect("target disconnect event");
        assert!(matches!(
            server.server_event_rx.try_recv(),
            Ok(ServerEvent::LinkOutboundReadyAfterCleanup)
        ));
        server.handle_server_event(ServerEvent::LinkOutboundReadyAfterCleanup);
        assert!(matches!(
            server.server_event_rx.try_recv(),
            Ok(ServerEvent::ClientDisconnected { client_id: 1 })
        ));
        server.handle_server_event(ServerEvent::ClientDisconnected { client_id: 1 });

        assert!(
            automation_wake.was_woken(),
            "cleanup wakes Automation origin"
        );
        let responses = (0..32)
            .filter_map(|_| {
                let bytes = server
                    .link_runtime
                    .lock()
                    .unwrap()
                    .writer_dequeue(requester)?;
                let envelope = generated::Envelope::decode(bytes.as_slice()).ok()?;
                matches!(envelope.body, Some(envelope::Body::Response(_))).then_some(envelope)
            })
            .collect::<Vec<_>>();
        assert!(matches!(
            responses.as_slice(),
            [generated::Envelope { body: Some(envelope::Body::Response(response)), .. }]
                if response.request_id == key.request_id
                    && matches!(response.outcome,
                        Some(generated::response::Outcome::Error(ref error))
                            if error.code == generated::ErrorCode::Unavailable as i32)
        ));
        assert!(
            server
                .link_runtime
                .lock()
                .unwrap()
                .writer_dequeue(requester)
                .is_none(),
            "cleanup response must not replay"
        );
        assert_eq!(
            server
                .link_runtime
                .lock()
                .unwrap()
                .pending_client_effect_target(key),
            None,
            "target cleanup must remove pending effect resources"
        );
        assert!(!server.link_attachments.contains_key(&1));
        assert!(matches!(
            server.link_runtime.lock().unwrap().snapshot(Domain::PeerCatalog).unwrap().value,
            Some(snapshot::Value::PeerCatalog(ref peers))
                if peers.peers.iter().all(|peer| peer.attachment_id != owner)
        ));
        server.handle_server_event(ServerEvent::AutomationDisconnected {
            attachment_id: requester,
            owner_id: 2,
        });
    }

    #[test]
    fn link_client_effect_owner_correlation_sound_config_targets_current_owner_once() {
        let mut server = test_headless_server();
        let (observer_tx, observer_control_rx, _observer_rx) = test_client_writer();
        let (owner_tx, owner_control_rx, _owner_rx) = test_client_writer();

        for (client_id, writer) in [(1, observer_tx), (2, owner_tx)] {
            server.clients.insert(
                client_id,
                ClientConnection::new(
                    (80, 24),
                    crate::kitty_graphics::HostCellSize::default(),
                    crate::terminal_theme::TerminalTheme::default(),
                    None,
                    client_id,
                    RenderEncoding::SemanticFrame,
                    Some(writer),
                ),
            );
        }
        server.foreground_client_id = Some(2);
        server.sync_foreground_client_state();
        server.app.state.request_client_config_reload = true;

        server.drain_client_config_reload_request();
        assert!(matches!(
            read_server_message(
                owner_control_rx
                    .recv_timeout(Duration::from_millis(100))
                    .expect("owner sound config reload message"),
            ),
            ServerOutput::ReloadSoundConfig
        ));
        assert!(observer_control_rx.try_recv().is_err());
        assert!(!server.app.state.request_client_config_reload);

        server.drain_client_config_reload_request();
        assert!(owner_control_rx.try_recv().is_err());
    }

    #[test]
    fn clipboard_write_targets_foreground_client_only() {
        let mut server = test_headless_server();
        let (background_control_rx, _background_rx) =
            connect_test_app_client(&mut server, 1, 120, 40);
        let (foreground_control_rx, _foreground_rx) =
            connect_test_app_client(&mut server, 2, 80, 24);
        server.promote_client_to_foreground(2);
        while background_control_rx.try_recv().is_ok() {}
        while foreground_control_rx.try_recv().is_ok() {}

        let changed = server.handle_internal_event_with_forwarding(AppEvent::ClipboardWrite {
            content: b"test".to_vec(),
        });

        assert!(changed);
        assert_eq!(
            server
                .clients
                .get(&2)
                .and_then(|client| client.surface.as_ref())
                .and_then(|surface| surface.copy_feedback.as_ref())
                .map(|feedback| feedback.message.as_str()),
            Some("copied to clipboard")
        );
        let deadline = server.clients[&2]
            .surface
            .as_ref()
            .and_then(|surface| surface.copy_feedback_deadline)
            .expect("copy feedback deadline");
        assert!(server.handle_scheduled_tasks_headless(deadline, false));
        assert!(server
            .clients
            .get(&2)
            .and_then(|client| client.surface.as_ref())
            .and_then(|surface| surface.copy_feedback.as_ref())
            .is_none());
        match read_server_message(
            foreground_control_rx
                .recv_timeout(Duration::from_millis(100))
                .expect("foreground clipboard message"),
        ) {
            ServerOutput::Clipboard { data } => assert_eq!(data, "dGVzdA=="),
            other => panic!("expected clipboard message, got {other:?}"),
        }
        assert!(
            background_control_rx
                .recv_timeout(Duration::from_millis(50))
                .is_err(),
            "background client should not receive clipboard writes"
        );
    }

    #[test]
    fn clipboard_write_without_foreground_client_does_not_show_feedback() {
        let mut server = test_headless_server();
        server.foreground_client_id = None;

        let changed = server.handle_internal_event_with_forwarding(AppEvent::ClipboardWrite {
            content: b"test".to_vec(),
        });

        assert!(changed);
        assert!(
            server.app.state.copy_feedback.is_none(),
            "clipboard feedback should only show when a foreground client can receive the write"
        );
    }

    #[test]
    fn clipboard_write_failed_foreground_send_does_not_show_feedback() {
        let mut server = test_headless_server();
        let (foreground_tx, foreground_control_rx, _foreground_rx) = test_client_writer();
        drop(foreground_control_rx);

        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::SemanticFrame,
                Some(foreground_tx),
            ),
        );
        server.foreground_client_id = Some(1);

        let changed = server.handle_internal_event_with_forwarding(AppEvent::ClipboardWrite {
            content: b"test".to_vec(),
        });

        assert!(changed);
        assert!(
            server.app.state.copy_feedback.is_none(),
            "clipboard feedback should only show after the foreground client receives the write"
        );
        assert!(
            !server.clients.contains_key(&1),
            "failed targeted send should remove the broken foreground client"
        );
    }

    #[test]
    fn prefix_input_source_targets_foreground_client_only() {
        let mut server = test_headless_server();
        let (background_tx, background_control_rx, _background_rx) = test_client_writer();
        let (foreground_tx, foreground_control_rx, _foreground_rx) = test_client_writer();

        server.clients.insert(
            1,
            ClientConnection::new(
                (120, 40),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::SemanticFrame,
                Some(background_tx),
            ),
        );
        server.clients.insert(
            2,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                2,
                RenderEncoding::SemanticFrame,
                Some(foreground_tx),
            ),
        );
        server.foreground_client_id = Some(2);
        server.app.state.switch_ascii_input_source_in_prefix = true;
        server.app.state.mode = crate::app::Mode::Prefix;
        server.sync_foreground_client_state();
        // Drain any setup messages (e.g. mouse-capture sync) before exercising the event.
        while foreground_control_rx
            .recv_timeout(Duration::from_millis(20))
            .is_ok()
        {}

        let changed = server
            .handle_internal_event_with_forwarding(AppEvent::PrefixInputSource { active: true });

        assert!(changed);
        match read_server_message(
            foreground_control_rx
                .recv_timeout(Duration::from_millis(100))
                .expect("foreground prefix input-source message"),
        ) {
            ServerOutput::PrefixInputSource { active } => assert!(active),
            other => panic!("expected prefix input-source message, got {other:?}"),
        }
        assert!(
            background_control_rx
                .recv_timeout(Duration::from_millis(50))
                .is_err(),
            "background client should not receive prefix input-source changes"
        );
    }

    #[test]
    fn headless_app_keeps_prefix_input_source_switch_off_process() {
        // An App-internal drain (e.g. the exhaustive drain at the top of
        // handle_api_request) can consume a queued PrefixInputSource intent
        // before the forwarding drain sees it. The headless App must treat the
        // event as inert instead of switching the host input source from the
        // server process.
        struct CountingPrefixInputSource(std::rc::Rc<std::cell::Cell<usize>>);
        impl crate::platform::PrefixInputSource for CountingPrefixInputSource {
            fn switch_to_ascii(&mut self) {
                self.0.set(self.0.get() + 1);
            }
            fn restore(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }

        let mut server = test_headless_server();
        let calls = std::rc::Rc::new(std::cell::Cell::new(0));
        server
            .app
            .set_prefix_input_source(Box::new(CountingPrefixInputSource(calls.clone())));

        server
            .app
            .handle_internal_event(AppEvent::PrefixInputSource { active: true });
        server
            .app
            .handle_internal_event(AppEvent::PrefixInputSource { active: false });
        assert_eq!(
            calls.get(),
            0,
            "headless server must not apply the host input-source switch"
        );

        // Sanity: the same event does apply once the flag is on (monolithic semantics).
        server.app.local_input_source_switch = true;
        server
            .app
            .handle_internal_event(AppEvent::PrefixInputSource { active: true });
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn link_static_conversion_never_fabricates_host_effects() {
        let attachment = [9; 16];
        assert!(link_server_message(
            attachment,
            &ServerOutput::WindowTitle {
                title: Some("title".into())
            }
        )
        .is_none());
        assert!(link_server_message(
            attachment,
            &ServerOutput::Notify {
                kind: protocol::NotifyKind::Toast,
                message: "title".into(),
                body: None,
            }
        )
        .is_none());
        assert!(link_server_message(
            attachment,
            &ServerOutput::Clipboard {
                data: "dGVzdA==".into()
            }
        )
        .is_none());
    }

    #[test]
    fn link_static_conversion_consumes_reconnect_output_with_exact_target() {
        let target = crate::control_plane::ReconnectTarget {
            session: crate::control_plane::SessionRef {
                connection: "mesh".into(),
                session: "work".into(),
            },
            workspace_id: Some("workspace-7".into()),
        };
        let Some(LinkOutbound::Body(body)) = link_server_message(
            [9; 16],
            &ServerOutput::Reconnect {
                client_id: 7,
                epoch: 3,
                target: target.clone(),
            },
        ) else {
            panic!("missing typed reconnect request")
        };
        let crate::protocol::axis_link_v1::generated::envelope::Body::ClientControlPlaneRequest(
            request,
        ) = *body
        else {
            panic!("wrong Axis Link body")
        };
        assert_eq!(
            crate::protocol::client_control_plane::reconnect_request_from_link(&request),
            Some(target)
        );
    }

    #[test]
    fn link_static_conversion_carries_control_plane_requests() {
        let Some(LinkOutbound::Body(body)) = link_server_message(
            [9; 16],
            &ServerOutput::ControlPlaneRequest {
                client_id: 7,
                epoch: 3,
                request_id: 11,
                operation: crate::protocol::ClientControlPlaneOperation::Refresh,
            },
        ) else {
            panic!("missing typed control-plane request")
        };
        let crate::protocol::axis_link_v1::generated::envelope::Body::ClientControlPlaneRequest(
            request,
        ) = *body
        else {
            panic!("wrong Axis Link body")
        };
        assert_eq!(
            (request.client_id, request.epoch, request.request_id),
            (7, 3, 11)
        );
        assert_eq!(
            crate::protocol::client_control_plane::operation_from_link(request.operation.unwrap(),),
            Ok(crate::protocol::ClientControlPlaneOperation::Refresh)
        );
    }

    #[test]
    fn workspace_notification_has_no_foreground_fallback() {
        let mut server = test_headless_server();
        let (client_tx, client_control_rx, _client_rx) = test_client_writer();
        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::SemanticFrame,
                Some(client_tx),
            ),
        );
        server.foreground_client_id = Some(1);

        assert!(!server.send_notify_to_workspace_owner(
            "missing-workspace",
            protocol::NotifyKind::Toast,
            "done",
            None,
        ));
        assert!(client_control_rx
            .recv_timeout(Duration::from_millis(50))
            .is_err());
    }

    #[test]
    fn mouse_capture_delivery_is_tracked_per_client() {
        let mut server = test_headless_server();
        let (first_tx, first_control_rx, _first_rx) = test_client_writer();
        let (second_tx, second_control_rx, _second_rx) = test_client_writer();
        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::SemanticFrame,
                Some(first_tx),
            ),
        );
        server.clients.insert(
            2,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                2,
                RenderEncoding::SemanticFrame,
                Some(second_tx),
            ),
        );
        server
            .clients
            .get_mut(&1)
            .expect("first client")
            .host_mouse_capture_active = Some(server.app.state.mouse_capture);

        server.stream_host_mouse_capture_mode();

        assert!(first_control_rx
            .recv_timeout(Duration::from_millis(50))
            .is_err());
        assert!(matches!(
            read_server_message(
                second_control_rx
                    .recv_timeout(Duration::from_millis(100))
                    .expect("second client mouse capture"),
            ),
            ServerOutput::MouseCapture { enabled } if enabled == server.app.state.mouse_capture
        ));
    }

    #[test]
    fn client_local_notifications_target_foreground_client_only() {
        let mut server = test_headless_server();
        let (background_tx, background_control_rx, _background_rx) = test_client_writer();
        let (foreground_tx, foreground_control_rx, _foreground_rx) = test_client_writer();

        server.clients.insert(
            1,
            ClientConnection::new(
                (120, 40),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::SemanticFrame,
                Some(background_tx),
            ),
        );
        server.clients.insert(
            2,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                2,
                RenderEncoding::SemanticFrame,
                Some(foreground_tx),
            ),
        );
        server.foreground_client_id = Some(2);
        server.sync_foreground_client_state();

        assert!(server.send_to_current_owner(ServerOutput::Notify {
            kind: protocol::NotifyKind::Toast,
            message: "pi finished".to_string(),
            body: Some("workspace 1".to_string()),
        }));

        match read_server_message(
            foreground_control_rx
                .recv_timeout(Duration::from_millis(100))
                .expect("foreground toast message"),
        ) {
            ServerOutput::Notify {
                kind,
                message,
                body,
            } => {
                assert_eq!(kind, protocol::NotifyKind::Toast);
                assert_eq!(message, "pi finished");
                assert_eq!(body.as_deref(), Some("workspace 1"));
            }
            other => panic!("expected toast notify, got {other:?}"),
        }
        assert!(
            background_control_rx
                .recv_timeout(Duration::from_millis(50))
                .is_err(),
            "background client should not receive client-local notifications"
        );
    }

    #[test]
    fn axis_toast_delivery_keeps_toast_in_frame_without_client_notify() {
        let mut server = test_headless_server();
        let (client_tx, client_control_rx, _client_rx) = test_client_writer();

        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::SemanticFrame,
                Some(client_tx),
            ),
        );
        server.foreground_client_id = Some(1);
        server.app.state.toast_config.delivery = crate::config::ToastDelivery::Axis;

        let changed = server.handle_internal_event_with_forwarding(AppEvent::UpdateReady {
            version: "9.9.9".to_string(),
            install_command: "axis update".into(),
        });

        assert!(changed);
        assert!(server.app.state.toast.is_some());
        assert!(
            client_control_rx
                .recv_timeout(Duration::from_millis(50))
                .is_err(),
            "axis delivery should render in-frame instead of forwarding a client-local notification"
        );
    }

    #[test]
    fn system_toast_delivery_forwards_system_notify_kind() {
        let mut server = test_headless_server();
        let (client_tx, client_control_rx, _client_rx) = test_client_writer();

        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::SemanticFrame,
                Some(client_tx),
            ),
        );
        server.foreground_client_id = Some(1);
        server.app.state.toast_config.delivery = crate::config::ToastDelivery::System;

        let changed = server.handle_internal_event_with_forwarding(AppEvent::UpdateReady {
            version: "9.9.9".to_string(),
            install_command: "axis update".into(),
        });

        assert!(changed);
        match read_server_message(
            client_control_rx
                .recv_timeout(Duration::from_millis(100))
                .expect("system toast message"),
        ) {
            ServerOutput::Notify {
                kind,
                message,
                body,
            } => {
                assert_eq!(kind, protocol::NotifyKind::SystemToast);
                assert_eq!(message, "v9.9.9 available");
                assert_eq!(
                    body.as_deref(),
                    Some("detach, run `axis update`, then follow its restart guidance")
                );
            }
            other => panic!("expected system toast notify, got {other:?}"),
        }
    }

    #[test]
    fn explicit_attention_api_uses_shared_headless_state() {
        let mut server = test_headless_server();
        let (respond_to, response_rx) = std::sync::mpsc::channel();
        let changed = server.handle_api_request_with_shutdown_check(api::ApiRequestMessage {
            request: api::schema::Request {
                id: "attention-raise".into(),
                method: api::schema::Method::AttentionRaise(api::schema::AttentionRaiseParams {
                    source: "plugin".into(),
                    key: "review".into(),
                    title: "Review".into(),
                    body: None,
                    severity: api::schema::AttentionSeverity::Warning,
                    workspace_id: None,
                    tab_id: None,
                    pane_id: None,
                }),
            },
            respond_to,
            response_written: None,
        });
        assert!(changed);
        let response: api::schema::SuccessResponse = serde_json::from_str(
            &response_rx
                .recv_timeout(Duration::from_millis(100))
                .unwrap(),
        )
        .unwrap();
        assert!(matches!(
            response.result,
            api::schema::ResponseResult::AttentionRaised { created: true, .. }
        ));
        assert_eq!(server.app.state.attention.list().len(), 1);

        let (respond_to, response_rx) = std::sync::mpsc::channel();
        let changed = server.handle_api_request_with_shutdown_check(api::ApiRequestMessage {
            request: api::schema::Request {
                id: "attention-list".into(),
                method: api::schema::Method::AttentionList(api::schema::EmptyParams::default()),
            },
            respond_to,
            response_written: None,
        });
        assert!(!changed);
        let response: api::schema::SuccessResponse = serde_json::from_str(
            &response_rx
                .recv_timeout(Duration::from_millis(100))
                .unwrap(),
        )
        .unwrap();
        let api::schema::ResponseResult::AttentionList { items } = response.result else {
            panic!("expected attention list");
        };
        assert_eq!(items, server.app.state.attention.list());
    }

    #[test]
    fn notification_show_api_forwards_system_notification_to_foreground_client() {
        let mut server = test_headless_server();
        let (client_tx, client_control_rx, _client_rx) = test_client_writer();

        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::SemanticFrame,
                Some(client_tx),
            ),
        );
        server.foreground_client_id = Some(1);
        server.app.state.toast_config.delivery = crate::config::ToastDelivery::System;

        let (respond_to, response_rx) = std::sync::mpsc::channel();
        let changed = server.handle_api_request_with_shutdown_check(api::ApiRequestMessage {
            request: api::schema::Request {
                id: "notify".into(),
                method: api::schema::Method::NotificationShow(
                    api::schema::NotificationShowParams {
                        title: "build failed".into(),
                        body: Some("api workspace".into()),
                        position: Some(crate::config::ToastAxisPosition::TopLeft),
                        sound: api::schema::NotificationShowSound::Request,
                    },
                ),
            },
            respond_to,
            response_written: None,
        });

        assert!(changed);
        let response = response_rx
            .recv_timeout(Duration::from_millis(100))
            .unwrap();
        let parsed: api::schema::SuccessResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(
            parsed.result,
            api::schema::ResponseResult::NotificationShow {
                shown: true,
                reason: api::schema::NotificationShowReason::Shown,
            }
        );
        let first = read_server_message(
            client_control_rx
                .recv_timeout(Duration::from_millis(100))
                .expect("api notification message"),
        );
        let second = read_server_message(
            client_control_rx
                .recv_timeout(Duration::from_millis(100))
                .expect("api sound message"),
        );

        match first {
            ServerOutput::Notify {
                kind,
                message,
                body,
            } => {
                assert_eq!(kind, protocol::NotifyKind::SystemToast);
                assert_eq!(message, "build failed");
                assert_eq!(body.as_deref(), Some("api workspace"));
            }
            other => panic!("expected api notification, got {other:?}"),
        }
        match second {
            ServerOutput::Notify {
                kind,
                message,
                body,
            } => {
                assert_eq!(kind, protocol::NotifyKind::Sound);
                assert_eq!(message, "agent attention");
                assert!(body.is_none());
            }
            other => panic!("expected api sound, got {other:?}"),
        }
    }

    #[test]
    fn notification_show_api_preserves_colon_in_forwarded_title() {
        let mut server = test_headless_server();
        let (client_tx, client_control_rx, _client_rx) = test_client_writer();

        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::SemanticFrame,
                Some(client_tx),
            ),
        );
        server.foreground_client_id = Some(1);
        server.app.state.toast_config.delivery = crate::config::ToastDelivery::System;

        let (respond_to, response_rx) = std::sync::mpsc::channel();
        let changed = server.handle_api_request_with_shutdown_check(api::ApiRequestMessage {
            request: api::schema::Request {
                id: "notify".into(),
                method: api::schema::Method::NotificationShow(
                    api::schema::NotificationShowParams {
                        title: "build: failed".into(),
                        body: Some("api workspace".into()),
                        position: None,
                        sound: api::schema::NotificationShowSound::None,
                    },
                ),
            },
            respond_to,
            response_written: None,
        });

        assert!(changed);
        let response = response_rx
            .recv_timeout(Duration::from_millis(100))
            .unwrap();
        let parsed: api::schema::SuccessResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(
            parsed.result,
            api::schema::ResponseResult::NotificationShow {
                shown: true,
                reason: api::schema::NotificationShowReason::Shown,
            }
        );
        match read_server_message(
            client_control_rx
                .recv_timeout(Duration::from_millis(100))
                .expect("api notification message"),
        ) {
            ServerOutput::Notify {
                kind,
                message,
                body,
            } => {
                assert_eq!(kind, protocol::NotifyKind::SystemToast);
                assert_eq!(message, "build: failed");
                assert_eq!(body.as_deref(), Some("api workspace"));
            }
            other => panic!("expected api notification, got {other:?}"),
        }
    }

    #[test]
    fn notification_show_api_validates_empty_title_before_disabled_delivery() {
        let mut server = test_headless_server();
        server.app.state.toast_config.delivery = crate::config::ToastDelivery::Off;

        let (respond_to, response_rx) = std::sync::mpsc::channel();
        let changed = server.handle_api_request_with_shutdown_check(api::ApiRequestMessage {
            request: api::schema::Request {
                id: "notify".into(),
                method: api::schema::Method::NotificationShow(
                    api::schema::NotificationShowParams {
                        title: "\n\t".into(),
                        body: None,
                        position: None,
                        sound: api::schema::NotificationShowSound::None,
                    },
                ),
            },
            respond_to,
            response_written: None,
        });

        assert!(changed);
        let response = response_rx
            .recv_timeout(Duration::from_millis(100))
            .unwrap();
        let parsed: api::schema::ErrorResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(parsed.error.code, "invalid_params");
        assert_eq!(parsed.error.message, "notification title is empty");
    }

    #[test]
    fn notification_show_api_reports_no_foreground_client() {
        let mut server = test_headless_server();
        server.foreground_client_id = None;
        server.app.state.toast_config.delivery = crate::config::ToastDelivery::System;

        let (respond_to, response_rx) = std::sync::mpsc::channel();
        let changed = server.handle_api_request_with_shutdown_check(api::ApiRequestMessage {
            request: api::schema::Request {
                id: "notify".into(),
                method: api::schema::Method::NotificationShow(
                    api::schema::NotificationShowParams {
                        title: "build failed".into(),
                        body: None,
                        position: None,
                        sound: api::schema::NotificationShowSound::Request,
                    },
                ),
            },
            respond_to,
            response_written: None,
        });

        assert!(changed);
        let response = response_rx
            .recv_timeout(Duration::from_millis(100))
            .unwrap();
        let parsed: api::schema::SuccessResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(
            parsed.result,
            api::schema::ResponseResult::NotificationShow {
                shown: false,
                reason: api::schema::NotificationShowReason::NoForegroundClient,
            }
        );
    }

    #[test]
    fn notification_show_api_axis_toast_expires_headless() {
        let mut server = test_headless_server();
        server.app.state.toast_config.delivery = crate::config::ToastDelivery::Axis;

        let (respond_to, response_rx) = std::sync::mpsc::channel();
        assert!(
            server.handle_api_request_with_shutdown_check(api::ApiRequestMessage {
                request: api::schema::Request {
                    id: "notify".into(),
                    method: api::schema::Method::NotificationShow(
                        api::schema::NotificationShowParams {
                            title: "build failed".into(),
                            body: None,
                            position: None,
                            sound: api::schema::NotificationShowSound::None,
                        },
                    ),
                },
                respond_to,
                response_written: None,
            })
        );

        let response = response_rx
            .recv_timeout(Duration::from_millis(100))
            .unwrap();
        let parsed: api::schema::SuccessResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(
            parsed.result,
            api::schema::ResponseResult::NotificationShow {
                shown: true,
                reason: api::schema::NotificationShowReason::Shown,
            }
        );
        let deadline = server.app.toast_deadline.expect("api toast deadline");
        assert!(server.handle_scheduled_tasks_headless(deadline, false));
        assert!(server.app.state.toast.is_none());
        assert!(server.app.toast_deadline.is_none());
    }

    #[test]
    fn notification_show_api_forwards_sound_for_axis_delivery() {
        let mut server = test_headless_server();
        let (client_tx, client_control_rx, _client_rx) = test_client_writer();

        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::SemanticFrame,
                Some(client_tx),
            ),
        );
        server.foreground_client_id = Some(1);
        server.app.state.toast_config.delivery = crate::config::ToastDelivery::Axis;

        let (respond_to, response_rx) = std::sync::mpsc::channel();
        assert!(
            server.handle_api_request_with_shutdown_check(api::ApiRequestMessage {
                request: api::schema::Request {
                    id: "notify".into(),
                    method: api::schema::Method::NotificationShow(
                        api::schema::NotificationShowParams {
                            title: "build failed".into(),
                            body: None,
                            position: None,
                            sound: api::schema::NotificationShowSound::Done,
                        },
                    ),
                },
                respond_to,
                response_written: None,
            })
        );

        let response = response_rx
            .recv_timeout(Duration::from_millis(100))
            .unwrap();
        let parsed: api::schema::SuccessResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(
            parsed.result,
            api::schema::ResponseResult::NotificationShow {
                shown: true,
                reason: api::schema::NotificationShowReason::Shown,
            }
        );
        match read_server_message(
            client_control_rx
                .recv_timeout(Duration::from_millis(100))
                .expect("api sound message"),
        ) {
            ServerOutput::Notify {
                kind,
                message,
                body,
            } => {
                assert_eq!(kind, protocol::NotifyKind::Sound);
                assert_eq!(message, "agent done");
                assert!(body.is_none());
            }
            other => panic!("expected api sound, got {other:?}"),
        }
    }

    #[test]
    fn delayed_background_notification_has_no_foreground_fallback() {
        let mut server = test_headless_server();
        let background = crate::workspace::Workspace::test_new("background");
        let pane_id = background.tabs[0].root_pane;
        let foreground = crate::workspace::Workspace::test_new("foreground");
        server.app.state.workspaces = vec![background, foreground];
        server.app.state.ensure_test_terminals();
        server.app.state.active = Some(1);
        server.app.state.selected = 1;
        server.app.state.mode = crate::app::Mode::Terminal;
        server.app.state.toast_config.delivery = crate::config::ToastDelivery::System;
        server.app.state.toast_config.delay_seconds = 1;

        let (client_tx, client_control_rx, _client_rx) = test_client_writer();
        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::SemanticFrame,
                Some(client_tx),
            ),
        );
        server.foreground_client_id = Some(1);
        server.sync_foreground_client_state();

        let changed = server.handle_internal_event_with_forwarding(AppEvent::StateChanged {
            pane_id,
            agent: Some(crate::detect::Agent::Pi),
            state: crate::detect::AgentState::Blocked,
            visible_blocker: false,
            visible_working: false,
            process_exited: false,
            observed_at: Instant::now(),
        });

        assert!(changed);
        assert!(server.app.state.toast.is_none());
        assert!(
            client_control_rx
                .recv_timeout(Duration::from_millis(50))
                .is_err(),
            "delayed transition should not notify immediately"
        );

        let deadline = server
            .app
            .state
            .next_pending_agent_notification_deadline()
            .expect("pending notification deadline");
        assert!(server.handle_scheduled_tasks_headless(deadline, false));

        assert!(client_control_rx
            .recv_timeout(Duration::from_millis(50))
            .is_err());
        assert!(server.app.state.pending_agent_notifications.is_empty());
    }

    #[test]
    fn delayed_unfocused_agent_notification_has_no_owner_fallback() {
        let mut server = test_headless_server();
        let workspace = crate::workspace::Workspace::test_new("active");
        let pane_id = workspace.tabs[0].root_pane;
        server.app.state.workspaces = vec![workspace];
        server.app.state.ensure_test_terminals();
        server.app.state.active = Some(0);
        server.app.state.selected = 0;
        server.app.state.mode = crate::app::Mode::Terminal;
        server.app.state.toast_config.delivery = crate::config::ToastDelivery::System;
        server.app.state.toast_config.delay_seconds = 1;

        let (client_tx, client_control_rx, _client_rx) = test_client_writer();
        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                Some(false),
                1,
                RenderEncoding::SemanticFrame,
                Some(client_tx),
            ),
        );
        server.foreground_client_id = Some(1);
        server.sync_foreground_client_state();

        assert!(
            server.handle_internal_event_with_forwarding(AppEvent::StateChanged {
                pane_id,
                agent: Some(crate::detect::Agent::Pi),
                state: crate::detect::AgentState::Blocked,
                visible_blocker: false,
                visible_working: false,
                process_exited: false,
                observed_at: Instant::now(),
            })
        );
        assert!(server.app.state.toast.is_none());
        assert!(
            client_control_rx
                .recv_timeout(Duration::from_millis(50))
                .is_err(),
            "delayed transition should not notify immediately"
        );

        let deadline = server
            .app
            .state
            .next_pending_agent_notification_deadline()
            .expect("pending notification deadline");
        assert!(server.handle_scheduled_tasks_headless(deadline, false));

        assert!(client_control_rx
            .recv_timeout(Duration::from_millis(50))
            .is_err());
    }

    #[test]
    fn stale_api_agent_report_does_not_forward_done_sound() {
        let mut server = test_headless_server();
        let background = crate::workspace::Workspace::test_new("background");
        let pane_id = background.tabs[0].root_pane;
        let public_pane_id = format!("{}:p1", background.id);
        let foreground = crate::workspace::Workspace::test_new("foreground");
        server.app.state.workspaces = vec![background, foreground];
        server.app.state.ensure_test_terminals();
        let terminal_id = server.app.state.workspaces[0]
            .pane_state(pane_id)
            .unwrap()
            .attached_terminal_id
            .clone();
        server
            .app
            .state
            .terminals
            .get_mut(&terminal_id)
            .unwrap()
            .set_hook_authority(
                "axis:pi".into(),
                "pi".into(),
                crate::detect::AgentState::Working,
                None,
                Some(20),
            );
        server.app.state.active = Some(1);
        server.app.state.selected = 1;
        server.app.state.mode = crate::app::Mode::Terminal;

        let (client_tx, client_control_rx, _client_rx) = test_client_writer();
        server.clients.insert(
            1,
            ClientConnection::new(
                (80, 24),
                crate::kitty_graphics::HostCellSize::default(),
                crate::terminal_theme::TerminalTheme::default(),
                None,
                1,
                RenderEncoding::SemanticFrame,
                Some(client_tx),
            ),
        );
        server.foreground_client_id = Some(1);
        server.sync_foreground_client_state();

        let (respond_to, response_rx) = std::sync::mpsc::channel();
        let changed = server.handle_api_request_with_shutdown_check(api::ApiRequestMessage {
            request: api::schema::Request {
                id: "stale".into(),
                method: api::schema::Method::PaneReportAgent(api::schema::PaneReportAgentParams {
                    pane_id: public_pane_id,
                    source: "axis:pi".into(),
                    agent: "pi".into(),
                    state: api::schema::PaneAgentState::Idle,
                    message: None,
                    custom_status: None,
                    seq: Some(19),
                    agent_session_id: None,
                    agent_session_path: None,
                }),
            },
            respond_to,
            response_written: None,
        });

        assert!(changed);
        assert!(response_rx.recv_timeout(Duration::from_millis(100)).is_ok());
        assert_eq!(
            server.app.state.terminals.get(&terminal_id).unwrap().state,
            crate::detect::AgentState::Working
        );
        assert!(
            client_control_rx
                .recv_timeout(Duration::from_millis(50))
                .is_err(),
            "stale idle report must not forward a done sound"
        );
    }

    /// Verify that no direct calls to `self.app.handle_internal_event`
    /// (or its `handle_internal_event_with_prefix_sync` wrapper) exist
    /// outside of `handle_internal_event_with_forwarding` in this
    /// module. This ensures the forwarding bypass cannot be reintroduced.
    ///
    /// The search pattern looks for `handle_internal_event` calls that
    /// are NOT inside the `handle_internal_event_with_forwarding` method.
    #[test]
    fn no_handle_internal_event_bypass_in_module() {
        let source = include_str!("headless.rs");

        // Find all lines containing handle_internal_event
        let mut bypass_lines: Vec<String> = Vec::new();
        let mut inside_forwarding_method = false;
        let mut forwarding_method_brace_depth = 0u32;

        for (i, line) in source.lines().enumerate() {
            let line_num = i + 1;

            // Track when we're inside handle_internal_event_with_forwarding
            if line.contains("fn handle_internal_event_with_forwarding") {
                inside_forwarding_method = true;
                forwarding_method_brace_depth = 0;
            }

            if inside_forwarding_method {
                // Count braces to track when we exit the method
                for ch in line.chars() {
                    match ch {
                        '{' => forwarding_method_brace_depth += 1,
                        '}' => {
                            forwarding_method_brace_depth =
                                forwarding_method_brace_depth.saturating_sub(1);
                            if forwarding_method_brace_depth == 0 {
                                inside_forwarding_method = false;
                            }
                        }
                        _ => {}
                    }
                }
            } else if (line.contains("self.app.handle_internal_event(")
                || line.contains("self.app.handle_internal_event_with_prefix_sync("))
                && !line.trim().starts_with("///")
                && !line.contains("contains(")
            {
                // Direct call to handle_internal_event outside the forwarding method
                bypass_lines.push(format!("line {}: {}", line_num, line.trim()));
            }
        }

        assert!(
            bypass_lines.is_empty(),
            "Found direct calls to self.app.handle_internal_event outside \
             handle_internal_event_with_forwarding (bypass risk):\n  {}",
            bypass_lines.join("\n  ")
        );
    }

    #[cfg(unix)]
    #[test]
    fn live_handoff_only_reconnects_app_clients() {
        assert_eq!(
            HeadlessServer::handoff_disposition(&ClientConnectionMode::App),
            crate::protocol::ShutdownDisposition::LiveHandoff
        );
        for mode in [
            ClientConnectionMode::TerminalAttach {
                terminal_id: "one".into(),
            },
            ClientConnectionMode::TerminalObserve {
                terminal_id: "two".into(),
            },
        ] {
            assert_eq!(
                HeadlessServer::handoff_disposition(&mode),
                crate::protocol::ShutdownDisposition::Terminal
            );
        }
    }
}
