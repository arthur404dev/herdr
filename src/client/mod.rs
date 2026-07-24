//! Thin client mode — connects to the server's client socket.
//!
//! The client:
//! - Connects to `axis-client.sock`, sends Hello with terminal size and protocol version
//! - Sets up the real terminal (raw mode, mouse capture, keyboard enhancements)
//! - Receives Frame messages and blits them to the terminal (diff against last frame)
//! - Reads stdin events (keystrokes, mouse, paste) and sends them as ClientMessage::Input
//! - Detects terminal resize and sends ClientMessage::Resize
//! - Restores terminal on exit (normal or error)
//! - Handles ServerShutdown gracefully (clean exit, informative message to stderr)
//! - Handles server unreachable (clear error screen, not blank/hang)
//! - Forwards OSC 52 clipboard writes from server to its own stdout
//! - Displays sound/toast notifications forwarded from server

mod input;

use std::collections::HashSet;
use std::io::{self, BufRead, Read as _, Write as _};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use base64::Engine;
use crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, DisableMouseCapture, EnableBracketedPaste,
    EnableFocusChange, EnableMouseCapture,
};
#[cfg(unix)]
use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers, MouseEventKind};
#[cfg(not(windows))]
use crossterm::event::{PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags};
use crossterm::execute;
use interprocess::local_socket::traits::Stream as _;
use interprocess::TryClone as _;
use tracing::{debug, info, warn};

use crate::ipc::LocalStream;
use crate::protocol::render_ansi;
#[cfg(unix)]
use crate::protocol::MAX_CLIPBOARD_IMAGE_PAYLOAD;
use crate::protocol::{
    self, AttachScrollDirection, AttachScrollSource, ClientControlPlaneOperation,
    ClientKeybindings, ClientLaunchMode, ClientMessage, NotifyKind, RenderEncoding, ServerMessage,
    MAX_FRAME_SIZE, MAX_GRAPHICS_FRAME_SIZE, PROTOCOL_VERSION,
};
use crate::server::socket_paths::client_socket_path;

static RECEIVED_KITTY_GRAPHICS_IDS: OnceLock<Mutex<HashSet<u32>>> = OnceLock::new();
const CLIENT_HANDOFF_REEXEC_ENV_VAR: &str = "AXIS_CLIENT_HANDOFF_REEXEC";

/// Invocation facts captured before an updater can atomically replace the binary.
pub struct ClientLaunchContext {
    executable: std::path::PathBuf,
    args: Vec<std::ffi::OsString>,
    reexec_attempted: bool,
}

impl ClientLaunchContext {
    pub fn capture() -> io::Result<Self> {
        Ok(Self {
            executable: std::env::current_exe()?,
            args: std::env::args_os().collect(),
            reexec_attempted: std::env::var_os(CLIENT_HANDOFF_REEXEC_ENV_VAR).is_some(),
        })
    }
}

fn should_reexec_after_handoff(error: &ClientError, launch: &ClientLaunchContext) -> bool {
    matches!(
        error,
        ClientError::LiveHandoffReexec(_) | ClientError::LiveHandoffProtocolMismatch(_)
    ) && !launch.reexec_attempted
}

// ---------------------------------------------------------------------------
// Client state
// ---------------------------------------------------------------------------

struct ClientLoopConfig {
    sound_config: crate::config::SoundConfig,
    mouse_scroll_lines: usize,
    redraw_on_focus_gained: bool,
    host_cursor: crate::config::HostCursorModeConfig,
    kitty_graphics_enabled: bool,
    mouse_capture_active: bool,
    #[cfg(unix)]
    remote_image_paste_key: Option<(crossterm::event::KeyCode, crossterm::event::KeyModifiers)>,
}

/// State tracking for the thin client.
struct ClientState {
    /// Stateful semantic-frame encoder used when the server sends FrameData.
    blit_encoder: render_ansi::BlitEncoder,
    /// Whether host mouse capture is currently active.
    mouse_capture_active: bool,
    /// The terminal size we reported to the server in our last Hello/Resize.
    reported_size: (u16, u16),
    /// Client-local sound playback config, refreshed on server request.
    sound_config: crate::config::SoundConfig,
    /// Whether this client may write Kitty graphics bytes to its host terminal.
    kitty_graphics_enabled: bool,
    /// Direct attach prefix escape state. None for full-app clients.
    attach_escape: Option<AttachEscapeState>,
    /// Rows scrolled for one direct-attach wheel notch.
    #[cfg(unix)]
    mouse_scroll_lines: usize,
    /// Local-client shortcut that sends a clipboard image to a remote Axis session.
    #[cfg(unix)]
    remote_image_paste_key: Option<(crossterm::event::KeyCode, crossterm::event::KeyModifiers)>,
    /// Whether outer focus gain should force a full host-terminal redraw.
    redraw_on_focus_gained: bool,
    /// Whether this client draws the cursor into frame cells instead of using the host cursor.
    draw_host_cursor: bool,
}

#[derive(Debug, Default)]
#[cfg(windows)]
struct AttachEscapeState;

#[derive(Debug, Default)]
#[cfg(unix)]
struct AttachEscapeState {
    pending_prefix: bool,
}

#[derive(Debug)]
#[cfg(unix)]
enum AttachInputAction {
    Forward(Vec<u8>),
    Scroll {
        source: AttachScrollSource,
        direction: AttachScrollDirection,
        lines: u16,
        column: Option<u16>,
        row: Option<u16>,
        modifiers: u8,
    },
    Detach,
    None,
}

impl AttachEscapeState {
    #[cfg(unix)]
    fn filter_input(
        &mut self,
        data: Vec<u8>,
        viewport_rows: u16,
        mouse_scroll_lines: usize,
    ) -> AttachInputAction {
        const PREFIX: u8 = 0x02; // Ctrl+B

        let mut output = Vec::with_capacity(data.len());
        for byte in data {
            if self.pending_prefix {
                self.pending_prefix = false;
                match byte {
                    b'q' => return AttachInputAction::Detach,
                    PREFIX => output.push(PREFIX),
                    other => {
                        output.push(PREFIX);
                        output.push(other);
                    }
                }
                continue;
            }

            if byte == PREFIX {
                self.pending_prefix = true;
            } else {
                output.push(byte);
            }
        }

        if output.is_empty() {
            AttachInputAction::None
        } else if let Some(action) =
            attach_scroll_action(&output, viewport_rows, mouse_scroll_lines)
        {
            action
        } else {
            AttachInputAction::Forward(output)
        }
    }
}

#[cfg(unix)]
fn attach_scroll_action(
    data: &[u8],
    viewport_rows: u16,
    mouse_scroll_lines: usize,
) -> Option<AttachInputAction> {
    let mut events = crate::raw_input::parse_raw_input_bytes_sync(data);
    if events.len() != 1 {
        return None;
    }

    match events.pop()? {
        crate::raw_input::RawInputEvent::Mouse(mouse) => {
            let direction = match mouse.kind {
                MouseEventKind::ScrollUp => AttachScrollDirection::Up,
                MouseEventKind::ScrollDown => AttachScrollDirection::Down,
                _ => return Some(AttachInputAction::None),
            };
            Some(AttachInputAction::Scroll {
                source: AttachScrollSource::Wheel,
                direction,
                lines: mouse_scroll_lines.max(1).min(u16::MAX as usize) as u16,
                column: Some(mouse.column),
                row: Some(mouse.row),
                modifiers: mouse.modifiers.bits(),
            })
        }
        crate::raw_input::RawInputEvent::Key(key)
            if key.modifiers.is_empty()
                && matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) =>
        {
            let direction = match key.code {
                KeyCode::PageUp => AttachScrollDirection::Up,
                KeyCode::PageDown => AttachScrollDirection::Down,
                _ => return None,
            };
            Some(AttachInputAction::Scroll {
                source: AttachScrollSource::PageKey {
                    input: data.to_vec(),
                },
                direction,
                lines: viewport_rows.saturating_sub(1).max(1),
                column: None,
                row: None,
                modifiers: KeyModifiers::empty().bits(),
            })
        }
        crate::raw_input::RawInputEvent::Key(key)
            if key.modifiers.is_empty()
                && key.kind == KeyEventKind::Release
                && matches!(key.code, KeyCode::PageUp | KeyCode::PageDown) =>
        {
            Some(AttachInputAction::None)
        }
        _ => None,
    }
}

impl ClientState {
    fn request_full_redraw(&mut self) {
        self.blit_encoder = render_ansi::BlitEncoder::new();
    }
}

// ---------------------------------------------------------------------------
// Error types
// ---------------------------------------------------------------------------

/// Errors that can occur during client operation.
#[derive(Debug)]
pub enum ClientError {
    /// Could not connect to the server's client socket.
    ConnectionFailed(io::Error),
    /// Server rejected our handshake.
    HandshakeRejected { version: u32, error: String },
    /// Server shut down.
    ServerShutdown { reason: Option<String> },
    /// A bounded live-handoff reconnect did not succeed.
    LiveHandoffFailed(String),
    /// A live handoff requires restarting from the captured installed executable.
    LiveHandoffReexec(String),
    /// A typed live-handoff reconnect reached a server with an incompatible wire protocol.
    LiveHandoffProtocolMismatch(String),
    /// Lost connection to the server.
    ConnectionLost(io::Error),
    /// Protocol error (framing, deserialization).
    Protocol(protocol::FramingError),
}

impl std::fmt::Display for ClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClientError::ConnectionFailed(err) => {
                write!(f, "failed to connect to server: {err}")?;
                let path = client_socket_path();
                write!(f, "\nIs axis server running? Start it with `axis server`.")?;
                write!(f, "\nSocket path: {}", path.display())
            }
            ClientError::HandshakeRejected { version, error } => {
                write!(f, "server rejected handshake (version {version}): {error}")
            }
            ClientError::ServerShutdown { reason } => {
                match reason.as_deref() {
                    Some("detached") => {
                        if let Ok(reattach_command) =
                            std::env::var(crate::remote::REATTACH_COMMAND_ENV_VAR)
                        {
                            write!(f, "detached from remote server")?;
                            write!(f, "\nRun `{reattach_command}` to reattach")?;
                        } else {
                            write!(f, "detached from server")?;
                            write!(
                                f,
                                "\nRun `{}` to reattach",
                                crate::session::local_attach_command()
                            )?;
                        }
                    }
                    _ => {
                        write!(f, "server shut down")?;
                        if let Some(reason) = reason {
                            write!(f, ": {reason}")?;
                        }
                    }
                }
                Ok(())
            }
            ClientError::LiveHandoffFailed(error) => {
                write!(f, "live server handoff reconnect failed: {error}")?;
                if let Ok(command) = std::env::var(crate::remote::REATTACH_COMMAND_ENV_VAR) {
                    write!(f, "\nRun `{command}` to reattach")
                } else {
                    write!(
                        f,
                        "\nRun `{}` to reattach",
                        crate::session::local_attach_command()
                    )
                }
            }
            ClientError::LiveHandoffReexec(reason) => {
                write!(f, "live server handoff requires a client restart: {reason}")
            }
            ClientError::LiveHandoffProtocolMismatch(error) => write!(
                f,
                "live server handoff reached an incompatible protocol: {error}"
            ),
            ClientError::ConnectionLost(err) => {
                if let Ok(reattach_command) = std::env::var(crate::remote::REATTACH_COMMAND_ENV_VAR)
                {
                    write!(f, "lost connection to remote Axis: {err}")?;
                    write!(f, "\nIf the remote server survived the SSH or network drop, its panes may still be running.")?;
                    write!(f, "\nRun `{reattach_command}` to reattach")
                } else {
                    write!(f, "lost connection to server: {err}")
                }
            }
            ClientError::Protocol(err) => {
                write!(f, "protocol error: {err}")
            }
        }
    }
}

impl std::error::Error for ClientError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ClientError::ConnectionFailed(err) => Some(err),
            ClientError::ConnectionLost(err) => Some(err),
            ClientError::Protocol(err) => Some(err),
            _ => None,
        }
    }
}

impl From<protocol::FramingError> for ClientError {
    fn from(err: protocol::FramingError) -> Self {
        match err {
            protocol::FramingError::UnexpectedEof => ClientError::ConnectionLost(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "server closed connection",
            )),
            protocol::FramingError::Io(err) => ClientError::ConnectionLost(err),
            err => ClientError::Protocol(err),
        }
    }
}

// ---------------------------------------------------------------------------
// Terminal setup / restore
// ---------------------------------------------------------------------------

/// Sets up the terminal for client mode (raw mode, optional mouse, keyboard enhancements).
///
/// Returns a guard that restores the terminal when dropped.
fn setup_terminal(mouse_capture: bool) -> io::Result<TerminalGuard> {
    setup_terminal_with_capabilities(true, mouse_capture)
}

/// Sets up a direct attach terminal.
///
/// Direct attach forwards stdin to the attached PTY. It enables mouse capture
/// so wheel events can drive the attached viewport or be forwarded to child
/// programs that requested mouse input.
fn setup_direct_attach_terminal() -> io::Result<TerminalGuard> {
    setup_terminal_with_capabilities(false, true)
}

fn setup_terminal_with_capabilities(
    enable_client_protocols: bool,
    mouse_capture: bool,
) -> io::Result<TerminalGuard> {
    ratatui::init();
    crate::terminal_modes::clear_host_mouse_reporting(&mut io::stdout())?;
    let host_color_scheme_reports =
        should_enable_host_color_scheme_reports(enable_client_protocols);

    if enable_client_protocols {
        if mouse_capture {
            set_mouse_capture(true)?;
        } else {
            set_mouse_capture(false)?;
        }
        execute!(io::stdout(), EnableBracketedPaste, EnableFocusChange)?;
        if host_color_scheme_reports {
            write_host_color_scheme_report_mode(&mut io::stdout(), true)?;
        }
        push_keyboard_enhancement_flags()?;
    } else {
        if should_query_host_terminal_theme() {
            write_host_color_scheme_report_mode(&mut io::stdout(), false)?;
        }
        if mouse_capture {
            set_mouse_capture(true)?;
        } else {
            set_mouse_capture(false)?;
        }
    }

    #[cfg(windows)]
    let windows_virtual_terminal_input =
        if enable_client_protocols && windows_vti_input_backend_enabled() {
            enable_windows_virtual_terminal_input()
        } else {
            WindowsVirtualTerminalInputSetup::default()
        };

    #[cfg(windows)]
    if enable_client_protocols
        && windows_vti_input_backend_enabled()
        && windows_virtual_terminal_input.active
        && windows_win32_input_mode_enabled()
    {
        if let Err(err) = enable_windows_win32_input_mode(&mut io::stdout()) {
            if let Some(mode) = windows_virtual_terminal_input.restore_mode {
                restore_windows_input_mode_value(mode);
            }
            return Err(err);
        }
    }

    let modify_other_keys_mode = enable_client_protocols
        .then(crate::input::host_modify_other_keys_mode)
        .flatten();
    if let Some(mode) = modify_other_keys_mode {
        io::stdout().write_all(mode.set_sequence())?;
        io::stdout().flush()?;
    }

    Ok(TerminalGuard {
        reset_modify_other_keys: modify_other_keys_mode.is_some(),
        reset_host_color_scheme_reports: host_color_scheme_reports,
        #[cfg(windows)]
        restore_windows_input_mode: windows_virtual_terminal_input.restore_mode,
    })
}

fn should_enable_host_color_scheme_reports(enable_client_protocols: bool) -> bool {
    enable_client_protocols && should_query_host_terminal_theme()
}

/// Guard that restores the terminal when dropped.
struct TerminalGuard {
    reset_modify_other_keys: bool,
    reset_host_color_scheme_reports: bool,
    #[cfg(windows)]
    restore_windows_input_mode: Option<u32>,
}

fn write_host_color_scheme_report_mode(
    writer: &mut impl io::Write,
    enabled: bool,
) -> io::Result<()> {
    let sequence = if enabled {
        crate::terminal_theme::HOST_COLOR_SCHEME_REPORT_ENABLE_SEQUENCE
    } else {
        crate::terminal_theme::HOST_COLOR_SCHEME_REPORT_DISABLE_SEQUENCE
    };
    writer.write_all(sequence.as_bytes())?;
    writer.flush()
}

fn write_terminal_restore_postlude(
    writer: &mut impl io::Write,
    reset_host_color_scheme_reports: bool,
) -> io::Result<()> {
    if reset_host_color_scheme_reports {
        writer.write_all(
            crate::terminal_theme::HOST_COLOR_SCHEME_REPORT_DISABLE_SEQUENCE.as_bytes(),
        )?;
    }
    // Restore a visible cursor and reset DECSCUSR back to the terminal default.
    writer.write_all(b"\x1b[?25h\x1b[0 q")?;
    writer.flush()
}

fn should_draw_host_cursor(mode: crate::config::HostCursorModeConfig) -> bool {
    match mode {
        crate::config::HostCursorModeConfig::Auto => {
            crate::platform::should_draw_host_cursor_by_default()
        }
        crate::config::HostCursorModeConfig::Native => false,
        crate::config::HostCursorModeConfig::Drawn => true,
    }
}

#[cfg(windows)]
#[derive(Default)]
struct WindowsVirtualTerminalInputSetup {
    active: bool,
    restore_mode: Option<u32>,
}

#[cfg(windows)]
fn enable_windows_virtual_terminal_input() -> WindowsVirtualTerminalInputSetup {
    use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Console::{
        GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_VIRTUAL_TERMINAL_INPUT,
        STD_INPUT_HANDLE,
    };

    let handle: HANDLE = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        tracing::warn!("failed to get Windows console input handle for VT input");
        return WindowsVirtualTerminalInputSetup::default();
    }

    let mut mode = 0;
    if unsafe { GetConsoleMode(handle, &mut mode) } == 0 {
        tracing::warn!("failed to read Windows console input mode for VT input");
        return WindowsVirtualTerminalInputSetup::default();
    }

    let desired = windows_virtual_terminal_input_mode(mode);
    if desired == mode {
        return WindowsVirtualTerminalInputSetup {
            active: true,
            restore_mode: None,
        };
    }

    if unsafe { SetConsoleMode(handle, desired) } == 0 {
        tracing::warn!("failed to enable Windows virtual terminal input");
        return WindowsVirtualTerminalInputSetup::default();
    }

    let mut applied = 0;
    if unsafe { GetConsoleMode(handle, &mut applied) } == 0 {
        tracing::warn!("failed to verify Windows virtual terminal input mode");
        let _ = unsafe { SetConsoleMode(handle, mode) };
        return WindowsVirtualTerminalInputSetup::default();
    }
    if applied & ENABLE_VIRTUAL_TERMINAL_INPUT == 0 {
        tracing::warn!("Windows virtual terminal input bit did not stick");
        let _ = unsafe { SetConsoleMode(handle, mode) };
        return WindowsVirtualTerminalInputSetup::default();
    }

    WindowsVirtualTerminalInputSetup {
        active: true,
        restore_mode: Some(mode),
    }
}

#[cfg(windows)]
fn windows_vti_input_backend_enabled() -> bool {
    std::env::var("AXIS_WINDOWS_INPUT_BACKEND")
        .map(|backend| !backend.eq_ignore_ascii_case("crossterm"))
        .unwrap_or(true)
}

#[cfg(any(windows, test))]
fn windows_virtual_terminal_input_mode(mode: u32) -> u32 {
    mode | 0x0200
}

#[cfg(windows)]
fn restore_windows_input_mode_value(mode: u32) {
    use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Console::{GetStdHandle, SetConsoleMode, STD_INPUT_HANDLE};

    let handle: HANDLE = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return;
    }
    if unsafe { SetConsoleMode(handle, mode) } == 0 {
        tracing::warn!("failed to restore Windows console input mode");
    }
}

fn set_mouse_capture(enabled: bool) -> io::Result<()> {
    crate::terminal_modes::clear_host_mouse_reporting(&mut io::stdout())?;
    if enabled {
        execute!(io::stdout(), EnableMouseCapture)
    } else {
        match execute!(io::stdout(), DisableMouseCapture) {
            Ok(()) => Ok(()),
            #[cfg(windows)]
            Err(err) if err.to_string() == "Initial console modes not set" => Ok(()),
            Err(err) => Err(err),
        }
    }
}

fn restore_terminal_state(
    reset_modify_other_keys: bool,
    reset_host_color_scheme_reports: bool,
    #[cfg(windows)] restore_windows_input_mode: Option<u32>,
) {
    let _ = clear_received_kitty_graphics(&mut io::stdout());

    // Reset modifyOtherKeys if we enabled it.
    if reset_modify_other_keys {
        let _ = io::stdout().write_all(b"\x1b[>4;0m");
        let _ = io::stdout().flush();
    }

    let _ = pop_keyboard_enhancement_flags();

    let _ = execute!(
        io::stdout(),
        DisableFocusChange,
        DisableBracketedPaste,
        DisableMouseCapture
    );
    let _ = crate::terminal_modes::clear_host_mouse_reporting(&mut io::stdout());
    #[cfg(windows)]
    if let Some(mode) = restore_windows_input_mode {
        restore_windows_input_mode_value(mode);
    }

    ratatui::restore();
    let _ = write_terminal_restore_postlude(&mut io::stdout(), reset_host_color_scheme_reports);

    #[cfg(windows)]
    if windows_vti_input_backend_enabled() && windows_win32_input_mode_enabled() {
        let _ = disable_windows_win32_input_mode(&mut io::stdout());
    }
}

#[cfg(not(windows))]
fn push_keyboard_enhancement_flags() -> io::Result<()> {
    execute!(
        io::stdout(),
        PushKeyboardEnhancementFlags(crate::input::ime_compatible_keyboard_enhancement_flags())
    )
}

#[cfg(windows)]
fn push_keyboard_enhancement_flags() -> io::Result<()> {
    Ok(())
}

#[cfg(not(windows))]
fn pop_keyboard_enhancement_flags() -> io::Result<()> {
    execute!(io::stdout(), PopKeyboardEnhancementFlags)
}

#[cfg(windows)]
fn pop_keyboard_enhancement_flags() -> io::Result<()> {
    Ok(())
}

#[cfg(windows)]
fn windows_win32_input_mode_enabled() -> bool {
    std::env::var("AXIS_WINDOWS_INPUT_PROBE")
        .map(|probe| probe.eq_ignore_ascii_case("win32"))
        .unwrap_or(true)
}

#[cfg(windows)]
fn enable_windows_win32_input_mode(writer: &mut impl std::io::Write) -> io::Result<()> {
    writer.write_all(b"\x1b[?9001h")?;
    writer.flush()
}

#[cfg(windows)]
fn disable_windows_win32_input_mode(writer: &mut impl std::io::Write) -> io::Result<()> {
    writer.write_all(b"\x1b[?9001l")?;
    writer.flush()
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal_state(
            self.reset_modify_other_keys,
            self.reset_host_color_scheme_reports,
            #[cfg(windows)]
            self.restore_windows_input_mode,
        );
    }
}

// ---------------------------------------------------------------------------
// Handshake
// ---------------------------------------------------------------------------

fn requested_render_encoding() -> RenderEncoding {
    match std::env::var("AXIS_RENDER_ENCODING").ok().as_deref() {
        Some("terminal-ansi" | "terminal_ansi" | "ansi") => RenderEncoding::TerminalAnsi,
        _ => RenderEncoding::SemanticFrame,
    }
}

#[cfg(unix)]
fn is_remote_client_process() -> bool {
    std::env::var(crate::remote::REMOTE_KEYBINDINGS_ENV_VAR).is_ok()
}

/// Time to wait for the server's Welcome reply during the handshake.
///
/// A local client talks to an already-connected server, so 5s is plenty. The
/// remote bridge client (`axis --remote`) sits behind a fresh per-attach ssh
/// connection whose cold-connect (TCP + key exchange + auth) happens inside this
/// window; on a high-latency link that easily exceeds 5s, so it gets a far
/// larger budget. See issue #753.
const LOCAL_HANDSHAKE_READ_TIMEOUT: Duration = Duration::from_secs(5);
#[cfg(unix)]
const REMOTE_HANDSHAKE_READ_TIMEOUT: Duration = Duration::from_secs(60);
const EVENT_LOOP_WRITE_TIMEOUT: Duration = Duration::from_secs(1);

fn handshake_read_timeout() -> Duration {
    #[cfg(unix)]
    if is_remote_client_process() {
        return REMOTE_HANDSHAKE_READ_TIMEOUT;
    }
    LOCAL_HANDSHAKE_READ_TIMEOUT
}

fn requested_keybindings(propagate: Option<bool>) -> ClientKeybindings {
    let use_local = propagate.unwrap_or_else(|| {
        std::env::var(crate::remote::REMOTE_KEYBINDINGS_ENV_VAR)
            .ok()
            .as_deref()
            == Some("local")
    });
    if use_local {
        crate::config::Config::load()
            .config
            .local_keybindings_profile_toml()
            .map(|keys_toml| ClientKeybindings::Local { keys_toml })
            .unwrap_or(ClientKeybindings::Server)
    } else {
        ClientKeybindings::Server
    }
}

fn requested_auto_forward_ports(config: &crate::config::Config) -> bool {
    std::env::var(crate::remote::CONNECTION_CONTEXT_ENV_VAR)
        .ok()
        .and_then(|connection| config.connections.get(&connection))
        .is_some_and(|connection| {
            matches!(
                connection,
                crate::control_plane::ConnectionConfig::Remote {
                    auto_forward_ports: true,
                    ..
                }
            )
        })
}

fn initial_launch_mode(
    direct_attach_requested: bool,
    requested_context: Option<&crate::control_plane::SessionRef>,
) -> ClientLaunchMode {
    if direct_attach_requested {
        ClientLaunchMode::TerminalAttach
    } else if requested_context.is_some() {
        ClientLaunchMode::ProvisionalReconnect
    } else {
        ClientLaunchMode::App
    }
}

fn requested_session_context() -> io::Result<Option<crate::control_plane::SessionRef>> {
    let connection = std::env::var(crate::remote::CONNECTION_CONTEXT_ENV_VAR).ok();
    let session = std::env::var(crate::remote::SESSION_CONTEXT_ENV_VAR).ok();
    let context = match (connection, session) {
        (None, None) => return Ok(None),
        (Some(connection), Some(session)) => crate::control_plane::SessionRef {
            connection,
            session,
        },
        _ => return Err(io::Error::other("incomplete Axis reconnect context")),
    };
    context
        .validate()
        .map_err(|_| io::Error::other("invalid Axis reconnect context"))?;
    Ok(Some(context))
}

fn current_reconnect_target(
    requested_context: Option<&crate::control_plane::SessionRef>,
) -> crate::control_plane::ReconnectTarget {
    crate::control_plane::ReconnectTarget::session_only(requested_context.cloned().unwrap_or_else(
        || {
            crate::control_plane::SessionRef {
                connection: "local".to_owned(),
                session: crate::session::active_name()
                    .unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.to_owned()),
            }
        },
    ))
}

fn read_server_message_with_timeout(
    stream: &mut LocalStream,
    max_frame_size: usize,
    timeout: Duration,
) -> Result<ServerMessage, protocol::FramingError> {
    #[cfg(not(windows))]
    {
        stream.set_recv_timeout(Some(timeout))?;
        let result = protocol::read_message(stream, max_frame_size);
        stream.set_recv_timeout(None)?;
        result
    }

    #[cfg(windows)]
    {
        wait_for_windows_frame(stream, max_frame_size, timeout)?;
        protocol::read_message(stream, max_frame_size)
    }
}

#[cfg(windows)]
fn wait_for_windows_frame(
    stream: &LocalStream,
    max_frame_size: usize,
    timeout: Duration,
) -> Result<(), protocol::FramingError> {
    use std::os::windows::io::{AsHandle as _, AsRawHandle as _};

    let LocalStream::NamedPipe(pipe) = stream;
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let mut prefix = [0_u8; 4];
        let mut prefix_read = 0_u32;
        let mut available = 0_u32;
        let ok = unsafe {
            windows_sys::Win32::System::Pipes::PeekNamedPipe(
                pipe.as_handle().as_raw_handle(),
                prefix.as_mut_ptr().cast(),
                prefix.len() as u32,
                &mut prefix_read,
                &mut available,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(protocol::FramingError::Io(io::Error::last_os_error()));
        }
        if prefix_read == prefix.len() as u32 {
            let claimed = u32::from_le_bytes(prefix) as usize;
            if claimed > max_frame_size {
                return Err(protocol::FramingError::Oversized {
                    claimed,
                    max: max_frame_size,
                });
            }
            if available as usize >= prefix.len() + claimed {
                return Ok(());
            }
        }
        if std::time::Instant::now() >= deadline {
            return Err(protocol::FramingError::Io(io::Error::new(
                io::ErrorKind::TimedOut,
                "client handshake read deadline expired",
            )));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Performs the client→server handshake.
///
/// Sends Hello with the terminal size and protocol version, reads the Welcome
/// response. Returns Ok(()) on success, or an error if the server rejects us.
fn do_handshake(
    stream: &mut LocalStream,
    cols: u16,
    rows: u16,
    cell_width_px: u32,
    cell_height_px: u32,
    requested_encoding: RenderEncoding,
    direct_attach_requested: bool,
    propagate_keybindings: Option<bool>,
    auto_forward_ports: bool,
) -> Result<(RenderEncoding, Option<crate::protocol::PortForwardLease>), ClientError> {
    do_handshake_with_launch_mode(
        stream,
        cols,
        rows,
        cell_width_px,
        cell_height_px,
        requested_encoding,
        if direct_attach_requested {
            ClientLaunchMode::TerminalAttach
        } else {
            ClientLaunchMode::App
        },
        propagate_keybindings,
        auto_forward_ports,
    )
}

fn do_handshake_with_launch_mode(
    stream: &mut LocalStream,
    cols: u16,
    rows: u16,
    cell_width_px: u32,
    cell_height_px: u32,
    requested_encoding: RenderEncoding,
    launch_mode: ClientLaunchMode,
    propagate_keybindings: Option<bool>,
    auto_forward_ports: bool,
) -> Result<(RenderEncoding, Option<crate::protocol::PortForwardLease>), ClientError> {
    stream
        .set_nonblocking(false)
        .map_err(ClientError::ConnectionFailed)?;

    let hello = ClientMessage::Hello {
        version: PROTOCOL_VERSION,
        cols,
        rows,
        cell_width_px,
        cell_height_px,
        requested_encoding,
        keybindings: requested_keybindings(propagate_keybindings),
        launch_mode,
        auto_forward_ports,
    };
    protocol::write_message(stream, &hello)
        .map_err(|e| ClientError::ConnectionFailed(io::Error::other(e.to_string())))?;

    // Read Welcome.
    let welcome =
        read_server_message_with_timeout(stream, MAX_FRAME_SIZE, handshake_read_timeout())?;

    match welcome {
        ServerMessage::Welcome {
            version,
            encoding,
            error,
            port_forward,
        } => {
            if let Some(error) = error {
                return Err(ClientError::HandshakeRejected { version, error });
            }
            info!(version, ?encoding, "handshake succeeded");
            Ok((encoding, port_forward))
        }
        _ => Err(ClientError::Protocol(protocol::FramingError::Io(
            io::Error::new(io::ErrorKind::InvalidData, "expected Welcome message"),
        ))),
    }
}

const MAX_RECONNECT_PRELUDE_BYTES: usize = 64 * 1024 * 1024;

fn await_reconnect_accepted(
    stream: &mut LocalStream,
    max_frame_size: usize,
) -> Result<Vec<ServerMessage>, String> {
    let mut pending = Vec::new();
    let mut pending_bytes = 0_usize;
    let deadline = std::time::Instant::now() + handshake_read_timeout();
    loop {
        let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) else {
            return Err("destination reconnect acknowledgement timed out".into());
        };
        match read_server_message_with_timeout(stream, max_frame_size, remaining) {
            Ok(ServerMessage::ReconnectAccepted { error: None }) => return Ok(pending),
            Ok(ServerMessage::ReconnectAccepted { error: Some(error) }) => return Err(error),
            Ok(ServerMessage::ServerShutdown { reason, .. }) => {
                return Err(reason.unwrap_or_else(|| "destination server shut down".into()))
            }
            // The server can publish initial state before it processes
            // ReconnectArrived. Replay it through the normal event loop once
            // the destination transport is active.
            Ok(message) => {
                if pending.len() >= 256 {
                    return Err("destination reconnect prelude exceeded 256 messages".into());
                }
                let message_bytes =
                    bincode::serde::encode_to_vec(&message, bincode::config::standard())
                        .map_err(|error| format!("failed to size reconnect prelude: {error}"))?
                        .len();
                pending_bytes = pending_bytes.saturating_add(message_bytes);
                if pending_bytes > MAX_RECONNECT_PRELUDE_BYTES {
                    return Err("destination reconnect prelude exceeded 64 MiB".into());
                }
                pending.push(message);
            }
            Err(protocol::FramingError::Io(error))
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Err("destination reconnect acknowledgement timed out".into());
            }
            Err(error) => return Err(error.to_string()),
        }
    }
}

// ---------------------------------------------------------------------------
// Client event loop
// ---------------------------------------------------------------------------

/// Internal events for the client event loop.
struct ServerReader {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl ServerReader {
    fn stop_and_join(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for ServerReader {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

fn spawn_server_reader(
    stream: &LocalStream,
    event_tx: tokio::sync::mpsc::Sender<ClientLoopEvent>,
    max_frame_size: usize,
    generation: u64,
) -> io::Result<ServerReader> {
    let read_stream = stream.try_clone()?;
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    let thread = std::thread::spawn(move || {
        info!(generation, "client server reader started");
        server_reader_thread(
            read_stream,
            event_tx,
            &thread_stop,
            max_frame_size,
            generation,
        );
        info!(generation, "client server reader exited");
    });
    Ok(ServerReader {
        stop,
        thread: Some(thread),
    })
}

#[derive(Debug, PartialEq, Eq)]
enum ReconnectFailure {
    IncompatibleProtocol(String),
    ReexecEligible(String),
    Other(String),
}

impl std::fmt::Display for ReconnectFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::IncompatibleProtocol(error)
            | Self::ReexecEligible(error)
            | Self::Other(error) => f.write_str(error),
        }
    }
}

impl From<String> for ReconnectFailure {
    fn from(error: String) -> Self {
        Self::Other(error)
    }
}

impl From<&str> for ReconnectFailure {
    fn from(error: &str) -> Self {
        Self::Other(error.to_owned())
    }
}

fn classify_reconnect_handshake_rejection(version: u32, error: String) -> ReconnectFailure {
    if version == PROTOCOL_VERSION {
        ReconnectFailure::Other(error)
    } else {
        ReconnectFailure::IncompatibleProtocol(error)
    }
}

type ReconnectPreparation = Result<
    (
        crate::connection::ClientAttachment,
        LocalStream,
        Vec<ServerMessage>,
        Option<Box<crate::remote::port_forward::PortForwardRuntime>>,
    ),
    ReconnectFailure,
>;

fn execute_control_plane_operation(
    operation: ClientControlPlaneOperation,
) -> (
    Option<crate::control_plane_read::ControlPlaneCatalog>,
    Option<crate::control_plane::SessionRef>,
    Option<String>,
) {
    if let ClientControlPlaneOperation::AddConnection {
        name,
        transport,
        target,
        propagate_keybindings,
        auto_forward_ports,
    } = operation
    {
        if let Err(error) = crate::config::create_remote_connection(
            &name,
            transport,
            &target,
            propagate_keybindings,
            auto_forward_ports,
        ) {
            return (None, None, Some(error));
        }
    } else if let ClientControlPlaneOperation::DefaultSession { connection } = operation {
        let result = crate::connection::ConnectionService::from_config(
            &crate::config::Config::load().config,
        )
        .map_err(|error| error.message)
        .and_then(|service| {
            crate::control_plane_read::ControlPlaneClient::new(service)
                .activate_connection(&connection)
        });
        return match result {
            Ok(target) => (None, Some(target), None),
            Err(error) => (None, None, Some(error)),
        };
    } else {
        let service = match crate::connection::ConnectionService::from_config(
            &crate::config::Config::load().config,
        ) {
            Ok(service) => service,
            Err(error) => return (None, None, Some(error.message)),
        };
        let mut client = crate::control_plane_read::ControlPlaneClient::new(service);
        let reconnect = match &operation {
            ClientControlPlaneOperation::CreateSession {
                connection,
                session,
                ..
            } => Some(crate::control_plane::SessionRef {
                connection: connection.clone(),
                session: session.clone(),
            }),
            ClientControlPlaneOperation::StartSession(session) => Some(session.clone()),
            _ => None,
        };
        let result = match operation {
            ClientControlPlaneOperation::Refresh => Ok(()),
            ClientControlPlaneOperation::CreateSession {
                connection,
                session,
                root,
            } => client
                .execute_session_action(
                    &crate::control_plane::SessionRef {
                        connection,
                        session: session.clone(),
                    },
                    crate::control_plane::HostRequest::SessionCreate {
                        session: session.clone(),
                        root,
                    },
                )
                .and_then(|result| {
                    crate::control_plane_read::validate_session_created(result, &session)
                }),
            ClientControlPlaneOperation::StartSession(session) => client
                .execute_session_action(
                    &session,
                    crate::control_plane::HostRequest::SessionStart {
                        session: session.session.clone(),
                    },
                )
                .and_then(|result| {
                    crate::control_plane_read::validate_session_started(result, &session.session)
                }),
            ClientControlPlaneOperation::StopSession(session) => client
                .execute_session_action(
                    &session,
                    crate::control_plane::HostRequest::SessionStop {
                        session: session.session.clone(),
                    },
                )
                .map(|_| ()),
            ClientControlPlaneOperation::ResetSession { session, reconnect } => {
                let result = client.execute_session_action(
                    &session,
                    crate::control_plane::HostRequest::SessionReset {
                        session: session.session.clone(),
                    },
                );
                if reconnect {
                    return match result {
                        Ok(_) => (None, Some(session), None),
                        Err(error) => (None, None, Some(error)),
                    };
                }
                result.map(|_| ())
            }
            ClientControlPlaneOperation::DeleteSession(session) => client
                .execute_session_action(
                    &session,
                    crate::control_plane::HostRequest::SessionDelete {
                        session: session.session.clone(),
                    },
                )
                .map(|_| ()),
            ClientControlPlaneOperation::AddConnection { .. }
            | ClientControlPlaneOperation::DefaultSession { .. } => unreachable!(),
        };
        client.refresh_sessions_only();
        let error = result.err();
        return (
            Some(client.catalog().clone()),
            error.is_none().then_some(reconnect).flatten(),
            error,
        );
    }

    let service = match crate::connection::ConnectionService::from_config(
        &crate::config::Config::load().config,
    ) {
        Ok(service) => service,
        Err(error) => return (None, None, Some(error.message)),
    };
    let mut client = crate::control_plane_read::ControlPlaneClient::new(service);
    client.refresh_sessions_only();
    (Some(client.catalog().clone()), None, None)
}

type ControlPlaneExecution = (
    Option<crate::control_plane_read::ControlPlaneCatalog>,
    Option<crate::control_plane::SessionRef>,
    Option<String>,
);

enum ControlPlaneCompletionAction {
    PrepareReconnect(crate::control_plane::SessionRef),
    Forward(ClientMessage),
}

fn control_plane_completion_action(
    self_reset_in_progress: &mut bool,
    reconnect_in_progress: &mut bool,
    reconnect: Option<crate::control_plane::SessionRef>,
    message: ClientMessage,
) -> ControlPlaneCompletionAction {
    if *self_reset_in_progress {
        if let Some(target) = reconnect {
            *reconnect_in_progress = true;
            return ControlPlaneCompletionAction::PrepareReconnect(target);
        }
        *self_reset_in_progress = false;
    }
    ControlPlaneCompletionAction::Forward(message)
}

fn spawn_control_plane_worker(
    event_tx: tokio::sync::mpsc::Sender<ClientLoopEvent>,
) -> std::sync::mpsc::SyncSender<(u64, u64, u64, u64, ClientControlPlaneOperation)> {
    spawn_control_plane_worker_with(event_tx, execute_control_plane_operation)
}

fn spawn_control_plane_worker_with(
    event_tx: tokio::sync::mpsc::Sender<ClientLoopEvent>,
    execute: impl Fn(ClientControlPlaneOperation) -> ControlPlaneExecution + Send + 'static,
) -> std::sync::mpsc::SyncSender<(u64, u64, u64, u64, ClientControlPlaneOperation)> {
    let (tx, rx) = std::sync::mpsc::sync_channel(8);
    std::thread::spawn(move || {
        while let Ok((generation, client_id, epoch, request_id, operation)) = rx.recv() {
            let (catalog, reconnect, error) = execute(operation);
            if event_tx
                .blocking_send(ClientLoopEvent::ControlPlaneCompleted {
                    generation,
                    client_id,
                    epoch,
                    request_id,
                    catalog,
                    reconnect,
                    error,
                })
                .is_err()
            {
                break;
            }
        }
    });
    tx
}

fn control_plane_result_message(
    client_id: u64,
    epoch: u64,
    request_id: u64,
    catalog: Option<crate::control_plane_read::ControlPlaneCatalog>,
    reconnect: Option<crate::control_plane::SessionRef>,
    error: Option<String>,
) -> ClientMessage {
    ClientMessage::ControlPlaneResult {
        client_id,
        epoch,
        request_id,
        catalog,
        reconnect,
        error,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReconnectAttachmentAuthority {
    ExistingOnly,
    CurrentSessionResetMayStart,
}

fn prepare_reconnect_attachment(
    target: crate::control_plane::ReconnectTarget,
    authority: ReconnectAttachmentAuthority,
    cols: u16,
    rows: u16,
    negotiated_encoding: RenderEncoding,
    max_frame_size: usize,
) -> ReconnectPreparation {
    target
        .validate()
        .map_err(|_| ReconnectFailure::Other("invalid reconnect target".to_owned()))?;
    let service =
        crate::connection::ConnectionService::from_config(&crate::config::Config::load().config)
            .map_err(|error| error.message)?;
    let propagate_keybindings = service
        .propagate_keybindings(&target.session.connection)
        .map_err(|error| error.message)?;
    let next_attachment = match authority {
        ReconnectAttachmentAuthority::ExistingOnly => {
            service.begin_existing_reconnect_attachment(&target.session)
        }
        ReconnectAttachmentAuthority::CurrentSessionResetMayStart => {
            service.begin_attachment(&target.session.connection, Some(&target.session.session))
        }
    }
    .map_err(|error| error.message)?;
    let socket = next_attachment
        .socket()
        .ok_or_else(|| "new attachment has no client socket".to_string())?;
    let mut next_stream =
        crate::ipc::connect_local_stream(socket).map_err(|error| error.to_string())?;
    let (_, port_forward_lease) = do_handshake_with_launch_mode(
        &mut next_stream,
        cols,
        rows,
        0,
        0,
        negotiated_encoding,
        ClientLaunchMode::ProvisionalReconnect,
        Some(propagate_keybindings),
        service
            .auto_forward_ports(&target.session.connection)
            .map_err(|error| error.message)?,
    )
    .map_err(|error| match error {
        ClientError::HandshakeRejected { version, error } => {
            classify_reconnect_handshake_rejection(version, error)
        }
        ClientError::ConnectionLost(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
            ReconnectFailure::ReexecEligible(error.to_string())
        }
        ClientError::Protocol(error) => ReconnectFailure::ReexecEligible(error.to_string()),
        error => ReconnectFailure::Other(error.to_string()),
    })?;
    #[cfg(not(unix))]
    let _ = port_forward_lease;
    write_to_server(
        &mut next_stream,
        &ClientMessage::ReconnectArrived { target },
    )
    .map_err(|error| error.to_string())?;
    let pending = await_reconnect_accepted(&mut next_stream, max_frame_size)?;
    #[cfg(unix)]
    let port_forward_runtime = port_forward_lease.and_then(|lease| {
        next_attachment.gateway().map(|gateway| {
            Box::new(crate::remote::port_forward::PortForwardRuntime::new(
                gateway,
                lease.capability,
            ))
        })
    });
    #[cfg(not(unix))]
    let port_forward_runtime = None;
    Ok((next_attachment, next_stream, pending, port_forward_runtime))
}

const LIVE_HANDOFF_RECONNECT_ATTEMPTS: usize = 12;

fn retry_live_handoff_reconnect<T>(
    attempts: usize,
    mut prepare: impl FnMut() -> Result<T, ReconnectFailure>,
    mut wait: impl FnMut(Duration),
) -> Result<T, ReconnectFailure> {
    let mut delay = Duration::from_millis(100);
    let mut last_error =
        ReconnectFailure::Other("live handoff reconnect was not attempted".to_owned());
    for attempt in 0..attempts {
        match prepare() {
            Ok(prepared) => return Ok(prepared),
            Err(error @ ReconnectFailure::IncompatibleProtocol(_)) => return Err(error),
            Err(error) => last_error = error,
        }
        if attempt + 1 < attempts {
            wait(delay);
            delay = (delay * 2).min(Duration::from_secs(1));
        }
    }
    Err(last_error)
}

fn prepare_live_handoff_reconnect(
    prepare: impl FnMut() -> ReconnectPreparation,
) -> ReconnectPreparation {
    #[cfg(test)]
    if let Some(prepare) = LIVE_HANDOFF_TEST_PREPARE
        .get_or_init(|| std::sync::Mutex::new(None))
        .lock()
        .expect("live handoff test hook poisoned")
        .take()
    {
        return prepare();
    }
    retry_live_handoff_reconnect(LIVE_HANDOFF_RECONNECT_ATTEMPTS, prepare, std::thread::sleep)
}

#[cfg(test)]
type LiveHandoffTestPrepare = Box<dyn FnOnce() -> ReconnectPreparation + Send>;

#[cfg(test)]
static LIVE_HANDOFF_TEST_PREPARE: std::sync::OnceLock<
    std::sync::Mutex<Option<LiveHandoffTestPrepare>>,
> = std::sync::OnceLock::new();

fn spawn_reconnect_preparation(
    event_tx: tokio::sync::mpsc::Sender<ClientLoopEvent>,
    source_generation: u64,
    client_id: u64,
    epoch: u64,
    target: crate::control_plane::ReconnectTarget,
    prepare: impl FnOnce() -> ReconnectPreparation + Send + 'static,
) {
    std::thread::spawn(move || {
        let result = prepare();
        let _ = event_tx.blocking_send(ClientLoopEvent::ReconnectPrepared {
            source_generation,
            client_id,
            epoch,
            target,
            result,
        });
    });
}

enum ClientLoopEvent {
    /// Raw input bytes from stdin.
    #[cfg(unix)]
    StdinInput(Vec<u8>),
    /// Structured input events from platforms without Unix-style stdin bytes.
    #[cfg(windows)]
    StdinEvents(Vec<crate::protocol::ClientInputEvent>),
    /// Terminal resize detected.
    Resize(u16, u16, u32, u32),
    /// Server message received.
    ServerMessage(u64, ServerMessage),
    /// Server reader thread exited (connection lost).
    ServerDisconnected(u64),
    /// Background reconnect preparation completed.
    ReconnectPrepared {
        source_generation: u64,
        client_id: u64,
        epoch: u64,
        target: crate::control_plane::ReconnectTarget,
        result: ReconnectPreparation,
    },
    /// A client-owned Sessions operation completed off the event loop.
    ControlPlaneCompleted {
        generation: u64,
        client_id: u64,
        epoch: u64,
        request_id: u64,
        catalog: Option<crate::control_plane_read::ControlPlaneCatalog>,
        reconnect: Option<crate::control_plane::SessionRef>,
        error: Option<String>,
    },
    /// Timer tick.
    Timer,
}

/// Runs the thin client: connects to the server, performs the handshake,
/// and enters the main event loop.
///
/// This is the entry point called from `main.rs` when running in client mode.
pub fn run_client(launch: ClientLaunchContext) -> io::Result<()> {
    run_client_with_mode(
        requested_render_encoding(),
        None,
        None,
        "connecting to server",
        Some(launch),
    )
}

/// Runs a direct terminal attach client.
#[cfg(unix)]
pub fn run_terminal_attach(terminal_id: String, takeover: bool) -> io::Result<()> {
    run_client_with_mode(
        RenderEncoding::TerminalAnsi,
        Some((terminal_id, takeover)),
        Some(AttachEscapeState::default()),
        "attaching to terminal",
        None,
    )
}

/// Direct terminal attach is Unix raw-byte input only until Windows gets a semantic attach path.
#[cfg(windows)]
pub fn run_terminal_attach(_terminal_id: String, _takeover: bool) -> io::Result<()> {
    debug_assert!(!crate::platform::capabilities().direct_terminal_attach);
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "direct terminal attach is not supported on Windows yet",
    ))
}

/// Runs a read-only terminal session observer and prints one JSON envelope per frame.
pub fn run_terminal_session_observe(target: String, cols: u16, rows: u16) -> io::Result<()> {
    let mut stream =
        connect_terminal_session_stream(target.clone(), cols, rows, "observing terminal session")?;
    write_to_server(&mut stream, &ClientMessage::ObserveTerminal { target })?;
    write_terminal_session_output(stream)
}

/// Runs a writable terminal session controller.
pub fn run_terminal_session_control(
    target: String,
    takeover: bool,
    cols: u16,
    rows: u16,
) -> io::Result<()> {
    let mut stream = connect_terminal_session_stream(
        target.clone(),
        cols,
        rows,
        "controlling terminal session",
    )?;
    write_to_server(
        &mut stream,
        &ClientMessage::ControlTerminal { target, takeover },
    )?;

    let mut write_stream = stream.try_clone()?;
    let _input_thread = std::thread::spawn(move || {
        let stdin = io::stdin();
        for line in stdin.lock().lines() {
            let Ok(line) = line else {
                break;
            };
            if line.trim().is_empty() {
                continue;
            }
            match terminal_control_command_from_json(&line) {
                Ok(message) => {
                    let release = matches!(message, ClientMessage::Detach);
                    if write_to_server(&mut write_stream, &message).is_err() {
                        return;
                    }
                    if release {
                        return;
                    }
                }
                Err(err) => eprintln!("axis: terminal session control input ignored: {err}"),
            }
        }
        let _ = write_to_server(&mut write_stream, &ClientMessage::Detach);
    });

    write_terminal_session_output(stream)
}

fn connect_terminal_session_stream(
    target: String,
    cols: u16,
    rows: u16,
    log_message: &'static str,
) -> io::Result<LocalStream> {
    init_logging();

    let socket_path = client_socket_path();
    crate::logging::startup("client");
    info!(path = %socket_path.display(), target = %target, cols, rows, "{log_message}");

    let mut stream = match crate::ipc::connect_local_stream(&socket_path) {
        Ok(stream) => stream,
        Err(err) => {
            eprintln!("axis: {}", ClientError::ConnectionFailed(err));
            std::process::exit(1);
        }
    };

    match do_handshake(
        &mut stream,
        cols,
        rows,
        0,
        0,
        RenderEncoding::TerminalAnsi,
        true,
        None,
        false,
    ) {
        Ok((RenderEncoding::TerminalAnsi, _)) => {}
        Ok((encoding, _)) => {
            eprintln!(
                "axis: terminal session observe negotiated unsupported encoding {encoding:?}"
            );
            std::process::exit(1);
        }
        Err(err) => {
            eprintln!("axis: {err}");
            std::process::exit(1);
        }
    }

    stream.set_nonblocking(false)?;
    Ok(stream)
}

fn write_terminal_session_output(mut stream: LocalStream) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    loop {
        match protocol::read_message(&mut stream, MAX_GRAPHICS_FRAME_SIZE) {
            Ok(ServerMessage::Terminal(frame)) => {
                let encoded = base64::engine::general_purpose::STANDARD.encode(&frame.bytes);
                let line = serde_json::json!({
                    "type": "terminal.frame",
                    "seq": frame.seq,
                    "encoding": "ansi",
                    "width": frame.width,
                    "height": frame.height,
                    "full": frame.full,
                    "bytes": encoded,
                });
                serde_json::to_writer(&mut stdout, &line)?;
                stdout.write_all(b"\n")?;
                stdout.flush()?;
            }
            Ok(ServerMessage::ServerShutdown { reason, .. }) => {
                let line = serde_json::json!({
                    "type": "terminal.closed",
                    "reason": reason,
                });
                serde_json::to_writer(&mut stdout, &line)?;
                stdout.write_all(b"\n")?;
                stdout.flush()?;
                return Ok(());
            }
            Ok(ServerMessage::Graphics { .. }) => {}
            Ok(_) => {}
            Err(protocol::FramingError::UnexpectedEof) => return Ok(()),
            Err(err) => return Err(io::Error::other(err.to_string())),
        }
    }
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

fn terminal_control_command_from_json(raw: &str) -> Result<ClientMessage, String> {
    let command = serde_json::from_str::<TerminalControlCommand>(raw)
        .map_err(|err| format!("invalid json command: {err}"))?;
    match command {
        TerminalControlCommand::Input { text, bytes } => {
            let data = match (text, bytes) {
                (Some(_), Some(_)) => {
                    return Err("terminal.input accepts text or bytes, not both".into())
                }
                (Some(text), None) => text.into_bytes(),
                (None, Some(bytes)) => base64::engine::general_purpose::STANDARD
                    .decode(bytes)
                    .map_err(|err| format!("invalid terminal.input bytes: {err}"))?,
                (None, None) => Vec::new(),
            };
            Ok(ClientMessage::Input { data })
        }
        TerminalControlCommand::Resize {
            cols,
            rows,
            cell_width_px,
            cell_height_px,
        } => {
            if cols == 0 || rows == 0 {
                return Err("terminal.resize cols and rows must be greater than 0".into());
            }
            Ok(ClientMessage::Resize {
                cols,
                rows,
                cell_width_px,
                cell_height_px,
            })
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
            let direction = match direction {
                TerminalControlScrollDirection::Up => AttachScrollDirection::Up,
                TerminalControlScrollDirection::Down => AttachScrollDirection::Down,
            };
            let source = match source {
                TerminalControlScrollSource::Wheel => AttachScrollSource::Wheel,
                TerminalControlScrollSource::PageKey => AttachScrollSource::PageKey {
                    input: match direction {
                        AttachScrollDirection::Up => b"\x1b[5~".to_vec(),
                        AttachScrollDirection::Down => b"\x1b[6~".to_vec(),
                    },
                },
            };
            Ok(ClientMessage::AttachScroll {
                source,
                direction,
                lines,
                column,
                row,
                modifiers,
            })
        }
        TerminalControlCommand::Release {} => Ok(ClientMessage::Detach),
    }
}

fn run_client_with_mode(
    requested_encoding: RenderEncoding,
    attach_request: Option<(String, bool)>,
    attach_escape: Option<AttachEscapeState>,
    log_message: &'static str,
    launch: Option<ClientLaunchContext>,
) -> io::Result<()> {
    init_logging();

    let loaded_config = crate::config::Config::load();
    let auto_forward_ports = requested_auto_forward_ports(&loaded_config.config);
    crate::terminal_modes::clear_host_mouse_reporting(&mut io::stdout())?;
    let mouse_capture = loaded_config.config.ui.mouse_capture;
    let mouse_scroll_lines = loaded_config.config.ui.mouse_scroll_lines();
    let redraw_on_focus_gained = loaded_config.config.ui.redraw_on_focus_gained;
    let host_cursor = loaded_config.config.ui.host_cursor;
    let direct_attach_requested = attach_request.is_some();
    let requested_context = requested_session_context()?;
    let launch_mode = initial_launch_mode(direct_attach_requested, requested_context.as_ref());
    #[cfg(unix)]
    let remote_image_paste_key = client_remote_image_paste_key(&loaded_config.config);
    let kitty_graphics_enabled =
        loaded_config.config.experimental.kitty_graphics && !direct_attach_requested;
    let loop_config = ClientLoopConfig {
        sound_config: loaded_config.config.ui.sound,
        mouse_scroll_lines,
        redraw_on_focus_gained,
        host_cursor,
        kitty_graphics_enabled,
        mouse_capture_active: mouse_capture,
        #[cfg(unix)]
        remote_image_paste_key,
    };

    let socket_path = client_socket_path();
    crate::logging::startup("client");
    info!(path = %socket_path.display(), "{log_message}");

    // Try to connect to the server.
    let mut stream = match crate::ipc::connect_local_stream(&socket_path) {
        Ok(s) => s,
        Err(err) => {
            // Server unreachable — show clear error and exit.
            let client_err = ClientError::ConnectionFailed(err);
            eprintln!("axis: {client_err}");
            std::process::exit(1);
        }
    };

    // Get the terminal geometry before handshake (before raw mode).
    let (cols, rows, cell_width_px, cell_height_px) =
        current_terminal_geometry(kitty_graphics_enabled);

    // Perform handshake while the stream is still in blocking mode.
    let (negotiated_encoding, port_forward_lease) = match do_handshake_with_launch_mode(
        &mut stream,
        cols,
        rows,
        cell_width_px,
        cell_height_px,
        requested_encoding,
        launch_mode,
        None,
        auto_forward_ports,
    ) {
        Ok(result) => result,
        Err(err) => {
            eprintln!("axis: {err}");
            std::process::exit(1);
        }
    };

    #[cfg(not(unix))]
    let _ = port_forward_lease;
    #[cfg(unix)]
    let port_forward_runtime = port_forward_lease.and_then(|lease| {
        std::env::var(crate::remote::PORT_GATEWAY_ENV_VAR)
            .ok()
            .and_then(|address| address.parse().ok())
            .map(|gateway| {
                crate::remote::port_forward::PortForwardRuntime::new(gateway, lease.capability)
            })
    });

    let reconnect_target = current_reconnect_target(requested_context.as_ref());
    let initial_pending = if let Some(context) = requested_context {
        write_to_server(
            &mut stream,
            &ClientMessage::ReconnectArrived {
                target: crate::control_plane::ReconnectTarget::session_only(context),
            },
        )?;
        let max_frame_size = if kitty_graphics_enabled {
            MAX_GRAPHICS_FRAME_SIZE
        } else {
            MAX_FRAME_SIZE
        };
        await_reconnect_accepted(&mut stream, max_frame_size)
            .map_err(|error| io::Error::other(error.to_string()))?
    } else {
        Vec::new()
    };

    if let Some((terminal_id, takeover)) = attach_request {
        let attach = ClientMessage::AttachTerminal {
            terminal_id,
            takeover,
        };
        if let Err(err) = write_to_server(&mut stream, &attach) {
            eprintln!("axis: failed to request terminal attach: {err}");
            std::process::exit(1);
        }
    }

    // Now set up the terminal. This must happen AFTER the handshake succeeds,
    // so we don't leave the terminal in raw mode if the server rejects us.
    let direct_attach = attach_escape.is_some();
    let terminal_guard = if direct_attach {
        setup_direct_attach_terminal()
    } else {
        setup_terminal(mouse_capture)
    }
    .map_err(|err| {
        eprintln!("axis: failed to set up terminal: {err}");
        err
    })?;

    // Install a panic hook to restore the terminal on panic (same as monolithic).
    let panic_resets_modify_other_keys = terminal_guard.reset_modify_other_keys;
    let panic_resets_host_color_scheme_reports = terminal_guard.reset_host_color_scheme_reports;
    #[cfg(windows)]
    let panic_restore_windows_input_mode = terminal_guard.restore_windows_input_mode;
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal_state(
            panic_resets_modify_other_keys,
            panic_resets_host_color_scheme_reports,
            #[cfg(windows)]
            panic_restore_windows_input_mode,
        );
        original_hook(info);
    }));

    // Create the tokio runtime.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(io::Error::other)?;

    let should_quit = Arc::new(AtomicBool::new(false));

    // Install Ctrl+C handler.
    let quit_flag = should_quit.clone();
    let _ = ctrlc::set_handler(move || {
        quit_flag.store(true, Ordering::Release);
    });

    let result = rt.block_on(async {
        run_client_loop(
            stream,
            cols,
            rows,
            should_quit,
            loop_config,
            negotiated_encoding,
            attach_escape,
            initial_pending,
            reconnect_target,
            #[cfg(unix)]
            port_forward_runtime,
        )
        .await
    });

    // Restore the terminal before printing any final status message.
    drop(terminal_guard);

    if let Err(err) = result {
        rt.shutdown_timeout(Duration::from_millis(100));
        crate::logging::shutdown("client");

        if matches!(
            err,
            ClientError::LiveHandoffReexec(_) | ClientError::LiveHandoffProtocolMismatch(_)
        ) {
            if let Some(launch) = launch {
                if should_reexec_after_handoff(&err, &launch) {
                    let exec_error = crate::platform::exec_staged_client(
                        &launch.executable,
                        &launch.args,
                        CLIENT_HANDOFF_REEXEC_ENV_VAR,
                    );
                    eprintln!(
                        "axis: failed to restart the staged client after live handoff: {exec_error}\nRerun the original axis command to reattach."
                    );
                    return Err(exec_error);
                }
                eprintln!(
                    "axis: live-handoff client restart was already attempted; rerun the original axis command to reattach"
                );
                return Err(io::Error::other(
                    "live-handoff client restart loop prevented",
                ));
            }
        }

        eprintln!("axis: {err}");

        if matches!(
            err,
            ClientError::ServerShutdown {
                reason: Some(reason)
            } if reason == "detached"
        ) {
            return Ok(());
        }

        std::process::exit(1);
    }

    rt.shutdown_timeout(Duration::from_millis(100));
    crate::logging::shutdown("client");
    Ok(())
}

/// The main client event loop.
///
/// Uses a threaded architecture:
/// - stdin reader thread → sends raw input bytes to main loop
/// - resize poller thread → sends resize events to main loop
/// - server reader thread → reads ServerMessages and sends to main loop
/// - main loop: coordinates input, output, and server communication
async fn run_client_loop(
    stream: LocalStream,
    cols: u16,
    rows: u16,
    should_quit: Arc<AtomicBool>,
    config: ClientLoopConfig,
    negotiated_encoding: RenderEncoding,
    attach_escape: Option<AttachEscapeState>,
    initial_pending: Vec<ServerMessage>,
    reconnect_target: crate::control_plane::ReconnectTarget,
    #[cfg(unix)] mut port_forward_runtime: Option<crate::remote::port_forward::PortForwardRuntime>,
) -> Result<(), ClientError> {
    #[cfg(windows)]
    let _ = config.mouse_scroll_lines;
    let draw_host_cursor = attach_escape.is_none() && should_draw_host_cursor(config.host_cursor);
    #[cfg(unix)]
    let mut is_remote_client = is_remote_client_process();

    let mut state = ClientState {
        blit_encoder: render_ansi::BlitEncoder::new(),
        mouse_capture_active: config.mouse_capture_active,
        reported_size: (cols, rows),
        sound_config: config.sound_config,
        kitty_graphics_enabled: config.kitty_graphics_enabled,
        attach_escape,
        #[cfg(unix)]
        mouse_scroll_lines: config.mouse_scroll_lines,
        #[cfg(unix)]
        remote_image_paste_key: config.remote_image_paste_key,
        redraw_on_focus_gained: config.redraw_on_focus_gained,
        draw_host_cursor,
    };
    debug!(?negotiated_encoding, "client render encoding active");
    let host_mouse_capture_active = Arc::new(AtomicBool::new(state.mouse_capture_active));

    // Channel for events from the stdin, resize, and server reader threads.
    let (event_tx, mut event_rx) = tokio::sync::mpsc::channel::<ClientLoopEvent>(256);
    let control_plane_worker = spawn_control_plane_worker(event_tx.clone());

    // Spawn the stdin reader thread.
    let will_query_host_terminal_theme =
        state.attach_escape.is_none() && should_query_host_terminal_theme();
    let stdin_quit = should_quit.clone();
    let stdin_tx = event_tx.clone();
    let stdin_mouse_capture_active = host_mouse_capture_active.clone();
    std::thread::spawn(move || {
        input::stdin_reader_loop(
            stdin_tx,
            &stdin_quit,
            will_query_host_terminal_theme,
            stdin_mouse_capture_active,
        );
    });

    if will_query_host_terminal_theme {
        query_host_terminal_theme();
    }

    // Spawn the resize poller thread.
    let resize_quit = should_quit.clone();
    let resize_tx = event_tx.clone();
    let kitty_graphics_enabled = state.kitty_graphics_enabled;
    std::thread::spawn(move || {
        resize_poll_loop(resize_tx, cols, rows, kitty_graphics_enabled, &resize_quit);
    });

    // Spawn the server reader thread (blocking reads from the socket).
    // Clone the stream's file descriptor so we can read from a blocking stream.
    let max_frame_size = if kitty_graphics_enabled {
        MAX_GRAPHICS_FRAME_SIZE
    } else {
        MAX_FRAME_SIZE
    };
    let mut server_reader = spawn_server_reader(&stream, event_tx.clone(), max_frame_size, 0)
        .map_err(ClientError::ConnectionFailed)?;

    // Use the original stream for writing (blocking is fine since we write
    // from the async loop).
    let mut write_stream = stream;
    write_stream
        .set_nonblocking(false)
        .map_err(ClientError::ConnectionFailed)?;
    let mut _attachment: Option<crate::connection::ClientAttachment> = None;
    let mut transport_generation = 0_u64;
    let mut reconnect_in_progress = false;
    let mut self_reset_in_progress = false;
    let mut self_reset_reconnect = false;
    let mut pending_events = initial_pending
        .into_iter()
        .map(|message| ClientLoopEvent::ServerMessage(0, message))
        .collect::<std::collections::VecDeque<_>>();

    // This (foreground) client owns the prefix ASCII input-source switch; a no-op on non-macOS.
    use crate::platform::PrefixInputSource;
    let mut prefix_input_source = crate::platform::RealPrefixInputSource::default();

    // Main event loop.
    while !should_quit.load(Ordering::Acquire) {
        let event = if let Some(event) = pending_events.pop_front() {
            event
        } else {
            tokio::select! {
                ev = event_rx.recv() => ev.unwrap_or(ClientLoopEvent::Timer),
                _ = tokio::time::sleep(Duration::from_millis(100)) => ClientLoopEvent::Timer,
            }
        };

        if self_reset_in_progress
            && !matches!(
                &event,
                ClientLoopEvent::ControlPlaneCompleted { .. }
                    | ClientLoopEvent::ReconnectPrepared { .. }
                    | ClientLoopEvent::ServerDisconnected(_)
                    | ClientLoopEvent::Timer
            )
        {
            continue;
        }

        match event {
            #[cfg(unix)]
            ClientLoopEvent::StdinInput(data) => {
                let data = if let Some(attach_escape) = &mut state.attach_escape {
                    match attach_escape.filter_input(
                        data,
                        state.reported_size.1,
                        state.mouse_scroll_lines,
                    ) {
                        AttachInputAction::Forward(data) => data,
                        AttachInputAction::Scroll {
                            source,
                            direction,
                            lines,
                            column,
                            row,
                            modifiers,
                        } => {
                            let msg = ClientMessage::AttachScroll {
                                source,
                                direction,
                                lines,
                                column,
                                row,
                                modifiers,
                            };
                            if let Err(e) = write_to_server(&mut write_stream, &msg) {
                                return Err(ClientError::ConnectionLost(e));
                            }
                            continue;
                        }
                        AttachInputAction::Detach => {
                            let _ = write_to_server(&mut write_stream, &ClientMessage::Detach);
                            return Ok(());
                        }
                        AttachInputAction::None => continue,
                    }
                } else {
                    let events = crate::raw_input::parse_raw_input_bytes_sync(&data);
                    if crate::raw_input::events_require_host_surface_redraw(
                        &events,
                        state.redraw_on_focus_gained,
                    ) {
                        state.request_full_redraw();
                    }
                    if crate::raw_input::events_require_host_terminal_theme_query(&events) {
                        query_host_terminal_theme();
                    }
                    data
                };
                if should_bridge_clipboard_image_paste(
                    &data,
                    is_remote_client,
                    state.remote_image_paste_key,
                ) {
                    if let Some(image) = crate::platform::read_clipboard_image() {
                        if image.bytes.len() > MAX_CLIPBOARD_IMAGE_PAYLOAD {
                            warn!(
                                bytes = image.bytes.len(),
                                max = MAX_CLIPBOARD_IMAGE_PAYLOAD,
                                "local clipboard image is too large to bridge"
                            );
                            continue;
                        }
                        info!(
                            bytes = image.bytes.len(),
                            extension = image.extension,
                            "bridging local clipboard image paste to remote server"
                        );
                        let msg = ClientMessage::ClipboardImage {
                            extension: image.extension.to_owned(),
                            data: image.bytes,
                        };
                        if let Err(e) = write_to_server(&mut write_stream, &msg) {
                            return Err(ClientError::ConnectionLost(e));
                        }
                        continue;
                    }
                    info!(
                        "clipboard image paste trigger received, but local clipboard has no image"
                    );
                }
                if let Some(image) = read_image_file_from_terminal_drop(&data, is_remote_client) {
                    info!(
                        bytes = image.bytes.len(),
                        extension = image.extension,
                        "bridging local image file drop to remote server"
                    );
                    let msg = ClientMessage::ClipboardImage {
                        extension: image.extension.to_owned(),
                        data: image.bytes,
                    };
                    if let Err(e) = write_to_server(&mut write_stream, &msg) {
                        return Err(ClientError::ConnectionLost(e));
                    }
                    continue;
                }
                let msg = ClientMessage::Input { data };
                if let Err(e) = write_to_server(&mut write_stream, &msg) {
                    return Err(ClientError::ConnectionLost(e));
                }
            }
            #[cfg(windows)]
            ClientLoopEvent::StdinEvents(events) => {
                if state.attach_escape.is_some() {
                    continue;
                }
                let raw_events = events
                    .iter()
                    .map(crate::protocol::ClientInputEvent::to_raw_input_event)
                    .collect::<Vec<_>>();
                if crate::raw_input::events_require_host_surface_redraw(
                    &raw_events,
                    state.redraw_on_focus_gained,
                ) {
                    state.request_full_redraw();
                }
                let msg = ClientMessage::InputEvents { events };
                if let Err(e) = write_to_server(&mut write_stream, &msg) {
                    return Err(ClientError::ConnectionLost(e));
                }
            }
            ClientLoopEvent::Resize(new_cols, new_rows, cell_width_px, cell_height_px) => {
                state.reported_size = (new_cols, new_rows);
                let msg = ClientMessage::Resize {
                    cols: new_cols,
                    rows: new_rows,
                    cell_width_px,
                    cell_height_px,
                };
                if let Err(e) = write_to_server(&mut write_stream, &msg) {
                    return Err(ClientError::ConnectionLost(e));
                }
            }
            ClientLoopEvent::ServerMessage(generation, msg)
                if generation == transport_generation =>
            {
                match msg {
                    ServerMessage::Frame(frame_data) => {
                        let frame_data = if state.draw_host_cursor {
                            render_ansi::frame_with_drawn_cursor(frame_data)
                        } else {
                            frame_data
                        };
                        let encoded = if state.draw_host_cursor {
                            state
                                .blit_encoder
                                .encode_with_suppressed_visible_cursor(&frame_data, false)
                        } else {
                            state.blit_encoder.encode(&frame_data, false)
                        };
                        let mut stdout = io::stdout();
                        let graphics = if state.kitty_graphics_enabled {
                            frame_data.graphics.as_slice()
                        } else {
                            &[]
                        };
                        let _ = write_encoded_frame_with_graphics(
                            &mut stdout,
                            &encoded.bytes,
                            graphics,
                        );
                        let _ = stdout.flush();
                        state.blit_encoder.commit(frame_data, encoded);
                    }
                    ServerMessage::Terminal(frame) => {
                        if state.kitty_graphics_enabled
                            && contains_kitty_graphics_bytes(&frame.bytes)
                        {
                            record_received_kitty_graphics(&frame.bytes);
                        }
                        let mut stdout = io::stdout();
                        let _ = stdout.write_all(&frame.bytes);
                        let _ = stdout.flush();
                    }
                    ServerMessage::Graphics { bytes } => {
                        if state.kitty_graphics_enabled {
                            record_received_kitty_graphics(&bytes);
                            let mut stdout = io::stdout();
                            let _ = stdout.write_all(&bytes);
                            let _ = stdout.flush();
                        }
                    }
                    ServerMessage::ServerShutdown {
                        disposition: crate::protocol::ShutdownDisposition::Terminal,
                        reason,
                    } => return Err(ClientError::ServerShutdown { reason }),
                    ServerMessage::ServerShutdown {
                        disposition: crate::protocol::ShutdownDisposition::LiveHandoff,
                        ..
                    } => {
                        if reconnect_in_progress {
                            continue;
                        }
                        reconnect_in_progress = true;
                        self_reset_in_progress = true;
                        self_reset_reconnect = true;
                        let worker_target = reconnect_target.clone();
                        let (worker_cols, worker_rows) = state.reported_size;
                        spawn_reconnect_preparation(
                            event_tx.clone(),
                            transport_generation,
                            0,
                            0,
                            reconnect_target.clone(),
                            move || {
                                prepare_live_handoff_reconnect(|| {
                                    prepare_reconnect_attachment(
                                        worker_target.clone(),
                                        ReconnectAttachmentAuthority::ExistingOnly,
                                        worker_cols,
                                        worker_rows,
                                        negotiated_encoding,
                                        max_frame_size,
                                    )
                                })
                            },
                        );
                    }
                    ServerMessage::Notify {
                        kind,
                        message,
                        body,
                    } => {
                        handle_notify(kind, &message, body.as_deref(), &state.sound_config);
                    }
                    ServerMessage::Clipboard { data } => {
                        forward_clipboard(&data);
                        let _ = io::stdout().flush();
                    }
                    ServerMessage::WindowTitle { title } => {
                        write_window_title(title.as_deref());
                        let _ = io::stdout().flush();
                    }
                    ServerMessage::ReloadSoundConfig => {
                        reload_local_client_config(
                            &mut state.sound_config,
                            &mut state.redraw_on_focus_gained,
                            &mut state.draw_host_cursor,
                            #[cfg(unix)]
                            &mut state.remote_image_paste_key,
                        );
                    }
                    ServerMessage::MouseCapture { enabled } => {
                        let desired = enabled;
                        if desired != state.mouse_capture_active {
                            set_mouse_capture(desired).map_err(ClientError::ConnectionFailed)?;
                            #[cfg(windows)]
                            if windows_vti_input_backend_enabled() {
                                let _ = enable_windows_virtual_terminal_input();
                            }
                            state.mouse_capture_active = desired;
                            host_mouse_capture_active.store(desired, Ordering::Release);
                        }
                    }
                    ServerMessage::PrefixInputSource { active } => {
                        if active {
                            prefix_input_source.switch_to_ascii();
                        } else {
                            prefix_input_source.restore();
                        }
                    }
                    ServerMessage::Reconnect {
                        client_id,
                        epoch,
                        target,
                    } => {
                        #[cfg(unix)]
                        {
                            port_forward_runtime = None;
                        }
                        if reconnect_in_progress {
                            write_to_server(
                                &mut write_stream,
                                &ClientMessage::ReconnectResult {
                                    client_id,
                                    epoch,
                                    target,
                                    error: Some("another reconnect is already in progress".into()),
                                },
                            )
                            .map_err(ClientError::ConnectionLost)?;
                            continue;
                        }
                        reconnect_in_progress = true;
                        let worker_target = target.clone();
                        let (worker_cols, worker_rows) = state.reported_size;
                        spawn_reconnect_preparation(
                            event_tx.clone(),
                            transport_generation,
                            client_id,
                            epoch,
                            target,
                            move || {
                                prepare_reconnect_attachment(
                                    worker_target,
                                    ReconnectAttachmentAuthority::ExistingOnly,
                                    worker_cols,
                                    worker_rows,
                                    negotiated_encoding,
                                    max_frame_size,
                                )
                            },
                        );
                    }
                    ServerMessage::ControlPlaneRequest {
                        client_id,
                        epoch,
                        request_id,
                        operation,
                    } => {
                        if matches!(
                            &operation,
                            ClientControlPlaneOperation::ResetSession {
                                reconnect: true,
                                ..
                            }
                        ) {
                            self_reset_in_progress = true;
                        }
                        if control_plane_worker
                            .try_send((
                                transport_generation,
                                client_id,
                                epoch,
                                request_id,
                                operation,
                            ))
                            .is_err()
                        {
                            self_reset_in_progress = false;
                            write_to_server(
                                &mut write_stream,
                                &ClientMessage::ControlPlaneResult {
                                    client_id,
                                    epoch,
                                    request_id,
                                    catalog: None,
                                    reconnect: None,
                                    error: Some("control-plane worker queue is full".into()),
                                },
                            )
                            .map_err(ClientError::ConnectionLost)?;
                        }
                    }
                    ServerMessage::PaneTcpListeners { snapshots } => {
                        #[cfg(not(unix))]
                        let _ = snapshots;
                        #[cfg(unix)]
                        if let Some(runtime) = port_forward_runtime.as_mut() {
                            runtime.reconcile(snapshots);
                        }
                    }
                    ServerMessage::BrowserOpenRequest {
                        client_id,
                        request_id,
                        pane_id,
                        url,
                        callback_port,
                    } => {
                        #[cfg(unix)]
                        let callback_ready = callback_port.is_none_or(|port| {
                            port_forward_runtime
                                .as_ref()
                                .is_some_and(|runtime| runtime.forwards_pane_port(&pane_id, port))
                        });
                        #[cfg(not(unix))]
                        let callback_ready = {
                            let _ = pane_id;
                            callback_port.is_none()
                        };
                        let error = if callback_ready {
                            crate::platform::open_url(&url)
                                .err()
                                .map(|_| "local browser launch failed".to_owned())
                        } else {
                            Some(format!(
                                "callback port {} is not locally forwarded for this pane",
                                callback_port.unwrap_or_default()
                            ))
                        };
                        write_to_server(
                            &mut write_stream,
                            &ClientMessage::BrowserOpenResult {
                                client_id,
                                request_id,
                                error,
                            },
                        )
                        .map_err(ClientError::ConnectionLost)?;
                    }
                    ServerMessage::Welcome { .. } | ServerMessage::ReconnectAccepted { .. } => {
                        debug!("received unexpected handshake message in main loop");
                    }
                }
            }
            ClientLoopEvent::ServerMessage(_, _) => {}
            ClientLoopEvent::ReconnectPrepared {
                source_generation,
                client_id,
                epoch,
                target,
                result,
            } => {
                reconnect_in_progress = false;
                if source_generation != transport_generation {
                    continue;
                }
                let resetting = self_reset_reconnect;
                match result {
                    Ok((next_attachment, next_stream, pending, next_port_forward_runtime)) => {
                        #[cfg(not(unix))]
                        let _ = next_port_forward_runtime;
                        let next_generation = transport_generation + 1;
                        let mut next_reader = match spawn_server_reader(
                            &next_stream,
                            event_tx.clone(),
                            max_frame_size,
                            next_generation,
                        ) {
                            Ok(reader) => reader,
                            Err(error) if resetting => {
                                return Err(ClientError::ConnectionLost(error));
                            }
                            Err(error) => {
                                write_to_server(
                                    &mut write_stream,
                                    &ClientMessage::ReconnectResult {
                                        client_id,
                                        epoch,
                                        target,
                                        error: Some(error.to_string()),
                                    },
                                )
                                .map_err(ClientError::ConnectionLost)?;
                                continue;
                            }
                        };
                        if !resetting {
                            let result = ClientMessage::ReconnectResult {
                                client_id,
                                epoch,
                                target,
                                error: None,
                            };
                            if let Err(error) = write_to_server(&mut write_stream, &result) {
                                next_reader.stop_and_join();
                                return Err(ClientError::ConnectionLost(error));
                            }
                            if let Err(error) =
                                write_to_server(&mut write_stream, &ClientMessage::Detach)
                            {
                                next_reader.stop_and_join();
                                return Err(ClientError::ConnectionLost(error));
                            }
                        }

                        server_reader.stop_and_join();
                        transport_generation = next_generation;
                        server_reader = next_reader;
                        write_stream = next_stream;
                        #[cfg(unix)]
                        {
                            is_remote_client = next_attachment.is_remote();
                        }
                        _attachment = Some(next_attachment);
                        #[cfg(unix)]
                        if resetting {
                            if let Some(marker) =
                                std::env::var_os(crate::remote::HANDOFF_READY_MARKER_ENV_VAR)
                            {
                                std::fs::write(marker, []).map_err(|error| {
                                    ClientError::LiveHandoffFailed(format!(
                                        "failed to release previous remote bridge: {error}"
                                    ))
                                })?;
                            }
                        }
                        self_reset_in_progress = false;
                        self_reset_reconnect = false;
                        if resetting {
                            return Err(ClientError::LiveHandoffReexec(
                                "replacement server accepted the reconnect".to_owned(),
                            ));
                        }
                        state.blit_encoder = render_ansi::BlitEncoder::new();
                        #[cfg(unix)]
                        {
                            port_forward_runtime =
                                next_port_forward_runtime.map(|runtime| *runtime);
                        }
                        pending_events.extend(pending.into_iter().map(|message| {
                            ClientLoopEvent::ServerMessage(next_generation, message)
                        }));
                    }
                    Err(ReconnectFailure::IncompatibleProtocol(error)) if resetting => {
                        return Err(ClientError::LiveHandoffProtocolMismatch(error));
                    }
                    Err(ReconnectFailure::ReexecEligible(error)) if resetting => {
                        return Err(ClientError::LiveHandoffReexec(error));
                    }
                    Err(error) if resetting => {
                        return Err(ClientError::LiveHandoffFailed(error.to_string()));
                    }
                    Err(error) => {
                        write_to_server(
                            &mut write_stream,
                            &ClientMessage::ReconnectResult {
                                client_id,
                                epoch,
                                target,
                                error: Some(error.to_string()),
                            },
                        )
                        .map_err(ClientError::ConnectionLost)?;
                    }
                }
            }
            ClientLoopEvent::ControlPlaneCompleted {
                generation,
                client_id,
                epoch,
                request_id,
                catalog,
                reconnect,
                error,
            } => {
                if generation != transport_generation {
                    continue;
                }
                let completion = control_plane_completion_action(
                    &mut self_reset_in_progress,
                    &mut reconnect_in_progress,
                    reconnect.clone(),
                    control_plane_result_message(
                        client_id, epoch, request_id, catalog, reconnect, error,
                    ),
                );
                match completion {
                    ControlPlaneCompletionAction::PrepareReconnect(target) => {
                        self_reset_reconnect = true;
                        let (worker_cols, worker_rows) = state.reported_size;
                        let reconnect_target =
                            crate::control_plane::ReconnectTarget::session_only(target);
                        let worker_target = reconnect_target.clone();
                        spawn_reconnect_preparation(
                            event_tx.clone(),
                            transport_generation,
                            client_id,
                            epoch,
                            reconnect_target,
                            move || {
                                prepare_reconnect_attachment(
                                    worker_target,
                                    ReconnectAttachmentAuthority::CurrentSessionResetMayStart,
                                    worker_cols,
                                    worker_rows,
                                    negotiated_encoding,
                                    max_frame_size,
                                )
                            },
                        );
                    }
                    ControlPlaneCompletionAction::Forward(message) => {
                        write_to_server(&mut write_stream, &message)
                            .map_err(ClientError::ConnectionLost)?;
                    }
                }
            }
            ClientLoopEvent::ServerDisconnected(generation) => {
                if generation == transport_generation && !self_reset_in_progress {
                    return Err(ClientError::ConnectionLost(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "server closed connection",
                    )));
                }
            }
            ClientLoopEvent::Timer => {}
        }
    }

    // Clean exit (Ctrl+C). Send Detach before closing.
    let detach = ClientMessage::Detach;
    let _ = write_to_server(&mut write_stream, &detach);
    let _ = io::stdout().flush();

    Ok(())
}

// ---------------------------------------------------------------------------
// Server reader thread
// ---------------------------------------------------------------------------

/// Blocking thread that reads ServerMessages from the server and sends them
/// to the main event loop.
fn send_reader_event(
    event_tx: &tokio::sync::mpsc::Sender<ClientLoopEvent>,
    should_quit: &AtomicBool,
    mut event: ClientLoopEvent,
) -> bool {
    loop {
        match event_tx.try_send(event) {
            Ok(()) => return true,
            Err(tokio::sync::mpsc::error::TrySendError::Full(returned)) => {
                if should_quit.load(Ordering::Acquire) {
                    return false;
                }
                event = returned;
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => return false,
        }
    }
}

fn server_reader_thread(
    mut stream: LocalStream,
    event_tx: tokio::sync::mpsc::Sender<ClientLoopEvent>,
    should_quit: &Arc<AtomicBool>,
    max_frame_size: usize,
    generation: u64,
) {
    if stream.set_nonblocking(false).is_err()
        || stream
            .set_recv_timeout(Some(Duration::from_millis(100)))
            .is_err()
    {
        let _ = send_reader_event(
            &event_tx,
            should_quit,
            ClientLoopEvent::ServerDisconnected(generation),
        );
        return;
    }

    let mut buffered = Vec::new();
    let mut chunk = [0_u8; 8192];
    loop {
        if should_quit.load(Ordering::Acquire) {
            break;
        }

        while buffered.len() >= 4 {
            let mut length = [0_u8; 4];
            length.copy_from_slice(&buffered[..4]);
            let claimed = u32::from_le_bytes(length) as usize;
            if claimed > max_frame_size {
                warn!(
                    claimed,
                    max_frame_size, "server frame exceeded configured limit"
                );
                let _ = send_reader_event(
                    &event_tx,
                    should_quit,
                    ClientLoopEvent::ServerDisconnected(generation),
                );
                return;
            }
            let frame_len = 4 + claimed;
            if buffered.len() < frame_len {
                break;
            }
            let mut frame = io::Cursor::new(&buffered[..frame_len]);
            match protocol::read_message(&mut frame, max_frame_size) {
                Ok(msg) => {
                    buffered.drain(..frame_len);
                    if !send_reader_event(
                        &event_tx,
                        should_quit,
                        ClientLoopEvent::ServerMessage(generation, msg),
                    ) {
                        return;
                    }
                }
                Err(err) => {
                    warn!(err = %err, "server read error");
                    let _ = send_reader_event(
                        &event_tx,
                        should_quit,
                        ClientLoopEvent::ServerDisconnected(generation),
                    );
                    return;
                }
            }
        }

        match stream.read(&mut chunk) {
            Ok(0) => {
                let _ = send_reader_event(
                    &event_tx,
                    should_quit,
                    ClientLoopEvent::ServerDisconnected(generation),
                );
                break;
            }
            Ok(read) => buffered.extend_from_slice(&chunk[..read]),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(error) => {
                warn!(err = %error, "server read error");
                let _ = send_reader_event(
                    &event_tx,
                    should_quit,
                    ClientLoopEvent::ServerDisconnected(generation),
                );
                break;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Write helper
// ---------------------------------------------------------------------------

/// Writes one message without allowing the client event loop to stall indefinitely.
fn write_to_server(stream: &mut LocalStream, msg: &ClientMessage) -> io::Result<()> {
    write_to_server_with_timeout(stream, msg, EVENT_LOOP_WRITE_TIMEOUT)
}

fn write_to_server_with_timeout(
    stream: &mut LocalStream,
    msg: &ClientMessage,
    timeout: Duration,
) -> io::Result<()> {
    #[cfg(not(windows))]
    {
        stream.set_send_timeout(Some(timeout))?;
        let result = protocol::write_message(stream, msg).map_err(|error| match error {
            protocol::FramingError::Io(error) => error,
            error => io::Error::other(error.to_string()),
        });
        stream.set_send_timeout(None)?;
        result
    }

    #[cfg(windows)]
    {
        use io::Write as _;

        let mut framed = Vec::new();
        protocol::write_message(&mut framed, msg)
            .map_err(|error| io::Error::other(error.to_string()))?;
        stream.set_nonblocking(true)?;
        let deadline = std::time::Instant::now() + timeout;
        let mut written = 0;
        let result = loop {
            match stream.write(&framed[written..]) {
                Ok(0) => {
                    break Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "client write closed",
                    ))
                }
                Ok(count) => {
                    written += count;
                    if written == framed.len() {
                        break stream.flush();
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if std::time::Instant::now() >= deadline {
                        break Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "client write deadline expired",
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(error) => break Err(error),
            }
        };
        stream.set_nonblocking(false)?;
        result
    }
}

// ---------------------------------------------------------------------------
// Notifications
// ---------------------------------------------------------------------------

#[cfg(unix)]
fn client_remote_image_paste_key(
    config: &crate::config::Config,
) -> Option<(crossterm::event::KeyCode, crossterm::event::KeyModifiers)> {
    match config.remote_image_paste_key() {
        Ok(key) => key,
        Err(diagnostic) => {
            warn!(diagnostic = %diagnostic, "local remote image paste key config diagnostic");
            None
        }
    }
}

fn reload_local_client_config(
    sound_config: &mut crate::config::SoundConfig,
    redraw_on_focus_gained: &mut bool,
    draw_host_cursor: &mut bool,
    #[cfg(unix)] remote_image_paste_key: &mut Option<(
        crossterm::event::KeyCode,
        crossterm::event::KeyModifiers,
    )>,
) {
    match crate::config::load_live_config() {
        Ok(loaded) => {
            for diagnostic in loaded.config.ui.sound.diagnostics() {
                warn!(diagnostic = %diagnostic, "local sound config diagnostic");
            }
            #[cfg(unix)]
            let loaded_remote_image_paste_key = client_remote_image_paste_key(&loaded.config);
            *sound_config = loaded.config.ui.sound;
            *redraw_on_focus_gained = loaded.config.ui.redraw_on_focus_gained;
            *draw_host_cursor = should_draw_host_cursor(loaded.config.ui.host_cursor);
            #[cfg(unix)]
            {
                *remote_image_paste_key = loaded_remote_image_paste_key;
            }
            debug!("reloaded local client config");
        }
        Err(diagnostics) => {
            warn!(diagnostics = ?diagnostics, "failed to reload local client config; keeping current client config");
        }
    }
}

fn handle_notify(
    kind: NotifyKind,
    message: &str,
    body: Option<&str>,
    sound_config: &crate::config::SoundConfig,
) {
    handle_notify_with_notifiers(
        kind,
        message,
        body,
        sound_config,
        crate::terminal_notify::show_notification,
        crate::platform::show_desktop_notification,
    );
}

fn handle_notify_with_notifiers(
    kind: NotifyKind,
    message: &str,
    body: Option<&str>,
    sound_config: &crate::config::SoundConfig,
    mut show_terminal_notification: impl FnMut(&str, Option<&str>) -> io::Result<bool>,
    mut show_system_notification: impl FnMut(&str, Option<&str>) -> io::Result<bool>,
) {
    match kind {
        NotifyKind::Sound => {
            let Some(sound) = sound_from_notify_message(message) else {
                warn!(
                    message = message,
                    "received unknown sound notification from server"
                );
                return;
            };
            if sound_config.enabled {
                crate::sound::play(sound, sound_config);
            }
        }
        NotifyKind::Toast => {
            debug!(
                message = message,
                "received terminal toast notification from server"
            );
            if let Err(err) = show_terminal_notification(message, body) {
                warn!(err = %err, "failed to emit terminal notification");
            }
        }
        NotifyKind::SystemToast => {
            debug!(
                message = message,
                "received system toast notification from server"
            );
            if let Err(err) = show_system_notification(message, body) {
                warn!(err = %err, "failed to emit system notification");
            }
        }
    }
}

fn sound_from_notify_message(message: &str) -> Option<crate::sound::Sound> {
    match message {
        "agent done" => Some(crate::sound::Sound::Done),
        "agent attention" => Some(crate::sound::Sound::Request),
        _ => None,
    }
}

#[cfg(unix)]
fn should_bridge_clipboard_image_paste(
    data: &[u8],
    is_remote_client: bool,
    remote_image_paste_key: Option<(crossterm::event::KeyCode, crossterm::event::KeyModifiers)>,
) -> bool {
    if data == b"\x1b[200~\x1b[201~" {
        return is_remote_client;
    }

    let Some(remote_image_paste_key) = remote_image_paste_key else {
        return false;
    };

    let events = crate::raw_input::parse_raw_input_bytes_sync(data);
    matches!(
        events.as_slice(),
        [crate::raw_input::RawInputEvent::Key(key)]
            if key.kind == crossterm::event::KeyEventKind::Press
                && crate::config::terminal_key_matches_combo(*key, remote_image_paste_key)
    )
}

#[cfg(unix)]
fn read_image_file_from_terminal_drop(
    data: &[u8],
    is_remote_client: bool,
) -> Option<crate::platform::ClipboardImage> {
    let (path, extension) = image_path_from_terminal_drop(data, is_remote_client)?;
    let metadata = std::fs::metadata(&path).ok()?;
    if !metadata.is_file() {
        return None;
    }

    let file = std::fs::File::open(&path).ok()?;
    let bytes =
        match crate::platform::read_limited_reader(file, MAX_CLIPBOARD_IMAGE_PAYLOAD).ok()? {
            crate::platform::LimitedRead::Complete(bytes) => bytes,
            crate::platform::LimitedRead::Empty => return None,
            crate::platform::LimitedRead::Oversized => {
                warn!(
                    max = MAX_CLIPBOARD_IMAGE_PAYLOAD,
                    "local image file drop is too large to bridge"
                );
                return None;
            }
        };

    Some(crate::platform::ClipboardImage { bytes, extension })
}

#[cfg(unix)]
fn image_path_from_terminal_drop(
    data: &[u8],
    is_remote_client: bool,
) -> Option<(std::path::PathBuf, &'static str)> {
    if !is_remote_client {
        return None;
    }

    let bytes = bracketed_paste_payload(data).unwrap_or(data);
    let text = std::str::from_utf8(bytes).ok()?;
    let text = text.trim_end_matches(['\r', '\n']);
    if text.is_empty() || text.contains(['\r', '\n']) {
        return None;
    }

    let text = unescape_terminal_drop_path(strip_matching_path_quotes(text));
    let path = std::path::PathBuf::from(text);
    if !path.is_absolute() {
        return None;
    }

    let extension = recognized_image_extension(path.extension()?.to_str()?)?;
    Some((path, extension))
}

#[cfg(unix)]
fn bracketed_paste_payload(data: &[u8]) -> Option<&[u8]> {
    const START: &[u8] = b"\x1b[200~";
    const END: &[u8] = b"\x1b[201~";
    data.strip_prefix(START)?.strip_suffix(END)
}

#[cfg(unix)]
fn strip_matching_path_quotes(text: &str) -> &str {
    if text.len() < 2 {
        return text;
    }

    let bytes = text.as_bytes();
    match (bytes.first(), bytes.last()) {
        (Some(b'\''), Some(b'\'')) | (Some(b'"'), Some(b'"')) => &text[1..text.len() - 1],
        _ => text,
    }
}

#[cfg(unix)]
fn unescape_terminal_drop_path(text: &str) -> String {
    let mut unescaped = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(escaped) = chars.next() {
                unescaped.push(escaped);
            } else {
                unescaped.push(ch);
            }
        } else {
            unescaped.push(ch);
        }
    }
    unescaped
}

#[cfg(unix)]
fn recognized_image_extension(extension: &str) -> Option<&'static str> {
    if extension.eq_ignore_ascii_case("png") {
        Some("png")
    } else if extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg") {
        Some("jpg")
    } else if extension.eq_ignore_ascii_case("gif") {
        Some("gif")
    } else if extension.eq_ignore_ascii_case("webp") {
        Some("webp")
    } else if extension.eq_ignore_ascii_case("bmp") {
        Some("bmp")
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Clipboard forwarding
// ---------------------------------------------------------------------------

/// Decode a clipboard payload forwarded by the server.
fn decode_clipboard_payload(data: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(data).ok()
}

/// Forwards a clipboard write from the server to the local client clipboard.
fn forward_clipboard(data: &str) {
    let Some(bytes) = decode_clipboard_payload(data) else {
        warn!("received invalid clipboard payload from server");
        return;
    };

    crate::selection::write_osc52_bytes(&bytes);
}

fn window_title_osc(title: Option<&str>) -> Vec<u8> {
    let title = title.unwrap_or("axis");
    let safe_title = title
        .chars()
        .filter(|ch| !matches!(*ch, '\u{1b}' | '\u{7}' | '\u{9c}'))
        .collect::<String>();
    format!("\x1b]0;{safe_title}\x07").into_bytes()
}

fn write_window_title(title: Option<&str>) {
    let _ = io::stdout().write_all(&window_title_osc(title));
}

// ---------------------------------------------------------------------------
// Frame output
// ---------------------------------------------------------------------------

fn write_encoded_frame_with_graphics(
    mut writer: impl io::Write,
    encoded: &[u8],
    graphics: &[u8],
) -> io::Result<()> {
    writer.write_all(encoded)?;
    if graphics.is_empty() {
        return Ok(());
    }

    record_received_kitty_graphics(graphics);
    writer.write_all(b"\x1b7")?;
    writer.write_all(graphics)?;
    writer.write_all(b"\x1b8")
}

fn contains_kitty_graphics_bytes(bytes: &[u8]) -> bool {
    bytes.windows(3).any(|window| window == b"\x1b_G")
}

fn record_received_kitty_graphics(bytes: &[u8]) {
    let ids = kitty_graphics_image_ids(bytes);
    if ids.is_empty() {
        return;
    }
    let set = RECEIVED_KITTY_GRAPHICS_IDS.get_or_init(|| Mutex::new(HashSet::new()));
    if let Ok(mut set) = set.lock() {
        set.extend(ids);
    }
}

fn clear_received_kitty_graphics(mut writer: impl io::Write) -> io::Result<()> {
    let Some(set) = RECEIVED_KITTY_GRAPHICS_IDS.get() else {
        return Ok(());
    };
    let Ok(mut set) = set.lock() else {
        return Ok(());
    };
    for id in set.drain() {
        write!(writer, "\x1b_Ga=d,d=I,i={id},q=2;\x1b\\")?;
    }
    writer.flush()
}

fn kitty_graphics_image_ids(bytes: &[u8]) -> Vec<u32> {
    let mut ids = Vec::new();
    let mut index = 0usize;
    while let Some(start) = find_subslice(&bytes[index..], b"\x1b_G") {
        let command_start = index + start + 3;
        let Some(end) = find_subslice(&bytes[command_start..], b"\x1b\\") else {
            break;
        };
        let command = &bytes[command_start..command_start + end];
        if let Some(id) = kitty_graphics_command_image_id(command) {
            ids.push(id);
        }
        index = command_start + end + 2;
    }
    ids
}

fn kitty_graphics_command_image_id(command: &[u8]) -> Option<u32> {
    let header_end = command
        .iter()
        .position(|byte| *byte == b';')
        .unwrap_or(command.len());
    for part in command[..header_end].split(|byte| *byte == b',') {
        let Some(value) = part.strip_prefix(b"i=") else {
            continue;
        };
        let text = std::str::from_utf8(value).ok()?;
        if let Ok(id) = text.parse::<u32>() {
            return Some(id);
        }
    }
    None
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

// ---------------------------------------------------------------------------
// Resize polling
// ---------------------------------------------------------------------------

fn current_terminal_geometry(kitty_graphics_enabled: bool) -> (u16, u16, u32, u32) {
    let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
    if !kitty_graphics_enabled {
        return (cols, rows, 0, 0);
    }
    let Ok(size) = crossterm::terminal::window_size() else {
        return (cols, rows, 8, 16);
    };
    if size.columns == 0 || size.rows == 0 || size.width == 0 || size.height == 0 {
        return (cols, rows, 8, 16);
    }
    (
        cols,
        rows,
        (size.width as u32 / size.columns as u32).max(1),
        (size.height as u32 / size.rows as u32).max(1),
    )
}

/// Polls the terminal size and sends resize events when it changes.
fn resize_poll_loop(
    resize_tx: tokio::sync::mpsc::Sender<ClientLoopEvent>,
    initial_cols: u16,
    initial_rows: u16,
    kitty_graphics_enabled: bool,
    should_quit: &Arc<AtomicBool>,
) {
    let (_, _, initial_cell_width, initial_cell_height) =
        current_terminal_geometry(kitty_graphics_enabled);
    let mut last_size = (
        initial_cols,
        initial_rows,
        initial_cell_width,
        initial_cell_height,
    );
    while !should_quit.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(100));
        let new_size = current_terminal_geometry(kitty_graphics_enabled);
        if new_size != last_size {
            last_size = new_size;
            if resize_tx
                .blocking_send(ClientLoopEvent::Resize(
                    new_size.0, new_size.1, new_size.2, new_size.3,
                ))
                .is_err()
            {
                break; // Main loop gone.
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Logging
// ---------------------------------------------------------------------------

/// Initialize logging for the client process.
fn query_host_terminal_theme() {
    let _ = write_host_terminal_theme_query(io::stdout());
}

fn should_query_host_terminal_theme() -> bool {
    !cfg!(windows)
}

fn write_host_terminal_theme_query(mut writer: impl io::Write) -> io::Result<()> {
    writer.write_all(crate::terminal_theme::HOST_COLOR_QUERY_SEQUENCE.as_bytes())?;
    writer.flush()
}

fn init_logging() {
    crate::logging::init_file_logging("axis-client.log");
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use interprocess::local_socket::traits::Listener as _;
    use std::ffi::OsString;
    use std::sync::Mutex;

    fn local_stream_pair(name: &str) -> (LocalStream, LocalStream, std::path::PathBuf) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("axis-client-{name}-{}-{nanos}", std::process::id()));
        let listener = crate::ipc::bind_local_listener(&path).unwrap();
        let client = crate::ipc::connect_local_stream(&path).unwrap();
        let server = listener.accept().unwrap();
        (client, server, path)
    }

    fn env_lock() -> &'static Mutex<()> {
        crate::config::test_config_env_lock()
    }

    fn restore_env_var(key: &str, value: Option<OsString>) {
        if let Some(value) = value {
            std::env::set_var(key, value);
        } else {
            std::env::remove_var(key);
        }
    }

    struct EnvVarGuard {
        key: &'static str,
        previous: Option<OsString>,
    }

    impl EnvVarGuard {
        fn set(key: &'static str, value: &str) -> Self {
            let previous = std::env::var_os(key);
            std::env::set_var(key, value);
            Self { key, previous }
        }

        fn remove(key: &'static str) -> Self {
            let previous = std::env::var_os(key);
            std::env::remove_var(key);
            Self { key, previous }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            restore_env_var(self.key, self.previous.clone());
        }
    }

    #[test]
    fn named_remote_switch_can_propagate_source_keybindings() {
        let _lock = env_lock().lock().unwrap();
        let _remote_mode = EnvVarGuard::remove(crate::remote::REMOTE_KEYBINDINGS_ENV_VAR);
        assert!(matches!(
            requested_keybindings(Some(true)),
            ClientKeybindings::Local { .. }
        ));
        assert_eq!(
            requested_keybindings(Some(false)),
            ClientKeybindings::Server
        );
        drop(_remote_mode);
        let _inherited_local = EnvVarGuard::set(crate::remote::REMOTE_KEYBINDINGS_ENV_VAR, "local");
        assert_eq!(
            requested_keybindings(Some(false)),
            ClientKeybindings::Server
        );
    }

    #[test]
    fn named_attach_reports_connection_and_session_context() {
        let _lock = env_lock().lock().unwrap();
        let _local_session = EnvVarGuard::remove(crate::session::SESSION_ENV_VAR);
        let _socket = EnvVarGuard::remove(crate::api::SOCKET_PATH_ENV_VAR);
        let _client_socket =
            EnvVarGuard::remove(crate::server::socket_paths::CLIENT_SOCKET_PATH_ENV_VAR);
        let _connection = EnvVarGuard::set(crate::remote::CONNECTION_CONTEXT_ENV_VAR, "dev");
        let _session = EnvVarGuard::set(crate::remote::SESSION_CONTEXT_ENV_VAR, "review");
        let expected = crate::control_plane::SessionRef {
            connection: "dev".into(),
            session: "review".into(),
        };
        assert_eq!(requested_session_context().unwrap(), Some(expected.clone()));
        assert_eq!(
            current_reconnect_target(Some(&expected)),
            crate::control_plane::ReconnectTarget::session_only(expected)
        );
    }

    #[test]
    fn incomplete_context_is_rejected_before_handshake() {
        let _lock = env_lock().lock().unwrap();
        let _connection = EnvVarGuard::set(crate::remote::CONNECTION_CONTEXT_ENV_VAR, "dev");
        let _session = EnvVarGuard::remove(crate::remote::SESSION_CONTEXT_ENV_VAR);
        assert_eq!(
            requested_session_context().unwrap_err().to_string(),
            "incomplete Axis reconnect context"
        );
    }

    #[test]
    fn local_attach_reconnects_to_active_session() {
        let _lock = env_lock().lock().unwrap();
        let _connection = EnvVarGuard::remove(crate::remote::CONNECTION_CONTEXT_ENV_VAR);
        let _remote_session = EnvVarGuard::remove(crate::remote::SESSION_CONTEXT_ENV_VAR);
        let _socket = EnvVarGuard::remove(crate::api::SOCKET_PATH_ENV_VAR);
        let _client_socket =
            EnvVarGuard::remove(crate::server::socket_paths::CLIENT_SOCKET_PATH_ENV_VAR);
        let _local_session = EnvVarGuard::set(crate::session::SESSION_ENV_VAR, "work");
        assert_eq!(
            current_reconnect_target(None),
            crate::control_plane::ReconnectTarget::session_only(crate::control_plane::SessionRef {
                connection: "local".into(),
                session: "work".into(),
            })
        );
    }

    #[test]
    fn reconnect_start_authority_is_explicit() {
        assert_ne!(
            ReconnectAttachmentAuthority::ExistingOnly,
            ReconnectAttachmentAuthority::CurrentSessionResetMayStart
        );
    }

    #[test]
    fn invalid_reconnect_target_is_rejected_before_attachment() {
        let error = match prepare_reconnect_attachment(
            crate::control_plane::ReconnectTarget {
                session: crate::control_plane::SessionRef {
                    connection: "local".into(),
                    session: "work".into(),
                },
                workspace_id: Some("".into()),
            },
            ReconnectAttachmentAuthority::ExistingOnly,
            80,
            24,
            RenderEncoding::SemanticFrame,
            MAX_FRAME_SIZE,
        ) {
            Ok(_) => panic!("invalid target should fail"),
            Err(error) => error,
        };
        assert_eq!(error.to_string(), "invalid reconnect target");
    }

    #[test]
    fn windows_and_unix_handshake_reads_have_deadline() {
        let (mut client, server, path) = local_stream_pair("handshake-deadline");
        let started = std::time::Instant::now();
        let error = read_server_message_with_timeout(
            &mut client,
            MAX_FRAME_SIZE,
            Duration::from_millis(25),
        )
        .unwrap_err();
        assert!(matches!(
            error,
            protocol::FramingError::Io(ref error)
                if matches!(error.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock)
        ));
        assert!(started.elapsed() < Duration::from_secs(1));
        drop(server);
        drop(client);
        let _ = std::fs::remove_file(path);
    }

    #[cfg(unix)]
    #[test]
    fn event_loop_write_has_hard_deadline() {
        let (mut client, _server, path) = local_stream_pair("write-deadline");
        let message = ClientMessage::Input {
            data: vec![b'x'; 4 * 1024 * 1024],
        };
        let started = std::time::Instant::now();
        let error = write_to_server_with_timeout(&mut client, &message, Duration::from_millis(25))
            .unwrap_err();
        assert!(matches!(
            error.kind(),
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
        ));
        assert!(started.elapsed() < Duration::from_secs(1));
        let _ = std::fs::remove_file(path);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn slow_reconnect_preparation_does_not_block_client_events() {
        let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(4);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(0);
        let target = crate::control_plane::ReconnectTarget {
            session: crate::control_plane::SessionRef {
                connection: "slow".into(),
                session: "work".into(),
            },
            workspace_id: Some("workspace-1".into()),
        };
        spawn_reconnect_preparation(event_tx.clone(), 7, 1, 2, target.clone(), move || {
            release_rx.recv().unwrap();
            Err("slow attachment failed".into())
        });

        event_tx.send(ClientLoopEvent::Timer).await.unwrap();
        assert!(matches!(
            tokio::time::timeout(Duration::from_millis(100), event_rx.recv())
                .await
                .unwrap(),
            Some(ClientLoopEvent::Timer)
        ));

        release_tx.send(()).unwrap();
        assert!(matches!(
            tokio::time::timeout(Duration::from_millis(100), event_rx.recv())
                .await
                .unwrap(),
            Some(ClientLoopEvent::ReconnectPrepared {
                source_generation: 7,
                target: prepared_target,
                result: Err(_),
                ..
            }) if prepared_target == target
        ));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn slow_control_plane_work_does_not_block_client_events() {
        let (event_tx, mut event_rx) = tokio::sync::mpsc::channel(4);
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel(0);
        let worker = spawn_control_plane_worker_with(event_tx.clone(), move |_| {
            release_rx.recv().unwrap();
            (None, None, None)
        });
        worker
            .try_send((9, 1, 2, 3, ClientControlPlaneOperation::Refresh))
            .unwrap();

        event_tx.send(ClientLoopEvent::Timer).await.unwrap();
        assert!(matches!(
            tokio::time::timeout(Duration::from_millis(100), event_rx.recv())
                .await
                .unwrap(),
            Some(ClientLoopEvent::Timer)
        ));

        release_tx.send(()).unwrap();
        assert!(matches!(
            tokio::time::timeout(Duration::from_millis(100), event_rx.recv())
                .await
                .unwrap(),
            Some(ClientLoopEvent::ControlPlaneCompleted {
                generation: 9,
                client_id: 1,
                epoch: 2,
                request_id: 3,
                ..
            })
        ));
    }

    #[test]
    fn completion_branch_forwards_reconnect_when_not_resetting() {
        let target = crate::control_plane::SessionRef {
            connection: "remote".into(),
            session: "work".into(),
        };
        let message = control_plane_result_message(7, 8, 9, None, Some(target.clone()), None);
        let mut resetting = false;
        let mut reconnecting = false;

        let action = control_plane_completion_action(
            &mut resetting,
            &mut reconnecting,
            Some(target.clone()),
            message,
        );

        assert!(matches!(
            action,
            ControlPlaneCompletionAction::Forward(ClientMessage::ControlPlaneResult {
                reconnect: Some(actual),
                ..
            }) if actual == target
        ));
    }

    #[test]
    fn completion_branch_starts_reconnect_during_reset() {
        let target = crate::control_plane::SessionRef {
            connection: "remote".into(),
            session: "work".into(),
        };
        let mut resetting = true;
        let mut reconnecting = false;

        let action = control_plane_completion_action(
            &mut resetting,
            &mut reconnecting,
            Some(target.clone()),
            control_plane_result_message(7, 8, 9, None, Some(target.clone()), None),
        );

        assert!(matches!(
            action,
            ControlPlaneCompletionAction::PrepareReconnect(actual) if actual == target
        ));
        assert!(reconnecting);
        assert!(resetting);
    }

    #[test]
    fn control_plane_completion_keeps_reconnect_target_in_outgoing_result() {
        let target = crate::control_plane::SessionRef {
            connection: "remote".into(),
            session: "work".into(),
        };
        let message = control_plane_result_message(7, 8, 9, None, Some(target.clone()), None);
        assert!(matches!(
            message,
            ClientMessage::ControlPlaneResult {
                client_id: 7,
                epoch: 8,
                request_id: 9,
                reconnect: Some(actual),
                error: None,
                ..
            } if actual == target
        ));
    }

    #[test]
    fn client_control_plane_reset_returns_fresh_reconnect_target() {
        let _lock = env_lock().lock().unwrap();
        let root = std::env::temp_dir().join(format!(
            "axis-client-reset-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let config_path = root.join("config.toml");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&config_path, "").unwrap();
        let _config = EnvVarGuard::set(
            crate::config::CONFIG_PATH_ENV_VAR,
            config_path.to_str().unwrap(),
        );
        let _xdg = EnvVarGuard::set("XDG_CONFIG_HOME", root.to_str().unwrap());
        let session_dir = crate::session::data_dir_for(Some("work"));
        std::fs::create_dir_all(&session_dir).unwrap();
        std::fs::write(session_dir.join("session.json"), "saved").unwrap();
        let target = crate::control_plane::SessionRef {
            connection: "local".into(),
            session: "work".into(),
        };

        let (catalog, reconnect, error) =
            execute_control_plane_operation(ClientControlPlaneOperation::ResetSession {
                session: target.clone(),
                reconnect: true,
            });

        assert!(catalog.is_none());
        assert_eq!(reconnect, Some(target));
        assert!(error.is_none(), "{error:?}");
        assert!(!session_dir.join("session.json").exists());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn client_control_plane_connection_add_writes_client_config() {
        let _lock = env_lock().lock().unwrap();
        let config_path = std::env::temp_dir().join(format!(
            "axis-client-control-plane-{}-{}.toml",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _config = EnvVarGuard::set(
            crate::config::CONFIG_PATH_ENV_VAR,
            config_path.to_str().unwrap(),
        );

        let (_, _, error) =
            execute_control_plane_operation(ClientControlPlaneOperation::AddConnection {
                name: "build".into(),
                transport: crate::control_plane::RemoteTransport::Openssh,
                target: "dev@example.test".into(),
                propagate_keybindings: true,
                auto_forward_ports: false,
            });

        assert!(error.is_none(), "{error:?}");
        assert!(matches!(
            crate::config::Config::load().config.connections.get("build"),
            Some(crate::control_plane::ConnectionConfig::Remote { target, .. })
                if target == "dev@example.test"
        ));
        let _ = std::fs::remove_file(config_path);
    }

    #[test]
    fn windows_virtual_terminal_input_mode_sets_only_vti_bit() {
        assert_eq!(windows_virtual_terminal_input_mode(0x01f0), 0x03f0);
        assert_eq!(windows_virtual_terminal_input_mode(0x03f0), 0x03f0);
    }

    struct EnvVarsRemovedGuard {
        previous: Vec<(&'static str, Option<OsString>)>,
    }

    impl EnvVarsRemovedGuard {
        fn new(keys: &[&'static str]) -> Self {
            let previous: Vec<_> = keys
                .iter()
                .map(|key| (*key, std::env::var_os(key)))
                .collect();
            for key in keys {
                std::env::remove_var(key);
            }
            Self { previous }
        }
    }

    impl Drop for EnvVarsRemovedGuard {
        fn drop(&mut self) {
            for (key, value) in self.previous.clone() {
                restore_env_var(key, value);
            }
        }
    }

    #[test]
    fn host_cursor_policy_auto_uses_platform_default() {
        assert_eq!(
            should_draw_host_cursor(crate::config::HostCursorModeConfig::Auto),
            crate::platform::should_draw_host_cursor_by_default()
        );
    }

    #[test]
    fn host_cursor_policy_native_and_drawn_override_auto_detection() {
        let _guard = env_lock().lock().unwrap();
        let _env = EnvVarGuard::set("TERM_PROGRAM", "WezTerm");

        assert!(!should_draw_host_cursor(
            crate::config::HostCursorModeConfig::Native
        ));
        assert!(should_draw_host_cursor(
            crate::config::HostCursorModeConfig::Drawn
        ));
    }

    #[cfg(unix)]
    #[test]
    fn remote_image_paste_key_loads_before_a_dynamic_remote_switch() {
        let _guard = env_lock().lock().unwrap();
        let _remote_mode = EnvVarGuard::remove(crate::remote::REMOTE_KEYBINDINGS_ENV_VAR);
        let config = crate::config::Config::default();

        assert_eq!(
            client_remote_image_paste_key(&config),
            Some(crate::config::parse_key_combo("ctrl+v").unwrap())
        );
    }

    #[cfg(unix)]
    #[test]
    fn clipboard_image_paste_bridge_triggers_on_configured_key_and_empty_paste() {
        let ctrl_v = crate::config::parse_key_combo("ctrl+v").unwrap();
        assert!(should_bridge_clipboard_image_paste(
            &[0x16],
            true,
            Some(ctrl_v)
        ));
        assert!(should_bridge_clipboard_image_paste(
            b"\x1b[118;5u",
            true,
            Some(ctrl_v)
        ));
        assert!(should_bridge_clipboard_image_paste(
            b"\x1b[200~\x1b[201~",
            true,
            None
        ));
        assert!(!should_bridge_clipboard_image_paste(
            b"\x1b[200~\x1b[201~",
            false,
            Some(ctrl_v)
        ));
        assert!(!should_bridge_clipboard_image_paste(
            b"\x1b[200~text\x1b[201~",
            true,
            Some(ctrl_v)
        ));
        assert!(!should_bridge_clipboard_image_paste(&[0x16], true, None));
        assert!(!should_bridge_clipboard_image_paste(
            b"v",
            true,
            Some(ctrl_v)
        ));
    }

    #[cfg(unix)]
    struct TempImageFile {
        path: std::path::PathBuf,
    }

    #[cfg(unix)]
    impl TempImageFile {
        fn new(extension: &str, bytes: &[u8]) -> Self {
            Self::with_name_fragment("test", extension, bytes)
        }

        fn with_name_fragment(name_fragment: &str, extension: &str, bytes: &[u8]) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "axis-client-drop-{name_fragment}-{}-{nanos}.{extension}",
                std::process::id()
            ));
            std::fs::write(&path, bytes).unwrap();
            Self { path }
        }
    }

    #[cfg(unix)]
    impl Drop for TempImageFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.path);
        }
    }

    #[cfg(unix)]
    #[test]
    fn remote_image_file_drop_bridge_reads_bracketed_absolute_image_path() {
        let file = TempImageFile::new("PNG", b"image-bytes");
        let input = format!("\x1b[200~{}\x1b[201~", file.path.display());

        let image = read_image_file_from_terminal_drop(input.as_bytes(), true).unwrap();

        assert_eq!(image.extension, "png");
        assert_eq!(image.bytes, b"image-bytes");
    }

    #[cfg(unix)]
    #[test]
    fn remote_image_file_drop_bridge_reads_plain_quoted_path_with_newline() {
        let file = TempImageFile::new("jpeg", b"jpeg-bytes");
        let input = format!("'{}'\n", file.path.display());

        let image = read_image_file_from_terminal_drop(input.as_bytes(), true).unwrap();

        assert_eq!(image.extension, "jpg");
        assert_eq!(image.bytes, b"jpeg-bytes");
    }

    #[cfg(unix)]
    #[test]
    fn remote_image_file_drop_bridge_unescapes_spaces_in_paths() {
        let file = TempImageFile::with_name_fragment("space test", "png", b"image-bytes");
        let escaped_path = file.path.display().to_string().replace(' ', "\\ ");

        let image = read_image_file_from_terminal_drop(escaped_path.as_bytes(), true).unwrap();

        assert_eq!(image.extension, "png");
        assert_eq!(image.bytes, b"image-bytes");
    }

    #[cfg(unix)]
    #[test]
    fn remote_image_file_drop_bridge_ignores_non_remote_and_non_image_input() {
        let file = TempImageFile::new("png", b"image-bytes");
        let path = file.path.display().to_string();

        assert!(read_image_file_from_terminal_drop(path.as_bytes(), false).is_none());
        assert!(read_image_file_from_terminal_drop(b"relative.png\n", true).is_none());
        assert!(read_image_file_from_terminal_drop(b"/tmp/file.txt\n", true).is_none());
        assert!(read_image_file_from_terminal_drop(
            format!("{}\nextra", file.path.display()).as_bytes(),
            true
        )
        .is_none());
    }

    #[test]
    fn graphics_bytes_are_written_after_blit_with_saved_cursor() {
        let mut output = Vec::new();
        write_encoded_frame_with_graphics(
            &mut output,
            b"\x1b[?2026htext\x1b[?2026lcursor",
            b"graphics",
        )
        .unwrap();

        assert_eq!(
            output,
            b"\x1b[?2026htext\x1b[?2026lcursor\x1b7graphics\x1b8"
        );
    }

    #[test]
    fn empty_graphics_writes_only_blit_frame() {
        let mut output = Vec::new();
        write_encoded_frame_with_graphics(&mut output, b"text", b"").unwrap();

        assert_eq!(output, b"text");
    }

    #[test]
    fn terminal_frame_kitty_detection_matches_apc_prefix() {
        assert!(contains_kitty_graphics_bytes(b"text\x1b_Ga=p;\x1b\\"));
        assert!(!contains_kitty_graphics_bytes(b"text\x1b[?2026h"));
    }

    #[test]
    fn kitty_graphics_image_id_parser_tracks_axis_ids_only() {
        let ids = kitty_graphics_image_ids(
            b"text\x1b_Ga=t,t=d,f=32,s=1,v=1,i=10023,q=2;AAAA\x1b\\\x1b_Ga=p,i=10023,p=7;\x1b\\",
        );
        assert_eq!(ids, vec![10023, 10023]);
    }

    #[test]
    fn kitty_graphics_cleanup_deletes_tracked_images_not_all_images() {
        record_received_kitty_graphics(b"\x1b_Ga=t,i=123,q=2;AAAA\x1b\\");
        let mut output = Vec::new();
        clear_received_kitty_graphics(&mut output).unwrap();
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("a=d,d=I,i=123"));
        assert!(!text.contains("d=A"));
    }

    #[test]
    fn write_host_terminal_theme_query_emits_osc_queries() {
        let mut output = Vec::new();
        write_host_terminal_theme_query(&mut output).unwrap();
        assert_eq!(
            output,
            crate::terminal_theme::HOST_COLOR_QUERY_SEQUENCE.as_bytes()
        );
    }

    #[test]
    fn write_host_color_scheme_report_mode_emits_mode_sequences() {
        let mut output = Vec::new();
        write_host_color_scheme_report_mode(&mut output, true).unwrap();
        write_host_color_scheme_report_mode(&mut output, false).unwrap();

        let mut expected = Vec::new();
        expected.extend_from_slice(
            crate::terminal_theme::HOST_COLOR_SCHEME_REPORT_ENABLE_SEQUENCE.as_bytes(),
        );
        expected.extend_from_slice(
            crate::terminal_theme::HOST_COLOR_SCHEME_REPORT_DISABLE_SEQUENCE.as_bytes(),
        );
        assert_eq!(output, expected);
    }

    #[test]
    fn color_scheme_change_event_requests_host_theme_query() {
        let events = crate::raw_input::parse_raw_input_bytes_sync(b"\x1b[?997;1n");

        assert!(crate::raw_input::events_require_host_terminal_theme_query(
            &events
        ));
    }

    #[test]
    fn host_terminal_theme_query_is_disabled_on_windows() {
        assert_eq!(should_query_host_terminal_theme(), !cfg!(windows));
    }

    #[test]
    fn color_scheme_reports_are_enabled_only_for_full_clients() {
        assert_eq!(
            should_enable_host_color_scheme_reports(true),
            !cfg!(windows)
        );
        assert!(!should_enable_host_color_scheme_reports(false));
    }

    #[test]
    fn terminal_restore_postlude_restores_visible_default_cursor() {
        let mut output = Vec::new();
        write_terminal_restore_postlude(&mut output, false).unwrap();
        assert_eq!(output, b"\x1b[?25h\x1b[0 q");
    }

    #[test]
    fn terminal_restore_postlude_disables_color_scheme_reports_when_enabled() {
        let mut output = Vec::new();
        write_terminal_restore_postlude(&mut output, true).unwrap();

        let mut expected = Vec::new();
        expected.extend_from_slice(
            crate::terminal_theme::HOST_COLOR_SCHEME_REPORT_DISABLE_SEQUENCE.as_bytes(),
        );
        expected.extend_from_slice(b"\x1b[?25h\x1b[0 q");
        assert_eq!(output, expected);
    }

    #[cfg(unix)]
    #[test]
    fn attach_escape_detaches_on_prefix_q() {
        let mut escape = AttachEscapeState::default();
        assert!(matches!(
            escape.filter_input(vec![0x02], 24, 3),
            AttachInputAction::None
        ));
        assert!(matches!(
            escape.filter_input(vec![b'q'], 24, 3),
            AttachInputAction::Detach
        ));
    }

    #[cfg(unix)]
    #[test]
    fn attach_escape_sends_literal_prefix_on_double_prefix() {
        let mut escape = AttachEscapeState::default();
        assert!(matches!(
            escape.filter_input(vec![0x02], 24, 3),
            AttachInputAction::None
        ));
        match escape.filter_input(vec![0x02], 24, 3) {
            AttachInputAction::Forward(bytes) => assert_eq!(bytes, vec![0x02]),
            other => panic!("expected forwarded prefix, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn attach_escape_forwards_prefix_before_non_escape_key() {
        let mut escape = AttachEscapeState::default();
        assert!(matches!(
            escape.filter_input(vec![b'a', 0x02], 24, 3),
            AttachInputAction::Forward(bytes) if bytes == b"a"
        ));
        match escape.filter_input(vec![b'x'], 24, 3) {
            AttachInputAction::Forward(bytes) => assert_eq!(bytes, vec![0x02, b'x']),
            other => panic!("expected forwarded bytes, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn attach_escape_turns_wheel_into_scroll_action() {
        let mut escape = AttachEscapeState::default();
        match escape.filter_input(b"\x1b[<64;11;6M".to_vec(), 24, 7) {
            AttachInputAction::Scroll {
                source,
                direction,
                lines,
                column,
                row,
                ..
            } => {
                assert_eq!(source, AttachScrollSource::Wheel);
                assert_eq!(direction, AttachScrollDirection::Up);
                assert_eq!(lines, 7);
                assert_eq!(column, Some(10));
                assert_eq!(row, Some(5));
            }
            other => panic!("expected scroll action, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn attach_escape_swallows_non_wheel_mouse_reports() {
        let mut escape = AttachEscapeState::default();
        assert!(matches!(
            escape.filter_input(b"\x1b[<0;11;6M".to_vec(), 24, 7),
            AttachInputAction::None
        ));
    }

    #[cfg(unix)]
    #[test]
    fn attach_escape_turns_plain_page_keys_into_scroll_actions() {
        let mut escape = AttachEscapeState::default();
        match escape.filter_input(b"\x1b[5~".to_vec(), 12, 3) {
            AttachInputAction::Scroll {
                source,
                direction,
                lines,
                ..
            } => {
                assert_eq!(
                    source,
                    AttachScrollSource::PageKey {
                        input: b"\x1b[5~".to_vec()
                    }
                );
                assert_eq!(direction, AttachScrollDirection::Up);
                assert_eq!(lines, 11);
            }
            other => panic!("expected page-up scroll action, got {other:?}"),
        }

        match escape.filter_input(b"\x1b[6~".to_vec(), 12, 3) {
            AttachInputAction::Scroll {
                source,
                direction,
                lines,
                ..
            } => {
                assert_eq!(
                    source,
                    AttachScrollSource::PageKey {
                        input: b"\x1b[6~".to_vec()
                    }
                );
                assert_eq!(direction, AttachScrollDirection::Down);
                assert_eq!(lines, 11);
            }
            other => panic!("expected page-down scroll action, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn attach_escape_forwards_modified_page_key() {
        let mut escape = AttachEscapeState::default();
        match escape.filter_input(b"\x1b[5;5~".to_vec(), 12, 3) {
            AttachInputAction::Forward(bytes) => assert_eq!(bytes, b"\x1b[5;5~"),
            other => panic!("expected modified page key to forward, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn live_handoff_swaps_transport_and_releases_old_bridge() {
        use std::sync::atomic::AtomicBool;

        let _guard = env_lock().lock().unwrap();
        let marker = std::env::temp_dir().join(format!(
            "axis-live-handoff-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _marker_env = EnvVarGuard::set(
            crate::remote::HANDOFF_READY_MARKER_ENV_VAR,
            marker.as_os_str().to_string_lossy().as_ref(),
        );
        let (client, mut old_server, old_path) = local_stream_pair("live-handoff-old");
        let old_closed = Arc::new(AtomicBool::new(false));
        let old_closed_worker = old_closed.clone();
        std::thread::spawn(move || {
            protocol::write_message(
                &mut old_server,
                &ServerMessage::ServerShutdown {
                    disposition: crate::protocol::ShutdownDisposition::LiveHandoff,
                    reason: Some("update".into()),
                },
            )
            .unwrap();
            let mut byte = [0];
            old_closed_worker.store(old_server.read(&mut byte).unwrap() == 0, Ordering::Release);
        });

        let replacement_dropped = Arc::new(AtomicBool::new(false));
        let dropped = replacement_dropped.clone();
        *LIVE_HANDOFF_TEST_PREPARE
            .get_or_init(|| std::sync::Mutex::new(None))
            .lock()
            .unwrap() = Some(Box::new(move || {
            let (mut next_client, mut next_server, next_path) =
                local_stream_pair("live-handoff-next");
            let _ = std::fs::remove_file(next_path);
            write_to_server(
                &mut next_client,
                &ClientMessage::ReconnectArrived {
                    target: crate::control_plane::ReconnectTarget::session_only(
                        crate::control_plane::SessionRef {
                            connection: "local".into(),
                            session: "test".into(),
                        },
                    ),
                },
            )
            .map_err(|error| error.to_string())?;
            let arrived: ClientMessage = protocol::read_message(&mut next_server, MAX_FRAME_SIZE)
                .map_err(|error| error.to_string())?;
            assert!(matches!(arrived, ClientMessage::ReconnectArrived { .. }));
            protocol::write_message(
                &mut next_server,
                &ServerMessage::ReconnectAccepted { error: None },
            )
            .map_err(|error| error.to_string())?;
            let pending = await_reconnect_accepted(&mut next_client, MAX_FRAME_SIZE)?;
            protocol::write_message(
                &mut next_server,
                &ServerMessage::ServerShutdown {
                    disposition: crate::protocol::ShutdownDisposition::Terminal,
                    reason: Some("done".into()),
                },
            )
            .map_err(|error| error.to_string())?;
            Ok((
                crate::connection::ClientAttachment::test_fake(
                    "/tmp/axis-live-handoff-test.sock".into(),
                    dropped,
                ),
                next_client,
                pending,
                None,
            ))
        }));

        let result = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(run_client_loop(
                client,
                80,
                24,
                Arc::new(AtomicBool::new(false)),
                ClientLoopConfig {
                    sound_config: Default::default(),
                    mouse_scroll_lines: 3,
                    redraw_on_focus_gained: false,
                    host_cursor: Default::default(),
                    kitty_graphics_enabled: false,
                    mouse_capture_active: false,
                    remote_image_paste_key: None,
                },
                RenderEncoding::SemanticFrame,
                None,
                Vec::new(),
                crate::control_plane::ReconnectTarget::session_only(
                    crate::control_plane::SessionRef {
                        connection: "local".into(),
                        session: "test".into(),
                    },
                ),
                None,
            ));

        assert!(matches!(result, Err(ClientError::LiveHandoffReexec(_))));
        assert!(marker.exists(), "replacement must signal bridge release");
        for _ in 0..100 {
            if old_closed.load(Ordering::Acquire) {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(old_closed.load(Ordering::Acquire));
        assert!(replacement_dropped.load(Ordering::Acquire));
        let _ = std::fs::remove_file(marker);
        let _ = std::fs::remove_file(old_path);
    }

    #[test]
    fn live_handoff_reconnect_retries_until_success() {
        let mut attempts = 0;
        let mut delays = Vec::new();
        let result = retry_live_handoff_reconnect(
            4,
            || {
                attempts += 1;
                (attempts == 3)
                    .then_some("connected")
                    .ok_or_else(|| "not ready".into())
            },
            |delay| delays.push(delay),
        );

        assert_eq!(result.as_deref(), Ok("connected"));
        assert_eq!(attempts, 3);
        assert_eq!(
            delays,
            [Duration::from_millis(100), Duration::from_millis(200)]
        );
    }

    #[test]
    fn live_handoff_reconnect_failure_is_bounded() {
        let mut attempts = 0;
        let result = retry_live_handoff_reconnect::<()>(
            3,
            || {
                attempts += 1;
                Err(format!("failure {attempts}").into())
            },
            |_| {},
        );

        assert_eq!(attempts, 3);
        assert_eq!(result, Err(ReconnectFailure::Other("failure 3".into())));
    }

    #[test]
    fn live_handoff_framing_failure_stops_retrying_for_reexec() {
        let mut attempts = 0;
        let result = retry_live_handoff_reconnect::<()>(
            3,
            || {
                attempts += 1;
                Err(ReconnectFailure::ReexecEligible("unexpected eof".into()))
            },
            |_| {},
        );

        assert_eq!(attempts, 3);
        assert_eq!(
            result,
            Err(ReconnectFailure::ReexecEligible("unexpected eof".into()))
        );
    }

    #[test]
    fn live_handoff_protocol_mismatch_stops_retrying_for_reexec() {
        let mut attempts = 0;
        let result = retry_live_handoff_reconnect::<()>(
            3,
            || {
                attempts += 1;
                Err(ReconnectFailure::IncompatibleProtocol("wire 20".into()))
            },
            |_| panic!("protocol mismatch must not be retried"),
        );

        assert_eq!(attempts, 1);
        assert_eq!(
            result,
            Err(ReconnectFailure::IncompatibleProtocol("wire 20".into()))
        );
    }

    #[test]
    fn reconnect_rejection_is_reexec_eligible_only_for_protocol_mismatch() {
        for version in [PROTOCOL_VERSION - 1, PROTOCOL_VERSION + 1] {
            assert_eq!(
                classify_reconnect_handshake_rejection(version, format!("wire {version}")),
                ReconnectFailure::IncompatibleProtocol(format!("wire {version}"))
            );
        }
    }

    #[test]
    fn same_protocol_reconnect_rejection_is_an_ordinary_failure_and_never_execs() {
        let rejection =
            classify_reconnect_handshake_rejection(PROTOCOL_VERSION, "keybinding rejected".into());
        assert_eq!(
            rejection,
            ReconnectFailure::Other("keybinding rejected".into())
        );

        let launch = ClientLaunchContext {
            executable: "/opt/axis/bin/axis".into(),
            args: vec!["axis".into()],
            reexec_attempted: false,
        };
        assert!(!should_reexec_after_handoff(
            &ClientError::LiveHandoffFailed(rejection.to_string()),
            &launch
        ));
    }

    #[test]
    fn contextual_attach_sends_provisional_hello_before_exact_target() {
        let context = crate::control_plane::SessionRef {
            connection: "remote".into(),
            session: "work".into(),
        };
        let target = crate::control_plane::ReconnectTarget::session_only(context.clone());
        let (mut client, mut server, path) = local_stream_pair("contextual-attach-hello");
        let expected_target = target.clone();
        let recorder = std::thread::spawn(move || {
            let hello: ClientMessage = protocol::read_message(&mut server, MAX_FRAME_SIZE).unwrap();
            assert!(matches!(
                hello,
                ClientMessage::Hello {
                    launch_mode: ClientLaunchMode::ProvisionalReconnect,
                    ..
                }
            ));
            protocol::write_message(
                &mut server,
                &ServerMessage::Welcome {
                    version: PROTOCOL_VERSION,
                    encoding: RenderEncoding::SemanticFrame,
                    error: None,
                    port_forward: None,
                },
            )
            .unwrap();
            let arrived: ClientMessage =
                protocol::read_message(&mut server, MAX_FRAME_SIZE).unwrap();
            assert_eq!(
                arrived,
                ClientMessage::ReconnectArrived {
                    target: expected_target
                }
            );
        });

        do_handshake_with_launch_mode(
            &mut client,
            80,
            24,
            0,
            0,
            RenderEncoding::SemanticFrame,
            initial_launch_mode(false, Some(&context)),
            Some(false),
            false,
        )
        .unwrap();
        write_to_server(&mut client, &ClientMessage::ReconnectArrived { target }).unwrap();
        recorder.join().unwrap();
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn initial_launch_mode_preserves_attach_precedence() {
        let context = crate::control_plane::SessionRef {
            connection: "remote".into(),
            session: "work".into(),
        };
        assert_eq!(
            initial_launch_mode(false, Some(&context)),
            ClientLaunchMode::ProvisionalReconnect
        );
        assert_eq!(
            initial_launch_mode(true, Some(&context)),
            ClientLaunchMode::TerminalAttach
        );
        assert_eq!(initial_launch_mode(false, None), ClientLaunchMode::App);
    }

    #[test]
    fn staged_client_reexec_requires_live_handoff_and_is_one_shot() {
        let mut launch = ClientLaunchContext {
            executable: "/opt/axis/bin/axis".into(),
            args: ["axis", "client", "--session", "secret-value"]
                .into_iter()
                .map(std::ffi::OsString::from)
                .collect(),
            reexec_attempted: false,
        };
        let handoff_reconnect = ClientError::LiveHandoffReexec("accepted".into());
        let handoff_mismatch = ClientError::LiveHandoffProtocolMismatch("wire 20".into());
        let ordinary_mismatch = ClientError::HandshakeRejected {
            version: 20,
            error: "wire 20".into(),
        };

        assert!(should_reexec_after_handoff(&handoff_reconnect, &launch));
        assert!(should_reexec_after_handoff(&handoff_mismatch, &launch));
        assert!(!should_reexec_after_handoff(&ordinary_mismatch, &launch));
        assert_eq!(
            launch.executable,
            std::path::Path::new("/opt/axis/bin/axis")
        );
        assert_eq!(launch.args[2], "--session");
        assert_eq!(launch.args[3], "secret-value");

        launch.reexec_attempted = true;
        assert!(!should_reexec_after_handoff(&handoff_reconnect, &launch));
        assert!(!should_reexec_after_handoff(&handoff_mismatch, &launch));
    }

    #[test]
    fn client_error_display_connection_failed() {
        let err = ClientError::ConnectionFailed(io::Error::new(
            io::ErrorKind::ConnectionRefused,
            "connection refused",
        ));
        let msg = err.to_string();
        assert!(
            msg.contains("failed to connect to server"),
            "should mention connection failure: {msg}"
        );
        assert!(
            msg.contains("axis server"),
            "should suggest starting server: {msg}"
        );
    }

    #[test]
    fn client_error_display_handshake_rejected() {
        let err = ClientError::HandshakeRejected {
            version: 1,
            error: "incompatible".into(),
        };
        let msg = err.to_string();
        assert!(
            msg.contains("rejected handshake"),
            "should mention rejection: {msg}"
        );
        assert!(msg.contains("incompatible"), "should include error: {msg}");
    }

    #[test]
    fn client_error_display_live_handoff_failure_has_local_reattach_hint() {
        let _guard = env_lock().lock().unwrap();
        let _env = EnvVarsRemovedGuard::new(&[
            crate::remote::REATTACH_COMMAND_ENV_VAR,
            crate::session::SESSION_ENV_VAR,
        ]);
        let message = ClientError::LiveHandoffFailed("timed out".into()).to_string();
        assert!(message.contains("timed out"));
        assert!(message.contains("Run `axis` to reattach"));
    }

    #[test]
    fn client_error_display_server_shutdown() {
        let err = ClientError::ServerShutdown {
            reason: Some("maintenance".into()),
        };
        let msg = err.to_string();
        assert!(
            msg.contains("server shut down"),
            "should mention shutdown: {msg}"
        );
        assert!(msg.contains("maintenance"), "should include reason: {msg}");
    }

    #[test]
    fn client_error_display_server_shutdown_no_reason() {
        let err = ClientError::ServerShutdown { reason: None };
        let msg = err.to_string();
        assert!(
            msg.contains("server shut down"),
            "should mention shutdown: {msg}"
        );
    }

    #[test]
    fn client_error_display_detached_default_session_reattach_hint() {
        let _guard = env_lock().lock().unwrap();
        let _env = EnvVarsRemovedGuard::new(&[
            crate::remote::REATTACH_COMMAND_ENV_VAR,
            crate::session::SESSION_ENV_VAR,
        ]);
        let err = ClientError::ServerShutdown {
            reason: Some("detached".into()),
        };
        let msg = err.to_string();
        assert!(
            msg.contains("Run `axis` to reattach"),
            "should suggest default reattach command: {msg}"
        );
    }

    #[test]
    fn client_error_display_detached_named_session_reattach_hint() {
        let _guard = env_lock().lock().unwrap();
        let _remote_env = EnvVarsRemovedGuard::new(&[crate::remote::REATTACH_COMMAND_ENV_VAR]);
        let _session_env = EnvVarGuard::set(crate::session::SESSION_ENV_VAR, "work");
        let err = ClientError::ServerShutdown {
            reason: Some("detached".into()),
        };
        let msg = err.to_string();
        assert!(
            msg.contains("Run `axis session attach work` to reattach"),
            "should suggest named session reattach command: {msg}"
        );
    }

    #[test]
    fn client_error_display_detached_remote_reattach_hint_takes_precedence() {
        let _guard = env_lock().lock().unwrap();
        let _remote_env = EnvVarGuard::set(
            crate::remote::REATTACH_COMMAND_ENV_VAR,
            "axis --remote host --session work",
        );
        let _session_env = EnvVarGuard::set(crate::session::SESSION_ENV_VAR, "work");
        let err = ClientError::ServerShutdown {
            reason: Some("detached".into()),
        };
        let msg = err.to_string();
        assert!(
            msg.contains("Run `axis --remote host --session work` to reattach"),
            "should prefer remote reattach command: {msg}"
        );
    }

    #[test]
    fn client_error_display_connection_lost() {
        let _guard = env_lock().lock().unwrap();
        let _env = EnvVarsRemovedGuard::new(&[crate::remote::REATTACH_COMMAND_ENV_VAR]);
        let err =
            ClientError::ConnectionLost(io::Error::new(io::ErrorKind::BrokenPipe, "broken pipe"));
        let msg = err.to_string();
        assert!(
            msg.contains("lost connection to server"),
            "should mention lost connection: {msg}"
        );
    }

    #[test]
    fn client_error_display_remote_connection_lost_has_reattach_hint() {
        let _guard = env_lock().lock().unwrap();
        let _remote_env = EnvVarGuard::set(
            crate::remote::REATTACH_COMMAND_ENV_VAR,
            "axis --remote host --session work",
        );
        let err =
            ClientError::ConnectionLost(io::Error::new(io::ErrorKind::BrokenPipe, "broken pipe"));
        let msg = err.to_string();
        assert!(
            msg.contains("lost connection to remote Axis"),
            "should mention remote connection loss: {msg}"
        );
        assert!(
            msg.contains("panes may still be running"),
            "should explain possible persistence: {msg}"
        );
        assert!(
            msg.contains("Run `axis --remote host --session work` to reattach"),
            "should show remote reattach command: {msg}"
        );
    }

    #[test]
    fn sound_from_notify_message_maps_done() {
        assert_eq!(
            sound_from_notify_message("agent done"),
            Some(crate::sound::Sound::Done)
        );
    }

    #[test]
    fn sound_from_notify_message_maps_attention() {
        assert_eq!(
            sound_from_notify_message("agent attention"),
            Some(crate::sound::Sound::Request)
        );
    }

    #[test]
    fn sound_from_notify_message_rejects_unknown_payloads() {
        assert_eq!(sound_from_notify_message("toast"), None);
    }

    #[test]
    fn reload_local_client_config_refreshes_local_client_presentation_state() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let path = std::env::temp_dir().join(format!(
            "axis-client-config-reload-{}-{}.toml",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(
            &path,
            "[ui]\nredraw_on_focus_gained = false\nhost_cursor = \"drawn\"\n",
        )
        .unwrap();
        let path_string = path.to_string_lossy().to_string();
        let _env = EnvVarGuard::set(crate::config::CONFIG_PATH_ENV_VAR, &path_string);
        let mut sound_config = crate::config::SoundConfig::default();
        let mut redraw_on_focus_gained = true;
        let mut draw_host_cursor = false;
        #[cfg(unix)]
        let mut remote_image_paste_key = None;

        reload_local_client_config(
            &mut sound_config,
            &mut redraw_on_focus_gained,
            &mut draw_host_cursor,
            #[cfg(unix)]
            &mut remote_image_paste_key,
        );

        assert!(!redraw_on_focus_gained);
        assert!(draw_host_cursor);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn toast_notify_from_server_is_emitted_even_when_attach_config_was_off() {
        let sound_config = crate::config::SoundConfig::default();
        let mut emitted = None;

        handle_notify_with_notifiers(
            NotifyKind::Toast,
            "pi finished",
            Some("workspace 1"),
            &sound_config,
            |title, body| {
                emitted = Some((title.to_string(), body.map(str::to_string)));
                Ok(true)
            },
            |_, _| Ok(false),
        );

        assert_eq!(
            emitted,
            Some(("pi finished".to_string(), Some("workspace 1".to_string())))
        );
    }

    #[test]
    fn system_toast_notify_from_server_uses_system_notifier() {
        let sound_config = crate::config::SoundConfig::default();
        let mut emitted = None;

        handle_notify_with_notifiers(
            NotifyKind::SystemToast,
            "pi finished",
            Some("workspace 1"),
            &sound_config,
            |_, _| Ok(false),
            |title, body| {
                emitted = Some((title.to_string(), body.map(str::to_string)));
                Ok(true)
            },
        );

        assert_eq!(
            emitted,
            Some(("pi finished".to_string(), Some("workspace 1".to_string())))
        );
    }

    #[test]
    fn system_toast_notify_preserves_colon_in_title() {
        let sound_config = crate::config::SoundConfig::default();
        let mut emitted = None;

        handle_notify_with_notifiers(
            NotifyKind::SystemToast,
            "build: failed",
            Some("api workspace"),
            &sound_config,
            |_, _| Ok(false),
            |title, body| {
                emitted = Some((title.to_string(), body.map(str::to_string)));
                Ok(true)
            },
        );

        assert_eq!(
            emitted,
            Some((
                "build: failed".to_string(),
                Some("api workspace".to_string())
            ))
        );
    }

    #[test]
    fn decode_clipboard_payload_decodes_base64() {
        assert_eq!(decode_clipboard_payload("dGVzdA=="), Some(b"test".to_vec()));
    }

    #[test]
    fn decode_clipboard_payload_rejects_invalid_base64() {
        assert_eq!(decode_clipboard_payload("not-base64!!!"), None);
    }

    #[test]
    fn terminal_control_input_command_accepts_text() {
        let action =
            terminal_control_command_from_json(r#"{"type":"terminal.input","text":"hello"}"#)
                .unwrap();
        let ClientMessage::Input { data } = action else {
            panic!("expected input command");
        };
        assert_eq!(data, b"hello");
    }

    #[test]
    fn terminal_control_input_command_accepts_base64_bytes() {
        let action =
            terminal_control_command_from_json(r#"{"type":"terminal.input","bytes":"G1tB"}"#)
                .unwrap();
        let ClientMessage::Input { data } = action else {
            panic!("expected input command");
        };
        assert_eq!(data, b"\x1b[A");
    }

    #[test]
    fn terminal_control_resize_command_maps_to_client_resize() {
        let action = terminal_control_command_from_json(
            r#"{"type":"terminal.resize","cols":100,"rows":30,"cell_width_px":8,"cell_height_px":16}"#,
        )
        .unwrap();
        let ClientMessage::Resize {
            cols,
            rows,
            cell_width_px,
            cell_height_px,
        } = action
        else {
            panic!("expected resize command");
        };
        assert_eq!(
            (cols, rows, cell_width_px, cell_height_px),
            (100, 30, 8, 16)
        );
    }

    #[test]
    fn terminal_control_scroll_command_maps_to_attach_scroll() {
        let action = terminal_control_command_from_json(
            r#"{"type":"terminal.scroll","direction":"up","lines":3}"#,
        )
        .unwrap();
        let ClientMessage::AttachScroll {
            source,
            direction,
            lines,
            ..
        } = action
        else {
            panic!("expected scroll command");
        };
        assert_eq!(source, AttachScrollSource::Wheel);
        assert_eq!(direction, AttachScrollDirection::Up);
        assert_eq!(lines, 3);
    }

    #[test]
    fn forward_clipboard_uses_local_clipboard_path() {
        unsafe {
            std::env::set_var("SSH_CONNECTION", "1 2 3 4");
        }
        forward_clipboard("dGVzdA==");
        unsafe {
            std::env::remove_var("SSH_CONNECTION");
        }
    }

    #[test]
    fn window_title_osc_strips_terminators_and_defaults_to_axis() {
        assert_eq!(
            window_title_osc(Some("axis\x1b api\u{7}\u{9c}")),
            b"\x1b]0;axis api\x07"
        );
        assert_eq!(window_title_osc(None), b"\x1b]0;axis\x07");
    }
}
