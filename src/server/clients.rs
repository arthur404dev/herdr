use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

use crate::app::state::{
    ContextMenuState, CopyFeedback, CopyModeState, DragState, KeybindHelpState, NavigatorState,
    ProductAnnouncementState, ReleaseNotesState, RightClickPassthroughGesture, SettingsState,
    SidebarWidthSource, TabPressState, ToastNotification, ViewState, WorkspacePressState,
    WorktreeCreateState, WorktreeOpenState, WorktreeRemoveState,
};
use crate::app::Mode;

use crate::protocol::RenderEncoding;
use crate::server::client_transport::ClientWriter;
use crate::server::render_stream::ClientRenderState;

#[derive(Debug, Clone)]
pub(crate) struct StagedClipboardFile {
    pub(crate) path: PathBuf,
    pub(crate) expires_at: Instant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ClientConnectionMode {
    App,
    TerminalAttach { terminal_id: String },
    TerminalObserve { terminal_id: String },
}

pub(crate) type RenderTarget = (
    u64,
    (u16, u16),
    crate::kitty_graphics::HostCellSize,
    bool,
    ClientConnectionMode,
);

/// Client-local presentation state projected into the canonical App only while that client is
/// processing input or rendering. Pane/process/runtime facts remain server-owned and shared.
pub(crate) struct ClientSurfaceState {
    pub(crate) active_workspace_id: Option<String>,
    pub(crate) selected_workspace_id: Option<String>,
    pub(crate) workspace_claimed: bool,
    pub(crate) mode: Mode,
    pub(crate) control_plane: crate::app::control_plane::ControlPlaneState,
    pub(crate) detach_requested: bool,
    pub(crate) request_complete_onboarding: bool,
    pub(crate) request_new_workspace: bool,
    pub(crate) request_new_tab: bool,
    pub(crate) request_new_linked_worktree: Option<usize>,
    pub(crate) request_open_existing_worktree: Option<usize>,
    pub(crate) request_new_workspace_cwd: Option<PathBuf>,
    pub(crate) request_remove_linked_worktree: Option<usize>,
    pub(crate) request_submit_worktree_create: bool,
    pub(crate) request_submit_worktree_open: bool,
    pub(crate) request_submit_worktree_remove: bool,
    pub(crate) request_reload_config: bool,
    pub(crate) request_clipboard_write: Option<Vec<u8>>,
    pub(crate) creating_new_tab: bool,
    pub(crate) requested_new_tab_name: Option<String>,
    pub(crate) rename_pane_target: Option<crate::layout::PaneId>,
    pub(crate) worktree_create: Option<WorktreeCreateState>,
    pub(crate) worktree_open: Option<WorktreeOpenState>,
    pub(crate) worktree_remove: Option<WorktreeRemoveState>,
    pub(crate) name_input: String,
    pub(crate) name_input_replace_on_type: bool,
    pub(crate) release_notes: Option<ReleaseNotesState>,
    pub(crate) product_announcement: Option<ProductAnnouncementState>,
    pub(crate) keybind_help: KeybindHelpState,
    pub(crate) navigator: NavigatorState,
    pub(crate) copy_mode: Option<CopyModeState>,
    pub(crate) workspace_scroll: usize,
    pub(crate) explorer_scroll: usize,
    pub(crate) agent_panel_scroll: usize,
    pub(crate) tab_scroll: usize,
    pub(crate) tab_scroll_follow_active: bool,
    pub(crate) mobile_switcher_scroll: usize,
    pub(crate) collapsed_space_keys: std::collections::HashSet<String>,
    pub(crate) sidebar_width: u16,
    pub(crate) sidebar_width_source: SidebarWidthSource,
    pub(crate) sidebar_width_auto: bool,
    pub(crate) sidebar_collapsed: bool,
    pub(crate) sidebar_section_split: Option<f32>,
    pub(crate) selection: Option<crate::selection::Selection>,
    pub(crate) selection_autoscroll: Option<crate::app::state::SelectionAutoscroll>,
    pub(crate) context_menu: Option<ContextMenuState>,
    pub(crate) drag: Option<DragState>,
    pub(crate) workspace_press: Option<WorkspacePressState>,
    pub(crate) tab_press: Option<TabPressState>,
    pub(crate) right_click_passthrough: Option<RightClickPassthroughGesture>,
    pub(crate) copy_feedback: Option<CopyFeedback>,
    pub(crate) toast: Option<ToastNotification>,
    pub(crate) settings: SettingsState,
    pub(crate) view: ViewState,
    pub(crate) last_sidebar_divider_click: Option<Instant>,
    pub(crate) last_sidebar_section_divider_click: Option<Instant>,
    pub(crate) last_pane_click: Option<crate::app::PaneClickState>,
    pub(crate) toast_deadline: Option<Instant>,
    pub(crate) copy_feedback_deadline: Option<Instant>,
    pub(crate) selection_autoscroll_deadline: Option<Instant>,
    pub(crate) selection_highlight_clear_deadline: Option<Instant>,
    pub(crate) suppressed_repeat_keys:
        std::collections::HashSet<(crossterm::event::KeyCode, crossterm::event::KeyModifiers)>,
}

impl ClientSurfaceState {
    pub(crate) fn new(state: &crate::app::state::AppState) -> Self {
        Self {
            active_workspace_id: state
                .active
                .and_then(|idx| state.workspaces.get(idx))
                .map(|ws| ws.id.clone()),
            selected_workspace_id: state.workspaces.get(state.selected).map(|ws| ws.id.clone()),
            workspace_claimed: false,
            mode: state.mode,
            control_plane: state.control_plane.clone(),
            detach_requested: state.detach_requested,
            request_complete_onboarding: state.request_complete_onboarding,
            request_new_workspace: state.request_new_workspace,
            request_new_tab: state.request_new_tab,
            request_new_linked_worktree: state.request_new_linked_worktree,
            request_open_existing_worktree: state.request_open_existing_worktree,
            request_new_workspace_cwd: state.request_new_workspace_cwd.clone(),
            request_remove_linked_worktree: state.request_remove_linked_worktree,
            request_submit_worktree_create: state.request_submit_worktree_create,
            request_submit_worktree_open: state.request_submit_worktree_open,
            request_submit_worktree_remove: state.request_submit_worktree_remove,
            request_reload_config: state.request_reload_config,
            request_clipboard_write: state.request_clipboard_write.clone(),
            creating_new_tab: state.creating_new_tab,
            requested_new_tab_name: state.requested_new_tab_name.clone(),
            rename_pane_target: state.rename_pane_target,
            worktree_create: state.worktree_create.clone(),
            worktree_open: state.worktree_open.clone(),
            worktree_remove: state.worktree_remove.clone(),
            name_input: state.name_input.clone(),
            name_input_replace_on_type: state.name_input_replace_on_type,
            release_notes: state.release_notes.clone(),
            product_announcement: state.product_announcement.clone(),
            keybind_help: state.keybind_help.clone(),
            navigator: state.navigator.clone(),
            copy_mode: state.copy_mode,
            workspace_scroll: state.workspace_scroll,
            explorer_scroll: state.explorer_scroll,
            agent_panel_scroll: state.agent_panel_scroll,
            tab_scroll: state.tab_scroll,
            tab_scroll_follow_active: state.tab_scroll_follow_active,
            mobile_switcher_scroll: state.mobile_switcher_scroll,
            collapsed_space_keys: state.collapsed_space_keys.clone(),
            sidebar_width: state.sidebar_width,
            sidebar_width_source: state.sidebar_width_source,
            sidebar_width_auto: state.sidebar_width_auto,
            sidebar_collapsed: state.sidebar_collapsed,
            sidebar_section_split: state.sidebar_section_split,
            selection: state.selection.clone(),
            selection_autoscroll: state.selection_autoscroll.clone(),
            context_menu: state.context_menu.clone(),
            drag: state.drag.clone(),
            workspace_press: state.workspace_press.clone(),
            tab_press: state.tab_press.clone(),
            right_click_passthrough: state.right_click_passthrough.clone(),
            copy_feedback: state.copy_feedback.clone(),
            toast: state.toast.clone(),
            settings: state.settings.clone(),
            view: state.view.clone(),
            last_sidebar_divider_click: None,
            last_sidebar_section_divider_click: None,
            last_pane_click: None,
            toast_deadline: None,
            copy_feedback_deadline: None,
            selection_autoscroll_deadline: None,
            selection_highlight_clear_deadline: None,
            suppressed_repeat_keys: std::collections::HashSet::new(),
        }
    }

    pub(crate) fn empty() -> Self {
        Self {
            active_workspace_id: None,
            selected_workspace_id: None,
            workspace_claimed: false,
            mode: Mode::Navigate,
            control_plane: crate::app::control_plane::ControlPlaneState::default(),
            detach_requested: false,
            request_complete_onboarding: false,
            request_new_workspace: false,
            request_new_tab: false,
            request_new_linked_worktree: None,
            request_open_existing_worktree: None,
            request_new_workspace_cwd: None,
            request_remove_linked_worktree: None,
            request_submit_worktree_create: false,
            request_submit_worktree_open: false,
            request_submit_worktree_remove: false,
            request_reload_config: false,
            request_clipboard_write: None,
            creating_new_tab: false,
            requested_new_tab_name: None,
            rename_pane_target: None,
            worktree_create: None,
            worktree_open: None,
            worktree_remove: None,
            name_input: String::new(),
            name_input_replace_on_type: false,
            release_notes: None,
            product_announcement: None,
            keybind_help: KeybindHelpState { scroll: 0 },
            navigator: NavigatorState::default(),
            copy_mode: None,
            workspace_scroll: 0,
            explorer_scroll: 0,
            agent_panel_scroll: 0,
            tab_scroll: 0,
            tab_scroll_follow_active: true,
            mobile_switcher_scroll: 0,
            collapsed_space_keys: std::collections::HashSet::new(),
            sidebar_width: 24,
            sidebar_width_source: SidebarWidthSource::ConfigDefault,
            sidebar_width_auto: true,
            sidebar_collapsed: false,
            sidebar_section_split: None,
            selection: None,
            selection_autoscroll: None,
            context_menu: None,
            drag: None,
            workspace_press: None,
            tab_press: None,
            right_click_passthrough: None,
            copy_feedback: None,
            toast: None,
            settings: SettingsState::default(),
            view: ViewState::default(),
            last_sidebar_divider_click: None,
            last_sidebar_section_divider_click: None,
            last_pane_click: None,
            toast_deadline: None,
            copy_feedback_deadline: None,
            selection_autoscroll_deadline: None,
            selection_highlight_clear_deadline: None,
            suppressed_repeat_keys: std::collections::HashSet::new(),
        }
    }

    pub(crate) fn active_workspace_id(&self) -> Option<&str> {
        self.active_workspace_id.as_deref()
    }

    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        [
            self.toast_deadline,
            self.copy_feedback_deadline,
            self.selection_autoscroll_deadline,
            self.selection_highlight_clear_deadline,
        ]
        .into_iter()
        .flatten()
        .min()
    }

    pub(crate) fn swap_with_app_state(&mut self, state: &mut crate::app::state::AppState) {
        let app_active_workspace_id = state
            .active
            .and_then(|idx| state.workspaces.get(idx))
            .map(|ws| ws.id.clone());
        let app_selected_workspace_id =
            state.workspaces.get(state.selected).map(|ws| ws.id.clone());

        state.active = self
            .active_workspace_id
            .as_deref()
            .and_then(|id| state.workspaces.iter().position(|ws| ws.id == id));
        if state.active.is_none() && !state.workspaces.is_empty() {
            state.active = Some(0);
        }
        state.selected = self
            .selected_workspace_id
            .as_deref()
            .and_then(|id| state.workspaces.iter().position(|ws| ws.id == id))
            .or(state.active)
            .unwrap_or(0);

        self.active_workspace_id = app_active_workspace_id;
        self.selected_workspace_id = app_selected_workspace_id;

        std::mem::swap(&mut self.mode, &mut state.mode);
        std::mem::swap(&mut self.control_plane, &mut state.control_plane);
        std::mem::swap(&mut self.detach_requested, &mut state.detach_requested);
        std::mem::swap(
            &mut self.request_complete_onboarding,
            &mut state.request_complete_onboarding,
        );
        std::mem::swap(
            &mut self.request_new_workspace,
            &mut state.request_new_workspace,
        );
        std::mem::swap(&mut self.request_new_tab, &mut state.request_new_tab);
        std::mem::swap(
            &mut self.request_new_linked_worktree,
            &mut state.request_new_linked_worktree,
        );
        std::mem::swap(
            &mut self.request_open_existing_worktree,
            &mut state.request_open_existing_worktree,
        );
        std::mem::swap(
            &mut self.request_new_workspace_cwd,
            &mut state.request_new_workspace_cwd,
        );
        std::mem::swap(
            &mut self.request_remove_linked_worktree,
            &mut state.request_remove_linked_worktree,
        );
        std::mem::swap(
            &mut self.request_submit_worktree_create,
            &mut state.request_submit_worktree_create,
        );
        std::mem::swap(
            &mut self.request_submit_worktree_open,
            &mut state.request_submit_worktree_open,
        );
        std::mem::swap(
            &mut self.request_submit_worktree_remove,
            &mut state.request_submit_worktree_remove,
        );
        std::mem::swap(
            &mut self.request_reload_config,
            &mut state.request_reload_config,
        );
        std::mem::swap(
            &mut self.request_clipboard_write,
            &mut state.request_clipboard_write,
        );
        std::mem::swap(&mut self.creating_new_tab, &mut state.creating_new_tab);
        std::mem::swap(
            &mut self.requested_new_tab_name,
            &mut state.requested_new_tab_name,
        );
        std::mem::swap(&mut self.rename_pane_target, &mut state.rename_pane_target);
        std::mem::swap(&mut self.worktree_create, &mut state.worktree_create);
        std::mem::swap(&mut self.worktree_open, &mut state.worktree_open);
        std::mem::swap(&mut self.worktree_remove, &mut state.worktree_remove);
        std::mem::swap(&mut self.name_input, &mut state.name_input);
        std::mem::swap(
            &mut self.name_input_replace_on_type,
            &mut state.name_input_replace_on_type,
        );
        std::mem::swap(&mut self.release_notes, &mut state.release_notes);
        std::mem::swap(
            &mut self.product_announcement,
            &mut state.product_announcement,
        );
        std::mem::swap(&mut self.keybind_help, &mut state.keybind_help);
        std::mem::swap(&mut self.navigator, &mut state.navigator);
        std::mem::swap(&mut self.copy_mode, &mut state.copy_mode);
        std::mem::swap(&mut self.workspace_scroll, &mut state.workspace_scroll);
        std::mem::swap(&mut self.explorer_scroll, &mut state.explorer_scroll);
        std::mem::swap(&mut self.agent_panel_scroll, &mut state.agent_panel_scroll);
        std::mem::swap(&mut self.tab_scroll, &mut state.tab_scroll);
        std::mem::swap(
            &mut self.tab_scroll_follow_active,
            &mut state.tab_scroll_follow_active,
        );
        std::mem::swap(
            &mut self.mobile_switcher_scroll,
            &mut state.mobile_switcher_scroll,
        );
        std::mem::swap(
            &mut self.collapsed_space_keys,
            &mut state.collapsed_space_keys,
        );
        std::mem::swap(&mut self.sidebar_width, &mut state.sidebar_width);
        std::mem::swap(
            &mut self.sidebar_width_source,
            &mut state.sidebar_width_source,
        );
        std::mem::swap(&mut self.sidebar_width_auto, &mut state.sidebar_width_auto);
        std::mem::swap(&mut self.sidebar_collapsed, &mut state.sidebar_collapsed);
        std::mem::swap(
            &mut self.sidebar_section_split,
            &mut state.sidebar_section_split,
        );
        std::mem::swap(&mut self.selection, &mut state.selection);
        std::mem::swap(
            &mut self.selection_autoscroll,
            &mut state.selection_autoscroll,
        );
        std::mem::swap(&mut self.context_menu, &mut state.context_menu);
        std::mem::swap(&mut self.drag, &mut state.drag);
        std::mem::swap(&mut self.workspace_press, &mut state.workspace_press);
        std::mem::swap(&mut self.tab_press, &mut state.tab_press);
        std::mem::swap(
            &mut self.right_click_passthrough,
            &mut state.right_click_passthrough,
        );
        std::mem::swap(&mut self.copy_feedback, &mut state.copy_feedback);
        std::mem::swap(&mut self.toast, &mut state.toast);
        std::mem::swap(&mut self.settings, &mut state.settings);
        std::mem::swap(&mut self.view, &mut state.view);
    }

    pub(crate) fn swap_with_app(&mut self, app: &mut crate::app::App) {
        self.swap_with_app_state(&mut app.state);
        std::mem::swap(
            &mut self.last_sidebar_divider_click,
            &mut app.last_sidebar_divider_click,
        );
        std::mem::swap(
            &mut self.last_sidebar_section_divider_click,
            &mut app.last_sidebar_section_divider_click,
        );
        std::mem::swap(&mut self.last_pane_click, &mut app.last_pane_click);
        std::mem::swap(&mut self.toast_deadline, &mut app.toast_deadline);
        std::mem::swap(
            &mut self.copy_feedback_deadline,
            &mut app.copy_feedback_deadline,
        );
        std::mem::swap(
            &mut self.selection_autoscroll_deadline,
            &mut app.selection_autoscroll_deadline,
        );
        std::mem::swap(
            &mut self.selection_highlight_clear_deadline,
            &mut app.selection_highlight_clear_deadline,
        );
        std::mem::swap(
            &mut self.suppressed_repeat_keys,
            &mut app.suppressed_repeat_keys,
        );
    }
}

/// A connected client tracked by the server.
pub(crate) struct ClientConnection {
    /// Whether this connection is the full app client or a direct terminal attach.
    pub(crate) mode: ClientConnectionMode,
    /// True after the handshake for clients that will switch into direct terminal attach mode.
    pub(crate) pending_terminal_attach: bool,
    /// True until an exact reconnect destination accepts this transport.
    pub(crate) provisional_reconnect: bool,
    /// Client-local app keybindings. None means use the server's keybindings.
    pub(crate) keybindings: Option<Box<crate::config::LiveKeybindConfig>>,
    /// The client's terminal size after clamping.
    pub(crate) terminal_size: (u16, u16),
    /// Pixel size of one client terminal cell.
    pub(crate) cell_size: crate::kitty_graphics::HostCellSize,
    /// Last known host terminal default colors for this client.
    pub(crate) host_terminal_theme: crate::terminal_theme::TerminalTheme,
    /// Last known host terminal appearance for this client.
    pub(crate) host_terminal_appearance: Option<crate::terminal_theme::HostAppearance>,
    /// True when appearance came from an explicit host color-scheme report.
    pub(crate) host_terminal_appearance_explicit: bool,
    /// Last reported focus state for this client's outer terminal.
    pub(crate) outer_terminal_focus: Option<bool>,
    /// Client-local presentation state for full app clients.
    pub(crate) surface: Option<ClientSurfaceState>,
    /// Stateful parser for app-client input split across transport reads.
    pub(crate) raw_input: crate::raw_input::RawInputFramer,
    /// Monotonic activity stamp used to choose the fallback foreground client.
    pub(crate) last_activity: u64,
    /// Render baseline for the negotiated client encoding.
    pub(crate) render_state: ClientRenderState,
    /// Client-local host Kitty graphics cache.
    pub(crate) graphics_cache: crate::kitty_graphics::HostGraphicsCache,
    /// Whether the next graphics frame must clear and rebuild host-side Kitty state.
    pub(crate) graphics_surface_reset_pending: bool,
    /// Latest Link graphics state awaiting atomic stream + presentation admission.
    pub(crate) pending_graphics: Option<crate::kitty_graphics::LinkGraphicsCollection>,
    /// Whether a render was skipped because the render channel was full.
    pub(crate) render_pending: bool,
    /// Last host mouse capture mode sent to this client.
    pub(crate) host_mouse_capture_active: Option<bool>,
    /// Last prefix input-source mode sent to this client.
    pub(crate) host_prefix_input_source_active: Option<bool>,
    /// Receiver-owned files staged from canonical clipboard blob streams.
    pub(crate) staged_clipboard_files: Vec<StagedClipboardFile>,
    /// Channels for sending encoded Axis Link output to the client writer task.
    pub(crate) writer: Option<ClientWriter>,
}

impl ClientConnection {
    #[cfg(test)]
    pub(crate) fn new(
        terminal_size: (u16, u16),
        cell_size: crate::kitty_graphics::HostCellSize,
        host_terminal_theme: crate::terminal_theme::TerminalTheme,
        outer_terminal_focus: Option<bool>,
        last_activity: u64,
        render_encoding: RenderEncoding,
        writer: Option<ClientWriter>,
    ) -> Self {
        Self::new_with_mode(
            ClientConnectionMode::App,
            None,
            terminal_size,
            cell_size,
            host_terminal_theme,
            outer_terminal_focus,
            last_activity,
            render_encoding,
            false,
            false,
            writer,
        )
    }

    pub(crate) fn new_with_mode(
        mode: ClientConnectionMode,
        keybindings: Option<Box<crate::config::LiveKeybindConfig>>,
        terminal_size: (u16, u16),
        cell_size: crate::kitty_graphics::HostCellSize,
        host_terminal_theme: crate::terminal_theme::TerminalTheme,
        outer_terminal_focus: Option<bool>,
        last_activity: u64,
        render_encoding: RenderEncoding,
        pending_terminal_attach: bool,
        provisional_reconnect: bool,
        writer: Option<ClientWriter>,
    ) -> Self {
        let is_app_surface = matches!(mode, ClientConnectionMode::App) && !pending_terminal_attach;
        Self {
            mode,
            pending_terminal_attach,
            provisional_reconnect,
            keybindings,
            terminal_size,
            cell_size,
            host_terminal_appearance: host_terminal_theme
                .background
                .map(crate::terminal_theme::RgbColor::inferred_appearance),
            host_terminal_appearance_explicit: false,
            host_terminal_theme,
            outer_terminal_focus,
            surface: is_app_surface.then(ClientSurfaceState::empty),
            raw_input: crate::raw_input::RawInputFramer::default(),
            last_activity,
            render_state: ClientRenderState::new(render_encoding),
            graphics_cache: crate::kitty_graphics::HostGraphicsCache::default(),
            graphics_surface_reset_pending: false,
            pending_graphics: None,
            render_pending: false,
            host_mouse_capture_active: None,
            host_prefix_input_source_active: None,
            staged_clipboard_files: Vec::new(),
            writer,
        }
    }

    pub(crate) fn request_full_redraw(&mut self) {
        self.render_state.reset_baseline();
        self.graphics_surface_reset_pending = true;
    }

    pub(crate) fn has_app_surface(&self) -> bool {
        matches!(self.mode, ClientConnectionMode::App) && !self.pending_terminal_attach
    }

    pub(crate) fn is_full_app_client(&self) -> bool {
        self.has_app_surface() && !self.provisional_reconnect
    }

    pub(crate) fn request_semantic_redraw_after_input(&mut self) {
        self.render_state.reset_semantic_input_baseline();
    }

    pub(crate) fn update_host_theme_from_events(
        &mut self,
        events: &[crate::raw_input::RawInputEvent],
    ) -> bool {
        let mut next_theme = self.host_terminal_theme;
        let mut changed = false;
        for event in events {
            match event {
                crate::raw_input::RawInputEvent::HostDefaultColor { kind, color } => {
                    next_theme = next_theme.with_color(*kind, *color);
                    if matches!(kind, crate::terminal_theme::DefaultColorKind::Background)
                        && !self.host_terminal_appearance_explicit
                    {
                        changed |=
                            self.set_host_appearance(Some(color.inferred_appearance()), false);
                    }
                }
                crate::raw_input::RawInputEvent::HostPaletteColor { index, color } => {
                    next_theme = next_theme.with_palette_color(*index, *color);
                }
                crate::raw_input::RawInputEvent::HostColorSchemeChanged(appearance) => {
                    next_theme = next_theme.without_palette();
                    changed |= self.set_host_appearance(Some(*appearance), true);
                }
                _ => {}
            }
        }

        if next_theme != self.host_terminal_theme {
            self.host_terminal_theme = next_theme;
            changed = true;
        }
        changed
    }

    fn set_host_appearance(
        &mut self,
        appearance: Option<crate::terminal_theme::HostAppearance>,
        explicit: bool,
    ) -> bool {
        if self.host_terminal_appearance_explicit && !explicit {
            return false;
        }
        if self.host_terminal_appearance == appearance
            && self.host_terminal_appearance_explicit == explicit
        {
            return false;
        }
        self.host_terminal_appearance = appearance;
        self.host_terminal_appearance_explicit = explicit;
        true
    }

    pub(crate) fn update_outer_focus_from_events(
        &mut self,
        events: &[crate::raw_input::RawInputEvent],
    ) -> Option<bool> {
        let next_focus = events
            .iter()
            .filter_map(|event| match event {
                crate::raw_input::RawInputEvent::OuterFocusGained => Some(true),
                crate::raw_input::RawInputEvent::OuterFocusLost => Some(false),
                _ => None,
            })
            .next_back()?;

        self.outer_terminal_focus = Some(next_focus);
        Some(next_focus)
    }
}

pub(crate) fn events_include_interaction(events: &[crate::raw_input::RawInputEvent]) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            crate::raw_input::RawInputEvent::Key(_)
                | crate::raw_input::RawInputEvent::Mouse(_)
                | crate::raw_input::RawInputEvent::Paste(_)
                | crate::raw_input::RawInputEvent::OuterFocusGained
        )
    })
}

pub(crate) fn latest_app_client(clients: &HashMap<u64, ClientConnection>) -> Option<u64> {
    clients
        .iter()
        .filter(|(_, client)| client.is_full_app_client())
        .max_by_key(|(_, client)| client.last_activity)
        .map(|(&client_id, _)| client_id)
}

pub(crate) fn terminal_stream_client_ids(
    clients: &HashMap<u64, ClientConnection>,
    terminal_id: &str,
) -> Vec<u64> {
    clients
        .iter()
        .filter_map(|(&client_id, client)| match &client.mode {
            ClientConnectionMode::TerminalAttach {
                terminal_id: attached,
            }
            | ClientConnectionMode::TerminalObserve {
                terminal_id: attached,
            } if attached == terminal_id => Some(client_id),
            _ => None,
        })
        .collect()
}

pub(crate) fn render_targets(
    clients: &HashMap<u64, ClientConnection>,
    foreground_client_id: Option<u64>,
) -> Vec<RenderTarget> {
    let mut targets: Vec<RenderTarget> = clients
        .iter()
        .filter(|(_, client)| {
            client.writer.is_some()
                && (client.is_full_app_client()
                    || matches!(
                        client.mode,
                        ClientConnectionMode::TerminalAttach { .. }
                            | ClientConnectionMode::TerminalObserve { .. }
                    ))
        })
        .map(|(&client_id, client)| {
            (
                client_id,
                client.terminal_size,
                client.cell_size,
                foreground_client_id == Some(client_id),
                client.mode.clone(),
            )
        })
        .collect();

    targets.sort_by_key(|(client_id, _, _, is_foreground, _)| (*is_foreground, *client_id));
    targets
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_retains_partial_host_palette_replies() {
        let mut client = ClientConnection::new(
            (80, 24),
            crate::kitty_graphics::HostCellSize::default(),
            crate::terminal_theme::TerminalTheme::default(),
            Some(true),
            1,
            RenderEncoding::SemanticFrame,
            None,
        );
        let first = crate::terminal_theme::RgbColor { r: 1, g: 2, b: 3 };
        let second = crate::terminal_theme::RgbColor { r: 4, g: 5, b: 6 };

        assert!(client.update_host_theme_from_events(&[
            crate::raw_input::RawInputEvent::HostPaletteColor {
                index: 16,
                color: first,
            },
            crate::raw_input::RawInputEvent::HostPaletteColor {
                index: 223,
                color: second,
            },
        ]));

        assert_eq!(client.host_terminal_theme.palette[16], Some(first));
        assert_eq!(client.host_terminal_theme.palette[223], Some(second));
        assert!(client.host_terminal_theme.palette[64].is_none());

        assert!(client.update_host_theme_from_events(&[
            crate::raw_input::RawInputEvent::HostColorSchemeChanged(
                crate::terminal_theme::HostAppearance::Light,
            ),
            crate::raw_input::RawInputEvent::HostPaletteColor {
                index: 64,
                color: second,
            },
        ]));
        assert!(client.host_terminal_theme.palette[16].is_none());
        assert_eq!(client.host_terminal_theme.palette[64], Some(second));
        assert!(client.host_terminal_theme.palette[223].is_none());
    }

    #[test]
    fn client_surface_swaps_leave_server_attention_shared() {
        let mut state = crate::app::state::AppState::test_new();
        state
            .attention
            .raise(
                crate::attention::AttentionInput {
                    source: "plugin".into(),
                    key: "review".into(),
                    title: "Review".into(),
                    body: None,
                    severity: crate::attention::AttentionSeverity::Warning,
                },
                crate::attention::AttentionTarget::default(),
                1,
            )
            .unwrap();
        let mut surface = ClientSurfaceState::empty();

        surface.swap_with_app_state(&mut state);
        assert_eq!(state.attention.list().len(), 1);
        surface.swap_with_app_state(&mut state);
        assert_eq!(state.attention.list().len(), 1);
    }
}
