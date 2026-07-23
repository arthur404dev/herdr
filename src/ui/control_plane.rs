use crate::app::{
    control_plane::{
        AxisChildState, ConnectionInputField, ControlPlaneAction, ControlPlaneRowKind,
        ControlPlaneSection,
    },
    AppState,
};
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
    Frame,
};

use super::text::{display_width, truncate_end};
use super::widgets::panel_contrast_fg;

pub(super) fn render_control_plane_overlay(app: &AppState, frame: &mut Frame) {
    let state = &app.control_plane;
    let p = &app.palette;
    // Dim the app behind the overlay first; Clear + panel fill then reset popup cells so
    // the dim modifier never bleeds into the palette surface.
    super::dim_background(frame, frame.area());
    frame.render_widget(Clear, state.popup);
    frame.render_widget(
        Block::default()
            .title(Line::from(vec![
                Span::styled(" axis · Command Palette ", Style::default().fg(p.accent)),
                Span::styled(
                    "search to run · commands are items",
                    Style::default().fg(p.overlay0),
                ),
            ]))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(p.accent))
            .style(Style::default().bg(p.panel_bg)),
        state.popup,
    );
    let sections = state.sections();
    for (idx, section) in sections.iter().enumerate() {
        let area = state.tabs[idx];
        if area.width == 0 || area.height == 0 {
            continue;
        }
        let active = *section == state.section;
        let style = if active {
            Style::default()
                .fg(panel_contrast_fg(p))
                .bg(p.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(p.overlay1)
        };
        let label = state.tab_label(*section);
        let label_len = label.chars().count() as u16;
        let width = area.width as usize;
        let text = if width == 0 {
            String::new()
        } else if label_len as usize >= width {
            label.chars().take(width).collect()
        } else {
            format!(" {:width$}", label, width = width - 1)
        };
        frame.render_widget(Paragraph::new(text).style(style), area);
        if idx + 1 < sections.len() && state.tabs[idx + 1].width > 0 {
            let separator_x = area.x.saturating_add(area.width);
            if separator_x < state.popup.right().saturating_sub(1) {
                frame.render_widget(
                    Paragraph::new(Span::styled("│", Style::default().fg(p.surface1))),
                    Rect::new(separator_x, area.y, 1, 1),
                );
            }
        }
    }
    let prompt = if let Some(input) = &state.settings_input {
        let label = match input.kind {
            crate::app::control_plane::SettingsInputKind::AddRoot(_) => "add root",
            crate::app::control_plane::SettingsInputKind::EditRoot(_, _) => "edit root",
            crate::app::control_plane::SettingsInputKind::MaxDepth(_) => "max depth",
            crate::app::control_plane::SettingsInputKind::CommandPaletteQuery => {
                "initial query (empty = All)"
            }
            crate::app::control_plane::SettingsInputKind::Config(id) => id.spec().label,
        };
        format!("{label}: {}▏", input.value)
    } else if let Some(input) = &state.connection_input {
        format!(
            "new remote connection · {:?} · ^T transport · ^K keybinds · ^F ports",
            input.transport
        )
        .to_lowercase()
    } else if let Some(input) = &state.create_input {
        format!(
            "new {}: {input}▏",
            if state.create_workspace {
                "workspace"
            } else {
                "session"
            }
        )
    } else {
        format!(
            "❯ {} {}{}",
            state.settings_breadcrumb().map_or_else(
                || {
                    state
                        .scoped_search_label()
                        .unwrap_or_else(|| "search".into())
                },
                |value| format!("{value} · search"),
            ),
            state.query,
            if state.search_accepts_input() {
                "▏"
            } else {
                ""
            }
        )
    };
    frame.render_widget(
        Paragraph::new(truncate_end(&prompt, state.search.width as usize))
            .style(Style::default().fg(p.text)),
        state.search,
    );
    if state.hint.height > 0 {
        frame.render_widget(Paragraph::new(scope_hint_line(p)), state.hint);
    }
    if state.divider.height > 0 {
        let rule = "─".repeat(state.divider.width as usize);
        frame.render_widget(
            Paragraph::new(Span::styled(rule, Style::default().fg(p.surface1))),
            state.divider,
        );
    }
    let rows = state.rows();
    if let Some(prefix) = state.command_palette_binding_capture_prefix {
        frame.render_widget(
            Paragraph::new(format!(
                "{} chord · Esc cancels",
                if prefix { "Prefix" } else { "Direct" }
            ))
            .style(Style::default().fg(p.text))
            .wrap(ratatui::widgets::Wrap { trim: false }),
            state.body,
        );
    } else if let Some(input) = &state.settings_input {
        let help = match input.kind {
            crate::app::control_plane::SettingsInputKind::Config(id) => {
                let spec = id.spec();
                match spec.editor {
                    crate::config::ConfigSettingEditor::Color { optional } => format!(
                        "Enter #rgb, #rrggbb, rgb(r,g,b), or a named color.{}\n\n{}",
                        if optional { " Empty unsets the override." } else { "" },
                        if input.value.is_empty() && optional { "Unset (use default)" } else if crate::config::valid_color(&input.value) { "  Valid color preview" } else { "Invalid color" }
                    ),
                    crate::config::ConfigSettingEditor::OptionalPath => "Enter a path, or leave empty to unset and use the default.".into(),
                    crate::config::ConfigSettingEditor::Path | crate::config::ConfigSettingEditor::NewCwd => "Enter a path.".into(),
                    crate::config::ConfigSettingEditor::Integer { min, max } | crate::config::ConfigSettingEditor::OptionalInteger { min, max } => format!("Enter a value from {min} to {max}."),
                    crate::config::ConfigSettingEditor::Duration { .. } => "Enter seconds or a duration such as 30s, 5m, 2h, or 1d.".into(),
                    crate::config::ConfigSettingEditor::ByteSize { optional, .. } => format!("Enter bytes or a size such as 512 MiB or 2 GB.{}", if optional { " Empty unsets the limit." } else { "" }),
                    _ => format!("Edit {}.", spec.path),
                }
            }
            crate::app::control_plane::SettingsInputKind::CommandPaletteQuery =>
                "Enter the exact initial palette query. Leave empty for All.".into(),
            crate::app::control_plane::SettingsInputKind::MaxDepth(key) => format!(
                "Enter a value from {} to {}.\n\nChanges are staged until Apply.",
                if key == crate::app::control_plane::SettingsKey::WorkspaceMaxDepth { 0 } else { 1 },
                crate::workspace_discovery::MAX_DEPTH
            ),
            _ => "Enter an existing directory. Relative workspace roots resolve from the current session root.\n\nRoot order is workspace priority. Changes are staged until Apply.".into(),
        };
        frame.render_widget(
            Paragraph::new(help)
                .style(Style::default().fg(p.text))
                .wrap(ratatui::widgets::Wrap { trim: false }),
            state.body,
        );
        if let crate::app::control_plane::SettingsInputKind::Config(id) = input.kind {
            if matches!(
                id.spec().editor,
                crate::config::ConfigSettingEditor::Color { .. }
            ) && crate::config::valid_color(&input.value)
            {
                frame.render_widget(
                    Paragraph::new(Span::styled(
                        "■",
                        Style::default().fg(crate::config::parse_color(&input.value)),
                    )),
                    Rect::new(state.body.x, state.body.y.saturating_add(2), 1, 1),
                );
            }
        }
    } else if let Some(input) = &state.connection_input {
        let name_cursor = if input.field == ConnectionInputField::Name {
            "▏"
        } else {
            ""
        };
        let target_cursor = if input.field == ConnectionInputField::Target {
            "▏"
        } else {
            ""
        };
        let error = state
            .error
            .as_deref()
            .map(|error| format!("\n\n! {error}"))
            .unwrap_or_default();
        frame.render_widget(
            Paragraph::new(format!(
                "name    {}{}\ntarget  {}{}\n\n[ {:?} ] transport\n[ {} ] keybindings\n[ {} ] auto-forward ports\n\nenter next/save · tab field · ^T/^K/^F toggle · esc cancel{}",
                input.name,
                name_cursor,
                input.target,
                target_cursor,
                input.transport,
                if input.propagate_keybindings { "source" } else { "server" },
                if input.auto_forward_ports { "on" } else { "off" },
                error
            ))
            .style(Style::default().fg(p.text)),
            state.body,
        );
    } else if let Some(pending) = &state.pending_confirmation {
        let message = match pending {
            crate::app::control_plane::ControlPlaneRequest::ResetSession(session) => format!(
                "Reset {}/{}?\n\nThis stops all pane processes and clears saved workspaces, tabs, panes, screen history, and Attention state.\n\nProject files, worktrees, configuration, plugins, and agent-owned conversations are preserved. This cannot be undone.",
                session.connection, session.session
            ),
            _ => "Confirm this destructive action?".into(),
        };
        frame.render_widget(
            Paragraph::new(message)
                .style(Style::default().fg(p.text))
                .wrap(ratatui::widgets::Wrap { trim: false }),
            state.body,
        );
    } else if state.show_help {
        let actions = state.selected_actions();
        let mut help = Vec::new();
        if actions.contains(&ControlPlaneAction::Activate) {
            help.push(format!(
                "↵  {}",
                state.action_label(ControlPlaneAction::Activate)
            ));
        }
        if actions.contains(&ControlPlaneAction::Create) {
            help.push("Ctrl+n create".to_owned());
        }
        if actions.contains(&ControlPlaneAction::Refresh) {
            help.push("Ctrl+r refresh".to_owned());
        }
        help.push("Ctrl+a action panel · Ctrl+? help".to_owned());
        help.push("Tab scope · ↑↓ select".to_owned());
        help.push("Type to search · Esc close".to_owned());
        frame.render_widget(
            Paragraph::new(help.join("\n")).style(Style::default().fg(p.text)),
            state.body,
        );
    } else if rows.is_empty() {
        let message = if state.loading {
            "Loading catalog…"
        } else if state.query.is_empty() {
            if let Some(child) = state.axis_child {
                match child {
                    AxisChildState::Theme(_) => "No themes available",
                    AxisChildState::Toast(_) => "No notification choices available",
                    AxisChildState::Keybinds => "No keybinds available",
                    AxisChildState::Integrations => "No integrations available",
                    AxisChildState::Experiments => "No experiments available",
                    AxisChildState::Settings(_) => "No matching settings",
                }
            } else {
                match state.section {
                    ControlPlaneSection::All => "No results available",
                    ControlPlaneSection::Commands => "No commands available",
                    ControlPlaneSection::Connections => "No connections available",
                    ControlPlaneSection::Sessions => "No sessions available",
                    ControlPlaneSection::Workspaces => "No workspaces or directories available",
                    ControlPlaneSection::Activities => "No live activity in this session",
                    ControlPlaneSection::Axis => "No Axis preferences available",
                }
            }
        } else {
            "No matches"
        };
        frame.render_widget(
            Paragraph::new(message).style(Style::default().fg(p.subtext0)),
            state.body,
        );
    }
    if !state.show_help
        && state.command_palette_binding_capture_prefix.is_none()
        && state.settings_input.is_none()
        && state.connection_input.is_none()
        && state.pending_confirmation.is_none()
    {
        let groups = state.groups();
        let mut row_index = 0;
        let mut display = Vec::new();
        for group in &groups {
            if state.grouped() {
                display.push((None, Some((group.label(), group.rows.len()))));
            }
            for row in &group.rows {
                display.push((Some((row_index, row)), None));
                row_index += 1;
            }
        }
        for (line, (row, header)) in display
            .into_iter()
            .skip(state.scroll)
            .take(state.body.height as usize)
            .enumerate()
        {
            let area = ratatui::layout::Rect::new(
                state.body.x,
                state.body.y + line as u16,
                state.body.width,
                1,
            );
            if let Some((label, count)) = header.filter(|_| state.grouped()) {
                frame.render_widget(
                    Paragraph::new(Line::from(vec![
                        Span::styled(
                            format!("{label} "),
                            Style::default().fg(section_fg(label, p)),
                        ),
                        Span::styled(count.to_string(), Style::default().fg(p.surface1)),
                    ])),
                    area,
                );
                continue;
            }
            let Some((idx, row)) = row else {
                continue;
            };
            let selected = idx == state.selected;
            let area = ratatui::layout::Rect::new(
                state.body.x,
                state.body.y + line as u16,
                state.body.width,
                1,
            );
            let row_bg = if selected {
                Style::default().bg(p.surface0)
            } else {
                Style::default()
            };
            frame.render_widget(
                Paragraph::new(row_line(row, state.body.width, selected, p)).style(row_bg),
                area,
            );
        }
    }
    let key = Style::default().fg(p.mauve);
    let danger_key = Style::default().fg(p.red);
    let label = Style::default().fg(p.subtext0);
    let muted = Style::default().fg(p.overlay0);
    let in_form = state.connection_input.is_some();
    let in_create = state.create_input.is_some();
    let in_confirm = state.pending_confirmation.is_some();
    // Form / create / confirmation / error states use the footer row only; the
    // governance row stays blank so no stale contextual actions leak through.
    if let Some(error) = state.settings_input_error.as_ref().or(state.error.as_ref()) {
        if state.settings_input_error.is_none() && state.reconnect_retry_target.is_some() {
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled("↻ retry", key),
                    Span::styled(format!("  {error}"), Style::default().fg(p.red)),
                    Span::styled(" · ", muted),
                    Span::styled("esc", key),
                    Span::styled(" dismiss", muted),
                ])),
                state.footer,
            );
        } else {
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(format!("! {error}"), Style::default().fg(p.red)),
                    Span::styled(" · ", muted),
                    Span::styled("esc", key),
                    Span::styled(" dismiss", muted),
                ])),
                state.footer,
            );
        }
    } else if state.settings_input.is_some() {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("enter", key),
                Span::styled(" Apply", label),
                Span::styled(" · ", muted),
                Span::styled("esc", key),
                Span::styled(" Cancel", label),
            ])),
            state.footer,
        );
    } else if in_form {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("enter", key),
                Span::styled(" Save", label),
                Span::styled(" · ", muted),
                Span::styled("esc", key),
                Span::styled(" Cancel", label),
            ])),
            state.footer,
        );
    } else if in_create {
        let verb = if state.create_workspace {
            "Create workspace"
        } else {
            "Create session"
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("enter", key),
                Span::styled(format!(" {verb}"), label),
                Span::styled(" · ", muted),
                Span::styled("esc", key),
                Span::styled(" Cancel", label),
            ])),
            state.footer,
        );
    } else if in_confirm {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("enter", danger_key),
                Span::styled(" Confirm", label),
                Span::styled(" · ", muted),
                Span::styled("esc", key),
                Span::styled(" Cancel", label),
            ])),
            state.footer,
        );
    } else {
        // Shared bounded footer: `ctrl: n create · r refresh · a panel · ? help
        // │ ↵ <activate> · esc close`. The governance row is gone; per-row
        // contextual actions live in the action panel (Ctrl+a). The legend and
        // `│` separator are structural; each kept unit label is clickable.
        if state.footer.height > 0 {
            let lay = state.footer_layout();
            let mut spans = Vec::new();
            let has_left = lay.units.iter().any(|unit| unit.left);
            if has_left {
                spans.push(Span::styled("ctrl: ", muted));
            }
            let mut left_emitted = 0usize;
            for u in &lay.units {
                if u.left {
                    if left_emitted > 0 {
                        spans.push(Span::styled(" · ", muted));
                    }
                    spans.push(Span::styled(u.key.as_str(), key));
                    spans.push(Span::styled(format!(" {}", u.label), label));
                    left_emitted += 1;
                }
            }
            let any_right = lay.units.iter().any(|u| !u.left);
            if lay.sep_mid && any_right {
                spans.push(Span::styled("  │  ", muted));
            }
            let mut right_emitted = 0usize;
            for u in &lay.units {
                if !u.left {
                    if right_emitted > 0 {
                        spans.push(Span::styled(" · ", muted));
                    }
                    spans.push(Span::styled(u.key.as_str(), key));
                    spans.push(Span::styled(format!(" {}", u.label), label));
                    right_emitted += 1;
                }
            }
            frame.render_widget(Paragraph::new(Line::from(spans)), state.footer);
        }
    }
    if state.action_panel_open && state.action_panel.width >= 2 && state.action_panel.height >= 2 {
        frame.render_widget(Clear, state.action_panel);
        let title = format!(
            " actions · {} ",
            state
                .selected_row()
                .map_or_else(String::new, |row| row.label)
        );
        frame.render_widget(
            Block::default()
                .title(title)
                .borders(Borders::ALL)
                .border_style(Style::default().fg(p.accent))
                .style(Style::default().bg(p.panel_bg)),
            state.action_panel,
        );
        let inner = ratatui::layout::Rect::new(
            state.action_panel.x + 1,
            state.action_panel.y + 1,
            state.action_panel.width.saturating_sub(2),
            state.action_panel.height.saturating_sub(2),
        );
        for (index, action) in state
            .selected_actions()
            .into_iter()
            .take(inner.height as usize)
            .enumerate()
        {
            let selected = index == state.action_panel_selected;
            let marker = if selected { "›" } else { " " };
            let label_text = state.action_label(action);
            let key_text = action.key();
            let label_fg = if selected { p.text } else { p.subtext0 };
            let key_style = if matches!(
                action,
                ControlPlaneAction::Delete | ControlPlaneAction::Reset
            ) {
                danger_key
            } else {
                key
            };
            let prefix_len = marker.chars().count() + 1 + label_text.chars().count();
            let gap = (inner.width as usize).saturating_sub(prefix_len + key_text.chars().count());
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(
                        marker,
                        Style::default().fg(if selected { p.accent } else { p.subtext0 }),
                    ),
                    Span::styled(" ", Style::default().fg(label_fg)),
                    Span::styled(label_text, Style::default().fg(label_fg)),
                    Span::raw(" ".repeat(gap)),
                    Span::styled(key_text, key_style),
                ]))
                .style(if selected {
                    Style::default().bg(p.surface0)
                } else {
                    Style::default()
                }),
                ratatui::layout::Rect::new(inner.x, inner.y + index as u16, inner.width, 1),
            );
        }
    }
}

fn scope_hint_line(p: &crate::app::state::Palette) -> Line<'static> {
    let label = Style::default().fg(p.overlay0);
    let sep = Style::default().fg(p.surface1);
    Line::from(vec![
        Span::styled(">", Style::default().fg(p.teal)),
        Span::styled(" connections", label),
        Span::styled(" · ", sep),
        Span::styled(":", Style::default().fg(p.blue)),
        Span::styled(" sessions", label),
        Span::styled(" · ", sep),
        Span::styled("#", Style::default().fg(p.accent)),
        Span::styled(" workspaces", label),
        Span::styled(" · ", sep),
        Span::styled("*", Style::default().fg(p.overlay1)),
        Span::styled(" activities", label),
        Span::styled(" · ", sep),
        Span::styled(";", Style::default().fg(p.mauve)),
        Span::styled(" commands", label),
        Span::styled(" · ", sep),
        Span::styled("@", Style::default().fg(p.accent)),
        Span::styled(" axis", label),
    ])
}

fn section_fg(label: &str, p: &crate::app::state::Palette) -> ratatui::style::Color {
    match label {
        "COMMANDS" => p.mauve,
        "CONNECTIONS" => p.teal,
        "SESSIONS" => p.blue,
        "WORKSPACES" => p.accent,
        "ACTIVITIES" => p.overlay1,
        "PREFERENCES" => p.accent,
        _ => p.overlay0,
    }
}

fn row_icon(kind: ControlPlaneRowKind) -> &'static str {
    match kind {
        ControlPlaneRowKind::Command => "󰘳",
        ControlPlaneRowKind::Connection => "󰖟",
        ControlPlaneRowKind::Session => "",
        ControlPlaneRowKind::Workspace => "󰙅",
        ControlPlaneRowKind::Directory => "",
        ControlPlaneRowKind::Activity => "󰐊",
        ControlPlaneRowKind::Axis => "󰒓",
    }
}

fn status_fg(status: &str, p: &crate::app::state::Palette) -> ratatui::style::Color {
    // Status is a display string; map known semantic tokens without changing data.
    let s = status.to_ascii_lowercase();
    if s.contains("blocked") {
        p.red
    } else if s.contains("working") {
        p.blue
    } else if s.contains("offline") || s.contains("disconnected") {
        p.red
    } else if s.contains("stale") {
        p.yellow
    } else if s.contains("online") {
        p.green
    } else if s.contains("idle") {
        p.overlay1
    } else {
        p.subtext0
    }
}

// Render a single palette row: fixed marker/current/icon prefix, then label, a muted
// subtitle, and the semantic status right-aligned to the body edge. The semantic status
// width is reserved first (so a status always stays right-anchored and visible), then the
// remaining budget is split between label and subtitle. On constrained widths subtitle is
// dropped/truncated first, then the label is truncated; a status is kept as a useful
// truncated fragment when one exists. Nerd-font icon and markers are single-cell glyphs by
// UI design, so the prefix is a fixed 6 columns regardless of unicode-width's view of
// private-use codepoints.
fn row_line(
    row: &crate::app::control_plane::ControlPlaneRow,
    width: u16,
    selected: bool,
    p: &crate::app::state::Palette,
) -> Line<'static> {
    let w = width as usize;
    let marker = if selected { "›" } else { " " };
    let current = if row.current { "●" } else { " " };
    let icon = row_icon(row.kind);
    let label_fg = if selected { p.text } else { p.subtext0 };
    let icon_fg = if selected {
        p.accent
    } else if row.kind == ControlPlaneRowKind::Activity {
        status_fg(&row.status, p)
    } else if row.kind == ControlPlaneRowKind::Axis {
        p.accent
    } else {
        match row.kind {
            ControlPlaneRowKind::Command => p.mauve,
            ControlPlaneRowKind::Connection => p.teal,
            ControlPlaneRowKind::Session => p.blue,
            ControlPlaneRowKind::Workspace | ControlPlaneRowKind::Directory => p.accent,
            ControlPlaneRowKind::Activity => unreachable!(),
            ControlPlaneRowKind::Axis => p.accent,
        }
    };
    let marker_fg = if selected { p.accent } else { p.subtext0 };
    let current_fg = if row.current { p.accent } else { p.subtext0 };
    let subtitle_fg = p.overlay1;
    let status_fg = status_fg(&row.status, p);

    let prefix_w = 6usize;
    let build_prefix = || {
        vec![
            Span::styled(marker, Style::default().fg(marker_fg)),
            Span::styled(" ", Style::default().fg(label_fg)),
            Span::styled(current, Style::default().fg(current_fg)),
            Span::styled(" ", Style::default().fg(label_fg)),
            Span::styled(icon, Style::default().fg(icon_fg)),
            Span::styled(" ", Style::default().fg(label_fg)),
        ]
    };

    if w == 0 {
        return Line::from(Vec::new());
    }
    if w <= prefix_w {
        // ponytail: extremely tiny terminals - show only the highest-priority prefix glyphs
        // that fit; the Paragraph bg fills the rest. Never panic on sub-prefix widths.
        let mut spans = build_prefix();
        spans.truncate(w.max(1));
        return Line::from(spans);
    }

    let avail = w - prefix_w;

    // 1. Reserve the semantic status first, right-anchored at the body edge. Keep a useful
    //    truncated fragment when a status exists and there is any room at all.
    let status_w = display_width(&row.status);
    let status_budget = if status_w == 0 {
        0
    } else {
        status_w.min(avail)
    };
    let status_text = if status_budget == 0 {
        String::new()
    } else if status_w <= status_budget {
        row.status.clone()
    } else {
        truncate_end(&row.status, status_budget)
    };
    let status_used = display_width(&status_text);

    // 2. Label gets the remainder; subtitle is dropped/truncated first, then the label.
    let label_budget = avail - status_used;
    let label_w = display_width(&row.label);
    let label_text = if label_w <= label_budget {
        row.label.clone()
    } else {
        truncate_end(&row.label, label_budget)
    };
    let label_used = display_width(&label_text);
    let after_label = label_budget - label_used;

    // 3. Subtitle fills the gap between label and status; needs a 2-col separator.
    let (sep, subtitle_text) = if row.subtitle.is_empty() || after_label < 2 {
        (0usize, String::new())
    } else {
        let gap = after_label - 2;
        let sub_w = display_width(&row.subtitle);
        let text = if sub_w <= gap {
            row.subtitle.clone()
        } else {
            truncate_end(&row.subtitle, gap)
        };
        (2usize, text)
    };
    let subtitle_used = display_width(&subtitle_text);

    // Pad between subtitle and status so the status stays flush with the body right edge.
    let pad = avail - label_used - sep - subtitle_used - status_used;

    let mut spans = build_prefix();
    spans.push(Span::styled(label_text, Style::default().fg(label_fg)));
    if sep > 0 {
        spans.push(Span::styled(
            " ".repeat(sep),
            Style::default().fg(subtitle_fg),
        ));
        spans.push(Span::styled(
            subtitle_text,
            Style::default().fg(subtitle_fg),
        ));
    }
    if pad > 0 {
        spans.push(Span::raw(" ".repeat(pad)));
    }
    if status_used > 0 {
        spans.push(Span::styled(status_text, Style::default().fg(status_fg)));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        api::schema::AgentStatus,
        app::control_plane::ControlPlaneTarget,
        control_plane::{AgentRef, SessionRef, WorkspaceRef},
        control_plane_read::{
            Actions, AgentView, ConnectionView, Freshness, SessionView, WorkspaceView,
        },
    };
    use ratatui::{backend::TestBackend, Terminal};

    #[test]
    fn entity_kinds_have_distinct_nerd_font_icons() {
        let icons = [
            row_icon(ControlPlaneRowKind::Command),
            row_icon(ControlPlaneRowKind::Connection),
            row_icon(ControlPlaneRowKind::Session),
            row_icon(ControlPlaneRowKind::Workspace),
            row_icon(ControlPlaneRowKind::Directory),
            row_icon(ControlPlaneRowKind::Activity),
        ];
        assert!(icons.iter().all(|icon| !icon.is_empty()));
        assert_eq!(
            icons.iter().collect::<std::collections::HashSet<_>>().len(),
            icons.len()
        );
    }

    #[test]
    fn semantic_anchors_keep_labels_neutral_and_selection_wins_for_icons() {
        let p = AppState::test_new().palette;
        let row = crate::app::control_plane::ControlPlaneRow {
            kind: ControlPlaneRowKind::Command,
            label: "reload config".into(),
            subtitle: "axis".into(),
            status: "disconnected".into(),
            current: false,
            target: crate::app::control_plane::ControlPlaneTarget::Command(
                crate::app::control_plane::ControlPlaneCommand::RefreshCatalog,
            ),
            can_focus: false,
            can_stop: false,
        };
        let line = row_line(&row, 40, false, &p);
        assert_eq!(line.spans[0].style.fg, Some(p.subtext0));
        assert_eq!(line.spans[4].style.fg, Some(p.mauve));
        assert_eq!(line.spans[6].style.fg, Some(p.subtext0));
        assert_eq!(
            line.spans.last().expect("status span").style.fg,
            Some(p.red)
        );

        let selected = row_line(&row, 40, true, &p);
        assert_eq!(selected.spans[4].style.fg, Some(p.accent));
        assert_eq!(selected.spans[6].style.fg, Some(p.text));
        assert_eq!(
            selected.spans.last().expect("status span").style.fg,
            Some(p.red)
        );
    }

    #[test]
    fn disconnected_connection_stays_activatable_and_red() {
        let p = AppState::test_new().palette;
        let row = crate::app::control_plane::ControlPlaneRow {
            kind: ControlPlaneRowKind::Connection,
            label: "build host".into(),
            subtitle: "ssh://build".into(),
            status: "disconnected".into(),
            current: false,
            target: crate::app::control_plane::ControlPlaneTarget::Connection("build".into()),
            can_focus: true,
            can_stop: false,
        };
        assert!(row.can_focus);
        let line = row_line(&row, 48, false, &p);
        assert_eq!(
            line.spans.last().expect("status span").style.fg,
            Some(p.red)
        );
        let text = line
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>();
        assert!(text.contains("build host"));
        assert!(text.contains("disconnected"));
        assert!(!text.contains("build hostssh"));
    }

    #[test]
    fn reset_confirmation_explains_scope_and_preservation() {
        let mut app = AppState::test_new();
        app.control_plane.pending_confirmation = Some(
            crate::app::control_plane::ControlPlaneRequest::ResetSession(
                crate::control_plane::SessionRef {
                    connection: "local".into(),
                    session: "default".into(),
                },
            ),
        );
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 100, 30));
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).expect("backend");
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw");
        let snapshot = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();

        assert!(snapshot.contains("Reset local/default?"));
        assert!(snapshot.contains("Project files, worktrees, configuration"));
        assert!(snapshot.contains("cannot be undone"));
    }

    #[test]
    fn grouped_all_renders_headers_counts_and_global_selection_without_mutation() {
        let mut app = AppState::test_new();
        app.control_plane.catalog.connections.push(ConnectionView {
            id: "local".into(),
            health: Freshness::Fresh,
            actions: Actions {
                inspect: false,
                focus: false,
                stop: false,
            },
        });
        app.control_plane.catalog.sessions.push(SessionView {
            id: SessionRef {
                connection: "local".into(),
                session: "main".into(),
            },
            running: true,
            configured: true,
            root: None,
            root_conflict: false,
            freshness: Freshness::Fresh,
            actions: Actions {
                inspect: false,
                focus: false,
                stop: false,
            },
        });
        app.control_plane.catalog.workspaces.push(WorkspaceView {
            id: WorkspaceRef {
                connection: "local".into(),
                session: "main".into(),
                workspace_id: "axis".into(),
            },
            label: "axis".into(),
            agent_status: AgentStatus::Idle,
            freshness: Freshness::Fresh,
            actions: Actions {
                inspect: false,
                focus: false,
                stop: false,
            },
        });
        app.control_plane.catalog.agents.push(AgentView {
            id: AgentRef {
                connection: "local".into(),
                session: "main".into(),
                workspace_id: "axis".into(),
                tab_id: "tab".into(),
                pane_id: "pane".into(),
                agent_id: "agent".into(),
            },
            label: "pi".into(),
            context: String::new(),
            state: AgentStatus::Working,
            freshness: Freshness::Fresh,
            actions: Actions {
                inspect: false,
                focus: false,
                stop: false,
            },
        });
        let connection_index = app
            .control_plane
            .rows()
            .iter()
            .position(|row| {
                row.label == "local"
                    && matches!(
                        &row.target,
                        ControlPlaneTarget::Connection(target) if target == "local"
                    )
            })
            .expect("local connection row");
        app.control_plane.selected = connection_index;
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 72, 30));
        let selected = app.control_plane.selected;
        let scroll = app.control_plane.scroll;
        let rows = app.control_plane.rows();
        let mut terminal = Terminal::new(TestBackend::new(72, 30)).expect("backend");
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw");
        let snapshot = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();

        for header in [
            "COMMANDS 6",
            "CONNECTIONS 1",
            "SESSIONS 1",
            "WORKSPACES 1",
            "ACTIVITIES 1",
        ] {
            assert!(snapshot.contains(header), "missing {header:?}");
        }
        assert!(snapshot.contains("›   󰖟 local"));
        assert_eq!(app.control_plane.selected, selected);
        assert_eq!(app.control_plane.scroll, scroll);
        assert_eq!(app.control_plane.rows(), rows);
    }

    #[test]
    fn custom_order_keeps_matching_rows_and_hitboxes_aligned_when_constrained() {
        let mut app = AppState::test_new();
        let session = SessionRef {
            connection: "local".into(),
            session: "tao-session".into(),
        };
        let actions = Actions {
            inspect: false,
            focus: false,
            stop: false,
        };
        app.control_plane.search_order = [
            crate::config::CommandPaletteSearchGroup::Sessions,
            crate::config::CommandPaletteSearchGroup::Workspaces,
            crate::config::CommandPaletteSearchGroup::Commands,
            crate::config::CommandPaletteSearchGroup::Axis,
        ]
        .into();
        app.control_plane.query = "tao".into();
        app.control_plane.current_session = Some(session.clone());
        app.control_plane.catalog.sessions.push(SessionView {
            id: session.clone(),
            running: true,
            configured: true,
            root: None,
            root_conflict: false,
            freshness: Freshness::Fresh,
            actions,
        });
        app.control_plane.catalog.workspaces.push(WorkspaceView {
            id: WorkspaceRef {
                connection: session.connection.clone(),
                session: session.session.clone(),
                workspace_id: "tango".into(),
            },
            label: "tango".into(),
            agent_status: AgentStatus::Idle,
            freshness: Freshness::Fresh,
            actions,
        });

        let groups = app.control_plane.groups();
        assert_eq!(
            groups.iter().map(|group| group.section).collect::<Vec<_>>(),
            [
                ControlPlaneSection::Sessions,
                ControlPlaneSection::Workspaces,
                ControlPlaneSection::Commands,
                ControlPlaneSection::Axis,
                ControlPlaneSection::Axis,
            ]
        );
        let rows = app.control_plane.rows();
        assert_eq!(rows[0].label, "local / tao-session");
        assert_eq!(rows[1].label, "tango");
        app.control_plane.selected = 1;
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 44, 12));
        assert_eq!(
            app.control_plane.selected_row().map(|row| row.label),
            Some("tango".into())
        );
        let hit_rows = (app.control_plane.body.y..app.control_plane.body.bottom())
            .filter_map(|row| {
                app.control_plane
                    .row_at(app.control_plane.body.x, row)
                    .map(|index| (row, index))
            })
            .collect::<Vec<_>>();
        assert_eq!(hit_rows.len(), 2);
        assert_eq!(hit_rows[0].1, 0);
        assert_eq!(hit_rows[1].1, 1);
        assert!(hit_rows[0].0 < hit_rows[1].0);

        let mut terminal = Terminal::new(TestBackend::new(44, 24)).expect("backend");
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw");
        let rendered = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        let session_row = rendered.find("local / tao-session").expect("session row");
        let workspaces = rendered.find("WORKSPACES 1").expect("workspaces header");
        assert!(session_row < workspaces);
        assert!(rendered.contains("tao-session"));
        assert!(rendered.contains("tango"));
    }

    #[test]
    fn commands_are_grouped_but_entity_sections_are_flat() {
        let mut app = AppState::test_new();
        app.control_plane.section = ControlPlaneSection::Commands;
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 72, 16));
        let mut terminal = Terminal::new(TestBackend::new(72, 16)).expect("backend");
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw");
        let commands = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(commands.contains("COMMANDS 6"));

        app.control_plane.section = ControlPlaneSection::Connections;
        app.control_plane.catalog.connections.push(ConnectionView {
            id: "local".into(),
            health: Freshness::Fresh,
            actions: Actions {
                inspect: false,
                focus: false,
                stop: false,
            },
        });
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw");
        let connections = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(connections.contains("local"));
        assert!(!connections.contains("CONNECTIONS 1"));
    }

    #[test]
    fn action_panel_renders_selected_actions_without_mutation() {
        let mut app = AppState::test_new();
        app.control_plane.action_panel_open = true;
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 72, 16));
        let selected = app.control_plane.action_panel_selected;
        let mut terminal = Terminal::new(TestBackend::new(72, 16)).expect("backend");
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw");
        let snapshot = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();

        assert!(snapshot.contains("actions · Create workspace"));
        assert!(snapshot.contains("› run"));
        assert!(snapshot.contains("󰌑"));
        assert_eq!(app.control_plane.action_panel_selected, selected);
        assert!(app.control_plane.action_panel_open);
    }

    #[test]
    fn footer_lists_every_valid_selected_row_action_and_key() {
        let mut app = AppState::test_new();
        app.control_plane.section = ControlPlaneSection::Workspaces;
        app.control_plane.catalog.workspaces.push(WorkspaceView {
            id: WorkspaceRef {
                connection: "local".into(),
                session: "main".into(),
                workspace_id: "axis".into(),
            },
            label: "axis".into(),
            agent_status: AgentStatus::Idle,
            freshness: Freshness::Fresh,
            actions: Actions {
                inspect: true,
                focus: true,
                stop: false,
            },
        });
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 100, 16));
        let mut terminal = Terminal::new(TestBackend::new(100, 16)).expect("backend");
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw");
        let snapshot = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();

        for action in [
            "↵ open",
            "n create",
            "r refresh",
            "a panel",
            "? help",
            "esc close",
        ] {
            assert!(
                snapshot.contains(action),
                "missing footer action {action:?}"
            );
        }
        // Row-specific actions belong to the action panel, not the bounded footer.
        for action in ["s stop", "d delete", "p pin", "e extend", "g collect"] {
            assert!(
                !snapshot.contains(action),
                "contextual action leaked: {action:?}"
            );
        }
        assert!(!snapshot.contains("? actions"));
    }

    #[test]
    fn control_plane_snapshot_shows_sections_status_and_current() {
        let mut app = AppState::test_new();
        app.control_plane.catalog.connections.push(ConnectionView {
            id: "local".into(),
            health: Freshness::Fresh,
            actions: Actions {
                inspect: true,
                focus: false,
                stop: false,
            },
        });
        app.control_plane.current_connection = Some("local".into());
        app.control_plane.section = ControlPlaneSection::Connections;
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 72, 16));
        let mut terminal = Terminal::new(TestBackend::new(72, 16)).expect("backend");
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw");
        let snapshot = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(snapshot.contains("All"));
        assert!(snapshot.contains("Sessions"));
        assert!(snapshot.contains("Connectio"));
        assert!(snapshot.contains("Workspac"));
        assert!(snapshot.contains(row_icon(ControlPlaneRowKind::Connection)));
        assert!(snapshot.contains("local"));
        assert!(snapshot.contains("online"));
        assert!(snapshot.contains("●"));
    }

    #[test]
    fn control_plane_key_cells_use_active_palette_tokens() {
        use crate::app::state::Palette;

        fn find_text(
            buffer: &ratatui::buffer::Buffer,
            text: &str,
            area: ratatui::layout::Rect,
        ) -> Option<(u16, u16)> {
            let chars: Vec<char> = text.chars().collect();
            for y in area.y..area.y + area.height {
                for x in area.x..area.x + area.width {
                    if chars.iter().enumerate().all(|(i, ch)| {
                        let cx = x + i as u16;
                        cx < area.x + area.width && buffer[(cx, y)].symbol() == ch.to_string()
                    }) {
                        return Some((x, y));
                    }
                }
            }
            None
        }

        let catppuccin = Palette::catppuccin();
        let nord = Palette::nord();
        assert_ne!(catppuccin.accent, nord.accent);
        assert_ne!(catppuccin.surface0, nord.surface0);
        assert_ne!(catppuccin.mauve, nord.mauve);
        assert_ne!(catppuccin.green, nord.green);
        assert_ne!(catppuccin.red, nord.red);

        for palette in [catppuccin, nord] {
            let mut app = AppState::test_new();
            app.palette = palette.clone();
            app.control_plane.catalog.connections.push(ConnectionView {
                id: "local".into(),
                health: Freshness::Fresh,
                actions: Actions {
                    inspect: true,
                    focus: false,
                    stop: false,
                },
            });
            app.control_plane.current_connection = Some("local".into());
            app.control_plane.section = ControlPlaneSection::Connections;
            app.control_plane.selected = 0;
            // Footer lists every action key plus a/?/esc; 72 cols clips "esc".
            app.control_plane
                .compute_geometry(ratatui::layout::Rect::new(0, 0, 100, 16));
            let popup = app.control_plane.popup;
            let body = app.control_plane.body;
            let tab = app.control_plane.tabs[app
                .control_plane
                .sections()
                .iter()
                .position(|section| *section == ControlPlaneSection::Connections)
                .expect("connections tab")];
            let footer = app.control_plane.footer;
            let mut terminal = Terminal::new(TestBackend::new(100, 16)).expect("backend");
            terminal
                .draw(|frame| render_control_plane_overlay(&app, frame))
                .expect("draw");
            let buffer = terminal.backend().buffer();

            assert_eq!(
                buffer[(popup.x, popup.y)].style().fg,
                Some(palette.accent),
                "border accent"
            );
            assert_eq!(
                buffer[(tab.x, tab.y)].style().bg,
                Some(palette.accent),
                "active tab chrome"
            );
            assert_eq!(
                buffer[(tab.x, tab.y)].style().fg,
                Some(panel_contrast_fg(&palette)),
                "active tab contrast"
            );

            let selected = find_text(buffer, "›", body).expect("selected marker");
            assert_eq!(
                buffer[selected].style().fg,
                Some(palette.accent),
                "selected marker accent"
            );
            assert_eq!(
                buffer[selected].style().bg,
                Some(palette.surface0),
                "selected row surface0"
            );

            let online = find_text(buffer, "online", body).expect("online status");
            assert_eq!(
                buffer[online].style().fg,
                Some(palette.green),
                "online status green"
            );

            let esc = find_text(buffer, "esc", footer).expect("esc key");
            assert_eq!(
                buffer[esc].style().fg,
                Some(palette.mauve),
                "normal key mauve"
            );

            app.control_plane.pending_confirmation = Some(
                crate::app::control_plane::ControlPlaneRequest::ResetSession(SessionRef {
                    connection: "local".into(),
                    session: "default".into(),
                }),
            );
            terminal
                .draw(|frame| render_control_plane_overlay(&app, frame))
                .expect("draw confirmation");
            let buffer = terminal.backend().buffer();
            let confirm = find_text(buffer, "enter", footer).expect("danger confirm key");
            assert_eq!(
                buffer[confirm].style().fg,
                Some(palette.red),
                "danger key red"
            );
            let confirm_label = find_text(buffer, "Confirm", footer).expect("confirm label");
            assert_eq!(
                buffer[confirm_label].style().fg,
                Some(palette.subtext0),
                "confirm label subtext0"
            );
        }
    }

    fn find_text(
        buffer: &ratatui::buffer::Buffer,
        text: &str,
        area: ratatui::layout::Rect,
    ) -> Option<(u16, u16)> {
        let chars: Vec<char> = text.chars().collect();
        for y in area.y..area.y + area.height {
            for x in area.x..area.x + area.width {
                if chars.iter().enumerate().all(|(i, ch)| {
                    let cx = x + i as u16;
                    cx < area.x + area.width && buffer[(cx, y)].symbol() == ch.to_string()
                }) {
                    return Some((x, y));
                }
            }
        }
        None
    }

    #[test]
    fn row_status_right_aligned_and_subtitle_muted() {
        let mut app = AppState::test_new();
        app.control_plane.catalog.sessions.push(SessionView {
            id: SessionRef {
                connection: "local".into(),
                session: "main".into(),
            },
            running: true,
            configured: true,
            root: Some("/mnt/workspace/axis".into()),
            root_conflict: false,
            freshness: Freshness::Fresh,
            actions: Actions {
                inspect: true,
                focus: true,
                stop: true,
            },
        });
        app.control_plane.section = ControlPlaneSection::Sessions;
        app.control_plane.selected = 0;
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 80, 24));
        let body = app.control_plane.body;
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("backend");
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw");
        let buffer = terminal.backend().buffer();

        // status is right-aligned to the body edge and colored via the semantic palette map
        let status_x = body.x + body.width - 6; // "online" is 6 cols
        let y = body.y;
        for (i, ch) in "online".chars().enumerate() {
            assert_eq!(
                buffer[(status_x + i as u16, y)].symbol(),
                ch.to_string(),
                "status char {ch} anchored at body right edge"
            );
        }
        assert_eq!(buffer[(status_x, y)].style().fg, Some(app.palette.green));

        // subtitle is muted (overlay1); "workspace" only appears in the subtitle
        let (sub_x, sub_y) = find_text(buffer, "workspace", body).expect("subtitle text rendered");
        assert_eq!(
            buffer[(sub_x, sub_y)].style().fg,
            Some(app.palette.overlay1),
            "subtitle uses a muted palette token"
        );
        // metadata path must not leak into the status area on the right
        assert!(
            find_text(buffer, "/mnt", body).is_some(),
            "subtitle path is rendered on the left"
        );
    }

    #[test]
    fn row_render_truncates_subtitle_and_survives_tiny_widths_without_mutation() {
        let mut app = AppState::test_new();
        app.control_plane.catalog.sessions.push(SessionView {
            id: SessionRef {
                connection: "local".into(),
                session: "main".into(),
            },
            running: true,
            configured: true,
            root: Some("/mnt/workspace/axis/very/long/path/to/project".into()),
            root_conflict: false,
            freshness: Freshness::Fresh,
            actions: Actions {
                inspect: true,
                focus: true,
                stop: true,
            },
        });
        app.control_plane.section = ControlPlaneSection::Sessions;

        // long-but-narrow width: label and status kept, subtitle truncated; render pure
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 40, 24));
        let selected = app.control_plane.selected;
        let scroll = app.control_plane.scroll;
        let rows = app.control_plane.rows();
        let mut terminal = Terminal::new(TestBackend::new(40, 24)).expect("backend");
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw");
        let snapshot = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(
            snapshot.contains("local / main"),
            "label kept on narrow width"
        );
        assert!(snapshot.contains("online"), "status kept on narrow width");
        assert_eq!(
            app.control_plane.selected, selected,
            "render did not mutate selected"
        );
        assert_eq!(
            app.control_plane.scroll, scroll,
            "render did not mutate scroll"
        );
        assert_eq!(app.control_plane.rows(), rows, "render did not mutate rows");

        // tiny terminal renders without panicking
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 3, 2));
        let mut tiny = Terminal::new(TestBackend::new(3, 2)).expect("backend");
        tiny.draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw tiny");
    }

    #[test]
    fn narrow_axis_row_keeps_separator_before_status_at_44_columns() {
        use crate::app::control_plane::{
            ControlPlaneCommand, ControlPlaneRow, ControlPlaneRowKind, ControlPlaneTarget,
        };
        let p = AppState::test_new().palette;
        let row = ControlPlaneRow {
            kind: ControlPlaneRowKind::Axis,
            target: ControlPlaneTarget::Command(ControlPlaneCommand::ToggleSound),
            label: "Integrations".into(),
            subtitle: "helper".into(),
            status: "online".into(),
            current: false,
            can_focus: true,
            can_stop: false,
        };
        let mut terminal = Terminal::new(TestBackend::new(44, 1)).expect("backend");
        terminal
            .draw(|frame| {
                frame.render_widget(
                    Paragraph::new(row_line(&row, 44, false, &p)),
                    ratatui::layout::Rect::new(0, 0, 44, 1),
                );
            })
            .expect("draw");
        let rendered = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert_eq!(rendered.chars().count(), 44);
        assert!(
            !rendered.contains("helperonline"),
            "subtitle/status concatenated: {rendered:?}"
        );
        let helper_end = rendered.find("helper").expect("subtitle") + "helper".len();
        let status_start = rendered.find("online").expect("status");
        assert!(status_start > helper_end, "separator missing: {rendered:?}");
    }

    #[test]
    fn row_layout_reserves_status_first_and_handles_wide_unicode_and_tiny_widths() {
        use crate::app::control_plane::{
            ControlPlaneCommand, ControlPlaneRow, ControlPlaneRowKind, ControlPlaneTarget,
        };
        use crate::app::state::Palette;

        // Wide-CJK label/subtitle/status: each CJK glyph is 2 display columns.
        let row = ControlPlaneRow {
            kind: ControlPlaneRowKind::Command,
            target: ControlPlaneTarget::Command(ControlPlaneCommand::ToggleSound),
            label: "提交工作区反馈".into(),     // 8 glyphs = 16 cols
            subtitle: "路径项目/反馈项".into(), // wide subtitle
            status: "在线".into(),              // 2 glyphs = 4 cols
            current: false,
            can_focus: true,
            can_stop: false,
        };
        let p = Palette::catppuccin();

        // Render a single row into a 1-row buffer of a given body width.
        let render = |width: u16| -> ratatui::buffer::Buffer {
            let mut terminal = Terminal::new(TestBackend::new(width, 1)).expect("backend");
            terminal
                .draw(|frame| {
                    let area = ratatui::layout::Rect::new(0, 0, width, 1);
                    frame.render_widget(
                        Paragraph::new(row_line(&row, width, true, &p))
                            .style(Style::default().bg(p.surface0)),
                        area,
                    );
                })
                .expect("draw");
            terminal.backend().buffer().clone()
        };

        // Wide width: status reserved right-aligned at the body edge (last 4 cols = "在线").
        let buf = render(60);
        let status_x = 60 - 4;
        assert_eq!(buf[(status_x, 0)].symbol(), "在");
        assert_eq!(buf[(status_x + 2, 0)].symbol(), "线");
        // Label glyphs appear on the left (after the 6-col prefix).
        assert_eq!(buf[(6, 0)].symbol(), "提");

        // Constrained width: subtitle dropped first, label truncated, but the full
        // status is still reserved and right-anchored.
        let buf = render(20);
        assert_eq!(buf[(16, 0)].symbol(), "在");
        assert_eq!(buf[(18, 0)].symbol(), "线");
        // No wide symbol straddles past the body edge.
        for x in 0..20u16 {
            let sym = buf[(x, 0)].symbol();
            assert!(
                x + unicode_width::UnicodeWidthStr::width(sym) as u16 <= 20,
                "no overflow past width at x={x}"
            );
        }

        // Tiny widths never panic and never overflow; extremely tiny shows prefix only.
        for width in [0u16, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12] {
            let buf = render(width);
            for x in 0..width {
                let sym = buf[(x, 0)].symbol();
                assert!(
                    x + unicode_width::UnicodeWidthStr::width(sym) as u16 <= width,
                    "wide symbol within budget at width={width} x={x}"
                );
            }
        }
    }

    fn cell_at(
        buffer: &ratatui::buffer::Buffer,
        x: u16,
        y: u16,
    ) -> (String, ratatui::style::Style) {
        (buffer[(x, y)].symbol().to_string(), buffer[(x, y)].style())
    }

    #[test]
    fn title_border_renders_accent_and_muted_spans() {
        let mut app = AppState::test_new();
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 100, 30));
        let popup = app.control_plane.popup;
        let p = app.palette.clone();
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).expect("backend");
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw");
        let buffer = terminal.backend().buffer();

        // "axis" sits on the top border row and uses the accent token.
        let axis = find_text(buffer, "axis", popup).expect("title accent text");
        assert_eq!(axis.1, popup.y, "title on border row");
        assert_eq!(buffer[axis].style().fg, Some(p.accent), "title accent span");

        // muted secondary span shares the border row but uses overlay0.
        let muted = find_text(buffer, "search to run", popup).expect("muted title span");
        assert_eq!(muted.1, popup.y, "muted title on border row");
        assert_eq!(
            buffer[muted].style().fg,
            Some(p.overlay0),
            "muted title overlay0"
        );
    }

    #[test]
    fn scope_hint_tokens_use_category_colors_and_surface_separators() {
        let mut app = AppState::test_new();
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 100, 30));
        let hint = app.control_plane.hint;
        let p = app.palette.clone();
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).expect("backend");
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw");
        let buffer = terminal.backend().buffer();

        // Scope tokens carry category color while their labels remain neutral.
        for (glyph, color) in [
            (">", p.teal),
            (":", p.blue),
            ("#", p.accent),
            ("*", p.overlay1),
            (";", p.mauve),
        ] {
            let found = find_text(buffer, glyph, hint)
                .unwrap_or_else(|| panic!("hint glyph {glyph:?} present"));
            assert_eq!(found.1, hint.y, "glyph {glyph:?} on hint row");
            assert_eq!(
                buffer[found].style().fg,
                Some(color),
                "glyph {glyph:?} category color"
            );
        }
        // labels use overlay0
        for label in [
            "connections",
            "sessions",
            "workspaces",
            "activities",
            "commands",
        ] {
            let found = find_text(buffer, label, hint)
                .unwrap_or_else(|| panic!("hint label {label:?} present"));
            assert_eq!(found.1, hint.y, "label {label:?} on hint row");
            assert_eq!(
                buffer[found].style().fg,
                Some(p.overlay0),
                "label {label:?} overlay0"
            );
        }
        // separators use surface1
        let sep_count = (hint.x..hint.x + hint.width)
            .filter(|x| buffer[(*x, hint.y)].symbol() == "·")
            .count();
        assert_eq!(sep_count, 5, "five scope separators");
        for x in hint.x..hint.x + hint.width {
            if buffer[(x, hint.y)].symbol() == "·" {
                assert_eq!(buffer[(x, hint.y)].style().fg, Some(p.surface1));
            }
        }
        // no Settings or '/' token leaked into the hint row
        assert!(find_text(buffer, "settings", hint).is_none());
        assert!(find_text(buffer, "/", hint).is_none());
    }

    #[test]
    fn header_divider_uses_surface1_box_drawing_glyph() {
        let mut app = AppState::test_new();
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 80, 24));
        let divider = app.control_plane.divider;
        let p = app.palette.clone();
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("backend");
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw");
        let buffer = terminal.backend().buffer();

        assert!(divider.height > 0, "divider row allocated");
        for x in divider.x..divider.x + divider.width {
            let (sym, style) = cell_at(buffer, x, divider.y);
            assert_eq!(sym, "─", "divider cell at {x} is box-drawing");
            assert_eq!(
                style.fg,
                Some(p.surface1),
                "divider uses surface1, no hardcoded rgb"
            );
        }
    }

    #[test]
    fn dim_backdrop_outside_popup_but_not_inside() {
        let mut app = AppState::test_new();
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 100, 30));
        let popup = app.control_plane.popup;
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).expect("backend");
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw");
        let buffer = terminal.backend().buffer();

        // a cell well outside the popup carries the DIM modifier (backdrop)
        let outside = (0u16, 0u16);
        assert!(outside.0 < popup.x || outside.1 < popup.y);
        assert!(
            buffer[outside].style().add_modifier == ratatui::style::Modifier::DIM
                || buffer[outside]
                    .style()
                    .add_modifier
                    .contains(ratatui::style::Modifier::DIM),
            "outside cell dimmed"
        );

        // popup interior cells are cleared/filled and do NOT carry DIM
        let interior = (popup.x + 2, popup.y + 2);
        assert!(!buffer[interior]
            .style()
            .add_modifier
            .contains(ratatui::style::Modifier::DIM));
        // border cells likewise remain un-dimmed (accent fg, no DIM)
        let border = (popup.x, popup.y);
        assert!(!buffer[border]
            .style()
            .add_modifier
            .contains(ratatui::style::Modifier::DIM));
    }

    #[test]
    fn terminal_backend_keeps_semantic_anchors_named_and_labels_neutral() {
        let mut app = AppState::test_new();
        app.palette = crate::app::state::Palette::terminal();
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 100, 30));
        let hint = app.control_plane.hint;
        let mut terminal = Terminal::new(TestBackend::new(100, 30)).expect("backend");
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw");
        let buffer = terminal.backend().buffer();
        let token = find_text(buffer, ">", hint).expect("connection scope token");
        let label = find_text(buffer, "connections", hint).expect("connection label");
        assert_eq!(buffer[token].style().fg, Some(ratatui::style::Color::Cyan));
        assert_eq!(buffer[label].style().fg, Some(ratatui::style::Color::Gray));
    }

    #[test]
    fn title_hint_and_divider_colors_track_two_themes() {
        use crate::app::state::Palette;
        for palette in [Palette::catppuccin(), Palette::nord()] {
            let mut app = AppState::test_new();
            app.palette = palette.clone();
            app.control_plane
                .compute_geometry(ratatui::layout::Rect::new(0, 0, 100, 30));
            let popup = app.control_plane.popup;
            let hint = app.control_plane.hint;
            let divider = app.control_plane.divider;
            let mut terminal = Terminal::new(TestBackend::new(100, 30)).expect("backend");
            terminal
                .draw(|frame| render_control_plane_overlay(&app, frame))
                .expect("draw");
            let buffer = terminal.backend().buffer();

            let axis = find_text(buffer, "axis", popup).expect("title accent");
            assert_eq!(buffer[axis].style().fg, Some(palette.accent));
            let muted = find_text(buffer, "search to run", popup).expect("muted title");
            assert_eq!(buffer[muted].style().fg, Some(palette.overlay0));
            let glyph = find_text(buffer, ":", hint).expect("hint glyph");
            assert_eq!(buffer[glyph].style().fg, Some(palette.blue));
            let (sym, style) = cell_at(buffer, divider.x, divider.y);
            assert_eq!(sym, "─");
            assert_eq!(style.fg, Some(palette.surface1));
        }
    }

    #[test]
    fn palette_tabs_have_exact_responsive_buffers_and_matching_hit_areas() {
        for (width, expected) in [
            (
                120,
                " All│ Commands│ Connections│ Sessions│ Workspaces│ Live Activity│ Axis",
            ),
            (
                80,
                " All│ Commands│ Connections│ Sessions│ Workspaces│ Live Activity│ Axis",
            ),
            (60, " All│ Cmds│ Conn│ Sessions│ Work│ Activity│ Axis"),
            (40, " All│Cmds│Conn│Sess│Work│Live│Axis"),
        ] {
            let mut app = AppState::test_new();
            app.control_plane
                .compute_geometry(ratatui::layout::Rect::new(0, 0, width, 20));
            let first = app.control_plane.tabs[0];
            let last = app.control_plane.tabs[6];
            let span = ratatui::layout::Rect::new(
                first.x,
                first.y,
                last.right().saturating_sub(first.x),
                1,
            );
            let mut terminal = Terminal::new(TestBackend::new(width, 20)).expect("backend");
            terminal
                .draw(|frame| render_control_plane_overlay(&app, frame))
                .expect("draw");
            let actual: String = (span.x..span.right())
                .map(|x| {
                    terminal.backend().buffer()[(x, span.y)]
                        .symbol()
                        .to_string()
                })
                .collect();
            assert_eq!(actual, expected, "tab buffer at width {width}");
            for (index, tab) in app.control_plane.tabs.iter().enumerate() {
                assert!(tab.width > 0, "tab {index} is visible at width {width}");
                assert!(tab.right() <= span.right());
                if index > 0 {
                    assert!(tab.x > app.control_plane.tabs[index - 1].right());
                }
            }
        }
    }

    #[test]
    fn compact_header_keeps_search_hint_divider_body_disjoint_and_pure() {
        let mut app = AppState::test_new();
        app.control_plane.query = "axis".to_string();
        app.control_plane.search_focused = true;
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 72, 24));
        let before = (
            app.control_plane.search,
            app.control_plane.hint,
            app.control_plane.divider,
            app.control_plane.body,
            app.control_plane.footer,
            app.control_plane.query.clone(),
            app.control_plane.selected,
            app.control_plane.scroll,
        );
        let mut terminal = Terminal::new(TestBackend::new(72, 24)).expect("backend");
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw");
        let buffer = terminal.backend().buffer();

        let (search, hint, divider, body, footer, query, selected, scroll) = before;
        // stacked order: tabs < search < hint < divider < body < footer
        assert_eq!(search.y + 1, hint.y, "search immediately above hint");
        assert_eq!(hint.y + 1, divider.y, "hint above divider");
        assert_eq!(divider.y + 1, body.y, "divider above body");
        assert!(body.y + body.height <= footer.y, "body above footer");
        // render purity: no state mutation
        assert_eq!(app.control_plane.search, search);
        assert_eq!(app.control_plane.hint, hint);
        assert_eq!(app.control_plane.divider, divider);
        assert_eq!(app.control_plane.body, body);
        assert_eq!(app.control_plane.footer, footer);
        assert_eq!(app.control_plane.query, query);
        assert_eq!(app.control_plane.selected, selected);
        assert_eq!(app.control_plane.scroll, scroll);
        // search prompt reads clearly with the query and cursor preserved
        let prompt_row: String = (search.x..search.x + search.width)
            .map(|x| buffer[(x, search.y)].symbol().to_string())
            .collect();
        assert!(
            prompt_row.starts_with("❯ search axis"),
            "prompt: {prompt_row:?}"
        );
        assert!(prompt_row.contains('▏'), "cursor preserved when focused");
    }

    #[test]
    fn tiny_terminals_clip_header_without_overlap_or_panic() {
        let mut app = AppState::test_new();
        for (w, h) in [(20u16, 6u16), (8, 5), (3, 2), (1, 1)] {
            app.control_plane
                .compute_geometry(ratatui::layout::Rect::new(0, 0, w, h));
            let search = app.control_plane.search;
            let hint = app.control_plane.hint;
            let divider = app.control_plane.divider;
            let body = app.control_plane.body;
            let footer = app.control_plane.footer;
            // every allocated header row stays strictly above the footer and body
            if search.height > 0 {
                assert!(search.y + search.height <= footer.y, "search({w}x{h})");
                assert!(
                    search.y + search.height <= body.y,
                    "search vs body({w}x{h})"
                );
            }
            if hint.height > 0 {
                assert!(hint.y + hint.height <= footer.y, "hint({w}x{h})");
            }
            if divider.height > 0 {
                assert!(divider.y + divider.height <= footer.y, "divider({w}x{h})");
            }
            if body.height > 0 {
                assert!(body.y + body.height <= footer.y, "body({w}x{h})");
            }
            // render must not panic at any tiny size
            let mut tiny = Terminal::new(TestBackend::new(w, h)).expect("backend");
            tiny.draw(|frame| render_control_plane_overlay(&app, frame))
                .expect("draw tiny");
        }
    }

    fn footer_row_text(buffer: &ratatui::buffer::Buffer, footer: ratatui::layout::Rect) -> String {
        (footer.x..footer.x + footer.width)
            .map(|x| buffer[(x, footer.y)].symbol().to_string())
            .collect()
    }

    #[test]
    fn footer_backend_matrix_keeps_units_and_hitboxes_in_sync() {
        use crate::app::control_plane::FooterUnitId;

        for (width, expected, retained) in [
            (
                100,
                "ctrl: n create · r refresh · a panel · ? help  │  ↵ open · esc close",
                &[
                    FooterUnitId::Create,
                    FooterUnitId::Refresh,
                    FooterUnitId::Panel,
                    FooterUnitId::Help,
                    FooterUnitId::Activate,
                    FooterUnitId::Close,
                ][..],
            ),
            (
                60,
                "ctrl: n create · r refresh  │  ↵ open · esc close",
                &[
                    FooterUnitId::Create,
                    FooterUnitId::Refresh,
                    FooterUnitId::Activate,
                    FooterUnitId::Close,
                ][..],
            ),
            (
                44,
                "ctrl: n create  │  ↵ open · esc close",
                &[
                    FooterUnitId::Create,
                    FooterUnitId::Activate,
                    FooterUnitId::Close,
                ][..],
            ),
            (
                40,
                "↵ open · esc close",
                &[FooterUnitId::Activate, FooterUnitId::Close][..],
            ),
        ] {
            let mut app = AppState::test_new();
            app.control_plane.section = ControlPlaneSection::Workspaces;
            app.control_plane.current_session = None;
            app.control_plane.catalog.workspaces.push(WorkspaceView {
                id: WorkspaceRef {
                    connection: "local".into(),
                    session: "main".into(),
                    workspace_id: "w1".into(),
                },
                label: "project".into(),
                agent_status: AgentStatus::Idle,
                freshness: Freshness::Fresh,
                actions: Actions {
                    inspect: true,
                    focus: true,
                    stop: false,
                },
            });
            app.control_plane
                .compute_geometry(ratatui::layout::Rect::new(0, 0, width, 10));
            let footer = app.control_plane.footer;
            let mut terminal = Terminal::new(TestBackend::new(width, 10)).expect("backend");
            terminal
                .draw(|frame| render_control_plane_overlay(&app, frame))
                .expect("draw footer");
            let row = footer_row_text(terminal.backend().buffer(), footer);
            assert_eq!(row.trim_end(), expected, "footer at width {width}");

            let ids: Vec<_> = app
                .control_plane
                .footer_layout()
                .units
                .iter()
                .map(|unit| unit.id)
                .collect();
            assert_eq!(ids, retained, "retained footer units at width {width}");
            for unit in app.control_plane.footer_layout().units {
                let expected_rect = ratatui::layout::Rect::new(
                    footer.x + unit.x,
                    footer.y,
                    unit.width,
                    footer.height,
                );
                let actual = match unit.id {
                    FooterUnitId::Create => app.control_plane.create_button,
                    FooterUnitId::Refresh => app.control_plane.retry_button,
                    FooterUnitId::Panel => app.control_plane.panel_button,
                    FooterUnitId::Help => app.control_plane.help_button,
                    FooterUnitId::Activate => app.control_plane.activate_button,
                    FooterUnitId::Close => app.control_plane.close_button,
                };
                assert_eq!(
                    actual, expected_rect,
                    "hitbox for {:?} at width {width}",
                    unit.id
                );
            }
            for (id, actual) in [
                (FooterUnitId::Create, app.control_plane.create_button),
                (FooterUnitId::Refresh, app.control_plane.retry_button),
                (FooterUnitId::Panel, app.control_plane.panel_button),
                (FooterUnitId::Help, app.control_plane.help_button),
                (FooterUnitId::Activate, app.control_plane.activate_button),
                (FooterUnitId::Close, app.control_plane.close_button),
            ] {
                if !retained.contains(&id) {
                    assert_eq!(
                        actual,
                        ratatui::layout::Rect::default(),
                        "omitted {:?} at width {width}",
                        id
                    );
                }
            }
        }
    }

    #[test]
    fn create_form_footer_renders_kind_specific_create_and_cancel() {
        let mut app = AppState::test_new();
        // Workspace create: footer reads "enter Create workspace · esc Cancel".
        app.control_plane.create_input = Some(String::new());
        app.control_plane.create_workspace = true;
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 80, 24));
        let footer = app.control_plane.footer;
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("backend");
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw");
        let row = footer_row_text(terminal.backend().buffer(), footer);
        assert!(
            row.contains("enter Create workspace"),
            "workspace footer: {row:?}"
        );
        assert!(row.contains("esc Cancel"), "cancel label: {row:?}");
        // Contextual governance actions are hidden while the create form is open.
        assert!(
            !row.contains("focus"),
            "no contextual actions in create footer"
        );

        // Session create: footer reads "enter Create session · esc Cancel".
        app.control_plane.create_input = Some(String::new());
        app.control_plane.create_workspace = false;
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 80, 24));
        let footer = app.control_plane.footer;
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw session");
        let row = footer_row_text(terminal.backend().buffer(), footer);
        assert!(
            row.contains("enter Create session"),
            "session footer: {row:?}"
        );
    }

    #[test]
    fn persistent_controls_render_when_governance_collapses() {
        let mut app = AppState::test_new();
        // 40x10: governance cannot fit, footer can and is wide enough for the
        // full persistent controls row. Contextual actions are omitted first.
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 40, 10));
        assert_eq!(app.control_plane.governance.height, 0);
        assert!(app.control_plane.footer.height > 0);
        let footer = app.control_plane.footer;
        let mut terminal = Terminal::new(TestBackend::new(40, 10)).expect("backend");
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw tiny");
        let row = footer_row_text(terminal.backend().buffer(), footer);
        assert!(
            !row.contains("a panel"),
            "panel is omitted at tiny width: {row:?}"
        );
        assert!(
            !row.contains("? help"),
            "help is omitted at tiny width: {row:?}"
        );
        assert!(row.contains("↵ run"), "primary action remains: {row:?}");
        assert!(row.contains("esc close"), "close remains: {row:?}");
    }

    #[test]
    fn error_footer_renders_dismiss_for_plain_and_retry_errors() {
        let mut app = AppState::test_new();
        // Plain error: "! boom · esc dismiss".
        app.control_plane.error = Some("boom".into());
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 80, 24));
        let footer = app.control_plane.footer;
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("backend");
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw");
        let row = footer_row_text(terminal.backend().buffer(), footer);
        assert!(row.contains("! boom"), "plain error text: {row:?}");
        assert!(row.contains("esc dismiss"), "plain error dismiss: {row:?}");

        // Retry error: "↻ retry  ... · esc dismiss".
        app.control_plane.error = Some("reconnect failed".into());
        app.control_plane.reconnect_retry_target = Some(
            crate::control_plane::ReconnectTarget::session_only(crate::control_plane::SessionRef {
                connection: "local".into(),
                session: "main".into(),
            }),
        );
        app.control_plane
            .compute_geometry(ratatui::layout::Rect::new(0, 0, 80, 24));
        let footer = app.control_plane.footer;
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .expect("draw retry");
        let row = footer_row_text(terminal.backend().buffer(), footer);
        assert!(row.contains("retry"), "retry label: {row:?}");
        assert!(row.contains("esc dismiss"), "retry error dismiss: {row:?}");
    }

    #[test]
    fn settings_form_renders_breadcrumb_preview_guidance_and_bounded_footer() {
        use crate::app::control_plane::{
            AxisChildState, ControlPlaneSection, SettingsInput, SettingsInputKind, SettingsKey,
            SettingsPage,
        };

        for width in [80, 40] {
            let mut app = AppState::test_new();
            app.control_plane.section = ControlPlaneSection::Axis;
            app.control_plane.axis_child = Some(AxisChildState::Settings(SettingsPage::Roots(
                SettingsKey::WorkspaceRoots,
            )));
            app.control_plane
                .compute_geometry(Rect::new(0, 0, width, 16));
            let mut terminal = Terminal::new(TestBackend::new(width, 16)).unwrap();
            terminal
                .draw(|frame| render_control_plane_overlay(&app, frame))
                .unwrap();
            let breadcrumb = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            assert!(breadcrumb.contains("Settings › Workspace"));

            app.control_plane.settings_input = Some(SettingsInput {
                kind: SettingsInputKind::Config(crate::config::ConfigSettingId::UiAccent),
                value: "#123456".into(),
            });
            app.control_plane
                .compute_geometry(Rect::new(0, 0, width, 16));
            terminal
                .draw(|frame| render_control_plane_overlay(&app, frame))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let text = buffer
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            assert!(text.contains("Valid color preview"));
            assert_eq!(
                buffer
                    .cell((app.control_plane.body.x, app.control_plane.body.y + 2))
                    .unwrap()
                    .fg,
                ratatui::style::Color::Rgb(0x12, 0x34, 0x56)
            );
            assert!(footer_row_text(buffer, app.control_plane.footer).contains("Apply"));
            assert!(app.control_plane.footer.right() <= width);

            app.control_plane.settings_input.as_mut().unwrap().value = "invalid".into();
            terminal
                .draw(|frame| render_control_plane_overlay(&app, frame))
                .unwrap();
            assert!(terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
                .contains("Invalid color"));
            assert_eq!(
                app.control_plane.settings_input.as_ref().unwrap().value,
                "invalid"
            );
        }
    }

    #[test]
    fn command_palette_binding_editor_is_truthful_at_40_columns() {
        use crate::app::control_plane::{
            AxisChildState, BindingDraftValue, CommandPaletteBinding, CommandPaletteBindingDraft,
            ControlPlaneSection, SettingsPage,
        };

        let mut app = AppState::test_new();
        app.control_plane.section = ControlPlaneSection::Axis;
        app.control_plane.axis_child = Some(AxisChildState::Settings(
            SettingsPage::CommandPaletteBinding,
        ));
        app.control_plane.command_palette_bindings = vec![CommandPaletteBinding {
            query: String::new(),
            user_configured: true,
            current: crate::config::BindingConfig::one("prefix+p"),
            effective: crate::config::BindingConfig::empty(),
        }];
        app.control_plane.command_palette_binding_draft = Some(CommandPaletteBindingDraft {
            original_query: Some(String::new()),
            query: String::new(),
            value: BindingDraftValue::Bindings(vec!["prefix+p".into()]),
        });
        app.control_plane.compute_geometry(Rect::new(0, 0, 40, 16));
        let mut terminal = Terminal::new(TestBackend::new(40, 16)).unwrap();
        terminal
            .draw(|frame| render_control_plane_overlay(&app, frame))
            .unwrap();
        let text = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        assert!(text.contains("Initial query · All"));

        for (prefix, expected) in [(false, "Direct chord"), (true, "Prefix chord")] {
            app.control_plane.command_palette_binding_capture_prefix = Some(prefix);
            terminal
                .draw(|frame| render_control_plane_overlay(&app, frame))
                .unwrap();
            let text = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            assert!(text.contains(expected), "capture prompt: {text:?}");
            assert!(text.contains("Esc cancels"), "capture prompt: {text:?}");
            assert!(app.control_plane.popup.right() <= 40);
        }
    }

    #[test]
    fn axis_visual_matrix_is_bounded_for_terminal_and_rgb_palettes() {
        use crate::app::{
            control_plane::{AxisChildState, ControlPlaneSection},
            state::Palette,
        };
        let widths = [120, 100, 80, 60, 44, 40, 3];
        let children = [
            AxisChildState::Theme(0),
            AxisChildState::Toast(0),
            AxisChildState::Keybinds,
            AxisChildState::Integrations,
            AxisChildState::Experiments,
        ];
        for palette in [Palette::terminal(), Palette::catppuccin()] {
            for width in widths {
                for child in children {
                    let mut app = AppState::test_new();
                    app.palette = palette.clone();
                    app.control_plane.section = ControlPlaneSection::Axis;
                    app.control_plane.axis_child = Some(child);
                    app.control_plane.current_theme = Some("catppuccin".into());
                    app.control_plane.current_toast = Some("inside axis".into());
                    app.control_plane.current_sound = true;
                    app.control_plane.current_pane_labels = true;
                    app.control_plane.current_restore_session = false;
                    app.control_plane.update_ready = true;
                    app.control_plane.effective_keybinds = vec![
                        ("Open palette".into(), "prefix+p".into()),
                        ("Reload config".into(), "prefix+r".into()),
                    ];
                    app.control_plane.integration_recommendations = vec![
                        crate::integration::IntegrationRecommendation {
                            target: crate::api::schema::IntegrationTarget::Claude,
                            label: "Claude Code",
                            command: "claude",
                            available: true,
                            path: "/tmp/axis-claude-hook".into(),
                            state: crate::integration::IntegrationStatusKind::Outdated,
                        },
                        crate::integration::IntegrationRecommendation {
                            target: crate::api::schema::IntegrationTarget::Codex,
                            label: "Codex",
                            command: "codex",
                            available: false,
                            path: "/tmp/axis-codex-hook".into(),
                            state: crate::integration::IntegrationStatusKind::NotInstalled,
                        },
                    ];
                    app.control_plane
                        .compute_geometry(ratatui::layout::Rect::new(0, 0, width, 12));
                    let mut terminal = Terminal::new(TestBackend::new(width, 12)).expect("backend");
                    terminal
                        .draw(|frame| render_control_plane_overlay(&app, frame))
                        .expect("Axis child visual matrix draw");
                    let state = &app.control_plane;
                    assert!(state.footer.right() <= width);
                    assert!(state.body.bottom() <= 12);
                    assert!(state.search.bottom() <= state.footer.y || state.search.height == 0);
                    let snapshot = terminal
                        .backend()
                        .buffer()
                        .content
                        .iter()
                        .map(|cell| cell.symbol())
                        .collect::<String>();
                    let expected = match child {
                        AxisChildState::Theme(_) => "catppuccin",
                        AxisChildState::Toast(_) => "Axis",
                        AxisChildState::Keybinds => "Open palette",
                        AxisChildState::Integrations => "Claude Code",
                        AxisChildState::Experiments => "pane screen history",
                        AxisChildState::Settings(_) => "No settings available",
                    };
                    if width >= 40 {
                        assert!(
                            snapshot.contains(expected),
                            "{child:?} missing {expected:?}: {snapshot:?}"
                        );
                    }
                    assert!(!snapshot.contains("currentonline"));
                    assert!(!snapshot.contains("statuscurrent"));
                    let footer = footer_row_text(terminal.backend().buffer(), state.footer);
                    if state.footer.width > 0 && state.footer.height > 0 {
                        assert!(
                            footer.contains("esc close"),
                            "footer close label: {footer:?}"
                        );
                    }
                }
                let mut app = AppState::test_new();
                app.palette = palette.clone();
                app.control_plane.section = ControlPlaneSection::Axis;
                app.control_plane.update_ready = true;
                app.control_plane.current_theme = Some("catppuccin".into());
                app.control_plane.current_toast = Some("inside axis".into());
                app.control_plane
                    .compute_geometry(ratatui::layout::Rect::new(0, 0, width, 12));
                let mut terminal = Terminal::new(TestBackend::new(width, 12)).expect("backend");
                terminal
                    .draw(|frame| render_control_plane_overlay(&app, frame))
                    .expect("Axis parent visual matrix draw");
                assert!(app.control_plane.popup.right() <= width);
                let snapshot = terminal
                    .backend()
                    .buffer()
                    .content
                    .iter()
                    .map(|cell| cell.symbol())
                    .collect::<String>();
                if width >= 40 {
                    assert!(
                        snapshot.contains("Change theme"),
                        "Axis parent content: {snapshot:?}"
                    );
                    assert!(!snapshot.contains("Change themecatppuccin"));
                }
                assert!(app
                    .control_plane
                    .rows()
                    .iter()
                    .any(|row| row.label.eq_ignore_ascii_case("what's new")));
            }
        }
    }

    #[test]
    fn footer_states_isolated_across_two_themes() {
        use crate::app::state::Palette;
        for palette in [Palette::catppuccin(), Palette::nord()] {
            let mut app = AppState::test_new();
            app.palette = palette.clone();
            app.control_plane
                .compute_geometry(ratatui::layout::Rect::new(0, 0, 80, 24));
            let footer = app.control_plane.footer;

            // Normal: persistent controls present, no Save/Confirm/Cancel-form.
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).expect("backend");
            terminal
                .draw(|frame| render_control_plane_overlay(&app, frame))
                .expect("draw normal");
            let normal = footer_row_text(terminal.backend().buffer(), footer);
            assert!(normal.contains("panel"), "normal persistent: {normal:?}");
            assert!(
                !normal.contains("Save"),
                "no stale form hit in normal: {normal:?}"
            );

            // Create form: kind-specific Create + Cancel, no persistent controls.
            app.control_plane.create_input = Some(String::new());
            app.control_plane.create_workspace = true;
            app.control_plane
                .compute_geometry(ratatui::layout::Rect::new(0, 0, 80, 24));
            terminal
                .draw(|frame| render_control_plane_overlay(&app, frame))
                .expect("draw create");
            let create_row = footer_row_text(terminal.backend().buffer(), footer);
            assert!(
                create_row.contains("Create workspace"),
                "create footer: {create_row:?}"
            );
            assert!(
                !create_row.contains("panel"),
                "no stale persistent in create: {create_row:?}"
            );

            // Error: dismiss present, no persistent controls.
            app.control_plane.create_input = None;
            app.control_plane.error = Some("boom".into());
            app.control_plane
                .compute_geometry(ratatui::layout::Rect::new(0, 0, 80, 24));
            terminal
                .draw(|frame| render_control_plane_overlay(&app, frame))
                .expect("draw error");
            let err_row = footer_row_text(terminal.backend().buffer(), footer);
            assert!(err_row.contains("dismiss"), "error dismiss: {err_row:?}");
            assert!(
                !err_row.contains("panel"),
                "no stale persistent in error: {err_row:?}"
            );
        }
    }
}
