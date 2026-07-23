use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    layout::Rect,
    widgets::{Block, Borders},
};

use crate::app::{
    state::{AppState, DragState, DragTarget, Mode, NavigatorTarget},
    App,
};

use super::{
    modal::{leave_modal, modal_action_from_buttons, ModalAction},
    ScrollbarClickTarget,
};

fn rect_contains(rect: Rect, col: u16, row: u16) -> bool {
    col >= rect.x && col < rect.x + rect.width && row >= rect.y && row < rect.y + rect.height
}

impl App {
    pub(super) fn handle_overlay_mouse(&mut self, mouse: MouseEvent) -> bool {
        if self.state.mode == Mode::ReleaseNotes {
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left)
                    if self
                        .state
                        .release_notes_close_button_at(mouse.column, mouse.row) =>
                {
                    self.dismiss_release_notes();
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(target) = self
                        .state
                        .release_notes_scrollbar_target_at(mouse.column, mouse.row)
                    {
                        match target {
                            ScrollbarClickTarget::Thumb { grab_row_offset } => {
                                self.state.drag = Some(DragState {
                                    target: DragTarget::ReleaseNotesScrollbar { grab_row_offset },
                                });
                            }
                            ScrollbarClickTarget::Track { offset_from_bottom } => {
                                self.state
                                    .set_release_notes_offset_from_bottom(offset_from_bottom);
                            }
                        }
                    }
                }
                MouseEventKind::Drag(MouseButton::Left) => {
                    if let Some(DragState {
                        target: DragTarget::ReleaseNotesScrollbar { grab_row_offset },
                    }) = &self.state.drag
                    {
                        if let Some(offset_from_bottom) = self
                            .state
                            .release_notes_offset_for_drag_row(mouse.row, *grab_row_offset)
                        {
                            self.state
                                .set_release_notes_offset_from_bottom(offset_from_bottom);
                        }
                    }
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    self.state.drag = None;
                }
                MouseEventKind::ScrollUp => self.scroll_release_notes(-3),
                MouseEventKind::ScrollDown => self.scroll_release_notes(3),
                _ => {}
            }
            return true;
        }

        if self.state.mode == Mode::ProductAnnouncement {
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left)
                    if self
                        .state
                        .product_announcement_close_button_at(mouse.column, mouse.row) =>
                {
                    self.dismiss_product_announcement();
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(target) = self
                        .state
                        .product_announcement_scrollbar_target_at(mouse.column, mouse.row)
                    {
                        match target {
                            ScrollbarClickTarget::Thumb { grab_row_offset } => {
                                self.state.drag = Some(DragState {
                                    target: DragTarget::ProductAnnouncementScrollbar {
                                        grab_row_offset,
                                    },
                                });
                            }
                            ScrollbarClickTarget::Track { offset_from_bottom } => self
                                .state
                                .set_product_announcement_offset_from_bottom(offset_from_bottom),
                        }
                    }
                }
                MouseEventKind::Drag(MouseButton::Left) => {
                    if let Some(DragState {
                        target: DragTarget::ProductAnnouncementScrollbar { grab_row_offset },
                    }) = &self.state.drag
                    {
                        if let Some(offset_from_bottom) = self
                            .state
                            .product_announcement_offset_for_drag_row(mouse.row, *grab_row_offset)
                        {
                            self.state
                                .set_product_announcement_offset_from_bottom(offset_from_bottom);
                        }
                    }
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    self.state.drag = None;
                }
                MouseEventKind::ScrollUp => self.scroll_product_announcement(-3),
                MouseEventKind::ScrollDown => self.scroll_product_announcement(3),
                _ => {}
            }
            return true;
        }

        if self.state.mode == Mode::ControlPlane {
            let launcher = self.state.global_launcher_rect();
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
                && mouse.column >= launcher.x
                && mouse.column < launcher.x + launcher.width
                && mouse.row >= launcher.y
                && mouse.row < launcher.y + launcher.height
            {
                return false;
            }

            match mouse.kind {
                MouseEventKind::Moved => {
                    if self.state.control_plane.action_panel_open {
                        if let Some(idx) =
                            self.state.control_plane.action_at(mouse.column, mouse.row)
                        {
                            self.state.control_plane.action_panel_selected = idx;
                        }
                    } else if let Some(idx) =
                        self.state.control_plane.row_at(mouse.column, mouse.row)
                    {
                        self.state.control_plane.selected = idx;
                    }
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if self.state.control_plane.action_panel_open {
                        if let Some(idx) =
                            self.state.control_plane.action_at(mouse.column, mouse.row)
                        {
                            if let Some(action) = self
                                .state
                                .control_plane
                                .selected_actions()
                                .get(idx)
                                .copied()
                            {
                                self.state.control_plane.action_panel_selected = idx;
                                self.state.control_plane.action_panel_open = false;
                                self.state.control_plane.run_action(action);
                                self.run_control_plane_request();
                            }
                        }
                        return true;
                    }
                    if self.state.control_plane.show_help {
                        if rect_contains(
                            self.state.control_plane.help_button,
                            mouse.column,
                            mouse.row,
                        ) {
                            self.state.control_plane.show_help = false;
                        }
                        return true;
                    }
                    if self.state.control_plane.settings_input_error.is_some()
                        || self.state.control_plane.error.is_some()
                    {
                        if rect_contains(
                            self.state.control_plane.retry_button,
                            mouse.column,
                            mouse.row,
                        ) && self.state.control_plane.settings_input_error.is_none()
                            && self.state.control_plane.reconnect_retry_target.is_some()
                        {
                            self.state.control_plane.request =
                                Some(crate::app::control_plane::ControlPlaneRequest::Retry);
                            self.run_control_plane_request();
                        } else if rect_contains(
                            self.state.control_plane.cancel_button,
                            mouse.column,
                            mouse.row,
                        ) {
                            if self.state.control_plane.settings_input_error.is_some() {
                                self.state.control_plane.settings_input_error = None;
                            } else {
                                self.state.control_plane.error = None;
                            }
                        }
                        return true;
                    }
                    if self.state.control_plane.settings_input.is_some() {
                        if rect_contains(
                            self.state.control_plane.confirm_button,
                            mouse.column,
                            mouse.row,
                        ) {
                            self.state.control_plane.submit_settings_input();
                            self.run_control_plane_request();
                        } else if rect_contains(
                            self.state.control_plane.cancel_button,
                            mouse.column,
                            mouse.row,
                        ) {
                            self.state.control_plane.cancel_settings_input();
                        }
                        return true;
                    }
                    if self.state.control_plane.connection_input.is_some() {
                        if rect_contains(
                            self.state.control_plane.confirm_button,
                            mouse.column,
                            mouse.row,
                        ) {
                            if let Some(input) = self.state.control_plane.connection_input.take() {
                                if input.name.trim().is_empty() || input.target.trim().is_empty() {
                                    self.state.control_plane.error =
                                        Some("connection name and target are required".into());
                                    self.state.control_plane.connection_input = Some(input);
                                } else {
                                    self.state.control_plane.request = Some(
                                        crate::app::control_plane::ControlPlaneRequest::CreateConnection {
                                            name: input.name.trim().into(),
                                            transport: input.transport,
                                            target: input.target.trim().into(),
                                            propagate_keybindings: input.propagate_keybindings,
                                            auto_forward_ports: input.auto_forward_ports,
                                        },
                                    );
                                    self.run_control_plane_request();
                                }
                            }
                            return true;
                        }
                        if rect_contains(
                            self.state.control_plane.cancel_button,
                            mouse.column,
                            mouse.row,
                        ) {
                            self.state.control_plane.connection_input = None;
                            self.state.control_plane.error = None;
                            return true;
                        }
                        let Some(input) = self.state.control_plane.connection_input.as_mut() else {
                            return true;
                        };
                        if rect_contains(
                            self.state.control_plane.connection_name_input,
                            mouse.column,
                            mouse.row,
                        ) {
                            input.field = crate::app::control_plane::ConnectionInputField::Name;
                            self.state.control_plane.error = None;
                        } else if rect_contains(
                            self.state.control_plane.connection_target_input,
                            mouse.column,
                            mouse.row,
                        ) {
                            input.field = crate::app::control_plane::ConnectionInputField::Target;
                            self.state.control_plane.error = None;
                        } else if rect_contains(
                            self.state.control_plane.connection_transport_button,
                            mouse.column,
                            mouse.row,
                        ) {
                            input.transport = match input.transport {
                                crate::control_plane::RemoteTransport::Openssh => {
                                    crate::control_plane::RemoteTransport::Netbird
                                }
                                crate::control_plane::RemoteTransport::Netbird => {
                                    crate::control_plane::RemoteTransport::Openssh
                                }
                            };
                            self.state.control_plane.error = None;
                        } else if rect_contains(
                            self.state.control_plane.connection_keybindings_button,
                            mouse.column,
                            mouse.row,
                        ) {
                            input.propagate_keybindings = !input.propagate_keybindings;
                            self.state.control_plane.error = None;
                        } else if rect_contains(
                            self.state.control_plane.connection_port_forward_button,
                            mouse.column,
                            mouse.row,
                        ) {
                            input.auto_forward_ports = !input.auto_forward_ports;
                            self.state.control_plane.error = None;
                        }
                        return true;
                    }
                    if self.state.control_plane.create_input.is_some() {
                        // Create form is isolated: only confirm/cancel hitboxes
                        // are live. Confirm routes through the same submit_create()
                        // helper as keyboard Enter; cancel matches Esc. Other
                        // clicks inside the popup are absorbed so no stale normal
                        // hits fire while the form is open.
                        if rect_contains(
                            self.state.control_plane.confirm_button,
                            mouse.column,
                            mouse.row,
                        ) {
                            self.state.control_plane.submit_create();
                            self.run_control_plane_request();
                        } else if rect_contains(
                            self.state.control_plane.cancel_button,
                            mouse.column,
                            mouse.row,
                        ) {
                            self.state.control_plane.cancel_create();
                        }
                        return true;
                    }
                    if self.state.control_plane.pending_confirmation.is_some() {
                        if rect_contains(
                            self.state.control_plane.confirm_button,
                            mouse.column,
                            mouse.row,
                        ) {
                            self.state.control_plane.request =
                                self.state.control_plane.pending_confirmation.take();
                            self.run_control_plane_request();
                        } else if rect_contains(
                            self.state.control_plane.cancel_button,
                            mouse.column,
                            mouse.row,
                        ) {
                            self.state.control_plane.pending_confirmation = None;
                        }
                        return true;
                    }
                    if self.state.control_plane.error.is_some() {
                        if rect_contains(
                            self.state.control_plane.retry_button,
                            mouse.column,
                            mouse.row,
                        ) && self.state.control_plane.reconnect_retry_target.is_some()
                        {
                            self.state.control_plane.request =
                                Some(crate::app::control_plane::ControlPlaneRequest::Retry);
                            self.run_control_plane_request();
                        } else if rect_contains(
                            self.state.control_plane.cancel_button,
                            mouse.column,
                            mouse.row,
                        ) {
                            // esc dismiss hitbox: clears the error, matching Esc.
                            self.state.control_plane.error = None;
                        }
                        return true;
                    }
                    if rect_contains(
                        self.state.control_plane.panel_button,
                        mouse.column,
                        mouse.row,
                    ) {
                        self.state.control_plane.action_panel_open = true;
                        self.state.control_plane.action_panel_selected = 0;
                    } else if rect_contains(
                        self.state.control_plane.help_button,
                        mouse.column,
                        mouse.row,
                    ) {
                        self.state.control_plane.show_help = true;
                    } else if rect_contains(
                        self.state.control_plane.close_button,
                        mouse.column,
                        mouse.row,
                    ) {
                        self.close_control_plane();
                    } else if rect_contains(
                        self.state.control_plane.activate_button,
                        mouse.column,
                        mouse.row,
                    ) && self
                        .state
                        .control_plane
                        .selected_actions()
                        .contains(&crate::app::control_plane::ControlPlaneAction::Activate)
                    {
                        // Activate is the contextual primary action (attach /
                        // focus / run / switch / new session / new workspace). It
                        // routes through the same run_action() path as Enter and
                        // the action panel so mouse and keyboard stay at parity.
                        self.state
                            .control_plane
                            .run_action(crate::app::control_plane::ControlPlaneAction::Activate);
                        self.run_control_plane_request();
                    } else if rect_contains(
                        self.state.control_plane.create_button,
                        mouse.column,
                        mouse.row,
                    ) && self
                        .state
                        .control_plane
                        .selected_actions()
                        .contains(&crate::app::control_plane::ControlPlaneAction::Create)
                    {
                        // Contextual Create: run_action derives the create kind
                        // (workspace vs session) from the section and selected
                        // row. The create_button hitbox is laid out only when
                        // Create is in selected_actions(). Add Connection stays
                        // reachable via `+` and the Commands-section command.
                        self.state
                            .control_plane
                            .run_action(crate::app::control_plane::ControlPlaneAction::Create);
                    } else if rect_contains(
                        self.state.control_plane.retry_button,
                        mouse.column,
                        mouse.row,
                    ) && self
                        .state
                        .control_plane
                        .selected_actions()
                        .contains(&crate::app::control_plane::ControlPlaneAction::Refresh)
                    {
                        // `r refresh` footer unit; keyboard and mouse share the
                        // same contextual action gate.
                        self.state.control_plane.request =
                            Some(crate::app::control_plane::ControlPlaneRequest::Refresh);
                        self.run_control_plane_request();
                    } else if let Some((idx, _)) = self
                        .state
                        .control_plane
                        .tabs
                        .iter()
                        .enumerate()
                        .find(|(_, rect)| rect_contains(**rect, mouse.column, mouse.row))
                    {
                        let section = self.state.control_plane.sections()[idx];
                        self.state.control_plane.select_section(section);
                    } else if let Some(idx) =
                        self.state.control_plane.row_at(mouse.column, mouse.row)
                    {
                        self.state.control_plane.selected = idx;
                        if self.state.control_plane.axis_child.is_some() {
                            self.state.control_plane.activate();
                            self.run_control_plane_request();
                        }
                    } else if !rect_contains(
                        self.state.control_plane.popup,
                        mouse.column,
                        mouse.row,
                    ) {
                        self.close_control_plane();
                    }
                }
                MouseEventKind::ScrollUp => self.state.control_plane.move_selection(-3),
                MouseEventKind::ScrollDown => self.state.control_plane.move_selection(3),
                _ => {}
            }
            return true;
        }

        if self.state.mode == Mode::Navigator {
            match mouse.kind {
                MouseEventKind::Moved => {
                    if let Some(idx) = self.state.navigator_row_index_at_from(
                        &self.terminal_runtimes,
                        mouse.column,
                        mouse.row,
                    ) {
                        self.state.navigator.selected = idx;
                        self.state
                            .ensure_navigator_selection_visible_from(&self.terminal_runtimes);
                    }
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if self
                        .state
                        .navigator_search_contains(mouse.column, mouse.row)
                    {
                        self.state.navigator.search_focused = true;
                    } else if let Some(idx) = self.state.navigator_row_index_at_from(
                        &self.terminal_runtimes,
                        mouse.column,
                        mouse.row,
                    ) {
                        self.state.navigator.selected = idx;
                        let target = self
                            .state
                            .navigator_rows_from(&self.terminal_runtimes)
                            .get(idx)
                            .map(|row| (row.target.clone(), row.is_workspace));
                        if let Some((NavigatorTarget::Workspace { .. }, true)) = target {
                            if self.state.navigator_row_caret_at(mouse.column) {
                                self.state.toggle_selected_navigator_workspace_from(
                                    &self.terminal_runtimes,
                                );
                            } else {
                                self.state
                                    .accept_navigator_selection_from(&self.terminal_runtimes);
                            }
                        } else {
                            self.state
                                .accept_navigator_selection_from(&self.terminal_runtimes);
                        }
                    } else if !self.state.navigator_popup_contains(mouse.column, mouse.row) {
                        leave_modal(&mut self.state);
                    }
                }
                MouseEventKind::ScrollUp => {
                    self.state.navigator.scroll = self.state.navigator.scroll.saturating_sub(3);
                    self.state.navigator.selected = self.state.navigator.scroll;
                    self.state
                        .clamp_navigator_selection_from(&self.terminal_runtimes);
                }
                MouseEventKind::ScrollDown => {
                    let viewport = self.state.navigator_body_rect().height as usize;
                    let max = self
                        .state
                        .navigator_max_scroll_from(&self.terminal_runtimes, viewport);
                    self.state.navigator.scroll =
                        self.state.navigator.scroll.saturating_add(3).min(max);
                    self.state.navigator.selected = self.state.navigator.scroll;
                    self.state
                        .clamp_navigator_selection_from(&self.terminal_runtimes);
                }
                _ => {}
            }
            return true;
        }

        if self.state.mode == Mode::KeybindHelp {
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left)
                    if self
                        .state
                        .keybind_help_close_button_at(mouse.column, mouse.row) =>
                {
                    leave_modal(&mut self.state);
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(target) = self
                        .state
                        .keybind_help_scrollbar_target_at(mouse.column, mouse.row)
                    {
                        match target {
                            ScrollbarClickTarget::Thumb { grab_row_offset } => {
                                self.state.drag = Some(DragState {
                                    target: DragTarget::KeybindHelpScrollbar { grab_row_offset },
                                });
                            }
                            ScrollbarClickTarget::Track { offset_from_bottom } => {
                                self.state
                                    .set_keybind_help_offset_from_bottom(offset_from_bottom);
                            }
                        }
                    } else {
                        let rect = self.state.keybind_help_popup_rect();
                        let inside = mouse.column >= rect.x
                            && mouse.column < rect.x + rect.width
                            && mouse.row >= rect.y
                            && mouse.row < rect.y + rect.height;
                        if !inside {
                            leave_modal(&mut self.state);
                        }
                    }
                }
                MouseEventKind::Drag(MouseButton::Left) => {
                    if let Some(DragState {
                        target: DragTarget::KeybindHelpScrollbar { grab_row_offset },
                    }) = &self.state.drag
                    {
                        if let Some(offset_from_bottom) = self
                            .state
                            .keybind_help_offset_for_drag_row(mouse.row, *grab_row_offset)
                        {
                            self.state
                                .set_keybind_help_offset_from_bottom(offset_from_bottom);
                        }
                    }
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    self.state.drag = None;
                }
                MouseEventKind::ScrollUp => self.state.scroll_keybind_help(-3),
                MouseEventKind::ScrollDown => self.state.scroll_keybind_help(3),
                _ => {}
            }
            return true;
        }

        false
    }
}

impl AppState {
    pub(super) fn onboarding_full_area(&self) -> Rect {
        self.view.sidebar_rect.union(self.view.terminal_area)
    }

    pub(crate) fn navigator_popup_rect(&self) -> Rect {
        let area = self.onboarding_full_area();
        let margin_x = (area.width / 16).max(2);
        let margin_y = (area.height / 10).max(1);
        let width = area.width.saturating_sub(margin_x.saturating_mul(2));
        let height = area.height.saturating_sub(margin_y.saturating_mul(2));
        Rect::new(
            area.x + margin_x,
            area.y + margin_y,
            width.max(4),
            height.max(4),
        )
    }

    pub(crate) fn navigator_inner_rect(&self) -> Rect {
        Block::default()
            .borders(Borders::ALL)
            .inner(self.navigator_popup_rect())
    }

    pub(crate) fn navigator_search_rect(&self) -> Rect {
        let inner = self.navigator_inner_rect();
        Rect::new(inner.x, inner.y, inner.width, inner.height.min(1))
    }

    pub(crate) fn navigator_body_rect(&self) -> Rect {
        let inner = self.navigator_inner_rect();
        if inner.height <= 4 {
            return Rect::default();
        }
        Rect::new(
            inner.x,
            inner.y + 2,
            inner.width,
            inner.height.saturating_sub(4),
        )
    }

    pub(crate) fn navigator_detail_rect(&self) -> Rect {
        let inner = self.navigator_inner_rect();
        Rect::new(
            inner.x,
            inner.y + inner.height.saturating_sub(2),
            inner.width,
            inner.height.min(1),
        )
    }

    pub(crate) fn navigator_footer_rect(&self) -> Rect {
        let inner = self.navigator_inner_rect();
        Rect::new(
            inner.x,
            inner.y + inner.height.saturating_sub(1),
            inner.width,
            inner.height.min(1),
        )
    }

    pub(crate) fn navigator_popup_contains(&self, col: u16, row: u16) -> bool {
        rect_contains(self.navigator_popup_rect(), col, row)
    }

    pub(crate) fn navigator_search_contains(&self, col: u16, row: u16) -> bool {
        rect_contains(self.navigator_search_rect(), col, row)
    }

    pub(crate) fn navigator_row_index_at_from(
        &self,
        terminal_runtimes: &crate::terminal::TerminalRuntimeRegistry,
        col: u16,
        row: u16,
    ) -> Option<usize> {
        let body = self.navigator_body_rect();
        if !rect_contains(body, col, row) {
            return None;
        }
        let idx = self
            .navigator
            .scroll
            .saturating_add(row.saturating_sub(body.y) as usize);
        (idx < self.navigator_rows_from(terminal_runtimes).len()).then_some(idx)
    }

    pub(crate) fn navigator_row_caret_at(&self, col: u16) -> bool {
        let body = self.navigator_body_rect();
        col <= body.x.saturating_add(3)
    }

    pub(super) fn onboarding_modal_inner(&self, popup_w: u16, popup_h: u16) -> Option<Rect> {
        let area = self.onboarding_full_area();
        let popup_w = popup_w.min(area.width.saturating_sub(4));
        let popup_h = popup_h.min(area.height.saturating_sub(2));
        if popup_w < 4 || popup_h < 4 {
            return None;
        }
        let popup_x = area.x + (area.width.saturating_sub(popup_w)) / 2;
        let popup_y = area.y + (area.height.saturating_sub(popup_h)) / 2;
        let popup = Rect::new(popup_x, popup_y, popup_w, popup_h);
        Some(Block::default().borders(Borders::ALL).inner(popup))
    }

    fn release_notes_modal_inner(&self) -> Option<Rect> {
        self.onboarding_modal_inner(
            crate::ui::RELEASE_NOTES_MODAL_SIZE.0,
            crate::ui::RELEASE_NOTES_MODAL_SIZE.1,
        )
    }

    fn product_announcement_modal_inner(&self) -> Option<Rect> {
        self.onboarding_modal_inner(
            crate::ui::PRODUCT_ANNOUNCEMENT_MODAL_SIZE.0,
            crate::ui::PRODUCT_ANNOUNCEMENT_MODAL_SIZE.1,
        )
    }

    fn release_notes_close_button_at(&self, col: u16, row: u16) -> bool {
        let Some(inner) = self.release_notes_modal_inner() else {
            return false;
        };
        if inner.height < 4 || inner.width < 12 {
            return false;
        }
        let button =
            crate::ui::release_notes_close_button_rect(Rect::new(inner.x, inner.y, inner.width, 1));
        col >= button.x
            && col < button.x + button.width
            && row >= button.y
            && row < button.y + button.height
    }

    pub(super) fn rename_modal_inner(&self) -> Option<Rect> {
        self.onboarding_modal_inner(56, 7)
    }

    fn release_notes_body_rect(&self) -> Option<Rect> {
        let inner = self.release_notes_modal_inner()?;
        if inner.height < 8 || inner.width < 4 {
            return None;
        }
        Some(crate::ui::modal_stack_areas(inner, 2, 1, 0, 1).content)
    }

    fn release_notes_scroll_metrics(&self) -> Option<crate::pane::ScrollMetrics> {
        let notes = self.release_notes.as_ref()?;
        let body = self.release_notes_body_rect()?;
        let viewport_rows = body.height.max(1) as usize;
        let lines = crate::ui::release_notes_display_lines(
            notes,
            &self.update_install_command,
            &self.palette,
        );

        let rows_for_width = |wrap_width: u16| {
            crate::ui::release_notes_wrapped_line_count(&lines, wrap_width.max(1))
        };

        let full_width = body.width.max(1);
        let mut total_rows = rows_for_width(full_width);
        let wrap_width = if total_rows > viewport_rows && full_width > 1 {
            body.width.saturating_sub(1).max(1)
        } else {
            full_width
        };
        total_rows = rows_for_width(wrap_width);

        let max_offset_from_bottom = total_rows.saturating_sub(viewport_rows);
        Some(crate::pane::ScrollMetrics {
            offset_from_bottom: max_offset_from_bottom.saturating_sub(notes.scroll as usize),
            max_offset_from_bottom,
            viewport_rows,
        })
    }

    pub(crate) fn release_notes_max_scroll(&self) -> u16 {
        self.release_notes_scroll_metrics()
            .map(|metrics| metrics.max_offset_from_bottom as u16)
            .unwrap_or(0)
    }

    fn release_notes_scrollbar_target_at(
        &self,
        col: u16,
        row: u16,
    ) -> Option<ScrollbarClickTarget> {
        let body = self.release_notes_body_rect()?;
        let metrics = self.release_notes_scroll_metrics()?;
        let track = crate::ui::release_notes_scrollbar_rect(body, metrics)?;
        if !(col >= track.x
            && col < track.x + track.width
            && row >= track.y
            && row < track.y + track.height)
        {
            return None;
        }
        if let Some(grab_row_offset) = crate::ui::scrollbar_thumb_grab_offset(metrics, track, row) {
            Some(ScrollbarClickTarget::Thumb { grab_row_offset })
        } else {
            Some(ScrollbarClickTarget::Track {
                offset_from_bottom: crate::ui::scrollbar_offset_from_row(metrics, track, row),
            })
        }
    }

    fn release_notes_offset_for_drag_row(&self, row: u16, grab_row_offset: u16) -> Option<usize> {
        let body = self.release_notes_body_rect()?;
        let metrics = self.release_notes_scroll_metrics()?;
        let track = crate::ui::release_notes_scrollbar_rect(body, metrics)?;
        Some(crate::ui::scrollbar_offset_from_drag_row(
            metrics,
            track,
            row,
            grab_row_offset,
        ))
    }

    fn set_release_notes_offset_from_bottom(&mut self, offset_from_bottom: usize) {
        let max_scroll = self.release_notes_max_scroll() as usize;
        if let Some(notes) = &mut self.release_notes {
            notes.scroll = max_scroll.saturating_sub(offset_from_bottom) as u16;
        }
    }

    fn product_announcement_close_button_at(&self, col: u16, row: u16) -> bool {
        let Some(inner) = self.product_announcement_modal_inner() else {
            return false;
        };
        if inner.height < 4 || inner.width < 12 {
            return false;
        }
        let button =
            crate::ui::release_notes_close_button_rect(Rect::new(inner.x, inner.y, inner.width, 1));
        col >= button.x
            && col < button.x + button.width
            && row >= button.y
            && row < button.y + button.height
    }

    fn product_announcement_body_rect(&self) -> Option<Rect> {
        let inner = self.product_announcement_modal_inner()?;
        if inner.height < 8 || inner.width < 4 {
            return None;
        }
        Some(crate::ui::modal_stack_areas(inner, 2, 1, 0, 1).content)
    }

    fn product_announcement_scroll_metrics(&self) -> Option<crate::pane::ScrollMetrics> {
        let announcement = self.product_announcement.as_ref()?;
        let body = self.product_announcement_body_rect()?;
        let viewport_rows = body.height.max(1) as usize;
        let lines = crate::ui::product_announcement_display_lines(announcement, &self.palette);

        let rows_for_width = |wrap_width: u16| {
            crate::ui::release_notes_wrapped_line_count(&lines, wrap_width.max(1))
        };

        let full_width = body.width.max(1);
        let mut total_rows = rows_for_width(full_width);
        let wrap_width = if total_rows > viewport_rows && full_width > 1 {
            body.width.saturating_sub(1).max(1)
        } else {
            full_width
        };
        total_rows = rows_for_width(wrap_width);

        let max_offset_from_bottom = total_rows.saturating_sub(viewport_rows);
        Some(crate::pane::ScrollMetrics {
            offset_from_bottom: max_offset_from_bottom.saturating_sub(announcement.scroll as usize),
            max_offset_from_bottom,
            viewport_rows,
        })
    }

    pub(crate) fn product_announcement_max_scroll(&self) -> u16 {
        self.product_announcement_scroll_metrics()
            .map(|metrics| metrics.max_offset_from_bottom as u16)
            .unwrap_or(0)
    }

    fn product_announcement_scrollbar_target_at(
        &self,
        col: u16,
        row: u16,
    ) -> Option<ScrollbarClickTarget> {
        let body = self.product_announcement_body_rect()?;
        let metrics = self.product_announcement_scroll_metrics()?;
        let track = crate::ui::release_notes_scrollbar_rect(body, metrics)?;
        if !(col >= track.x
            && col < track.x + track.width
            && row >= track.y
            && row < track.y + track.height)
        {
            return None;
        }
        if let Some(grab_row_offset) = crate::ui::scrollbar_thumb_grab_offset(metrics, track, row) {
            Some(ScrollbarClickTarget::Thumb { grab_row_offset })
        } else {
            Some(ScrollbarClickTarget::Track {
                offset_from_bottom: crate::ui::scrollbar_offset_from_row(metrics, track, row),
            })
        }
    }

    fn product_announcement_offset_for_drag_row(
        &self,
        row: u16,
        grab_row_offset: u16,
    ) -> Option<usize> {
        let body = self.product_announcement_body_rect()?;
        let metrics = self.product_announcement_scroll_metrics()?;
        let track = crate::ui::release_notes_scrollbar_rect(body, metrics)?;
        Some(crate::ui::scrollbar_offset_from_drag_row(
            metrics,
            track,
            row,
            grab_row_offset,
        ))
    }

    fn set_product_announcement_offset_from_bottom(&mut self, offset_from_bottom: usize) {
        let max_scroll = self.product_announcement_max_scroll() as usize;
        if let Some(announcement) = &mut self.product_announcement {
            announcement.scroll = max_scroll.saturating_sub(offset_from_bottom) as u16;
        }
    }

    pub(super) fn handle_onboarding_mouse(&mut self, mouse: MouseEvent) {
        if !matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
            return;
        }

        let Some(inner) = self.onboarding_modal_inner(64, 16) else {
            return;
        };
        let actions = crate::ui::modal_stack_areas(inner, 2, 0, 1, 1)
            .actions
            .unwrap_or_default();
        let button = crate::ui::onboarding_welcome_continue_rect(actions);
        if modal_action_from_buttons(mouse.column, mouse.row, &[(button, ModalAction::Continue)])
            == Some(ModalAction::Continue)
        {
            self.request_complete_onboarding = true;
        }
    }

    pub(super) fn keybind_help_popup_rect(&self) -> Rect {
        crate::ui::centered_popup_rect(self.screen_rect(), 76, 22).unwrap_or_default()
    }

    fn keybind_help_modal_inner(&self) -> Option<Rect> {
        self.onboarding_modal_inner(76, 22)
    }

    fn keybind_help_close_button_at(&self, col: u16, row: u16) -> bool {
        let Some(inner) = self.keybind_help_modal_inner() else {
            return false;
        };
        if inner.height < 4 || inner.width < 12 {
            return false;
        }
        let button =
            crate::ui::release_notes_close_button_rect(Rect::new(inner.x, inner.y, inner.width, 1));
        col >= button.x
            && col < button.x + button.width
            && row >= button.y
            && row < button.y + button.height
    }

    fn keybind_help_body_rect(&self) -> Option<Rect> {
        let inner = self.keybind_help_modal_inner()?;
        if inner.height < 6 || inner.width < 4 {
            return None;
        }
        Some(crate::ui::modal_stack_areas(inner, 2, 1, 0, 1).content)
    }

    fn keybind_help_scroll_metrics(&self) -> Option<crate::pane::ScrollMetrics> {
        let body = self.keybind_help_body_rect()?;
        let viewport_rows = body.height.max(1) as usize;
        let wrap_width = body.width.max(1) as usize;
        let total_rows = crate::app::keybind_help::keybind_help_line_widths(self)
            .into_iter()
            .map(|width| width.max(1).div_ceil(wrap_width))
            .sum::<usize>();
        let max_offset_from_bottom = total_rows.saturating_sub(viewport_rows);
        Some(crate::pane::ScrollMetrics {
            offset_from_bottom: max_offset_from_bottom
                .saturating_sub(self.keybind_help.scroll as usize),
            max_offset_from_bottom,
            viewport_rows,
        })
    }

    fn keybind_help_scrollbar_target_at(&self, col: u16, row: u16) -> Option<ScrollbarClickTarget> {
        let body = self.keybind_help_body_rect()?;
        let metrics = self.keybind_help_scroll_metrics()?;
        let track = crate::ui::release_notes_scrollbar_rect(body, metrics)?;
        if !(col >= track.x
            && col < track.x + track.width
            && row >= track.y
            && row < track.y + track.height)
        {
            return None;
        }
        if let Some(grab_row_offset) = crate::ui::scrollbar_thumb_grab_offset(metrics, track, row) {
            Some(ScrollbarClickTarget::Thumb { grab_row_offset })
        } else {
            Some(ScrollbarClickTarget::Track {
                offset_from_bottom: crate::ui::scrollbar_offset_from_row(metrics, track, row),
            })
        }
    }

    fn keybind_help_offset_for_drag_row(&self, row: u16, grab_row_offset: u16) -> Option<usize> {
        let body = self.keybind_help_body_rect()?;
        let metrics = self.keybind_help_scroll_metrics()?;
        let track = crate::ui::release_notes_scrollbar_rect(body, metrics)?;
        Some(crate::ui::scrollbar_offset_from_drag_row(
            metrics,
            track,
            row,
            grab_row_offset,
        ))
    }

    pub(crate) fn keybind_help_max_scroll(&self) -> u16 {
        self.keybind_help_scroll_metrics()
            .map(|metrics| metrics.max_offset_from_bottom as u16)
            .unwrap_or(0)
    }

    fn set_keybind_help_offset_from_bottom(&mut self, offset_from_bottom: usize) {
        let max_scroll = self.keybind_help_max_scroll() as usize;
        self.keybind_help.scroll = max_scroll.saturating_sub(offset_from_bottom) as u16;
    }

    pub(super) fn scroll_keybind_help(&mut self, delta: i16) {
        let max_scroll = self.keybind_help_max_scroll();
        let current = self.keybind_help.scroll as i16;
        self.keybind_help.scroll = current.saturating_add(delta).clamp(0, max_scroll as i16) as u16;
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers, MouseButton, MouseEventKind};
    use ratatui::layout::Rect;

    use crate::app::control_plane::ControlPlaneAction;

    use super::super::{app_for_mouse_test, mouse};
    use super::*;

    #[test]
    fn control_plane_action_panel_mouse_hover_and_click_runs_action() {
        let mut app = app_for_mouse_test();
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.open("");
        app.state.control_plane.request = None;
        app.state.control_plane.action_panel_open = true;
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let panel = app.state.control_plane.action_panel;

        app.handle_overlay_mouse(mouse(MouseEventKind::Moved, panel.x + 1, panel.y + 1));
        assert_eq!(app.state.control_plane.action_panel_selected, 0);
        app.handle_overlay_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            panel.x + 1,
            panel.y + 1,
        ));
        assert!(!app.state.control_plane.action_panel_open);
        assert_eq!(app.state.control_plane.create_input.as_deref(), Some(""));
    }

    #[test]
    fn grouped_palette_rows_hover_and_click_through_overlay_handler() {
        let mut app = app_for_mouse_test();
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.open("");
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let body = app.state.control_plane.body;

        app.handle_mouse(mouse(MouseEventKind::Moved, body.x, body.y + 2));
        assert_eq!(app.state.control_plane.selected, 1);

        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            body.x,
            body.y + 1,
        ));
        // A normal row click selects without blurring the persistent search
        // target, and it must not run the primary action.
        assert_eq!(app.state.control_plane.selected, 0);
        assert!(app.state.control_plane.create_input.is_none());
        assert!(app.state.control_plane.search_focused);
    }

    #[test]
    fn control_plane_row_click_selects_without_activating() {
        let mut app = app_for_mouse_test();
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.open("");
        app.state.control_plane.request = None;
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let body = app.state.control_plane.body;

        // Row 0 in All is the "Create workspace" command; clicking must select
        // it without activating, so no create form is opened.
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            body.x,
            body.y + 1,
        ));
        assert_eq!(app.state.control_plane.selected, 0);
        assert!(app.state.control_plane.create_input.is_none());
        assert!(app.state.control_plane.connection_input.is_none());
        assert!(app.state.control_plane.request.is_none());
        assert!(app.state.control_plane.search_focused);
    }

    #[tokio::test]
    async fn control_plane_row_click_keeps_real_search_handler_active() {
        let mut app = app_for_mouse_test();
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.open("");
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let body = app.state.control_plane.body;
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            body.x,
            body.y + 1,
        ));
        let initial_rows = app.state.control_plane.rows().len();

        app.handle_key(crate::input::TerminalKey::new(
            KeyCode::Char('z'),
            KeyModifiers::NONE,
        ))
        .await;
        app.handle_key(crate::input::TerminalKey::new(
            KeyCode::Char('z'),
            KeyModifiers::NONE,
        ))
        .await;
        assert_eq!(app.state.control_plane.query, "zz");
        app.handle_key(crate::input::TerminalKey::new(
            KeyCode::Backspace,
            KeyModifiers::NONE,
        ))
        .await;
        assert_eq!(app.state.control_plane.query, "z");
        assert!(app.state.control_plane.rows().len() < initial_rows);
        assert!(app.state.control_plane.rows().iter().all(|row| {
            row.label.to_ascii_lowercase().contains('a')
                || row.subtitle.to_ascii_lowercase().contains('a')
        }));
    }

    #[test]
    fn control_plane_child_help_mouse_precedes_navigation() {
        let mut app = app_for_mouse_test();
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.section = crate::app::control_plane::ControlPlaneSection::Axis;
        app.state.control_plane.axis_child =
            Some(crate::app::control_plane::AxisChildState::Experiments);
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let hit = app.state.control_plane.help_button;
        assert!(hit.width > 0);
        app.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), hit.x, hit.y));
        assert!(app.state.control_plane.show_help);
        app.state.control_plane.error = Some("save failed".into());
        app.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), hit.x, hit.y));
        assert!(!app.state.control_plane.show_help);
        assert!(app.state.control_plane.error.is_some());
        assert!(app.state.control_plane.axis_child.is_some());
    }

    #[test]
    fn settings_form_mouse_cancel_and_validation_dismiss_are_isolated() {
        use crate::app::control_plane::{SettingsInput, SettingsInputKind};

        let mut app = app_for_mouse_test();
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.settings_input = Some(SettingsInput {
            kind: SettingsInputKind::Config(crate::config::ConfigSettingId::UiAccent),
            value: "invalid".into(),
        });
        app.state.control_plane.settings_input_error = Some("invalid color".into());
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        assert_eq!(app.state.control_plane.retry_button, Rect::default());
        let dismiss = app.state.control_plane.cancel_button;
        app.handle_overlay_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            dismiss.x,
            dismiss.y,
        ));
        assert!(app.state.control_plane.settings_input_error.is_none());
        assert!(app.state.control_plane.settings_input.is_some());

        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let cancel = app.state.control_plane.cancel_button;
        app.handle_overlay_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            cancel.x,
            cancel.y,
        ));
        assert!(app.state.control_plane.settings_input.is_none());
    }

    #[test]
    fn command_palette_binding_editor_mouse_uses_generic_setting_rows() {
        use crate::app::control_plane::{
            AxisChildState, BindingDraftValue, CommandPaletteBinding, CommandPaletteBindingDraft,
            SettingsPage,
        };

        let mut app = app_for_mouse_test();
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.section = crate::app::control_plane::ControlPlaneSection::Axis;
        app.state.control_plane.axis_child = Some(AxisChildState::Settings(
            SettingsPage::CommandPaletteBindings,
        ));
        app.state.control_plane.command_palette_bindings = vec![CommandPaletteBinding {
            query: String::new(),
            user_configured: true,
            current: crate::config::BindingConfig::one("prefix+p"),
            effective: crate::config::BindingConfig::one("prefix+p"),
        }];
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let body = app.state.control_plane.body;
        app.handle_overlay_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            body.x,
            body.y + 1,
        ));
        assert!(matches!(
            app.state.control_plane.axis_child,
            Some(AxisChildState::Settings(
                SettingsPage::CommandPaletteBinding
            ))
        ));

        // The generic settings-row click path activates capture and reset without
        // a command-palette-specific mouse branch.
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let rows = app.state.control_plane.rows();
        let capture = rows
            .iter()
            .position(|row| row.label == "+ Capture direct binding")
            .unwrap();
        let body = app.state.control_plane.body;
        app.handle_overlay_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            body.x,
            body.y + capture as u16 + 1,
        ));
        assert_eq!(
            app.state
                .control_plane
                .command_palette_binding_capture_prefix,
            Some(false)
        );
        app.state
            .control_plane
            .command_palette_binding_capture_prefix = None;

        app.state.control_plane.command_palette_binding_draft = Some(CommandPaletteBindingDraft {
            original_query: Some(String::new()),
            query: String::new(),
            value: BindingDraftValue::Disabled,
        });
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let rows = app.state.control_plane.rows();
        let reset = rows
            .iter()
            .position(|row| row.label == "Reset to default")
            .unwrap();
        let body = app.state.control_plane.body;
        app.handle_overlay_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            body.x,
            body.y + reset as u16 + 1,
        ));
        assert_eq!(
            app.state
                .control_plane
                .command_palette_binding_draft
                .as_ref()
                .unwrap()
                .value,
            BindingDraftValue::Default
        );

        app.state.control_plane.command_palette_binding_draft = Some(CommandPaletteBindingDraft {
            original_query: None,
            query: "\n".into(),
            value: BindingDraftValue::Disabled,
        });
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let rows = app.state.control_plane.rows();
        let apply = rows
            .iter()
            .position(|row| row.label == "Apply binding")
            .unwrap();
        let body = app.state.control_plane.body;
        app.handle_overlay_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            body.x,
            body.y + apply as u16 + 1,
        ));
        assert!(app.state.control_plane.settings_input_error.is_some());
    }

    #[test]
    fn control_plane_normal_footer_mouse_actions_are_clickable() {
        // Context with Create + Refresh and no selected row.
        let mut create = app_for_mouse_test();
        create.state.mode = Mode::ControlPlane;
        create.state.control_plane.open("");
        create.state.control_plane.section =
            crate::app::control_plane::ControlPlaneSection::Workspaces;
        create
            .state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let hit = create.state.control_plane.create_button;
        assert!(hit.width > 0);
        create.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), hit.x, hit.y));
        assert!(create.state.control_plane.create_input.is_some());

        let mut refresh = app_for_mouse_test();
        refresh.state.mode = Mode::ControlPlane;
        refresh.state.control_plane.open("");
        refresh.state.control_plane.section =
            crate::app::control_plane::ControlPlaneSection::Workspaces;
        refresh
            .state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let hit = refresh.state.control_plane.retry_button;
        assert!(hit.width > 0);
        refresh.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), hit.x, hit.y));
        assert!(refresh.state.control_plane.error.is_none());

        let mut panel = app_for_mouse_test();
        panel.state.mode = Mode::ControlPlane;
        panel.state.control_plane.open("");
        panel
            .state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let hit = panel.state.control_plane.panel_button;
        panel.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), hit.x, hit.y));
        assert!(panel.state.control_plane.action_panel_open);

        let mut help = app_for_mouse_test();
        help.state.mode = Mode::ControlPlane;
        help.state.control_plane.open("");
        help.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let hit = help.state.control_plane.help_button;
        help.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), hit.x, hit.y));
        assert!(help.state.control_plane.show_help);

        let mut activate = app_for_mouse_test();
        activate.state.mode = Mode::ControlPlane;
        activate.state.control_plane.section =
            crate::app::control_plane::ControlPlaneSection::Commands;
        activate
            .state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let hit = activate.state.control_plane.activate_button;
        assert!(hit.width > 0);
        activate.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), hit.x, hit.y));
        assert!(activate.state.control_plane.create_input.is_some());

        let mut close = app_for_mouse_test();
        close.state.mode = Mode::ControlPlane;
        close.state.control_plane.open("");
        close
            .state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let hit = close.state.control_plane.close_button;
        close.handle_mouse(mouse(MouseEventKind::Down(MouseButton::Left), hit.x, hit.y));
        assert_ne!(close.state.mode, Mode::ControlPlane);
    }

    #[test]
    fn control_plane_action_panel_mouse_click_dispatches_non_first_action() {
        let mut app = app_for_mouse_test();
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.open("");
        app.state.control_plane.section =
            crate::app::control_plane::ControlPlaneSection::Workspaces;
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        app.state.control_plane.action_panel_open = true;
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let panel = app.state.control_plane.action_panel;
        assert_eq!(
            app.state.control_plane.selected_actions(),
            [ControlPlaneAction::Create, ControlPlaneAction::Refresh]
        );
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            panel.x + 1,
            panel.y + 2,
        ));
        assert!(!app.state.control_plane.action_panel_open);
        assert_eq!(app.state.control_plane.action_panel_selected, 1);
    }

    #[test]
    fn control_plane_footer_create_uses_selected_row_context_in_all() {
        let mut app = app_for_mouse_test();
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.open("");
        let session = crate::control_plane::SessionRef {
            connection: "local".into(),
            session: crate::session::DEFAULT_SESSION_NAME.into(),
        };
        app.state.control_plane.current_session = Some(session.clone());
        app.state
            .control_plane
            .catalog
            .workspaces
            .push(crate::control_plane_read::WorkspaceView {
                id: crate::control_plane::WorkspaceRef {
                    connection: session.connection,
                    session: session.session,
                    workspace_id: "w1".into(),
                },
                label: "project".into(),
                agent_status: crate::api::schema::AgentStatus::Idle,
                freshness: crate::control_plane_read::Freshness::Fresh,
                actions: crate::control_plane_read::Actions {
                    inspect: true,
                    focus: true,
                    stop: true,
                },
            });
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));

        let workspace_idx = app
            .state
            .control_plane
            .rows()
            .iter()
            .position(|row| {
                matches!(
                    row.target,
                    crate::app::control_plane::ControlPlaneTarget::Workspace(_)
                )
            })
            .expect("workspace row present");
        app.state.control_plane.selected = workspace_idx;
        // Recompute so the contextual Create hitbox is laid out for the selected row.
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));

        let create = app.state.control_plane.create_button;
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            create.x,
            create.y,
        ));
        assert_eq!(app.state.control_plane.create_input.as_deref(), Some(""));
        assert!(app.state.control_plane.create_workspace);

        // Now select a session row in All: Create must create a session.
        app.state.control_plane.create_input = None;
        app.state.control_plane.create_workspace = false;
        app.state
            .control_plane
            .catalog
            .sessions
            .push(crate::control_plane_read::SessionView {
                id: crate::control_plane::SessionRef {
                    connection: "local".into(),
                    session: "main".into(),
                },
                running: true,
                configured: false,
                root: None,
                root_conflict: false,
                freshness: crate::control_plane_read::Freshness::Fresh,
                actions: crate::control_plane_read::Actions {
                    inspect: true,
                    focus: true,
                    stop: true,
                },
            });
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let session_idx = app
            .state
            .control_plane
            .rows()
            .iter()
            .position(|row| {
                matches!(
                    row.target,
                    crate::app::control_plane::ControlPlaneTarget::Session(_)
                )
            })
            .expect("session row present");
        app.state.control_plane.selected = session_idx;
        // Recompute so the Create hitbox follows the session row's rendered label.
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let create = app.state.control_plane.create_button;
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            create.x,
            create.y,
        ));
        assert_eq!(app.state.control_plane.create_input.as_deref(), Some(""));
        assert!(!app.state.control_plane.create_workspace);
    }

    #[test]
    fn control_plane_commands_invisible_create_click_does_nothing() {
        let mut app = app_for_mouse_test();
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.section = crate::app::control_plane::ControlPlaneSection::Commands;
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        // A command row is selected; selected_actions() is [Activate], no Create.
        app.state.control_plane.selected = 0;
        assert!(app
            .state
            .control_plane
            .selected_actions()
            .iter()
            .all(|a| *a != crate::app::control_plane::ControlPlaneAction::Create));

        let create = app.state.control_plane.create_button;
        assert_eq!(
            create.width, 0,
            "no create hitbox when Create is not in selected_actions()"
        );
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            create.x,
            create.y,
        ));
        assert!(app.state.control_plane.create_input.is_none());
        assert!(app.state.control_plane.connection_input.is_none());
        assert!(app.state.control_plane.request.is_none());
    }

    #[test]
    fn control_plane_activities_invisible_create_click_does_nothing() {
        let mut app = app_for_mouse_test();
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.section =
            crate::app::control_plane::ControlPlaneSection::Activities;
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        // Activities never offers Create, with or without a selected row.
        assert!(app
            .state
            .control_plane
            .selected_actions()
            .iter()
            .all(|a| *a != crate::app::control_plane::ControlPlaneAction::Create));

        let create = app.state.control_plane.create_button;
        assert_eq!(
            create.width, 0,
            "no create hitbox when Create is not in selected_actions()"
        );
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            create.x,
            create.y,
        ));
        assert!(app.state.control_plane.create_input.is_none());
        assert!(app.state.control_plane.connection_input.is_none());
        assert!(app.state.control_plane.request.is_none());
    }

    #[test]
    fn control_plane_all_with_command_selected_invisible_create_click_does_nothing() {
        let mut app = app_for_mouse_test();
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.open("");
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        // In All, the first group is Commands, so row 0 is a command row whose
        // selected_actions() is [Activate] (no Create).
        let command_idx = app
            .state
            .control_plane
            .rows()
            .iter()
            .position(|row| {
                matches!(
                    row.target,
                    crate::app::control_plane::ControlPlaneTarget::Command(_)
                )
            })
            .expect("command row present in All");
        app.state.control_plane.selected = command_idx;
        assert!(app
            .state
            .control_plane
            .selected_actions()
            .iter()
            .all(|a| *a != crate::app::control_plane::ControlPlaneAction::Create));
        // `open()` seeds a Refresh request; clear it so the test only observes
        // what the click itself produces.
        app.state.control_plane.request = None;

        let create = app.state.control_plane.create_button;
        assert_eq!(
            create.width, 0,
            "no create hitbox when Create is not in selected_actions()"
        );
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            create.x,
            create.y,
        ));
        assert!(app.state.control_plane.create_input.is_none());
        assert!(app.state.control_plane.connection_input.is_none());
        assert!(app.state.control_plane.request.is_none());
    }

    #[test]
    fn control_plane_footer_create_section_flags() {
        let mut app = app_for_mouse_test();
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.section =
            crate::app::control_plane::ControlPlaneSection::Workspaces;
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let create = app.state.control_plane.create_button;
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            create.x,
            create.y,
        ));
        assert_eq!(app.state.control_plane.create_input.as_deref(), Some(""));
        assert!(app.state.control_plane.create_workspace);

        app.state.control_plane.create_input = None;
        app.state.control_plane.create_workspace = false;
        app.state.control_plane.section = crate::app::control_plane::ControlPlaneSection::Sessions;
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            create.x,
            create.y,
        ));
        assert_eq!(app.state.control_plane.create_input.as_deref(), Some(""));
        assert!(!app.state.control_plane.create_workspace);
    }

    #[test]
    fn control_plane_connection_session_button_hitbox_is_blank() {
        // The dedicated connection "new session" footer button is removed; its
        // hitbox is blank so no stale click can fire. Session creation in the
        // Connections section is still available via the keyboard 'n' contextual
        // Create action.
        let mut app = app_for_mouse_test();
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.section =
            crate::app::control_plane::ControlPlaneSection::Connections;
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let session = app.state.control_plane.session_button;
        assert_eq!(
            session.width, 0,
            "session_button no longer has a live hitbox"
        );
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            session.x,
            session.y,
        ));
        assert!(app.state.control_plane.create_input.is_none());
        assert!(app.state.control_plane.connection_input.is_none());
    }

    #[test]
    fn control_plane_connection_create_button_opens_session_creation() {
        // For a selected Connection row the contextual Create action means
        // "new session": a mouse click on the footer Create hitbox must open
        // session creation via run_action(Create), exactly like the keyboard
        // `n` hotkey. Add Connection stays a first-class command in the
        // Commands section and via the +/Ctrl+A path.
        let mut app = app_for_mouse_test();
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.section =
            crate::app::control_plane::ControlPlaneSection::Connections;
        app.state.control_plane.catalog.connections.push(
            crate::control_plane_read::ConnectionView {
                id: "local".into(),
                health: crate::control_plane_read::Freshness::Fresh,
                actions: crate::control_plane_read::Actions {
                    inspect: true,
                    focus: true,
                    stop: false,
                },
            },
        );
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let conn_idx = app
            .state
            .control_plane
            .rows()
            .iter()
            .position(|row| {
                matches!(
                    row.target,
                    crate::app::control_plane::ControlPlaneTarget::Connection(_)
                )
            })
            .expect("connection row present");
        app.state.control_plane.selected = conn_idx;
        // Recompute so the contextual Create hitbox is laid out for the row.
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let create = app.state.control_plane.create_button;
        assert!(
            create.width > 0,
            "Create hitbox is live for a connection row"
        );
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            create.x,
            create.y,
        ));
        assert_eq!(app.state.control_plane.create_input.as_deref(), Some(""));
        assert!(!app.state.control_plane.create_workspace);
        assert!(app.state.control_plane.connection_input.is_none());
    }

    #[test]
    fn control_plane_mouse_tabs_follow_sections() {
        let mut app = app_for_mouse_test();
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.open("");
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        let activities = app.state.control_plane.tabs[5];
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            activities.x,
            activities.y,
        ));
        assert_eq!(
            app.state.control_plane.section,
            crate::app::control_plane::ControlPlaneSection::Activities
        );

        let sessions = app.state.control_plane.tabs[3];
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            sessions.x,
            sessions.y,
        ));
        assert_eq!(
            app.state.control_plane.section,
            crate::app::control_plane::ControlPlaneSection::Sessions
        );
    }

    #[test]
    fn clicking_keybind_help_close_button_closes_overlay() {
        let mut app = app_for_mouse_test();
        app.state.mode = Mode::KeybindHelp;

        let rect = app.state.keybind_help_popup_rect();
        let inner = Rect::new(
            rect.x + 1,
            rect.y + 1,
            rect.width.saturating_sub(2),
            rect.height.saturating_sub(2),
        );
        let close =
            crate::ui::release_notes_close_button_rect(Rect::new(inner.x, inner.y, inner.width, 1));
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            close.x,
            close.y,
        ));

        assert_eq!(app.state.mode, Mode::Navigate);
    }

    #[test]
    fn onboarding_hover_does_not_change_selection() {
        let mut app = app_for_mouse_test();
        app.state.mode = Mode::Onboarding;

        let inner = app.state.onboarding_modal_inner(64, 16).unwrap();
        let content = crate::ui::modal_stack_areas(inner, 2, 0, 1, 1).content;
        app.handle_mouse(mouse(MouseEventKind::Moved, content.x + 2, content.y));

        assert!(!app.state.request_complete_onboarding);
    }

    #[test]
    fn onboarding_click_continue_requests_completion() {
        let mut app = app_for_mouse_test();
        app.state.mode = Mode::Onboarding;

        let inner = app.state.onboarding_modal_inner(64, 16).unwrap();
        let actions = crate::ui::modal_stack_areas(inner, 2, 0, 1, 1)
            .actions
            .unwrap();
        let continue_rect = crate::ui::onboarding_welcome_continue_rect(actions);
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            continue_rect.x,
            continue_rect.y,
        ));

        assert!(app.state.request_complete_onboarding);
    }

    #[test]
    fn release_notes_preview_scrollbar_uses_full_content_body() {
        let mut app = app_for_mouse_test();
        app.state.view.sidebar_rect = Rect::new(0, 0, 24, 16);
        app.state.view.terminal_area = Rect::new(24, 0, 96, 16);
        app.state.release_notes = Some(crate::app::state::ReleaseNotesState {
            version: "9.9.9".into(),
            body: "### Added\n- Custom command keybindings now accept an optional description field.\n\n### Fixed\n- Sidebar Git status refresh now deduplicates workspaces.\n- Large restored sessions no longer leave panes without shells after startup.\n- Pane shutdown no longer warns after the direct child has already exited.\n- Closing the last pane or tab in a parent worktree workspace now shows the existing confirmation before closing the whole worktree group.\n- Update prompts, toasts, and docs now distinguish installing a new binary from stopping or reattaching a running Axis session to use it."
                .into(),
            scroll: 0,
            preview: true,
        });
        app.state.update_install_command = "brew update && brew upgrade axis".into();

        let inner = app.state.release_notes_modal_inner().unwrap();
        let expected_body = crate::ui::modal_stack_areas(inner, 2, 1, 0, 1).content;
        let body = app.state.release_notes_body_rect().unwrap();

        assert_eq!(body, expected_body);

        let metrics = app.state.release_notes_scroll_metrics().unwrap();
        assert_eq!(metrics.viewport_rows, body.height as usize);
        assert!(metrics.max_offset_from_bottom > 0);

        let track = crate::ui::release_notes_scrollbar_rect(body, metrics).unwrap();
        assert_eq!(track.y, body.y);
        assert!(matches!(
            app.state
                .release_notes_scrollbar_target_at(track.x, track.y),
            Some(ScrollbarClickTarget::Thumb { .. } | ScrollbarClickTarget::Track { .. })
        ));
    }

    #[test]
    fn control_plane_activate_click_parity_across_row_kinds() {
        // Every rendered contextual action — including Activate/Enter — must
        // own an exact hitbox, and a mouse click on it must route through the
        // same run_action(Activate) path as the keyboard Enter hotkey and the
        // action panel. This sweeps command/connection/session/workspace/
        // candidate rows and asserts click == keyboard for the observable
        // effect, plus that the click never falls through to row selection.
        use crate::api::schema::WorkspaceCandidate;
        use crate::app::control_plane::{
            ControlPlaneCommand, ControlPlaneSection, ControlPlaneTarget,
        };
        use crate::control_plane::{SessionRef, WorkspaceRef};
        use crate::control_plane_read::{
            Actions, ConnectionView, Freshness, SessionView, WorkspaceView,
        };
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        #[derive(Debug, Clone, Copy)]
        enum Kind {
            Command,
            Connection,
            Session,
            Workspace,
            Candidate,
        }

        fn build(kind: Kind) -> App {
            let mut app = app_for_mouse_test();
            app.state.mode = Mode::ControlPlane;
            // Deterministic dispatch: no real connection service or job worker,
            // so Focus() attempts record intent (error / pending reconnect /
            // close) instead of spawning runtime work.
            app.control_plane_service = None;
            app.control_plane_jobs = None;
            let cp = &mut app.state.control_plane;
            match kind {
                Kind::Command => {
                    cp.section = ControlPlaneSection::Commands;
                    cp.compute_geometry(Rect::new(0, 0, 80, 24));
                    let idx = cp
                        .rows()
                        .iter()
                        .position(|r| {
                            matches!(
                                r.target,
                                ControlPlaneTarget::Command(ControlPlaneCommand::AddConnection)
                            )
                        })
                        .expect("AddConnection command row");
                    cp.selected = idx;
                }
                Kind::Connection => {
                    cp.section = ControlPlaneSection::Connections;
                    cp.catalog.connections.push(ConnectionView {
                        id: "local".into(),
                        health: Freshness::Fresh,
                        actions: Actions {
                            inspect: true,
                            focus: true,
                            stop: false,
                        },
                    });
                    cp.compute_geometry(Rect::new(0, 0, 80, 24));
                    let idx = cp
                        .rows()
                        .iter()
                        .position(|r| matches!(r.target, ControlPlaneTarget::Connection(_)))
                        .expect("connection row");
                    cp.selected = idx;
                }
                Kind::Session => {
                    cp.section = ControlPlaneSection::Sessions;
                    cp.catalog.sessions.push(SessionView {
                        id: SessionRef {
                            connection: "local".into(),
                            session: "main".into(),
                        },
                        running: true,
                        configured: false,
                        root: None,
                        root_conflict: false,
                        freshness: Freshness::Fresh,
                        actions: Actions {
                            inspect: true,
                            focus: true,
                            stop: true,
                        },
                    });
                    cp.compute_geometry(Rect::new(0, 0, 80, 24));
                    let idx = cp
                        .rows()
                        .iter()
                        .position(|r| matches!(r.target, ControlPlaneTarget::Session(_)))
                        .expect("session row");
                    cp.selected = idx;
                }
                Kind::Workspace => {
                    cp.section = ControlPlaneSection::Workspaces;
                    // App::new seeds current_session to the default local session;
                    // clear it so the workspace below is not filtered out of the
                    // Workspaces section.
                    cp.current_session = None;
                    cp.catalog.workspaces.push(WorkspaceView {
                        id: WorkspaceRef {
                            connection: "local".into(),
                            session: "main".into(),
                            workspace_id: "w1".into(),
                        },
                        label: "project".into(),
                        agent_status: crate::api::schema::AgentStatus::Idle,
                        freshness: Freshness::Fresh,
                        actions: Actions {
                            inspect: true,
                            focus: true,
                            stop: false,
                        },
                    });
                    cp.compute_geometry(Rect::new(0, 0, 80, 24));
                    let idx = cp
                        .rows()
                        .iter()
                        .position(|r| matches!(r.target, ControlPlaneTarget::Workspace(_)))
                        .expect("workspace row");
                    cp.selected = idx;
                }
                Kind::Candidate => {
                    cp.section = ControlPlaneSection::Workspaces;
                    cp.current_session = Some(SessionRef {
                        connection: "local".into(),
                        session: "main".into(),
                    });
                    cp.candidates.push(WorkspaceCandidate {
                        path: "/tmp/project".into(),
                        suggested_name: "project".into(),
                    });
                    // Candidate Activate targets the current session, which in
                    // the default path spawns a real workspace (needs a Tokio
                    // runtime unavailable here). Route through the client-owned
                    // path, which rejects Focus(Candidate) with a queued error
                    // instead of spawning — still the same run_action(Activate)
                    // path for both click and keyboard.
                    app.client_owned_control_plane = true;
                    cp.compute_geometry(Rect::new(0, 0, 80, 24));
                    let idx = cp
                        .rows()
                        .iter()
                        .position(|r| matches!(r.target, ControlPlaneTarget::Candidate { .. }))
                        .expect("candidate row");
                    cp.selected = idx;
                }
            }
            cp.compute_geometry(Rect::new(0, 0, 80, 24));
            app
        }

        for kind in [
            Kind::Command,
            Kind::Connection,
            Kind::Session,
            Kind::Workspace,
        ] {
            let mut click = build(kind);
            let mut keyb = build(kind);
            let selected = click.state.control_plane.selected;
            let activate = click.state.control_plane.activate_button;
            assert!(activate.width > 0, "{kind:?}: Activate hitbox is live");

            click.handle_mouse(mouse(
                MouseEventKind::Down(MouseButton::Left),
                activate.x,
                activate.y,
            ));
            crate::app::control_plane::handle_key(
                &mut keyb.state.control_plane,
                KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
            );
            keyb.run_control_plane_request();

            // Parity: the click and keyboard paths produce identical state.
            assert_eq!(
                click.state.control_plane.request, keyb.state.control_plane.request,
                "{kind:?}: request parity"
            );
            assert_eq!(
                click.state.control_plane.pending_confirmation,
                keyb.state.control_plane.pending_confirmation,
                "{kind:?}: pending_confirmation parity"
            );
            assert_eq!(
                click.state.control_plane.create_input, keyb.state.control_plane.create_input,
                "{kind:?}: create_input parity"
            );
            assert_eq!(
                click.state.control_plane.create_workspace,
                keyb.state.control_plane.create_workspace,
                "{kind:?}: create_workspace parity"
            );
            assert_eq!(
                click.state.control_plane.connection_input,
                keyb.state.control_plane.connection_input,
                "{kind:?}: connection_input parity"
            );
            assert_eq!(
                click.pending_client_reconnect, keyb.pending_client_reconnect,
                "{kind:?}: pending_client_reconnect parity"
            );
            assert_eq!(click.state.mode, keyb.state.mode, "{kind:?}: mode parity");
            assert_eq!(
                click.state.control_plane.error, keyb.state.control_plane.error,
                "{kind:?}: error parity"
            );
            // Clicking the footer Activate hitbox must not fall through to
            // row selection (row clicks select; Activate activates).
            assert_eq!(
                click.state.control_plane.selected, selected,
                "{kind:?}: Activate click did not change selection"
            );

            // Concrete effect: Activate actually did something per kind.
            match kind {
                Kind::Command => assert!(
                    click.state.control_plane.connection_input.is_some(),
                    "Command Activate ran the Add Connection command"
                ),
                Kind::Connection => assert!(
                    click.state.control_plane.error.is_some(),
                    "Connection Activate attempted attach (service unavailable in test)"
                ),
                Kind::Session => {
                    assert!(
                        click.pending_client_reconnect.is_some(),
                        "Session Activate scheduled attach"
                    );
                    assert_eq!(
                        click.state.mode,
                        Mode::Terminal,
                        "Session Activate closed the palette"
                    );
                }
                Kind::Workspace => assert!(
                    click.state.control_plane.error.is_some(),
                    "Workspace Activate attempted focus (no job worker in test)"
                ),
                Kind::Candidate => unreachable!("Candidate Activate is verified separately"),
            }
        }

        // Candidate Activate routes to Focus(Candidate). Dispatching that in a
        // plain unit test spawns a real workspace pane (needs a Tokio runtime),
        // so verify the routing target directly: the Activate hitbox is live,
        // disjoint from Create, and both run_action(Activate) and the keyboard
        // Enter hotkey set the same Focus(Candidate) request before dispatch.
        // The click handler routes through the same activate_button branch as
        // the kinds above, so its parity with keyboard is established there.
        let cand = build(Kind::Candidate);
        let cand_selected = cand.state.control_plane.selected;
        let cand_activate = cand.state.control_plane.activate_button;
        let cand_create = cand.state.control_plane.create_button;
        assert!(cand_activate.width > 0, "Candidate Activate hitbox is live");
        assert!(cand_create.width > 0, "Candidate Create hitbox is live");
        assert!(
            !rect_contains(cand_activate, cand_create.x, cand_create.y),
            "Candidate Activate hitbox is disjoint from Create"
        );
        assert!(
            !rect_contains(cand_create, cand_activate.x, cand_activate.y),
            "Candidate Create hitbox is disjoint from Activate"
        );
        // run_action(Activate) sets Focus(Candidate).
        let mut via_run = build(Kind::Candidate);
        via_run
            .state
            .control_plane
            .run_action(crate::app::control_plane::ControlPlaneAction::Activate);
        let focus_candidate = via_run.state.control_plane.request.clone();
        assert!(
            matches!(
                focus_candidate,
                Some(crate::app::control_plane::ControlPlaneRequest::Focus(
                    crate::app::control_plane::ControlPlaneTarget::Candidate { .. }
                ))
            ),
            "run_action(Activate) on a candidate sets Focus(Candidate)"
        );
        // Keyboard Enter sets the same request (no dispatch, to avoid spawn).
        let mut via_key = build(Kind::Candidate);
        crate::app::control_plane::handle_key(
            &mut via_key.state.control_plane,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        );
        assert_eq!(
            via_key.state.control_plane.request, focus_candidate,
            "Candidate: keyboard Enter sets the same request as run_action(Activate)"
        );
        assert_eq!(
            via_key.state.control_plane.selected, cand_selected,
            "Candidate: keyboard Enter did not change selection"
        );
    }

    #[test]
    fn control_plane_connection_create_new_session_vs_ctrl_a_add_connection() {
        // For a selected Connection row the contextual Create action means
        // "new session": both the keyboard `n` hotkey and a mouse click on the
        // footer Create hitbox must open session creation. Add Connection
        // stays a separate first-class path reachable via Ctrl+A and `+`.
        use crate::app::control_plane::{ControlPlaneSection, ControlPlaneTarget};
        use crate::control_plane_read::{Actions, ConnectionView, Freshness};
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        fn app_with_connection_selected() -> App {
            let mut app = app_for_mouse_test();
            app.state.mode = Mode::ControlPlane;
            app.control_plane_service = None;
            app.control_plane_jobs = None;
            let cp = &mut app.state.control_plane;
            cp.section = ControlPlaneSection::Connections;
            cp.catalog.connections.push(ConnectionView {
                id: "local".into(),
                health: Freshness::Fresh,
                actions: Actions {
                    inspect: true,
                    focus: true,
                    stop: false,
                },
            });
            cp.compute_geometry(Rect::new(0, 0, 80, 24));
            let idx = cp
                .rows()
                .iter()
                .position(|r| matches!(r.target, ControlPlaneTarget::Connection(_)))
                .expect("connection row");
            cp.selected = idx;
            cp.compute_geometry(Rect::new(0, 0, 80, 24));
            app
        }

        // Ctrl+n (contextual Create) opens session creation.
        let mut n = app_with_connection_selected();
        crate::app::control_plane::handle_key(
            &mut n.state.control_plane,
            KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL),
        );
        assert_eq!(n.state.control_plane.create_input.as_deref(), Some(""));
        assert!(
            !n.state.control_plane.create_workspace,
            "Create on a connection is a new session"
        );
        assert!(
            n.state.control_plane.connection_input.is_none(),
            "Create must not open Add Connection"
        );

        // Mouse click on the footer Create hitbox matches keyboard `n`.
        let mut click = app_with_connection_selected();
        let create = click.state.control_plane.create_button;
        assert!(
            create.width > 0,
            "Create hitbox is live for a connection row"
        );
        click.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            create.x,
            create.y,
        ));
        assert_eq!(click.state.control_plane.create_input.as_deref(), Some(""));
        assert!(!click.state.control_plane.create_workspace);
        assert!(click.state.control_plane.connection_input.is_none());

        // Ctrl+A opens the contextual action panel; Add Connection remains
        // reachable through its explicit `+` command path.
        let mut ctrl_a = app_with_connection_selected();
        crate::app::control_plane::handle_key(
            &mut ctrl_a.state.control_plane,
            KeyEvent::new(KeyCode::Char('a'), KeyModifiers::CONTROL),
        );
        assert!(ctrl_a.state.control_plane.action_panel_open);
        assert!(ctrl_a.state.control_plane.connection_input.is_none());
        assert!(ctrl_a.state.control_plane.create_input.is_none());

        // `+` likewise opens Add Connection.
        let mut plus = app_with_connection_selected();
        crate::app::control_plane::handle_key(
            &mut plus.state.control_plane,
            KeyEvent::new(KeyCode::Char('+'), KeyModifiers::NONE),
        );
        assert!(plus.state.control_plane.connection_input.is_some());
        assert!(plus.state.control_plane.create_input.is_none());
    }

    // --- footer state / tiny behavior repair coverage ---

    #[test]
    fn create_form_mouse_confirm_matches_keyboard_enter_and_cancel_matches_esc() {
        use crate::app::control_plane::{handle_key, ControlPlaneRequest, ControlPlaneSection};
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        // The mouse confirm hitbox self-executes run_control_plane_request
        // (the runtime has no post-mouse drain, unlike the keyboard dispatcher
        // which runs the drain when handle_key returns false). So the request
        // payload is visible only at the handle_key layer: verify it via
        // keyboard Enter, then assert mouse parity at the App layer.
        // jobs=None keeps the drain deterministic (no real worker).
        // CreateWorkspace is a contextual control-plane request that spawns a pane,
        // so its typed confirm is verified via keyboard only; CreateSession
        // drains through submit_control_plane_request and is verified end to
        // end via mouse.
        fn open_create_form(workspace: bool) -> App {
            let mut app = app_for_mouse_test();
            app.state.mode = Mode::ControlPlane;
            app.control_plane_jobs = None;
            app.state.control_plane.section = if workspace {
                ControlPlaneSection::Workspaces
            } else {
                ControlPlaneSection::Sessions
            };
            app.state.control_plane.current_connection = Some("local".into());
            app.state
                .control_plane
                .compute_geometry(Rect::new(0, 0, 80, 24));
            let create = app.state.control_plane.create_button;
            assert!(create.width > 0, "Create hitbox live");
            app.handle_mouse(mouse(
                MouseEventKind::Down(MouseButton::Left),
                create.x,
                create.y,
            ));
            assert!(app.state.control_plane.create_input.is_some());
            assert_eq!(app.state.control_plane.create_workspace, workspace);
            // Recompute in the create state so confirm/cancel hitboxes are live.
            app.state
                .control_plane
                .compute_geometry(Rect::new(0, 0, 80, 24));
            app
        }

        // Workspace: empty mouse confirm sets the validation error, like Enter.
        let mut app = open_create_form(true);
        let confirm = app.state.control_plane.confirm_button;
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            confirm.x,
            confirm.y,
        ));
        assert!(
            app.state.control_plane.create_input.is_some(),
            "empty keeps form open"
        );
        assert_eq!(
            app.state.control_plane.error.as_deref(),
            Some("workspace path cannot be empty")
        );
        assert!(app.state.control_plane.request.is_none());

        // Workspace: typed keyboard Enter emits the CreateWorkspace payload.
        // (Mouse typed confirm would spawn a pane via the control-plane path, so the
        // payload is verified at the handle_key layer where it is visible.)
        let mut keyb = open_create_form(true);
        for c in "/tmp/proj".chars() {
            handle_key(
                &mut keyb.state.control_plane,
                KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE),
            );
        }
        handle_key(
            &mut keyb.state.control_plane,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        );
        assert_eq!(
            keyb.state.control_plane.request,
            Some(ControlPlaneRequest::CreateWorkspace {
                root: "/tmp/proj".into()
            })
        );
        assert!(keyb.state.control_plane.create_input.is_none());

        // Session: empty mouse confirm sets the session validation error.
        let mut app = open_create_form(false);
        let confirm = app.state.control_plane.confirm_button;
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            confirm.x,
            confirm.y,
        ));
        assert!(
            app.state.control_plane.create_input.is_some(),
            "empty keeps form open"
        );
        assert_eq!(
            app.state.control_plane.error.as_deref(),
            Some("session name cannot be empty")
        );
        assert!(app.state.control_plane.request.is_none());

        // Session: typed mouse confirm == keyboard Enter (request + flags).
        let mut click = open_create_form(false);
        let mut keyb = open_create_form(false);
        for c in "main2".chars() {
            handle_key(
                &mut click.state.control_plane,
                KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE),
            );
            handle_key(
                &mut keyb.state.control_plane,
                KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE),
            );
        }
        handle_key(
            &mut keyb.state.control_plane,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        );
        assert_eq!(
            keyb.state.control_plane.request,
            Some(ControlPlaneRequest::CreateSession {
                connection: "local".into(),
                session: "main2".into(),
                root: None,
            })
        );
        assert!(keyb.state.control_plane.create_input.is_none());
        keyb.run_control_plane_request();
        let confirm = click.state.control_plane.confirm_button;
        click.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            confirm.x,
            confirm.y,
        ));
        assert_eq!(
            click.state.control_plane.request, keyb.state.control_plane.request,
            "session: request parity after run"
        );
        assert!(click.state.control_plane.create_input.is_none());
        assert_eq!(
            click.state.control_plane.create_input,
            keyb.state.control_plane.create_input,
        );
        assert_eq!(
            click.state.control_plane.error, keyb.state.control_plane.error,
            "session: error parity after run"
        );

        // Mouse cancel == Esc.
        let mut app = open_create_form(false);
        let cancel = app.state.control_plane.cancel_button;
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            cancel.x,
            cancel.y,
        ));
        assert!(app.state.control_plane.create_input.is_none());
        assert!(app.state.control_plane.pending_session_root.is_none());
    }

    #[test]
    fn create_form_hides_contextual_actions_and_absorbs_stale_normal_hits() {
        let mut app = app_for_mouse_test();
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.section =
            crate::app::control_plane::ControlPlaneSection::Workspaces;
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        // Open create form; in the create state the contextual action hitboxes
        // and persistent control hitboxes must all be blank (no stale hits).
        app.state.control_plane.create_input = Some(String::new());
        app.state.control_plane.create_workspace = true;
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        for hit in [
            app.state.control_plane.activate_button,
            app.state.control_plane.create_button,
            app.state.control_plane.stop_button,
            app.state.control_plane.delete_button,
            app.state.control_plane.reset_button,
            app.state.control_plane.panel_button,
            app.state.control_plane.help_button,
            app.state.control_plane.close_button,
        ] {
            assert_eq!(
                hit,
                Rect::default(),
                "create form must not lay out normal hit"
            );
        }
        // Clicking where the persistent panel control used to live does nothing.
        let panel = app.state.control_plane.panel_button;
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            panel.x,
            panel.y,
        ));
        assert!(!app.state.control_plane.action_panel_open);
        assert!(
            app.state.control_plane.create_input.is_some(),
            "form stays open"
        );
    }

    #[test]
    fn non_retry_error_dismiss_hitbox_clears_error() {
        let mut app = app_for_mouse_test();
        app.state.mode = Mode::ControlPlane;
        app.state.control_plane.error = Some("boom".into());
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 80, 24));
        // Non-retry error: retry hitbox is blank, dismiss (cancel) hitbox is live.
        assert_eq!(app.state.control_plane.retry_button.width, 0);
        let dismiss = app.state.control_plane.cancel_button;
        assert!(
            dismiss.width > 0,
            "dismiss hitbox laid out for non-retry error"
        );
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            dismiss.x,
            dismiss.y,
        ));
        assert!(app.state.control_plane.error.is_none());
    }

    #[test]
    fn retry_error_keeps_retry_and_dismiss_hitboxes() {
        use crate::app::control_plane::{handle_key, ControlPlaneRequest};
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        fn retry_target() -> crate::control_plane::ReconnectTarget {
            crate::control_plane::ReconnectTarget::session_only(crate::control_plane::SessionRef {
                connection: "local".into(),
                session: "main".into(),
            })
        }

        fn app_with_retry_error() -> App {
            let mut app = app_for_mouse_test();
            app.state.mode = Mode::ControlPlane;
            // jobs=None keeps the drain deterministic; the Retry branch only
            // needs reconnect_retry_target (no worker spawn).
            app.control_plane_jobs = None;
            app.state.control_plane.error = Some("reconnect failed".into());
            app.state.control_plane.reconnect_retry_target = Some(retry_target());
            app.state
                .control_plane
                .compute_geometry(Rect::new(0, 0, 80, 24));
            app
        }

        let mut app = app_with_retry_error();
        let retry = app.state.control_plane.retry_button;
        let dismiss = app.state.control_plane.cancel_button;
        assert!(retry.width > 0, "retry hitbox retained");
        assert!(dismiss.width > 0, "dismiss hitbox retained alongside retry");

        // Keyboard 'r' at the handle_key layer reveals the Retry request
        // payload; the mouse retry click self-executes run_control_plane_request
        // (Retry -> pending_client_reconnect + clear error + close), so verify
        // the payload via keyboard and the App-layer effect via mouse.
        let mut keyb = app_with_retry_error();
        handle_key(
            &mut keyb.state.control_plane,
            KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
        );
        assert_eq!(
            keyb.state.control_plane.request,
            Some(ControlPlaneRequest::Retry)
        );
        keyb.run_control_plane_request();
        assert_eq!(keyb.pending_client_reconnect, Some(retry_target()));
        assert!(keyb.state.control_plane.error.is_none());

        // Mouse retry click: same App-layer effect as keyboard 'r' + run.
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            retry.x,
            retry.y,
        ));
        assert_eq!(
            app.pending_client_reconnect, keyb.pending_client_reconnect,
            "retry click emits Retry"
        );
        assert!(
            app.state.control_plane.request.is_none(),
            "request drained by run"
        );
        assert!(app.state.control_plane.error.is_none());

        // Dismiss clears the error on a fresh error state, since the retry
        // click above consumed the error when it reconnected.
        let mut app = app_with_retry_error();
        let dismiss = app.state.control_plane.cancel_button;
        assert!(dismiss.width > 0, "dismiss hitbox live");
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            dismiss.x,
            dismiss.y,
        ));
        assert!(app.state.control_plane.error.is_none());
    }

    #[test]
    fn persistent_controls_render_when_governance_collapses_on_tiny_terminal() {
        let mut app = app_for_mouse_test();
        app.state.mode = Mode::ControlPlane;
        // Short + wide: governance row cannot fit but the footer is wide
        // enough for every persistent control, which must remain laid out.
        app.state
            .control_plane
            .compute_geometry(Rect::new(0, 0, 40, 10));
        assert_eq!(app.state.control_plane.governance.height, 0);
        assert!(app.state.control_plane.footer.height > 0);
        // Responsive footer keeps only the complete primary/close units here;
        // omitted labels have no active hitbox.
        assert!(app.state.control_plane.activate_button.width > 0);
        assert!(app.state.control_plane.close_button.width > 0);
        for hit in [
            app.state.control_plane.create_button,
            app.state.control_plane.stop_button,
            app.state.control_plane.delete_button,
            app.state.control_plane.retry_button,
            app.state.control_plane.panel_button,
            app.state.control_plane.help_button,
        ] {
            assert_eq!(
                hit,
                Rect::default(),
                "omitted tiny footer hitbox is inactive"
            );
        }
        let panel = app.state.control_plane.panel_button;
        app.handle_mouse(mouse(
            MouseEventKind::Down(MouseButton::Left),
            panel.x,
            panel.y,
        ));
        assert!(!app.state.control_plane.action_panel_open);
    }
}
