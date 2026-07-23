use std::path::PathBuf;

use crossterm::event::KeyModifiers;

use super::model::ImeCursorShape;
use super::sound::AgentSoundSetting;
use super::{
    Config, HostCursorModeConfig, NewTerminalCwdConfig, ShellModeConfig,
    SidebarCollapsedModeConfig, ToastAxisPosition, ToastClipboardPosition, ToastDelivery,
    UiComponentDensity, UiSectionSizing, UpdateChannelConfig,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ConfigSettingCategory {
    Appearance,
    Workbench,
    InputAndKeybindings,
    Notifications,
    Terminal,
    SessionsAndDiscovery,
    WorktreesAndResources,
    RemoteAndUpdates,
    AdvancedAndExperiments,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum UiSectionId {
    Top,
    Bottom,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum UiSectionField {
    Enabled,
    Components,
    Sizing,
    PrimaryMaxPercent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum UiComponentId {
    Workspaces,
    Attention,
    Explorer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum UiComponentField {
    Title,
    Density,
    Sort,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ThemeColorId {
    Accent,
    PanelBg,
    Surface0,
    Surface1,
    SurfaceDim,
    Overlay0,
    Overlay1,
    Text,
    Subtext0,
    Mauve,
    Green,
    Yellow,
    Red,
    Blue,
    Teal,
    Peach,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum SoundAgentId {
    Pi,
    Claude,
    Codex,
    Gemini,
    Cursor,
    Devin,
    Agy,
    Cline,
    OpenCode,
    GithubCopilot,
    Kimi,
    Kiro,
    Droid,
    Amp,
    Grok,
    Hermes,
    Kilo,
    Qodercli,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum ConfigSettingId {
    ThemeName,
    ThemeAutoSwitch,
    ThemeDarkName,
    ThemeLightName,
    ThemeColor(ThemeColorId),
    UiAccent,
    UiSection(UiSectionId, UiSectionField),
    UiComponent(UiComponentId, UiComponentField),
    SidebarWidth,
    SidebarMinWidth,
    SidebarMaxWidth,
    SidebarCollapsedMode,
    MobileWidthThreshold,
    ConfirmClose,
    PromptNewTabName,
    PaneBorders,
    PaneGaps,
    PaneLabels,
    HideSingleTabBar,
    MouseCapture,
    HostCursor,
    RightClickModifier,
    RedrawOnFocus,
    MouseScrollLines,
    ToastDelivery,
    ToastDelay,
    ToastAxisPosition,
    ToastClipboardEnabled,
    ToastClipboardPosition,
    SoundEnabled,
    SoundPath,
    SoundDonePath,
    SoundRequestPath,
    SoundAgent(SoundAgentId),
    TerminalDefaultShell,
    TerminalShellMode,
    TerminalNewCwd,
    SessionRestoreOnStart,
    SessionResumeAgentsOnRestore,
    CommandPaletteScopeNonDefaultSessions,
    UpdateChannel,
    UpdateVersionCheck,
    UpdateManifestCheck,
    WorktreesDirectory,
    RemoteManageSshConfig,
    ResourcesEnabled,
    ResourcesPinning,
    ResourcesMemoryHigh,
    ResourcesMemoryMax,
    ResourcesCpuQuota,
    ResourcesTasksMax,
    ResourcesIdleTimeout,
    ResourcesGrace,
    AdvancedScrollbackLimitBytes,
    ExperimentalAllowNested,
    ExperimentalKittyGraphics,
    ExperimentalPaneHistory,
    ExperimentalRevealHiddenCursorForCjkIme,
    ExperimentalCjkImeAgents,
    ExperimentalCjkImeCursorShape,
    ExperimentalSwitchAsciiInputSourceInPrefix,
    Onboarding,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConfigSettingValue {
    Bool(bool),
    Integer(u64),
    OptionalInteger(Option<u64>),
    Text(String),
    OptionalText(Option<String>),
    Choice(String),
    List(Vec<String>),
    Components(Vec<super::UiComponentId>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConfigSettingEditor {
    Boolean,
    Choice(&'static [&'static str]),
    Theme,
    OptionalTheme,
    Integer { min: u64, max: u64 },
    OptionalInteger { min: u64, max: u64 },
    Duration { min: u64, max: u64 },
    ByteSize { optional: bool, min: u64, max: u64 },
    Text,
    Path,
    OptionalPath,
    NewCwd,
    KnownAgentList,
    ComponentList(UiSectionId),
    Color { optional: bool },
    Unsupported(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConfigSettingScope {
    AxisHost,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ConfigSettingEffect {
    Immediate,
    ClientReload,
    NewPanes,
    NewWorkspaces,
    NextStart,
    Reconnect,
    LiveExperimental,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ConfigSettingSpec {
    pub id: ConfigSettingId,
    pub category: ConfigSettingCategory,
    pub label: &'static str,
    pub path: &'static str,
    pub editor: ConfigSettingEditor,
    pub scope: ConfigSettingScope,
    pub effect: ConfigSettingEffect,
}

const SIZING: &[&str] = &["fixed", "adaptive"];
const DENSITY: &[&str] = &["compact", "detailed"];
const SORT: &[&str] = &["spaces", "priority"];
const SIDEBAR_MODE: &[&str] = &["compact", "hidden"];
const HOST_CURSOR: &[&str] = &["auto", "native", "drawn"];
const RIGHT_CLICK_MODIFIERS: &[&str] = &[
    "off",
    "ctrl",
    "alt",
    "super",
    "meta",
    "hyper",
    "ctrl+alt",
    "ctrl+super",
    "ctrl+meta",
    "ctrl+hyper",
    "alt+super",
    "alt+meta",
    "alt+hyper",
    "super+meta",
    "super+hyper",
    "meta+hyper",
    "ctrl+alt+super",
    "ctrl+alt+meta",
    "ctrl+alt+hyper",
    "ctrl+super+meta",
    "ctrl+super+hyper",
    "ctrl+meta+hyper",
    "alt+super+meta",
    "alt+super+hyper",
    "alt+meta+hyper",
    "super+meta+hyper",
    "ctrl+alt+super+meta",
    "ctrl+alt+super+hyper",
    "ctrl+alt+meta+hyper",
    "ctrl+super+meta+hyper",
    "alt+super+meta+hyper",
    "ctrl+alt+super+meta+hyper",
];
const TOAST_DELIVERY: &[&str] = &["off", "axis", "terminal", "system"];
const AXIS_POSITION: &[&str] = &["top-left", "top-right", "bottom-left", "bottom-right"];
const CLIPBOARD_POSITION: &[&str] = &[
    "top-left",
    "top-center",
    "top-right",
    "bottom-left",
    "bottom-center",
    "bottom-right",
];
const TRI_STATE: &[&str] = &["default", "on", "off"];
const SHELL_MODES: &[&str] = &["auto", "login", "non_login"];
const UPDATE_CHANNELS: &[&str] = &["stable", "preview"];
const ONBOARDING: &[&str] = &["complete", "show_next_start"];
const IME_CURSOR_SHAPES: &[&str] = &[
    "block",
    "steady_block",
    "underline",
    "steady_underline",
    "bar",
    "steady_bar",
];
pub(crate) const CJK_IME_AGENTS: &[&str] = &[
    "pi",
    "claude",
    "codex",
    "gemini",
    "cursor",
    "devin",
    "agy",
    "cline",
    "opencode",
    "copilot",
    "kimi",
    "kiro",
    "droid",
    "amp",
    "grok",
    "hermes",
    "kilo",
    "qodercli",
    "omp",
    "mastracode",
];

const fn resource_editor(editor: ConfigSettingEditor) -> ConfigSettingEditor {
    if cfg!(target_os = "linux") {
        editor
    } else {
        ConfigSettingEditor::Unsupported(
            "workspace resources require Linux with delegated cgroup v2",
        )
    }
}

const fn macos_editor(editor: ConfigSettingEditor) -> ConfigSettingEditor {
    if cfg!(target_os = "macos") {
        editor
    } else {
        ConfigSettingEditor::Unsupported("ASCII input switching is only available on macOS")
    }
}

const fn ssh_config_editor(editor: ConfigSettingEditor) -> ConfigSettingEditor {
    if cfg!(unix) {
        editor
    } else {
        ConfigSettingEditor::Unsupported("SSH config management is only available on Unix hosts")
    }
}

macro_rules! spec {
    ($id:expr, $category:ident, $label:literal, $path:literal, $editor:expr) => {
        ConfigSettingSpec {
            id: $id,
            category: ConfigSettingCategory::$category,
            label: $label,
            path: $path,
            editor: $editor,
            scope: ConfigSettingScope::AxisHost,
            effect: ConfigSettingEffect::Immediate,
        }
    };
    ($id:expr, $category:ident, $label:literal, $path:literal, $editor:expr, $effect:ident) => {
        ConfigSettingSpec {
            id: $id,
            category: ConfigSettingCategory::$category,
            label: $label,
            path: $path,
            editor: $editor,
            scope: ConfigSettingScope::AxisHost,
            effect: ConfigSettingEffect::$effect,
        }
    };
}

pub(crate) const CONFIG_SETTING_SPECS: &[ConfigSettingSpec] = &[
    spec!(
        ConfigSettingId::ThemeName,
        Appearance,
        "Theme",
        "theme.name",
        ConfigSettingEditor::Theme
    ),
    spec!(
        ConfigSettingId::ThemeAutoSwitch,
        Appearance,
        "Automatic light/dark theme",
        "theme.auto_switch",
        ConfigSettingEditor::Boolean
    ),
    spec!(
        ConfigSettingId::ThemeDarkName,
        Appearance,
        "Dark theme",
        "theme.dark_name",
        ConfigSettingEditor::OptionalTheme
    ),
    spec!(
        ConfigSettingId::ThemeLightName,
        Appearance,
        "Light theme",
        "theme.light_name",
        ConfigSettingEditor::OptionalTheme
    ),
    spec!(
        ConfigSettingId::ThemeColor(ThemeColorId::Accent),
        Appearance,
        "Theme accent",
        "theme.custom.accent",
        ConfigSettingEditor::Color { optional: true }
    ),
    spec!(
        ConfigSettingId::ThemeColor(ThemeColorId::PanelBg),
        Appearance,
        "Panel background",
        "theme.custom.panel_bg",
        ConfigSettingEditor::Color { optional: true }
    ),
    spec!(
        ConfigSettingId::ThemeColor(ThemeColorId::Surface0),
        Appearance,
        "Surface 0",
        "theme.custom.surface0",
        ConfigSettingEditor::Color { optional: true }
    ),
    spec!(
        ConfigSettingId::ThemeColor(ThemeColorId::Surface1),
        Appearance,
        "Surface 1",
        "theme.custom.surface1",
        ConfigSettingEditor::Color { optional: true }
    ),
    spec!(
        ConfigSettingId::ThemeColor(ThemeColorId::SurfaceDim),
        Appearance,
        "Dim surface",
        "theme.custom.surface_dim",
        ConfigSettingEditor::Color { optional: true }
    ),
    spec!(
        ConfigSettingId::ThemeColor(ThemeColorId::Overlay0),
        Appearance,
        "Overlay 0",
        "theme.custom.overlay0",
        ConfigSettingEditor::Color { optional: true }
    ),
    spec!(
        ConfigSettingId::ThemeColor(ThemeColorId::Overlay1),
        Appearance,
        "Overlay 1",
        "theme.custom.overlay1",
        ConfigSettingEditor::Color { optional: true }
    ),
    spec!(
        ConfigSettingId::ThemeColor(ThemeColorId::Text),
        Appearance,
        "Text",
        "theme.custom.text",
        ConfigSettingEditor::Color { optional: true }
    ),
    spec!(
        ConfigSettingId::ThemeColor(ThemeColorId::Subtext0),
        Appearance,
        "Subtext",
        "theme.custom.subtext0",
        ConfigSettingEditor::Color { optional: true }
    ),
    spec!(
        ConfigSettingId::ThemeColor(ThemeColorId::Mauve),
        Appearance,
        "Mauve",
        "theme.custom.mauve",
        ConfigSettingEditor::Color { optional: true }
    ),
    spec!(
        ConfigSettingId::ThemeColor(ThemeColorId::Green),
        Appearance,
        "Green",
        "theme.custom.green",
        ConfigSettingEditor::Color { optional: true }
    ),
    spec!(
        ConfigSettingId::ThemeColor(ThemeColorId::Yellow),
        Appearance,
        "Yellow",
        "theme.custom.yellow",
        ConfigSettingEditor::Color { optional: true }
    ),
    spec!(
        ConfigSettingId::ThemeColor(ThemeColorId::Red),
        Appearance,
        "Red",
        "theme.custom.red",
        ConfigSettingEditor::Color { optional: true }
    ),
    spec!(
        ConfigSettingId::ThemeColor(ThemeColorId::Blue),
        Appearance,
        "Blue",
        "theme.custom.blue",
        ConfigSettingEditor::Color { optional: true }
    ),
    spec!(
        ConfigSettingId::ThemeColor(ThemeColorId::Teal),
        Appearance,
        "Teal",
        "theme.custom.teal",
        ConfigSettingEditor::Color { optional: true }
    ),
    spec!(
        ConfigSettingId::ThemeColor(ThemeColorId::Peach),
        Appearance,
        "Peach",
        "theme.custom.peach",
        ConfigSettingEditor::Color { optional: true }
    ),
    spec!(
        ConfigSettingId::UiAccent,
        Appearance,
        "UI accent",
        "ui.accent",
        ConfigSettingEditor::Color { optional: false }
    ),
    spec!(
        ConfigSettingId::UiSection(UiSectionId::Top, UiSectionField::Enabled),
        Workbench,
        "Top bar enabled",
        "ui.top_bar.enabled",
        ConfigSettingEditor::Boolean
    ),
    spec!(
        ConfigSettingId::UiSection(UiSectionId::Top, UiSectionField::Components),
        Workbench,
        "Top bar components",
        "ui.top_bar.components",
        ConfigSettingEditor::ComponentList(UiSectionId::Top)
    ),
    spec!(
        ConfigSettingId::UiSection(UiSectionId::Bottom, UiSectionField::Enabled),
        Workbench,
        "Bottom bar enabled",
        "ui.bottom_bar.enabled",
        ConfigSettingEditor::Boolean
    ),
    spec!(
        ConfigSettingId::UiSection(UiSectionId::Bottom, UiSectionField::Components),
        Workbench,
        "Bottom bar components",
        "ui.bottom_bar.components",
        ConfigSettingEditor::ComponentList(UiSectionId::Bottom)
    ),
    spec!(
        ConfigSettingId::UiSection(UiSectionId::Left, UiSectionField::Enabled),
        Workbench,
        "Left sidebar enabled",
        "ui.left_sidebar.enabled",
        ConfigSettingEditor::Boolean
    ),
    spec!(
        ConfigSettingId::UiSection(UiSectionId::Left, UiSectionField::Components),
        Workbench,
        "Left sidebar components",
        "ui.left_sidebar.components",
        ConfigSettingEditor::ComponentList(UiSectionId::Left)
    ),
    spec!(
        ConfigSettingId::UiSection(UiSectionId::Left, UiSectionField::Sizing),
        Workbench,
        "Left sidebar sizing",
        "ui.left_sidebar.sizing",
        ConfigSettingEditor::Choice(SIZING)
    ),
    spec!(
        ConfigSettingId::UiSection(UiSectionId::Left, UiSectionField::PrimaryMaxPercent),
        Workbench,
        "Left sidebar primary maximum",
        "ui.left_sidebar.primary_max_percent",
        ConfigSettingEditor::Integer { min: 1, max: 100 }
    ),
    spec!(
        ConfigSettingId::UiSection(UiSectionId::Right, UiSectionField::Enabled),
        Workbench,
        "Right sidebar enabled",
        "ui.right_sidebar.enabled",
        ConfigSettingEditor::Boolean
    ),
    spec!(
        ConfigSettingId::UiSection(UiSectionId::Right, UiSectionField::Components),
        Workbench,
        "Right sidebar components",
        "ui.right_sidebar.components",
        ConfigSettingEditor::ComponentList(UiSectionId::Right)
    ),
    spec!(
        ConfigSettingId::UiSection(UiSectionId::Right, UiSectionField::Sizing),
        Workbench,
        "Right sidebar sizing",
        "ui.right_sidebar.sizing",
        ConfigSettingEditor::Choice(SIZING)
    ),
    spec!(
        ConfigSettingId::UiSection(UiSectionId::Right, UiSectionField::PrimaryMaxPercent),
        Workbench,
        "Right sidebar primary maximum",
        "ui.right_sidebar.primary_max_percent",
        ConfigSettingEditor::Integer { min: 1, max: 100 }
    ),
    spec!(
        ConfigSettingId::UiComponent(UiComponentId::Workspaces, UiComponentField::Title),
        Workbench,
        "Workspaces title",
        "ui.components.workspaces.title",
        ConfigSettingEditor::Text
    ),
    spec!(
        ConfigSettingId::UiComponent(UiComponentId::Workspaces, UiComponentField::Density),
        Workbench,
        "Workspaces density",
        "ui.components.workspaces.density",
        ConfigSettingEditor::Choice(DENSITY)
    ),
    spec!(
        ConfigSettingId::UiComponent(UiComponentId::Attention, UiComponentField::Title),
        Workbench,
        "Attention title",
        "ui.components.attention.title",
        ConfigSettingEditor::Text
    ),
    spec!(
        ConfigSettingId::UiComponent(UiComponentId::Attention, UiComponentField::Density),
        Workbench,
        "Attention density",
        "ui.components.attention.density",
        ConfigSettingEditor::Choice(DENSITY)
    ),
    spec!(
        ConfigSettingId::UiComponent(UiComponentId::Attention, UiComponentField::Sort),
        Workbench,
        "Attention sort",
        "ui.components.attention.sort",
        ConfigSettingEditor::Choice(SORT)
    ),
    spec!(
        ConfigSettingId::UiComponent(UiComponentId::Explorer, UiComponentField::Title),
        Workbench,
        "Explorer title",
        "ui.components.explorer.title",
        ConfigSettingEditor::Text
    ),
    spec!(
        ConfigSettingId::SidebarWidth,
        Workbench,
        "Sidebar width",
        "ui.sidebar_width",
        ConfigSettingEditor::Integer { min: 1, max: 1000 }
    ),
    spec!(
        ConfigSettingId::SidebarMinWidth,
        Workbench,
        "Sidebar minimum width",
        "ui.sidebar_min_width",
        ConfigSettingEditor::Integer { min: 1, max: 1000 }
    ),
    spec!(
        ConfigSettingId::SidebarMaxWidth,
        Workbench,
        "Sidebar maximum width",
        "ui.sidebar_max_width",
        ConfigSettingEditor::Integer { min: 1, max: 1000 }
    ),
    spec!(
        ConfigSettingId::SidebarCollapsedMode,
        Workbench,
        "Collapsed sidebar mode",
        "ui.sidebar_collapsed_mode",
        ConfigSettingEditor::Choice(SIDEBAR_MODE)
    ),
    spec!(
        ConfigSettingId::MobileWidthThreshold,
        Workbench,
        "Mobile width threshold",
        "ui.mobile_width_threshold",
        ConfigSettingEditor::Integer { min: 1, max: 1000 }
    ),
    spec!(
        ConfigSettingId::ConfirmClose,
        Workbench,
        "Confirm workspace close",
        "ui.confirm_close",
        ConfigSettingEditor::Boolean
    ),
    spec!(
        ConfigSettingId::PromptNewTabName,
        Workbench,
        "Prompt for new tab name",
        "ui.prompt_new_tab_name",
        ConfigSettingEditor::Boolean
    ),
    spec!(
        ConfigSettingId::PaneBorders,
        Workbench,
        "Pane borders",
        "ui.pane_borders",
        ConfigSettingEditor::Boolean
    ),
    spec!(
        ConfigSettingId::PaneGaps,
        Workbench,
        "Pane gaps",
        "ui.pane_gaps",
        ConfigSettingEditor::Boolean
    ),
    spec!(
        ConfigSettingId::PaneLabels,
        Workbench,
        "Pane labels",
        "ui.show_agent_labels_on_pane_borders",
        ConfigSettingEditor::Boolean
    ),
    spec!(
        ConfigSettingId::HideSingleTabBar,
        Workbench,
        "Hide single-tab bar",
        "ui.hide_tab_bar_when_single_tab",
        ConfigSettingEditor::Boolean
    ),
    spec!(
        ConfigSettingId::MouseCapture,
        InputAndKeybindings,
        "Mouse capture",
        "ui.mouse_capture",
        ConfigSettingEditor::Boolean
    ),
    spec!(
        ConfigSettingId::HostCursor,
        InputAndKeybindings,
        "Host cursor",
        "ui.host_cursor",
        ConfigSettingEditor::Choice(HOST_CURSOR),
        ClientReload
    ),
    spec!(
        ConfigSettingId::RightClickModifier,
        InputAndKeybindings,
        "Right-click passthrough modifier",
        "ui.right_click_passthrough_modifier",
        ConfigSettingEditor::Choice(RIGHT_CLICK_MODIFIERS)
    ),
    spec!(
        ConfigSettingId::RedrawOnFocus,
        InputAndKeybindings,
        "Redraw on focus",
        "ui.redraw_on_focus_gained",
        ConfigSettingEditor::Boolean,
        ClientReload
    ),
    spec!(
        ConfigSettingId::MouseScrollLines,
        InputAndKeybindings,
        "Mouse scroll lines",
        "ui.mouse_scroll_lines",
        ConfigSettingEditor::Integer { min: 1, max: 1000 }
    ),
    spec!(
        ConfigSettingId::ToastDelivery,
        Notifications,
        "Toast delivery",
        "ui.toast.delivery",
        ConfigSettingEditor::Choice(TOAST_DELIVERY)
    ),
    spec!(
        ConfigSettingId::ToastDelay,
        Notifications,
        "Toast delay",
        "ui.toast.delay_seconds",
        ConfigSettingEditor::Integer {
            min: 0,
            max: super::MAX_TOAST_DELAY_SECONDS
        }
    ),
    spec!(
        ConfigSettingId::ToastAxisPosition,
        Notifications,
        "Axis toast position",
        "ui.toast.axis.position",
        ConfigSettingEditor::Choice(AXIS_POSITION)
    ),
    spec!(
        ConfigSettingId::ToastClipboardEnabled,
        Notifications,
        "Clipboard toast",
        "ui.toast.clipboard.enabled",
        ConfigSettingEditor::Boolean
    ),
    spec!(
        ConfigSettingId::ToastClipboardPosition,
        Notifications,
        "Clipboard toast position",
        "ui.toast.clipboard.position",
        ConfigSettingEditor::Choice(CLIPBOARD_POSITION)
    ),
    spec!(
        ConfigSettingId::SoundEnabled,
        Notifications,
        "Sound enabled",
        "ui.sound.enabled",
        ConfigSettingEditor::Boolean,
        ClientReload
    ),
    spec!(
        ConfigSettingId::SoundPath,
        Notifications,
        "Default sound path",
        "ui.sound.path",
        ConfigSettingEditor::OptionalPath,
        ClientReload
    ),
    spec!(
        ConfigSettingId::SoundDonePath,
        Notifications,
        "Done sound path",
        "ui.sound.done_path",
        ConfigSettingEditor::OptionalPath,
        ClientReload
    ),
    spec!(
        ConfigSettingId::SoundRequestPath,
        Notifications,
        "Request sound path",
        "ui.sound.request_path",
        ConfigSettingEditor::OptionalPath,
        ClientReload
    ),
    spec!(
        ConfigSettingId::SoundAgent(SoundAgentId::Pi),
        Notifications,
        "Pi sound override",
        "ui.sound.agents.pi",
        ConfigSettingEditor::Choice(TRI_STATE),
        ClientReload
    ),
    spec!(
        ConfigSettingId::SoundAgent(SoundAgentId::Claude),
        Notifications,
        "Claude sound override",
        "ui.sound.agents.claude",
        ConfigSettingEditor::Choice(TRI_STATE),
        ClientReload
    ),
    spec!(
        ConfigSettingId::SoundAgent(SoundAgentId::Codex),
        Notifications,
        "Codex sound override",
        "ui.sound.agents.codex",
        ConfigSettingEditor::Choice(TRI_STATE),
        ClientReload
    ),
    spec!(
        ConfigSettingId::SoundAgent(SoundAgentId::Gemini),
        Notifications,
        "Gemini sound override",
        "ui.sound.agents.gemini",
        ConfigSettingEditor::Choice(TRI_STATE),
        ClientReload
    ),
    spec!(
        ConfigSettingId::SoundAgent(SoundAgentId::Cursor),
        Notifications,
        "Cursor sound override",
        "ui.sound.agents.cursor",
        ConfigSettingEditor::Choice(TRI_STATE),
        ClientReload
    ),
    spec!(
        ConfigSettingId::SoundAgent(SoundAgentId::Devin),
        Notifications,
        "Devin sound override",
        "ui.sound.agents.devin",
        ConfigSettingEditor::Choice(TRI_STATE),
        ClientReload
    ),
    spec!(
        ConfigSettingId::SoundAgent(SoundAgentId::Agy),
        Notifications,
        "Antigravity sound override",
        "ui.sound.agents.agy",
        ConfigSettingEditor::Choice(TRI_STATE),
        ClientReload
    ),
    spec!(
        ConfigSettingId::SoundAgent(SoundAgentId::Cline),
        Notifications,
        "Cline sound override",
        "ui.sound.agents.cline",
        ConfigSettingEditor::Choice(TRI_STATE),
        ClientReload
    ),
    spec!(
        ConfigSettingId::SoundAgent(SoundAgentId::OpenCode),
        Notifications,
        "OpenCode sound override",
        "ui.sound.agents.open_code",
        ConfigSettingEditor::Choice(TRI_STATE),
        ClientReload
    ),
    spec!(
        ConfigSettingId::SoundAgent(SoundAgentId::GithubCopilot),
        Notifications,
        "GitHub Copilot sound override",
        "ui.sound.agents.github_copilot",
        ConfigSettingEditor::Choice(TRI_STATE),
        ClientReload
    ),
    spec!(
        ConfigSettingId::SoundAgent(SoundAgentId::Kimi),
        Notifications,
        "Kimi sound override",
        "ui.sound.agents.kimi",
        ConfigSettingEditor::Choice(TRI_STATE),
        ClientReload
    ),
    spec!(
        ConfigSettingId::SoundAgent(SoundAgentId::Kiro),
        Notifications,
        "Kiro sound override",
        "ui.sound.agents.kiro",
        ConfigSettingEditor::Choice(TRI_STATE),
        ClientReload
    ),
    spec!(
        ConfigSettingId::SoundAgent(SoundAgentId::Droid),
        Notifications,
        "Droid sound override",
        "ui.sound.agents.droid",
        ConfigSettingEditor::Choice(TRI_STATE),
        ClientReload
    ),
    spec!(
        ConfigSettingId::SoundAgent(SoundAgentId::Amp),
        Notifications,
        "Amp sound override",
        "ui.sound.agents.amp",
        ConfigSettingEditor::Choice(TRI_STATE),
        ClientReload
    ),
    spec!(
        ConfigSettingId::SoundAgent(SoundAgentId::Grok),
        Notifications,
        "Grok sound override",
        "ui.sound.agents.grok",
        ConfigSettingEditor::Choice(TRI_STATE),
        ClientReload
    ),
    spec!(
        ConfigSettingId::SoundAgent(SoundAgentId::Hermes),
        Notifications,
        "Hermes sound override",
        "ui.sound.agents.hermes",
        ConfigSettingEditor::Choice(TRI_STATE),
        ClientReload
    ),
    spec!(
        ConfigSettingId::SoundAgent(SoundAgentId::Kilo),
        Notifications,
        "Kilo sound override",
        "ui.sound.agents.kilo",
        ConfigSettingEditor::Choice(TRI_STATE),
        ClientReload
    ),
    spec!(
        ConfigSettingId::SoundAgent(SoundAgentId::Qodercli),
        Notifications,
        "Qoder CLI sound override",
        "ui.sound.agents.qodercli",
        ConfigSettingEditor::Choice(TRI_STATE),
        ClientReload
    ),
    spec!(
        ConfigSettingId::TerminalDefaultShell,
        Terminal,
        "Default shell",
        "terminal.default_shell",
        ConfigSettingEditor::Text,
        NewPanes
    ),
    spec!(
        ConfigSettingId::TerminalShellMode,
        Terminal,
        "Shell mode",
        "terminal.shell_mode",
        ConfigSettingEditor::Choice(SHELL_MODES),
        NewPanes
    ),
    spec!(
        ConfigSettingId::TerminalNewCwd,
        Terminal,
        "New terminal directory",
        "terminal.new_cwd",
        ConfigSettingEditor::NewCwd,
        NewPanes
    ),
    spec!(
        ConfigSettingId::SessionRestoreOnStart,
        SessionsAndDiscovery,
        "Restore on start",
        "session.restore_on_start",
        ConfigSettingEditor::Boolean,
        NextStart
    ),
    spec!(
        ConfigSettingId::CommandPaletteScopeNonDefaultSessions,
        SessionsAndDiscovery,
        "Scope non-default sessions",
        "ui.command_palette.scope_non_default_sessions",
        ConfigSettingEditor::Boolean
    ),
    spec!(
        ConfigSettingId::SessionResumeAgentsOnRestore,
        SessionsAndDiscovery,
        "Resume agents on restore",
        "session.resume_agents_on_restore",
        ConfigSettingEditor::Boolean,
        NextStart
    ),
    spec!(
        ConfigSettingId::UpdateChannel,
        RemoteAndUpdates,
        "Update channel",
        "update.channel",
        ConfigSettingEditor::Choice(UPDATE_CHANNELS)
    ),
    spec!(
        ConfigSettingId::UpdateVersionCheck,
        RemoteAndUpdates,
        "Version checks",
        "update.version_check",
        ConfigSettingEditor::Boolean
    ),
    spec!(
        ConfigSettingId::UpdateManifestCheck,
        RemoteAndUpdates,
        "Agent manifest checks",
        "update.manifest_check",
        ConfigSettingEditor::Boolean
    ),
    spec!(
        ConfigSettingId::WorktreesDirectory,
        WorktreesAndResources,
        "Worktree directory",
        "worktrees.directory",
        ConfigSettingEditor::Path,
        NewWorkspaces
    ),
    spec!(
        ConfigSettingId::RemoteManageSshConfig,
        RemoteAndUpdates,
        "Manage SSH config",
        "remote.manage_ssh_config",
        ssh_config_editor(ConfigSettingEditor::Boolean),
        Reconnect
    ),
    spec!(
        ConfigSettingId::ResourcesEnabled,
        WorktreesAndResources,
        "Resource governance",
        "resources.enabled",
        resource_editor(ConfigSettingEditor::Boolean)
    ),
    spec!(
        ConfigSettingId::ResourcesPinning,
        WorktreesAndResources,
        "Pin new workspaces",
        "resources.pinning",
        resource_editor(ConfigSettingEditor::Boolean)
    ),
    spec!(
        ConfigSettingId::ResourcesMemoryHigh,
        WorktreesAndResources,
        "Memory high",
        "resources.memory_high",
        resource_editor(ConfigSettingEditor::ByteSize {
            optional: true,
            min: 1,
            max: u64::MAX
        })
    ),
    spec!(
        ConfigSettingId::ResourcesMemoryMax,
        WorktreesAndResources,
        "Memory maximum",
        "resources.memory_max",
        resource_editor(ConfigSettingEditor::ByteSize {
            optional: true,
            min: 1,
            max: u64::MAX
        })
    ),
    spec!(
        ConfigSettingId::ResourcesCpuQuota,
        WorktreesAndResources,
        "CPU quota",
        "resources.cpu_quota",
        resource_editor(ConfigSettingEditor::OptionalInteger {
            min: 1,
            max: 10_000
        })
    ),
    spec!(
        ConfigSettingId::ResourcesTasksMax,
        WorktreesAndResources,
        "Task maximum",
        "resources.tasks_max",
        resource_editor(ConfigSettingEditor::OptionalInteger {
            min: 1,
            max: u64::MAX
        })
    ),
    spec!(
        ConfigSettingId::ResourcesIdleTimeout,
        WorktreesAndResources,
        "Idle timeout",
        "resources.idle_timeout",
        resource_editor(ConfigSettingEditor::Duration {
            min: 1,
            max: u64::MAX
        })
    ),
    spec!(
        ConfigSettingId::ResourcesGrace,
        WorktreesAndResources,
        "Idle warning grace",
        "resources.grace",
        resource_editor(ConfigSettingEditor::Duration {
            min: 1,
            max: u64::MAX
        })
    ),
    spec!(
        ConfigSettingId::AdvancedScrollbackLimitBytes,
        AdvancedAndExperiments,
        "Pane scrollback limit",
        "advanced.scrollback_limit_bytes",
        ConfigSettingEditor::ByteSize {
            optional: false,
            min: 0,
            max: usize::MAX as u64
        },
        NewPanes
    ),
    spec!(
        ConfigSettingId::ExperimentalAllowNested,
        AdvancedAndExperiments,
        "Allow nested Axis",
        "experimental.allow_nested",
        ConfigSettingEditor::Boolean,
        NextStart
    ),
    spec!(
        ConfigSettingId::ExperimentalKittyGraphics,
        AdvancedAndExperiments,
        "Kitty graphics",
        "experimental.kitty_graphics",
        ConfigSettingEditor::Boolean,
        LiveExperimental
    ),
    spec!(
        ConfigSettingId::ExperimentalPaneHistory,
        AdvancedAndExperiments,
        "Pane history",
        "experimental.pane_history",
        ConfigSettingEditor::Boolean,
        LiveExperimental
    ),
    spec!(
        ConfigSettingId::ExperimentalRevealHiddenCursorForCjkIme,
        AdvancedAndExperiments,
        "Reveal hidden cursor for CJK IME",
        "experimental.reveal_hidden_cursor_for_cjk_ime",
        ConfigSettingEditor::Boolean,
        LiveExperimental
    ),
    spec!(
        ConfigSettingId::ExperimentalCjkImeAgents,
        AdvancedAndExperiments,
        "CJK IME agents",
        "experimental.cjk_ime_agents",
        ConfigSettingEditor::KnownAgentList,
        LiveExperimental
    ),
    spec!(
        ConfigSettingId::ExperimentalCjkImeCursorShape,
        AdvancedAndExperiments,
        "CJK IME cursor shape",
        "experimental.cjk_ime_cursor_shape",
        ConfigSettingEditor::Choice(IME_CURSOR_SHAPES),
        LiveExperimental
    ),
    spec!(
        ConfigSettingId::ExperimentalSwitchAsciiInputSourceInPrefix,
        AdvancedAndExperiments,
        "ASCII input during prefix",
        "experimental.switch_ascii_input_source_in_prefix",
        macos_editor(ConfigSettingEditor::Boolean),
        LiveExperimental
    ),
    spec!(
        ConfigSettingId::Onboarding,
        AdvancedAndExperiments,
        "Onboarding",
        "onboarding",
        ConfigSettingEditor::Choice(ONBOARDING),
        NextStart
    ),
];

impl ConfigSettingId {
    pub(crate) fn spec(self) -> &'static ConfigSettingSpec {
        CONFIG_SETTING_SPECS
            .iter()
            .find(|spec| spec.id == self)
            .expect("closed config setting has catalog metadata")
    }

    pub(crate) fn value(self, config: &Config) -> ConfigSettingValue {
        use ConfigSettingValue as Value;
        match self {
            Self::ThemeName => Value::OptionalText(config.theme.name.clone()),
            Self::ThemeAutoSwitch => Value::Bool(config.theme.auto_switch),
            Self::ThemeDarkName => Value::OptionalText(config.theme.dark_name.clone()),
            Self::ThemeLightName => Value::OptionalText(config.theme.light_name.clone()),
            Self::ThemeColor(color) => Value::OptionalText(theme_color(config, color).cloned()),
            Self::UiAccent => Value::Text(config.ui.accent.clone()),
            Self::UiSection(section, field) => {
                let section = match section {
                    UiSectionId::Top => &config.ui.top_bar,
                    UiSectionId::Bottom => &config.ui.bottom_bar,
                    UiSectionId::Left => &config.ui.left_sidebar,
                    UiSectionId::Right => &config.ui.right_sidebar,
                };
                match field {
                    UiSectionField::Enabled => Value::Bool(section.enabled),
                    UiSectionField::Components => Value::Components(section.components.clone()),
                    UiSectionField::Sizing => Value::Choice(
                        match section.sizing {
                            UiSectionSizing::Fixed => "fixed",
                            UiSectionSizing::Adaptive => "adaptive",
                        }
                        .into(),
                    ),
                    UiSectionField::PrimaryMaxPercent => {
                        Value::Integer(section.primary_max_percent.into())
                    }
                }
            }
            Self::UiComponent(component, field) => match (component, field) {
                (UiComponentId::Workspaces, UiComponentField::Title) => {
                    Value::Text(config.ui.components.workspaces.title.clone())
                }
                (UiComponentId::Workspaces, UiComponentField::Density) => {
                    Value::Choice(density(config.ui.components.workspaces.density).into())
                }
                (UiComponentId::Attention, UiComponentField::Title) => {
                    Value::Text(config.ui.components.attention.title.clone())
                }
                (UiComponentId::Attention, UiComponentField::Density) => {
                    Value::Choice(density(config.ui.components.attention.density).into())
                }
                (UiComponentId::Attention, UiComponentField::Sort) => {
                    Value::Choice(config.ui.components.attention.sort.as_str().into())
                }
                (UiComponentId::Explorer, UiComponentField::Title) => {
                    Value::Text(config.ui.components.explorer.title.clone())
                }
                (UiComponentId::Workspaces | UiComponentId::Explorer, UiComponentField::Sort)
                | (UiComponentId::Explorer, UiComponentField::Density) => {
                    Value::Choice(String::new())
                }
            },
            Self::SidebarWidth => Value::Integer(config.ui.sidebar_width.into()),
            Self::SidebarMinWidth => Value::Integer(config.ui.sidebar_min_width.into()),
            Self::SidebarMaxWidth => Value::Integer(config.ui.sidebar_max_width.into()),
            Self::SidebarCollapsedMode => Value::Choice(
                match config.ui.sidebar_collapsed_mode {
                    SidebarCollapsedModeConfig::Compact => "compact",
                    SidebarCollapsedModeConfig::Hidden => "hidden",
                }
                .into(),
            ),
            Self::MobileWidthThreshold => Value::Integer(config.ui.mobile_width_threshold.into()),
            Self::ConfirmClose => Value::Bool(config.ui.confirm_close),
            Self::PromptNewTabName => Value::Bool(config.ui.prompt_new_tab_name),
            Self::PaneBorders => Value::Bool(config.ui.pane_borders),
            Self::PaneGaps => Value::Bool(config.ui.pane_gaps),
            Self::PaneLabels => Value::Bool(config.ui.show_agent_labels_on_pane_borders),
            Self::HideSingleTabBar => Value::Bool(config.ui.hide_tab_bar_when_single_tab),
            Self::MouseCapture => Value::Bool(config.ui.mouse_capture),
            Self::HostCursor => Value::Choice(
                match config.ui.host_cursor {
                    HostCursorModeConfig::Auto => "auto",
                    HostCursorModeConfig::Native => "native",
                    HostCursorModeConfig::Drawn => "drawn",
                }
                .into(),
            ),
            Self::RightClickModifier => Value::Choice(right_click_modifier(
                config.ui.right_click_passthrough_modifier.modifiers(),
            )),
            Self::RedrawOnFocus => Value::Bool(config.ui.redraw_on_focus_gained),
            Self::MouseScrollLines => Value::Integer(config.ui.mouse_scroll_lines() as u64),
            Self::ToastDelivery => Value::Choice(
                match config.ui.toast.delivery {
                    ToastDelivery::Off => "off",
                    ToastDelivery::Axis => "axis",
                    ToastDelivery::Terminal => "terminal",
                    ToastDelivery::System => "system",
                }
                .into(),
            ),
            Self::ToastDelay => Value::Integer(config.ui.toast.delay_seconds),
            Self::ToastAxisPosition => {
                Value::Choice(axis_position(config.ui.toast.axis.position).into())
            }
            Self::ToastClipboardEnabled => Value::Bool(config.ui.toast.clipboard.enabled),
            Self::ToastClipboardPosition => {
                Value::Choice(clipboard_position(config.ui.toast.clipboard.position).into())
            }
            Self::SoundEnabled => Value::Bool(config.ui.sound.enabled),
            Self::SoundPath => Value::OptionalText(path_text(config.ui.sound.path.as_ref())),
            Self::SoundDonePath => {
                Value::OptionalText(path_text(config.ui.sound.done_path.as_ref()))
            }
            Self::SoundRequestPath => {
                Value::OptionalText(path_text(config.ui.sound.request_path.as_ref()))
            }
            Self::SoundAgent(agent) => {
                Value::Choice(agent_sound(sound_agent(config, agent)).into())
            }
            Self::TerminalDefaultShell => Value::Text(config.terminal.default_shell.clone()),
            Self::TerminalShellMode => Value::Choice(
                match config.terminal.shell_mode {
                    ShellModeConfig::Auto => "auto",
                    ShellModeConfig::Login => "login",
                    ShellModeConfig::NonLogin => "non_login",
                }
                .into(),
            ),
            Self::TerminalNewCwd => Value::Text(match &config.terminal.new_cwd {
                NewTerminalCwdConfig::Follow => "follow".into(),
                NewTerminalCwdConfig::Home => "home".into(),
                NewTerminalCwdConfig::Current => "current".into(),
                NewTerminalCwdConfig::Path(path) => path.clone(),
            }),
            Self::SessionRestoreOnStart => Value::Bool(config.session.restore_on_start),
            Self::SessionResumeAgentsOnRestore => {
                Value::Bool(config.session.resume_agents_on_restore)
            }
            Self::CommandPaletteScopeNonDefaultSessions => {
                Value::Bool(config.ui.command_palette.scope_non_default_sessions)
            }
            Self::UpdateChannel => Value::Choice(
                match config.update.channel {
                    UpdateChannelConfig::Stable => "stable",
                    UpdateChannelConfig::Preview => "preview",
                }
                .into(),
            ),
            Self::UpdateVersionCheck => Value::Bool(config.update.version_check),
            Self::UpdateManifestCheck => Value::Bool(config.update.manifest_check),
            Self::WorktreesDirectory => Value::Text(config.worktrees.directory.clone()),
            Self::RemoteManageSshConfig => Value::Bool(config.remote.manage_ssh_config),
            Self::ResourcesEnabled => Value::Bool(config.resources.enabled),
            Self::ResourcesPinning => Value::Bool(config.resources.pinning),
            Self::ResourcesMemoryHigh => Value::OptionalInteger(config.resources.memory_high),
            Self::ResourcesMemoryMax => Value::OptionalInteger(config.resources.memory_max),
            Self::ResourcesCpuQuota => {
                Value::OptionalInteger(config.resources.cpu_quota.map(u64::from))
            }
            Self::ResourcesTasksMax => Value::OptionalInteger(config.resources.tasks_max),
            Self::ResourcesIdleTimeout => Value::Integer(config.resources.idle_timeout),
            Self::ResourcesGrace => Value::Integer(config.resources.grace),
            Self::AdvancedScrollbackLimitBytes => {
                Value::Integer(config.advanced.scrollback_limit_bytes as u64)
            }
            Self::ExperimentalAllowNested => Value::Bool(config.experimental.allow_nested),
            Self::ExperimentalKittyGraphics => Value::Bool(config.experimental.kitty_graphics),
            Self::ExperimentalPaneHistory => Value::Bool(config.experimental.pane_history),
            Self::ExperimentalRevealHiddenCursorForCjkIme => {
                Value::Bool(config.experimental.reveal_hidden_cursor_for_cjk_ime)
            }
            Self::ExperimentalCjkImeAgents => {
                Value::List(config.experimental.cjk_ime_agents.clone())
            }
            Self::ExperimentalCjkImeCursorShape => {
                Value::Choice(ime_cursor_shape(config.experimental.cjk_ime_cursor_shape).into())
            }
            Self::ExperimentalSwitchAsciiInputSourceInPrefix => {
                Value::Bool(config.experimental.switch_ascii_input_source_in_prefix)
            }
            Self::Onboarding => Value::Choice(
                if config.should_show_onboarding() {
                    "show_next_start"
                } else {
                    "complete"
                }
                .into(),
            ),
        }
    }
}

impl ConfigSettingValue {
    pub(crate) fn display(&self) -> String {
        match self {
            Self::Bool(value) => if *value { "on" } else { "off" }.into(),
            Self::Integer(value) => value.to_string(),
            Self::OptionalInteger(Some(value)) => value.to_string(),
            Self::OptionalInteger(None) => "unset (default)".into(),
            Self::Text(value) | Self::Choice(value) => value.clone(),
            Self::OptionalText(Some(value)) => value.clone(),
            Self::OptionalText(None) => "unset (default)".into(),
            Self::List(values) if values.is_empty() => "all known agents".into(),
            Self::List(values) => values.join(", "),
            Self::Components(values) if values.is_empty() => "empty".into(),
            Self::Components(values) => values
                .iter()
                .map(|component| ui_component_label(*component))
                .collect::<Vec<_>>()
                .join(" › "),
        }
    }
}

fn ime_cursor_shape(value: ImeCursorShape) -> &'static str {
    match value {
        ImeCursorShape::Block => "block",
        ImeCursorShape::SteadyBlock => "steady_block",
        ImeCursorShape::Underline => "underline",
        ImeCursorShape::SteadyUnderline => "steady_underline",
        ImeCursorShape::Bar => "bar",
        ImeCursorShape::SteadyBar => "steady_bar",
    }
}

pub(crate) const UI_COMPONENTS: [super::UiComponentId; 5] = [
    super::UiComponentId::Tabs,
    super::UiComponentId::PaneStatus,
    super::UiComponentId::Workspaces,
    super::UiComponentId::Attention,
    super::UiComponentId::Explorer,
];

pub(crate) fn ui_component_name(component: super::UiComponentId) -> &'static str {
    match component {
        super::UiComponentId::Tabs => "tabs",
        super::UiComponentId::PaneStatus => "pane_status",
        super::UiComponentId::Workspaces => "workspaces",
        super::UiComponentId::Attention => "attention",
        super::UiComponentId::Explorer => "explorer",
    }
}

pub(crate) fn ui_component_label(component: super::UiComponentId) -> &'static str {
    match component {
        super::UiComponentId::Tabs => "Tabs",
        super::UiComponentId::PaneStatus => "Pane status",
        super::UiComponentId::Workspaces => "Workspaces",
        super::UiComponentId::Attention => "Attention",
        super::UiComponentId::Explorer => "Explorer",
    }
}

pub(crate) fn ui_section_label(section: UiSectionId) -> &'static str {
    match section {
        UiSectionId::Top => "Top bar",
        UiSectionId::Bottom => "Bottom bar",
        UiSectionId::Left => "Left sidebar",
        UiSectionId::Right => "Right sidebar",
    }
}

pub(crate) fn ui_component_allowed(section: UiSectionId, component: super::UiComponentId) -> bool {
    matches!(
        (section, component),
        (UiSectionId::Top, super::UiComponentId::Tabs)
            | (UiSectionId::Bottom, super::UiComponentId::PaneStatus)
            | (
                UiSectionId::Left | UiSectionId::Right,
                super::UiComponentId::Workspaces
                    | super::UiComponentId::Attention
                    | super::UiComponentId::Explorer
            )
    )
}

pub(crate) fn validate_ui_section_components(
    section: UiSectionId,
    values: &[super::UiComponentId],
) -> Result<(), String> {
    let mut seen = Vec::new();
    for component in values {
        if seen.contains(component) {
            return Err(format!(
                "ui.{}.components contains duplicate {}",
                section_name(section),
                ui_component_name(*component)
            ));
        }
        seen.push(*component);
        if !ui_component_allowed(section, *component) {
            return Err(format!(
                "{} cannot be placed in {}",
                ui_component_label(*component),
                ui_section_label(section).to_lowercase()
            ));
        }
    }
    Ok(())
}

fn section_name(section: UiSectionId) -> &'static str {
    match section {
        UiSectionId::Top => "top_bar",
        UiSectionId::Bottom => "bottom_bar",
        UiSectionId::Left => "left_sidebar",
        UiSectionId::Right => "right_sidebar",
    }
}

fn right_click_modifier(modifiers: Option<KeyModifiers>) -> String {
    let Some(modifiers) = modifiers else {
        return "off".into();
    };
    [
        (KeyModifiers::CONTROL, "ctrl"),
        (KeyModifiers::ALT, "alt"),
        (KeyModifiers::SUPER, "super"),
        (KeyModifiers::META, "meta"),
        (KeyModifiers::HYPER, "hyper"),
    ]
    .into_iter()
    .filter_map(|(flag, name)| modifiers.contains(flag).then_some(name))
    .collect::<Vec<_>>()
    .join("+")
}

pub(crate) fn valid_color(value: &str) -> bool {
    let value = value.trim().to_ascii_lowercase();
    matches!(
        value.as_str(),
        "reset"
            | "default"
            | "none"
            | "transparent"
            | "black"
            | "red"
            | "green"
            | "yellow"
            | "blue"
            | "magenta"
            | "purple"
            | "cyan"
            | "white"
            | "gray"
            | "grey"
            | "darkgray"
            | "darkgrey"
            | "lightred"
            | "lightgreen"
            | "lightyellow"
            | "lightblue"
            | "lightmagenta"
            | "lightcyan"
    ) || value
        .strip_prefix('#')
        .is_some_and(|hex| matches!(hex.len(), 3 | 6) && hex.chars().all(|c| c.is_ascii_hexdigit()))
        || value
            .strip_prefix("rgb(")
            .and_then(|rgb| rgb.strip_suffix(')'))
            .is_some_and(|rgb| {
                let parts = rgb.split(',').collect::<Vec<_>>();
                parts.len() == 3 && parts.iter().all(|part| part.trim().parse::<u8>().is_ok())
            })
}

fn density(value: UiComponentDensity) -> &'static str {
    match value {
        UiComponentDensity::Compact => "compact",
        UiComponentDensity::Detailed => "detailed",
    }
}
fn axis_position(value: ToastAxisPosition) -> &'static str {
    match value {
        ToastAxisPosition::TopLeft => "top-left",
        ToastAxisPosition::TopRight => "top-right",
        ToastAxisPosition::BottomLeft => "bottom-left",
        ToastAxisPosition::BottomRight => "bottom-right",
    }
}
fn clipboard_position(value: ToastClipboardPosition) -> &'static str {
    match value {
        ToastClipboardPosition::TopLeft => "top-left",
        ToastClipboardPosition::TopCenter => "top-center",
        ToastClipboardPosition::TopRight => "top-right",
        ToastClipboardPosition::BottomLeft => "bottom-left",
        ToastClipboardPosition::BottomCenter => "bottom-center",
        ToastClipboardPosition::BottomRight => "bottom-right",
    }
}
fn agent_sound(value: AgentSoundSetting) -> &'static str {
    match value {
        AgentSoundSetting::Default => "default",
        AgentSoundSetting::On => "on",
        AgentSoundSetting::Off => "off",
    }
}
fn path_text(path: Option<&PathBuf>) -> Option<String> {
    path.map(|path| path.to_string_lossy().into_owned())
}

fn theme_color(config: &Config, id: ThemeColorId) -> Option<&String> {
    let custom = config.theme.custom.as_ref()?;
    match id {
        ThemeColorId::Accent => custom.accent.as_ref(),
        ThemeColorId::PanelBg => custom.panel_bg.as_ref(),
        ThemeColorId::Surface0 => custom.surface0.as_ref(),
        ThemeColorId::Surface1 => custom.surface1.as_ref(),
        ThemeColorId::SurfaceDim => custom.surface_dim.as_ref(),
        ThemeColorId::Overlay0 => custom.overlay0.as_ref(),
        ThemeColorId::Overlay1 => custom.overlay1.as_ref(),
        ThemeColorId::Text => custom.text.as_ref(),
        ThemeColorId::Subtext0 => custom.subtext0.as_ref(),
        ThemeColorId::Mauve => custom.mauve.as_ref(),
        ThemeColorId::Green => custom.green.as_ref(),
        ThemeColorId::Yellow => custom.yellow.as_ref(),
        ThemeColorId::Red => custom.red.as_ref(),
        ThemeColorId::Blue => custom.blue.as_ref(),
        ThemeColorId::Teal => custom.teal.as_ref(),
        ThemeColorId::Peach => custom.peach.as_ref(),
    }
}

pub(crate) fn validate_theme_settings(config: &Config) -> Result<(), String> {
    validate_settings_with_prefix(config, "theme.")
}

pub(crate) fn validate_ui_settings(config: &Config) -> Result<(), String> {
    validate_settings_with_prefix(config, "ui.")?;
    if super::validated_sidebar_bounds(config.ui.sidebar_min_width, config.ui.sidebar_max_width)
        .is_none()
    {
        return Err(format!(
            "ui.sidebar_min_width ({}) is greater than ui.sidebar_max_width ({})",
            config.ui.sidebar_min_width, config.ui.sidebar_max_width
        ));
    }
    Ok(())
}

pub(crate) fn validate_slice_settings(config: &Config) -> Result<(), String> {
    validate_theme_settings(config)?;
    validate_ui_settings(config)?;
    for spec in CONFIG_SETTING_SPECS {
        validate_setting_value(spec, &spec.id.value(config))?;
    }
    config.resources.validate()
}

pub(super) fn validate_settings_with_prefix(config: &Config, prefix: &str) -> Result<(), String> {
    for spec in CONFIG_SETTING_SPECS
        .iter()
        .filter(|spec| spec.path.starts_with(prefix))
    {
        validate_setting_value(spec, &spec.id.value(config))?;
    }
    Ok(())
}

#[cfg(test)]
impl ThemeColorId {
    const ALL: [Self; 16] = [
        Self::Accent,
        Self::PanelBg,
        Self::Surface0,
        Self::Surface1,
        Self::SurfaceDim,
        Self::Overlay0,
        Self::Overlay1,
        Self::Text,
        Self::Subtext0,
        Self::Mauve,
        Self::Green,
        Self::Yellow,
        Self::Red,
        Self::Blue,
        Self::Teal,
        Self::Peach,
    ];
}

impl ConfigSettingSpec {
    pub(crate) fn display(self, value: &ConfigSettingValue) -> String {
        match (self.editor, value) {
            (ConfigSettingEditor::Duration { .. }, ConfigSettingValue::Integer(value)) => {
                format_duration(*value)
            }
            (
                ConfigSettingEditor::ByteSize {
                    optional: false, ..
                },
                ConfigSettingValue::Integer(value),
            ) => format_byte_size(*value),
            (
                ConfigSettingEditor::ByteSize { optional: true, .. },
                ConfigSettingValue::OptionalInteger(Some(value)),
            ) => format_byte_size(*value),
            _ => value.display(),
        }
    }
}

pub(crate) fn parse_duration(value: &str) -> Result<u64, String> {
    parse_human_integer(
        value,
        &[
            ("", 1),
            ("s", 1),
            ("sec", 1),
            ("secs", 1),
            ("m", 60),
            ("min", 60),
            ("mins", 60),
            ("h", 3_600),
            ("hr", 3_600),
            ("hrs", 3_600),
            ("d", 86_400),
            ("day", 86_400),
            ("days", 86_400),
        ],
        "duration",
    )
}

pub(crate) fn parse_byte_size(value: &str) -> Result<u64, String> {
    parse_human_integer(
        value,
        &[
            ("", 1),
            ("b", 1),
            ("kb", 1_000),
            ("mb", 1_000_000),
            ("gb", 1_000_000_000),
            ("tb", 1_000_000_000_000),
            ("kib", 1 << 10),
            ("mib", 1 << 20),
            ("gib", 1 << 30),
            ("tib", 1 << 40),
        ],
        "byte size",
    )
}

fn parse_human_integer(value: &str, units: &[(&str, u64)], label: &str) -> Result<u64, String> {
    let value = value.trim();
    let digits = value
        .bytes()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if digits == 0 {
        return Err(format!("invalid {label}"));
    }
    let number = value[..digits]
        .parse::<u64>()
        .map_err(|_| format!("invalid {label}"))?;
    let unit = value[digits..].trim().to_ascii_lowercase();
    let multiplier = units
        .iter()
        .find_map(|(name, multiplier)| (*name == unit).then_some(*multiplier))
        .ok_or_else(|| format!("invalid {label} unit"))?;
    number
        .checked_mul(multiplier)
        .ok_or_else(|| format!("{label} is too large"))
}

fn format_duration(value: u64) -> String {
    for (unit, seconds) in [("d", 86_400), ("h", 3_600), ("m", 60)] {
        if value >= seconds && value.is_multiple_of(seconds) {
            return format!("{}{}", value / seconds, unit);
        }
    }
    format!("{value}s")
}

fn format_byte_size(value: u64) -> String {
    for (unit, bytes) in [
        ("TiB", 1_u64 << 40),
        ("GiB", 1_u64 << 30),
        ("MiB", 1_u64 << 20),
        ("KiB", 1_u64 << 10),
    ] {
        if value >= bytes && value.is_multiple_of(bytes) {
            return format!("{} {unit}", value / bytes);
        }
    }
    format!("{value} B")
}

pub(crate) fn setting_value_matches_editor(
    editor: ConfigSettingEditor,
    value: &ConfigSettingValue,
) -> bool {
    matches!(
        (editor, value),
        (ConfigSettingEditor::Boolean, ConfigSettingValue::Bool(_))
            | (
                ConfigSettingEditor::Integer { .. },
                ConfigSettingValue::Integer(_)
            )
            | (
                ConfigSettingEditor::Choice(_),
                ConfigSettingValue::Choice(_)
            )
            | (
                ConfigSettingEditor::OptionalInteger { .. },
                ConfigSettingValue::OptionalInteger(_)
            )
            | (
                ConfigSettingEditor::Duration { .. },
                ConfigSettingValue::Integer(_)
            )
            | (
                ConfigSettingEditor::ByteSize {
                    optional: false,
                    ..
                },
                ConfigSettingValue::Integer(_)
            )
            | (
                ConfigSettingEditor::ByteSize { optional: true, .. },
                ConfigSettingValue::OptionalInteger(_)
            )
            | (
                ConfigSettingEditor::Theme,
                ConfigSettingValue::OptionalText(_)
            )
            | (
                ConfigSettingEditor::OptionalTheme,
                ConfigSettingValue::OptionalText(_)
            )
            | (
                ConfigSettingEditor::Text | ConfigSettingEditor::Path | ConfigSettingEditor::NewCwd,
                ConfigSettingValue::Text(_)
            )
            | (
                ConfigSettingEditor::KnownAgentList,
                ConfigSettingValue::List(_)
            )
            | (
                ConfigSettingEditor::ComponentList(_),
                ConfigSettingValue::Components(_)
            )
            | (
                ConfigSettingEditor::OptionalPath,
                ConfigSettingValue::OptionalText(_)
            )
            | (
                ConfigSettingEditor::Color { optional: true },
                ConfigSettingValue::OptionalText(_)
            )
            | (
                ConfigSettingEditor::Color { optional: false },
                ConfigSettingValue::Text(_)
            )
            | (ConfigSettingEditor::Unsupported(_), _)
    )
}

fn validate_setting_value(
    spec: &ConfigSettingSpec,
    value: &ConfigSettingValue,
) -> Result<(), String> {
    if !setting_value_matches_editor(spec.editor, value) {
        return Err(format!("wrong value type for {}", spec.path));
    }
    let bounds = match (spec.editor, value) {
        (ConfigSettingEditor::Integer { min, max }, ConfigSettingValue::Integer(value))
        | (ConfigSettingEditor::Duration { min, max }, ConfigSettingValue::Integer(value))
        | (
            ConfigSettingEditor::ByteSize {
                optional: false,
                min,
                max,
            },
            ConfigSettingValue::Integer(value),
        ) => Some((min, max, Some(*value))),
        (
            ConfigSettingEditor::OptionalInteger { min, max }
            | ConfigSettingEditor::ByteSize {
                optional: true,
                min,
                max,
            },
            ConfigSettingValue::OptionalInteger(value),
        ) => Some((min, max, *value)),
        _ => None,
    };
    if let Some((min, max, Some(number))) = bounds {
        if !(min..=max).contains(&number) {
            return Err(format!("{} must be between {min} and {max}", spec.path));
        }
    }
    if let ConfigSettingEditor::Choice(choices) = spec.editor {
        let ConfigSettingValue::Choice(choice) = value else {
            unreachable!()
        };
        if !choices.contains(&choice.as_str()) {
            return Err(format!("invalid value for {}", spec.path));
        }
    }
    if let ConfigSettingEditor::ComponentList(section) = spec.editor {
        let ConfigSettingValue::Components(values) = value else {
            unreachable!()
        };
        validate_ui_section_components(section, values)?;
    }
    if matches!(spec.editor, ConfigSettingEditor::KnownAgentList) {
        let ConfigSettingValue::List(values) = value else {
            unreachable!()
        };
        let mut seen = std::collections::HashSet::new();
        if values
            .iter()
            .any(|agent| !CJK_IME_AGENTS.contains(&agent.as_str()) || !seen.insert(agent))
        {
            return Err(format!(
                "{} must contain unique known agent names",
                spec.path
            ));
        }
    }
    if matches!(spec.editor, ConfigSettingEditor::Path)
        && matches!(value, ConfigSettingValue::Text(text) if text.is_empty())
    {
        return Err(format!("{} cannot be empty", spec.path));
    }
    if matches!(spec.editor, ConfigSettingEditor::NewCwd)
        && matches!(value, ConfigSettingValue::Text(text) if text.is_empty())
    {
        return Err(format!("{} cannot be empty", spec.path));
    }
    if matches!(spec.editor, ConfigSettingEditor::Color { .. }) {
        let color = match value {
            ConfigSettingValue::Text(value) => Some(value.as_str()),
            ConfigSettingValue::OptionalText(value) => value.as_deref(),
            _ => None,
        };
        if color.is_some_and(|color| !valid_color(color)) {
            return Err(format!("{} is not a valid color", spec.path));
        }
    }
    let text = match value {
        ConfigSettingValue::Text(value) | ConfigSettingValue::Choice(value) => Some(value.as_str()),
        ConfigSettingValue::OptionalText(value) => value.as_deref(),
        _ => None,
    };
    if text.is_some_and(|value| value.len() > 4096 || value.contains(['\0', '\n', '\r'])) {
        return Err(format!("{} contains invalid text", spec.path));
    }
    if let ConfigSettingValue::List(values) = value {
        if values
            .iter()
            .any(|value| value.len() > 128 || value.contains(['\0', '\n', '\r']))
        {
            return Err(format!("{} contains invalid text", spec.path));
        }
    }
    Ok(())
}

pub(crate) fn apply_setting(
    content: &str,
    id: ConfigSettingId,
    value: &ConfigSettingValue,
) -> Result<String, String> {
    let spec = id.spec();
    if let ConfigSettingEditor::Unsupported(reason) = spec.editor {
        return Err(reason.into());
    }
    if id == ConfigSettingId::UpdateChannel {
        let ConfigSettingValue::Choice(channel) = value else {
            return Err("update.channel requires a channel choice".into());
        };
        validate_update_channel_change(
            channel,
            crate::update::preview_channel_rejection_for_current_install(),
            cfg!(windows),
        )?;
    }
    validate_setting_value(spec, value)?;
    if id == ConfigSettingId::Onboarding {
        return match value {
            ConfigSettingValue::Choice(value) if value == "show_next_start" => {
                remove_top_level_key(content, "onboarding")
            }
            ConfigSettingValue::Choice(value) if value == "complete" => {
                Ok(super::upsert_top_level_bool(content, "onboarding", false))
            }
            _ => Err("onboarding requires complete or show_next_start".into()),
        };
    }
    let (section, key) = setting_target(id);
    let Some(raw) = setting_raw(value) else {
        return Ok(super::remove_section_key(content, section, key));
    };
    Ok(super::upsert_section_value(content, section, key, &raw))
}

fn remove_top_level_key(content: &str, key: &str) -> Result<String, String> {
    let mut output = String::with_capacity(content.len());
    for line in content.split_inclusive('\n') {
        let field = line
            .strip_suffix('\n')
            .unwrap_or(line)
            .split_once('=')
            .map(|(field, _)| field.trim());
        if field != Some(key) || line.starts_with(char::is_whitespace) {
            output.push_str(line);
        }
    }
    Ok(output)
}

fn validate_update_channel_change(
    channel: &str,
    preview_rejection: Option<&str>,
    windows: bool,
) -> Result<(), String> {
    if channel == "preview" {
        if let Some(reason) = preview_rejection {
            return Err(reason.into());
        }
    } else if channel == "stable" && windows {
        return Err("Windows builds are preview-only for now".into());
    }
    Ok(())
}

fn setting_raw(value: &ConfigSettingValue) -> Option<String> {
    match value {
        ConfigSettingValue::Bool(value) => Some(value.to_string()),
        ConfigSettingValue::Integer(value) => Some(value.to_string()),
        ConfigSettingValue::OptionalInteger(value) => value.map(|value| value.to_string()),
        ConfigSettingValue::Text(value) | ConfigSettingValue::Choice(value) => {
            Some(toml::Value::String(value.clone()).to_string())
        }
        ConfigSettingValue::OptionalText(Some(value)) => {
            Some(toml::Value::String(value.clone()).to_string())
        }
        ConfigSettingValue::OptionalText(None) => None,
        ConfigSettingValue::List(values) => Some(
            toml::Value::Array(values.iter().cloned().map(toml::Value::String).collect())
                .to_string(),
        ),
        ConfigSettingValue::Components(values) => Some(
            toml::Value::Array(
                values
                    .iter()
                    .map(|value| toml::Value::String(ui_component_name(*value).into()))
                    .collect(),
            )
            .to_string(),
        ),
    }
}

fn setting_target(id: ConfigSettingId) -> (&'static str, &'static str) {
    match id {
        ConfigSettingId::ThemeName => ("theme", "name"),
        ConfigSettingId::ThemeAutoSwitch => ("theme", "auto_switch"),
        ConfigSettingId::ThemeDarkName => ("theme", "dark_name"),
        ConfigSettingId::ThemeLightName => ("theme", "light_name"),
        ConfigSettingId::ThemeColor(color) => (
            "theme.custom",
            match color {
                ThemeColorId::Accent => "accent",
                ThemeColorId::PanelBg => "panel_bg",
                ThemeColorId::Surface0 => "surface0",
                ThemeColorId::Surface1 => "surface1",
                ThemeColorId::SurfaceDim => "surface_dim",
                ThemeColorId::Overlay0 => "overlay0",
                ThemeColorId::Overlay1 => "overlay1",
                ThemeColorId::Text => "text",
                ThemeColorId::Subtext0 => "subtext0",
                ThemeColorId::Mauve => "mauve",
                ThemeColorId::Green => "green",
                ThemeColorId::Yellow => "yellow",
                ThemeColorId::Red => "red",
                ThemeColorId::Blue => "blue",
                ThemeColorId::Teal => "teal",
                ThemeColorId::Peach => "peach",
            },
        ),
        ConfigSettingId::UiAccent => ("ui", "accent"),
        ConfigSettingId::UiSection(section, field) => (
            match section {
                UiSectionId::Top => "ui.top_bar",
                UiSectionId::Bottom => "ui.bottom_bar",
                UiSectionId::Left => "ui.left_sidebar",
                UiSectionId::Right => "ui.right_sidebar",
            },
            match field {
                UiSectionField::Enabled => "enabled",
                UiSectionField::Components => "components",
                UiSectionField::Sizing => "sizing",
                UiSectionField::PrimaryMaxPercent => "primary_max_percent",
            },
        ),
        ConfigSettingId::UiComponent(component, field) => (
            match component {
                UiComponentId::Workspaces => "ui.components.workspaces",
                UiComponentId::Attention => "ui.components.attention",
                UiComponentId::Explorer => "ui.components.explorer",
            },
            match field {
                UiComponentField::Title => "title",
                UiComponentField::Density => "density",
                UiComponentField::Sort => "sort",
            },
        ),
        ConfigSettingId::SidebarWidth => ("ui", "sidebar_width"),
        ConfigSettingId::SidebarMinWidth => ("ui", "sidebar_min_width"),
        ConfigSettingId::SidebarMaxWidth => ("ui", "sidebar_max_width"),
        ConfigSettingId::SidebarCollapsedMode => ("ui", "sidebar_collapsed_mode"),
        ConfigSettingId::MobileWidthThreshold => ("ui", "mobile_width_threshold"),
        ConfigSettingId::ConfirmClose => ("ui", "confirm_close"),
        ConfigSettingId::PromptNewTabName => ("ui", "prompt_new_tab_name"),
        ConfigSettingId::PaneBorders => ("ui", "pane_borders"),
        ConfigSettingId::PaneGaps => ("ui", "pane_gaps"),
        ConfigSettingId::PaneLabels => ("ui", "show_agent_labels_on_pane_borders"),
        ConfigSettingId::HideSingleTabBar => ("ui", "hide_tab_bar_when_single_tab"),
        ConfigSettingId::MouseCapture => ("ui", "mouse_capture"),
        ConfigSettingId::HostCursor => ("ui", "host_cursor"),
        ConfigSettingId::RightClickModifier => ("ui", "right_click_passthrough_modifier"),
        ConfigSettingId::RedrawOnFocus => ("ui", "redraw_on_focus_gained"),
        ConfigSettingId::MouseScrollLines => ("ui", "mouse_scroll_lines"),
        ConfigSettingId::ToastDelivery => ("ui.toast", "delivery"),
        ConfigSettingId::ToastDelay => ("ui.toast", "delay_seconds"),
        ConfigSettingId::ToastAxisPosition => ("ui.toast.axis", "position"),
        ConfigSettingId::ToastClipboardEnabled => ("ui.toast.clipboard", "enabled"),
        ConfigSettingId::ToastClipboardPosition => ("ui.toast.clipboard", "position"),
        ConfigSettingId::SoundEnabled => ("ui.sound", "enabled"),
        ConfigSettingId::SoundPath => ("ui.sound", "path"),
        ConfigSettingId::SoundDonePath => ("ui.sound", "done_path"),
        ConfigSettingId::SoundRequestPath => ("ui.sound", "request_path"),
        ConfigSettingId::SoundAgent(agent) => (
            "ui.sound.agents",
            match agent {
                SoundAgentId::Pi => "pi",
                SoundAgentId::Claude => "claude",
                SoundAgentId::Codex => "codex",
                SoundAgentId::Gemini => "gemini",
                SoundAgentId::Cursor => "cursor",
                SoundAgentId::Devin => "devin",
                SoundAgentId::Agy => "agy",
                SoundAgentId::Cline => "cline",
                SoundAgentId::OpenCode => "open_code",
                SoundAgentId::GithubCopilot => "github_copilot",
                SoundAgentId::Kimi => "kimi",
                SoundAgentId::Kiro => "kiro",
                SoundAgentId::Droid => "droid",
                SoundAgentId::Amp => "amp",
                SoundAgentId::Grok => "grok",
                SoundAgentId::Hermes => "hermes",
                SoundAgentId::Kilo => "kilo",
                SoundAgentId::Qodercli => "qodercli",
            },
        ),
        ConfigSettingId::TerminalDefaultShell => ("terminal", "default_shell"),
        ConfigSettingId::TerminalShellMode => ("terminal", "shell_mode"),
        ConfigSettingId::TerminalNewCwd => ("terminal", "new_cwd"),
        ConfigSettingId::SessionRestoreOnStart => ("session", "restore_on_start"),
        ConfigSettingId::SessionResumeAgentsOnRestore => ("session", "resume_agents_on_restore"),
        ConfigSettingId::CommandPaletteScopeNonDefaultSessions => {
            ("ui.command_palette", "scope_non_default_sessions")
        }
        ConfigSettingId::UpdateChannel => ("update", "channel"),
        ConfigSettingId::UpdateVersionCheck => ("update", "version_check"),
        ConfigSettingId::UpdateManifestCheck => ("update", "manifest_check"),
        ConfigSettingId::WorktreesDirectory => ("worktrees", "directory"),
        ConfigSettingId::RemoteManageSshConfig => ("remote", "manage_ssh_config"),
        ConfigSettingId::ResourcesEnabled => ("resources", "enabled"),
        ConfigSettingId::ResourcesPinning => ("resources", "pinning"),
        ConfigSettingId::ResourcesMemoryHigh => ("resources", "memory_high"),
        ConfigSettingId::ResourcesMemoryMax => ("resources", "memory_max"),
        ConfigSettingId::ResourcesCpuQuota => ("resources", "cpu_quota"),
        ConfigSettingId::ResourcesTasksMax => ("resources", "tasks_max"),
        ConfigSettingId::ResourcesIdleTimeout => ("resources", "idle_timeout"),
        ConfigSettingId::ResourcesGrace => ("resources", "grace"),
        ConfigSettingId::AdvancedScrollbackLimitBytes => ("advanced", "scrollback_limit_bytes"),
        ConfigSettingId::ExperimentalAllowNested => ("experimental", "allow_nested"),
        ConfigSettingId::ExperimentalKittyGraphics => ("experimental", "kitty_graphics"),
        ConfigSettingId::ExperimentalPaneHistory => ("experimental", "pane_history"),
        ConfigSettingId::ExperimentalRevealHiddenCursorForCjkIme => {
            ("experimental", "reveal_hidden_cursor_for_cjk_ime")
        }
        ConfigSettingId::ExperimentalCjkImeAgents => ("experimental", "cjk_ime_agents"),
        ConfigSettingId::ExperimentalCjkImeCursorShape => ("experimental", "cjk_ime_cursor_shape"),
        ConfigSettingId::ExperimentalSwitchAsciiInputSourceInPrefix => {
            ("experimental", "switch_ascii_input_source_in_prefix")
        }
        ConfigSettingId::Onboarding => ("", "onboarding"),
    }
}

fn sound_agent(config: &Config, id: SoundAgentId) -> AgentSoundSetting {
    let agents = &config.ui.sound.agents;
    match id {
        SoundAgentId::Pi => agents.pi,
        SoundAgentId::Claude => agents.claude,
        SoundAgentId::Codex => agents.codex,
        SoundAgentId::Gemini => agents.gemini,
        SoundAgentId::Cursor => agents.cursor,
        SoundAgentId::Devin => agents.devin,
        SoundAgentId::Agy => agents.agy,
        SoundAgentId::Cline => agents.cline,
        SoundAgentId::OpenCode => agents.open_code,
        SoundAgentId::GithubCopilot => agents.github_copilot,
        SoundAgentId::Kimi => agents.kimi,
        SoundAgentId::Kiro => agents.kiro,
        SoundAgentId::Droid => agents.droid,
        SoundAgentId::Amp => agents.amp,
        SoundAgentId::Grok => agents.grok,
        SoundAgentId::Hermes => agents.hermes,
        SoundAgentId::Kilo => agents.kilo,
        SoundAgentId::Qodercli => agents.qodercli,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn slice_catalog_is_unique_exhaustive_and_type_aligned() {
        assert_eq!(CONFIG_SETTING_SPECS.len(), 110);
        assert_eq!(
            CONFIG_SETTING_SPECS
                .iter()
                .filter(|spec| spec.category == ConfigSettingCategory::Appearance)
                .count(),
            21
        );
        assert_eq!(
            CONFIG_SETTING_SPECS
                .iter()
                .filter(|spec| spec.category == ConfigSettingCategory::Workbench)
                .count(),
            29
        );
        assert_eq!(
            CONFIG_SETTING_SPECS
                .iter()
                .filter(|spec| spec.category == ConfigSettingCategory::InputAndKeybindings)
                .count(),
            5
        );
        assert_eq!(
            CONFIG_SETTING_SPECS
                .iter()
                .filter(|spec| spec.category == ConfigSettingCategory::Notifications)
                .count(),
            27
        );
        for (category, count) in [
            (ConfigSettingCategory::Terminal, 3),
            (ConfigSettingCategory::SessionsAndDiscovery, 3),
            (ConfigSettingCategory::WorktreesAndResources, 9),
            (ConfigSettingCategory::RemoteAndUpdates, 4),
            (ConfigSettingCategory::AdvancedAndExperiments, 9),
        ] {
            assert_eq!(
                CONFIG_SETTING_SPECS
                    .iter()
                    .filter(|spec| spec.category == category)
                    .count(),
                count
            );
        }
        assert_eq!(
            CONFIG_SETTING_SPECS
                .iter()
                .map(|spec| spec.id)
                .collect::<HashSet<_>>()
                .len(),
            CONFIG_SETTING_SPECS.len()
        );
        assert_eq!(
            CONFIG_SETTING_SPECS
                .iter()
                .map(|spec| spec.path)
                .collect::<HashSet<_>>()
                .len(),
            CONFIG_SETTING_SPECS.len()
        );

        for color in ThemeColorId::ALL {
            assert!(CONFIG_SETTING_SPECS
                .iter()
                .any(|spec| spec.id == ConfigSettingId::ThemeColor(color)));
        }
        for section in [
            UiSectionId::Top,
            UiSectionId::Bottom,
            UiSectionId::Left,
            UiSectionId::Right,
        ] {
            for field in [UiSectionField::Enabled, UiSectionField::Components] {
                assert!(CONFIG_SETTING_SPECS
                    .iter()
                    .any(|spec| spec.id == ConfigSettingId::UiSection(section, field)));
            }
        }
        for section in [UiSectionId::Left, UiSectionId::Right] {
            for field in [UiSectionField::Sizing, UiSectionField::PrimaryMaxPercent] {
                assert!(CONFIG_SETTING_SPECS
                    .iter()
                    .any(|spec| spec.id == ConfigSettingId::UiSection(section, field)));
            }
        }
        for id in [
            ConfigSettingId::UiComponent(UiComponentId::Workspaces, UiComponentField::Title),
            ConfigSettingId::UiComponent(UiComponentId::Workspaces, UiComponentField::Density),
            ConfigSettingId::UiComponent(UiComponentId::Attention, UiComponentField::Title),
            ConfigSettingId::UiComponent(UiComponentId::Attention, UiComponentField::Density),
            ConfigSettingId::UiComponent(UiComponentId::Attention, UiComponentField::Sort),
            ConfigSettingId::UiComponent(UiComponentId::Explorer, UiComponentField::Title),
        ] {
            assert!(CONFIG_SETTING_SPECS.iter().any(|spec| spec.id == id));
        }
        for agent in [
            SoundAgentId::Pi,
            SoundAgentId::Claude,
            SoundAgentId::Codex,
            SoundAgentId::Gemini,
            SoundAgentId::Cursor,
            SoundAgentId::Devin,
            SoundAgentId::Agy,
            SoundAgentId::Cline,
            SoundAgentId::OpenCode,
            SoundAgentId::GithubCopilot,
            SoundAgentId::Kimi,
            SoundAgentId::Kiro,
            SoundAgentId::Droid,
            SoundAgentId::Amp,
            SoundAgentId::Grok,
            SoundAgentId::Hermes,
            SoundAgentId::Kilo,
            SoundAgentId::Qodercli,
        ] {
            assert!(CONFIG_SETTING_SPECS
                .iter()
                .any(|spec| spec.id == ConfigSettingId::SoundAgent(agent)));
        }

        for id in [
            ConfigSettingId::TerminalDefaultShell,
            ConfigSettingId::TerminalShellMode,
            ConfigSettingId::TerminalNewCwd,
            ConfigSettingId::SessionRestoreOnStart,
            ConfigSettingId::SessionResumeAgentsOnRestore,
            ConfigSettingId::UpdateChannel,
            ConfigSettingId::UpdateVersionCheck,
            ConfigSettingId::UpdateManifestCheck,
            ConfigSettingId::WorktreesDirectory,
            ConfigSettingId::RemoteManageSshConfig,
            ConfigSettingId::ResourcesEnabled,
            ConfigSettingId::ResourcesPinning,
            ConfigSettingId::ResourcesMemoryHigh,
            ConfigSettingId::ResourcesMemoryMax,
            ConfigSettingId::ResourcesCpuQuota,
            ConfigSettingId::ResourcesTasksMax,
            ConfigSettingId::ResourcesIdleTimeout,
            ConfigSettingId::ResourcesGrace,
            ConfigSettingId::AdvancedScrollbackLimitBytes,
            ConfigSettingId::ExperimentalAllowNested,
            ConfigSettingId::ExperimentalKittyGraphics,
            ConfigSettingId::ExperimentalPaneHistory,
            ConfigSettingId::ExperimentalRevealHiddenCursorForCjkIme,
            ConfigSettingId::ExperimentalCjkImeAgents,
            ConfigSettingId::ExperimentalCjkImeCursorShape,
            ConfigSettingId::ExperimentalSwitchAsciiInputSourceInPrefix,
            ConfigSettingId::Onboarding,
        ] {
            assert!(CONFIG_SETTING_SPECS.iter().any(|spec| spec.id == id));
        }

        let config = Config::default();
        for spec in CONFIG_SETTING_SPECS {
            let value = spec.id.value(&config);
            assert!(
                setting_value_matches_editor(spec.editor, &value),
                "{}",
                spec.path
            );
        }
    }

    #[test]
    fn every_editable_default_round_trips_through_closed_mutation() {
        let defaults = Config::default();
        for spec in CONFIG_SETTING_SPECS {
            if matches!(spec.editor, ConfigSettingEditor::Unsupported(_)) {
                continue;
            }
            let updated = apply_setting("", spec.id, &spec.id.value(&defaults)).unwrap();
            let parsed: Config = toml::from_str(&updated).unwrap();
            validate_slice_settings(&parsed).unwrap();
        }
    }

    #[test]
    fn duration_and_byte_size_parsing_handles_units_and_overflow() {
        assert_eq!(parse_duration("90"), Ok(90));
        assert_eq!(parse_duration("5m"), Ok(300));
        assert_eq!(parse_duration("2 h"), Ok(7_200));
        assert_eq!(parse_duration("1day"), Ok(86_400));
        assert!(parse_duration("1ms").is_err());
        assert!(parse_duration(&format!("{}d", u64::MAX)).is_err());

        assert_eq!(parse_byte_size("512"), Ok(512));
        assert_eq!(parse_byte_size("2 KB"), Ok(2_000));
        assert_eq!(parse_byte_size("2 MiB"), Ok(2 << 20));
        assert!(parse_byte_size("1 XB").is_err());
        assert!(parse_byte_size(&format!("{} KiB", u64::MAX)).is_err());
        assert_eq!(format_duration(7_200), "2h");
        assert_eq!(format_byte_size(2 << 20), "2 MiB");
    }

    #[test]
    fn slice_specific_values_validate_and_round_trip() {
        let cwd = apply_setting(
            "",
            ConfigSettingId::TerminalNewCwd,
            &ConfigSettingValue::Text("~/Projects".into()),
        )
        .unwrap();
        assert_eq!(
            toml::from_str::<Config>(&cwd).unwrap().terminal.new_cwd,
            NewTerminalCwdConfig::Path("~/Projects".into())
        );

        let agents = ConfigSettingValue::List(vec!["omp".into(), "mastracode".into()]);
        let content =
            apply_setting("", ConfigSettingId::ExperimentalCjkImeAgents, &agents).unwrap();
        assert_eq!(
            toml::from_str::<Config>(&content)
                .unwrap()
                .experimental
                .cjk_ime_agents,
            vec!["omp", "mastracode"]
        );
        assert!(apply_setting(
            "",
            ConfigSettingId::ExperimentalCjkImeAgents,
            &ConfigSettingValue::List(vec!["unknown".into()])
        )
        .is_err());
        assert!(apply_setting(
            "",
            ConfigSettingId::ExperimentalCjkImeAgents,
            &ConfigSettingValue::List(vec!["claude".into(), "claude".into()])
        )
        .is_err());

        #[cfg(target_os = "linux")]
        {
            let set = apply_setting(
                "",
                ConfigSettingId::ResourcesMemoryMax,
                &ConfigSettingValue::OptionalInteger(Some(1 << 30)),
            )
            .unwrap();
            let unset = apply_setting(
                &set,
                ConfigSettingId::ResourcesMemoryMax,
                &ConfigSettingValue::OptionalInteger(None),
            )
            .unwrap();
            assert!(toml::from_str::<Config>(&unset)
                .unwrap()
                .resources
                .memory_max
                .is_none());
        }

        let mut invalid = Config::default();
        invalid.resources.memory_high = Some(2);
        invalid.resources.memory_max = Some(1);
        assert!(validate_slice_settings(&invalid)
            .unwrap_err()
            .contains("memory_high"));
    }

    #[cfg(not(target_os = "linux"))]
    #[test]
    fn resource_editors_are_disabled_off_linux() {
        for id in [
            ConfigSettingId::ResourcesEnabled,
            ConfigSettingId::ResourcesPinning,
            ConfigSettingId::ResourcesMemoryHigh,
            ConfigSettingId::ResourcesMemoryMax,
            ConfigSettingId::ResourcesCpuQuota,
            ConfigSettingId::ResourcesTasksMax,
            ConfigSettingId::ResourcesIdleTimeout,
            ConfigSettingId::ResourcesGrace,
        ] {
            assert!(matches!(
                id.spec().editor,
                ConfigSettingEditor::Unsupported(_)
            ));
        }
    }

    #[cfg(not(unix))]
    #[test]
    fn ssh_config_management_is_disabled_and_rejected_off_unix() {
        let id = ConfigSettingId::RemoteManageSshConfig;
        assert!(matches!(
            id.spec().editor,
            ConfigSettingEditor::Unsupported(reason) if reason.contains("Unix")
        ));
        assert!(apply_setting("", id, &ConfigSettingValue::Bool(false))
            .unwrap_err()
            .contains("Unix"));
    }

    #[cfg(unix)]
    #[test]
    fn ssh_config_management_remains_editable_and_consumed_on_unix() {
        let id = ConfigSettingId::RemoteManageSshConfig;
        assert_eq!(id.spec().editor, ConfigSettingEditor::Boolean);
        let updated = apply_setting("", id, &ConfigSettingValue::Bool(false)).unwrap();
        assert!(
            !toml::from_str::<Config>(&updated)
                .unwrap()
                .remote
                .manage_ssh_config
        );
    }

    #[test]
    fn update_channel_reuses_install_restrictions() {
        assert!(validate_update_channel_change("preview", Some("managed install"), false).is_err());
        assert!(validate_update_channel_change("stable", None, true).is_err());
        assert!(validate_update_channel_change("stable", Some("ignored"), false).is_ok());
        assert!(validate_update_channel_change("preview", None, false).is_ok());
    }

    #[test]
    fn component_lists_are_typed_ordered_empty_and_placement_validated() {
        use super::super::UiComponentId as Component;

        for (section, expected) in [
            (UiSectionId::Top, vec![Component::Tabs]),
            (UiSectionId::Bottom, vec![Component::PaneStatus]),
            (
                UiSectionId::Left,
                vec![Component::Workspaces, Component::Attention],
            ),
            (UiSectionId::Right, vec![]),
        ] {
            let id = ConfigSettingId::UiSection(section, UiSectionField::Components);
            assert_eq!(
                id.value(&Config::default()),
                ConfigSettingValue::Components(expected)
            );
            assert!(
                matches!(id.spec().editor, ConfigSettingEditor::ComponentList(value) if value == section)
            );
        }

        assert!(validate_ui_section_components(
            UiSectionId::Left,
            &[
                Component::Explorer,
                Component::Attention,
                Component::Workspaces,
            ]
        )
        .is_ok());
        assert!(validate_ui_section_components(UiSectionId::Left, &[]).is_ok());
        assert!(validate_ui_section_components(
            UiSectionId::Right,
            &[Component::Workspaces, Component::Explorer]
        )
        .is_ok());
        assert_eq!(
            UI_COMPONENTS,
            [
                Component::Tabs,
                Component::PaneStatus,
                Component::Workspaces,
                Component::Attention,
                Component::Explorer,
            ]
        );
        assert!(validate_ui_section_components(
            UiSectionId::Left,
            &[Component::Attention, Component::Attention]
        )
        .unwrap_err()
        .contains("duplicate"));
        assert!(
            validate_ui_section_components(UiSectionId::Top, &[Component::Attention])
                .unwrap_err()
                .contains("cannot be placed")
        );
    }

    #[test]
    fn component_list_mutation_preserves_comments_and_unrelated_values() {
        use super::super::UiComponentId as Component;
        let original = "# keep me\n[ui]\nsidebar_width = 31 # unrelated\n\n[ui.left_sidebar]\n# keep section comment\ncomponents = [\"workspaces\", \"attention\"]\nenabled = true\n";
        let id = ConfigSettingId::UiSection(UiSectionId::Left, UiSectionField::Components);
        let updated = apply_setting(
            original,
            id,
            &ConfigSettingValue::Components(vec![Component::Attention]),
        )
        .unwrap();
        assert!(updated.contains("# keep me"));
        assert!(updated.contains("sidebar_width = 31 # unrelated"));
        assert!(updated.contains("# keep section comment"));
        assert!(updated.contains("enabled = true"));
        assert!(updated.contains("components = [\"attention\"]"));

        let emptied = apply_setting(&updated, id, &ConfigSettingValue::Components(vec![])).unwrap();
        assert!(emptied.contains("components = []"));
        assert!(toml::from_str::<Config>(&emptied)
            .unwrap()
            .ui
            .left_sidebar
            .components
            .is_empty());
    }

    #[test]
    fn optional_unset_color_validation_and_agent_tri_state_are_closed() {
        let set = apply_setting(
            "",
            ConfigSettingId::SoundPath,
            &ConfigSettingValue::OptionalText(Some("tone.mp3".into())),
        )
        .unwrap();
        let unset = apply_setting(
            &set,
            ConfigSettingId::SoundPath,
            &ConfigSettingValue::OptionalText(None),
        )
        .unwrap();
        assert!(toml::from_str::<Config>(&unset)
            .unwrap()
            .ui
            .sound
            .path
            .is_none());

        assert!(apply_setting(
            "",
            ConfigSettingId::UiAccent,
            &ConfigSettingValue::Text("not-a-color".into())
        )
        .is_err());
        assert!(apply_setting(
            "",
            ConfigSettingId::SoundAgent(SoundAgentId::Claude),
            &ConfigSettingValue::Choice("sometimes".into())
        )
        .is_err());
        let updated = apply_setting(
            "",
            ConfigSettingId::SoundAgent(SoundAgentId::Claude),
            &ConfigSettingValue::Choice("off".into()),
        )
        .unwrap();
        assert_eq!(
            toml::from_str::<Config>(&updated)
                .unwrap()
                .ui
                .sound
                .agents
                .claude,
            AgentSoundSetting::Off
        );
    }

    #[test]
    fn onboarding_actions_write_false_or_remove_the_key() {
        let skipped = apply_setting(
            "",
            ConfigSettingId::Onboarding,
            &ConfigSettingValue::Choice("complete".into()),
        )
        .unwrap();
        assert_eq!(skipped, "onboarding = false\n");

        let reset = apply_setting(
            &skipped,
            ConfigSettingId::Onboarding,
            &ConfigSettingValue::Choice("show_next_start".into()),
        )
        .unwrap();
        assert!(!reset.contains("onboarding"));
        assert!(toml::from_str::<Config>(&reset)
            .unwrap()
            .should_show_onboarding());
    }

    #[test]
    fn current_config_model_has_exhaustive_catalog_or_record_ownership() {
        use super::super::model::{
            AdvancedConfig, AttentionComponentConfig, AxisToastConfig, ClipboardToastConfig,
            CommandPaletteConfig, ConfiguredSessionConfig, DiscoveryConfig, ExperimentalConfig,
            ExplorerComponentConfig, IndexedKeysConfig, KeysConfig, RemoteConfig,
            ResourcePolicyConfig, SessionConfig, SessionDiscoveryConfig, TerminalConfig,
            UiComponentsConfig, UiConfig, UiSectionConfig, UpdateConfig, WorkspaceDiscoveryConfig,
            WorkspacesComponentConfig, WorktreesConfig,
        };
        use super::super::sound::AgentSoundOverrides;
        use super::super::{
            CommandKeybindConfig, CustomThemeColors, SoundConfig, ThemeConfig, ToastConfig,
        };

        fn fixed<T: ?Sized>(paths: &mut Vec<&'static str>, path: &'static str, _: &T) {
            paths.push(path);
        }
        fn record<T: ?Sized>(
            records: &mut Vec<(&'static str, &'static str)>,
            path: &'static str,
            owner: &'static str,
            _: &T,
        ) {
            records.push((path, owner));
        }
        macro_rules! fixed_fields {
            ($paths:expr, $value:expr, $ty:ident { $($field:ident => $path:literal),+ $(,)? }) => {{
                let $ty { $($field),+ } = $value;
                $(fixed($paths, $path, $field);)+
            }};
        }
        macro_rules! record_fields {
            ($records:expr, $owner:literal, $value:expr, $ty:ident { $($field:ident => $path:literal),+ $(,)? }) => {{
                let $ty { $($field),+, .. } = $value;
                $(record($records, $path, $owner, $field);)+
            }};
        }

        fn audit_keys(config: &KeysConfig, records: &mut Vec<(&'static str, &'static str)>) {
            macro_rules! canonical_fields {
                ($($field:ident),+ $(,)?) => {
                    let KeysConfig {
                        $($field,)+
                        command_palette,
                        indexed,
                        command,
                        user_fields,
                        command_palette_user_queries,
                    } = config;
                    $(let _ = $field;)+
                    record(records, "keys.command_palette.*", "command palette binding compiler", command_palette);
                    record(records, "keys.indexed", "indexed keybinding editor", indexed);
                    record(records, "keys.command[]", "custom command editor", command);
                    record(records, "keys.<presence>", "keybinding deserializer", user_fields);
                    record(records, "keys.command_palette.<presence>", "keybinding deserializer", command_palette_user_queries);
                };
            }
            canonical_fields!(
                prefix,
                help,
                settings,
                new_workspace,
                new_worktree,
                open_worktree,
                remove_worktree,
                rename_workspace,
                close_workspace,
                workspace_picker,
                goto,
                navigate_workspace_up,
                navigate_workspace_down,
                navigate_pane_left,
                navigate_pane_down,
                navigate_pane_up,
                navigate_pane_right,
                detach,
                reload_config,
                open_notification_target,
                previous_workspace,
                next_workspace,
                previous_agent,
                next_agent,
                focus_agent,
                remote_image_paste,
                new_tab,
                rename_tab,
                previous_tab,
                next_tab,
                switch_tab,
                switch_workspace,
                close_tab,
                rename_pane,
                edit_scrollback,
                copy_mode,
                focus_pane_left,
                focus_pane_down,
                focus_pane_up,
                focus_pane_right,
                swap_pane_left,
                swap_pane_down,
                swap_pane_up,
                swap_pane_right,
                cycle_pane_next,
                cycle_pane_previous,
                last_pane,
                split_vertical,
                split_horizontal,
                close_pane,
                zoom,
                resize_mode,
                toggle_sidebar,
            );
        }

        fn audit_section(
            config: &UiSectionConfig,
            prefix: &'static str,
            catalog_sizing: bool,
            paths: &mut Vec<&'static str>,
            records: &mut Vec<(&'static str, &'static str)>,
        ) {
            let UiSectionConfig {
                enabled,
                components,
                sizing,
                primary_max_percent,
            } = config;
            let (enabled_path, components_path) = match prefix {
                "ui.top_bar" => ("ui.top_bar.enabled", "ui.top_bar.components"),
                "ui.bottom_bar" => ("ui.bottom_bar.enabled", "ui.bottom_bar.components"),
                "ui.left_sidebar" => ("ui.left_sidebar.enabled", "ui.left_sidebar.components"),
                _ => ("ui.right_sidebar.enabled", "ui.right_sidebar.components"),
            };
            fixed(paths, enabled_path, enabled);
            fixed(paths, components_path, components);
            if catalog_sizing {
                let (sizing_path, percent_path) = if prefix == "ui.left_sidebar" {
                    (
                        "ui.left_sidebar.sizing",
                        "ui.left_sidebar.primary_max_percent",
                    )
                } else {
                    (
                        "ui.right_sidebar.sizing",
                        "ui.right_sidebar.primary_max_percent",
                    )
                };
                fixed(paths, sizing_path, sizing);
                fixed(paths, percent_path, primary_max_percent);
            } else {
                let (sizing_path, percent_path) = if prefix == "ui.top_bar" {
                    ("ui.top_bar.<sizing>", "ui.top_bar.<primary_max_percent>")
                } else {
                    (
                        "ui.bottom_bar.<sizing>",
                        "ui.bottom_bar.<primary_max_percent>",
                    )
                };
                record(records, sizing_path, "fixed bar defaults", sizing);
                record(
                    records,
                    percent_path,
                    "fixed bar defaults",
                    primary_max_percent,
                );
            }
        }

        fn audit_ui(
            config: &UiConfig,
            paths: &mut Vec<&'static str>,
            records: &mut Vec<(&'static str, &'static str)>,
        ) {
            let UiConfig {
                preset,
                command_palette,
                top_bar,
                bottom_bar,
                left_sidebar,
                right_sidebar,
                components,
                sidebar_width,
                sidebar_min_width,
                sidebar_max_width,
                sidebar_collapsed_mode,
                mobile_width_threshold,
                mouse_capture,
                host_cursor,
                right_click_passthrough_modifier,
                redraw_on_focus_gained,
                mouse_scroll_lines,
                confirm_close,
                prompt_new_tab_name,
                pane_borders,
                pane_gaps,
                show_agent_labels_on_pane_borders,
                hide_tab_bar_when_single_tab,
                accent,
                toast,
                sound,
                agent_panel_sort,
            } = config;
            record(records, "ui.preset", "preset resolver", preset);
            let CommandPaletteConfig {
                search_order,
                scope_non_default_sessions,
            } = command_palette;
            record(
                records,
                "ui.command_palette.search_order",
                "search order editor",
                search_order,
            );
            fixed(
                paths,
                "ui.command_palette.scope_non_default_sessions",
                scope_non_default_sessions,
            );
            audit_section(top_bar, "ui.top_bar", false, paths, records);
            audit_section(bottom_bar, "ui.bottom_bar", false, paths, records);
            audit_section(left_sidebar, "ui.left_sidebar", true, paths, records);
            audit_section(right_sidebar, "ui.right_sidebar", true, paths, records);
            record(
                records,
                "ui.agent_panel_sort",
                "legacy compatibility",
                agent_panel_sort,
            );
            let UiComponentsConfig {
                workspaces,
                attention,
                explorer,
            } = components;
            fixed_fields!(paths, workspaces, WorkspacesComponentConfig {
                title => "ui.components.workspaces.title",
                density => "ui.components.workspaces.density",
            });
            fixed_fields!(paths, attention, AttentionComponentConfig {
                title => "ui.components.attention.title",
                density => "ui.components.attention.density",
                sort => "ui.components.attention.sort",
            });
            fixed_fields!(paths, explorer, ExplorerComponentConfig {
                title => "ui.components.explorer.title",
            });
            for (path, value) in [
                ("ui.sidebar_width", sidebar_width),
                ("ui.sidebar_min_width", sidebar_min_width),
                ("ui.sidebar_max_width", sidebar_max_width),
                ("ui.mobile_width_threshold", mobile_width_threshold),
            ] {
                fixed(paths, path, value);
            }
            fixed(paths, "ui.sidebar_collapsed_mode", sidebar_collapsed_mode);
            fixed(paths, "ui.mouse_capture", mouse_capture);
            fixed(paths, "ui.host_cursor", host_cursor);
            fixed(
                paths,
                "ui.right_click_passthrough_modifier",
                right_click_passthrough_modifier,
            );
            fixed(paths, "ui.redraw_on_focus_gained", redraw_on_focus_gained);
            fixed(paths, "ui.mouse_scroll_lines", mouse_scroll_lines);
            fixed(paths, "ui.confirm_close", confirm_close);
            fixed(paths, "ui.prompt_new_tab_name", prompt_new_tab_name);
            fixed(paths, "ui.pane_borders", pane_borders);
            fixed(paths, "ui.pane_gaps", pane_gaps);
            fixed(
                paths,
                "ui.show_agent_labels_on_pane_borders",
                show_agent_labels_on_pane_borders,
            );
            fixed(
                paths,
                "ui.hide_tab_bar_when_single_tab",
                hide_tab_bar_when_single_tab,
            );
            fixed(paths, "ui.accent", accent);

            let ToastConfig {
                delivery,
                delay_seconds,
                axis,
                clipboard,
            } = toast;
            fixed(paths, "ui.toast.delivery", delivery);
            fixed(paths, "ui.toast.delay_seconds", delay_seconds);
            fixed_fields!(paths, axis, AxisToastConfig { position => "ui.toast.axis.position" });
            fixed_fields!(paths, clipboard, ClipboardToastConfig {
                enabled => "ui.toast.clipboard.enabled",
                position => "ui.toast.clipboard.position",
            });

            let SoundConfig {
                enabled,
                path,
                done_path,
                request_path,
                agents,
            } = sound;
            fixed(paths, "ui.sound.enabled", enabled);
            fixed(paths, "ui.sound.path", path);
            fixed(paths, "ui.sound.done_path", done_path);
            fixed(paths, "ui.sound.request_path", request_path);
            fixed_fields!(paths, agents, AgentSoundOverrides {
                pi => "ui.sound.agents.pi", claude => "ui.sound.agents.claude",
                codex => "ui.sound.agents.codex", gemini => "ui.sound.agents.gemini",
                cursor => "ui.sound.agents.cursor", devin => "ui.sound.agents.devin",
                agy => "ui.sound.agents.agy", cline => "ui.sound.agents.cline",
                open_code => "ui.sound.agents.open_code",
                github_copilot => "ui.sound.agents.github_copilot",
                kimi => "ui.sound.agents.kimi", kiro => "ui.sound.agents.kiro",
                droid => "ui.sound.agents.droid", amp => "ui.sound.agents.amp",
                grok => "ui.sound.agents.grok", hermes => "ui.sound.agents.hermes",
                kilo => "ui.sound.agents.kilo", qodercli => "ui.sound.agents.qodercli",
            });
        }

        fn audit_connections(records: &mut Vec<(&'static str, &'static str)>) {
            use crate::control_plane::{ConnectionConfig, RemoteTransport};
            fn audit(config: &ConnectionConfig, records: &mut Vec<(&'static str, &'static str)>) {
                match config {
                    ConnectionConfig::Local {
                        default_session,
                        keybindings,
                    } => {
                        record(
                            records,
                            "connections.*.keybindings",
                            "connection record editor",
                            keybindings,
                        );
                        record(
                            records,
                            "connections.*.default_session",
                            "connection record editor",
                            default_session,
                        )
                    }
                    ConnectionConfig::Remote {
                        transport,
                        target,
                        propagate_keybindings,
                        auto_forward_ports,
                        default_session,
                        keybindings,
                    } => {
                        record(
                            records,
                            "connections.*.transport",
                            "connection record editor",
                            transport,
                        );
                        record(
                            records,
                            "connections.*.target",
                            "connection record editor",
                            target,
                        );
                        record(
                            records,
                            "connections.*.propagate_keybindings",
                            "connection record editor",
                            propagate_keybindings,
                        );
                        record(
                            records,
                            "connections.*.auto_forward_ports",
                            "connection record editor",
                            auto_forward_ports,
                        );
                        record(
                            records,
                            "connections.*.default_session",
                            "connection record editor",
                            default_session,
                        );
                        record(
                            records,
                            "connections.*.keybindings",
                            "connection record editor",
                            keybindings,
                        );
                    }
                }
            }
            audit(
                &ConnectionConfig::Local {
                    default_session: None,
                    keybindings: Default::default(),
                },
                records,
            );
            audit(
                &ConnectionConfig::Remote {
                    transport: RemoteTransport::Openssh,
                    target: String::new(),
                    propagate_keybindings: true,
                    auto_forward_ports: Default::default(),
                    default_session: None,
                    keybindings: Default::default(),
                },
                records,
            );
        }

        let config = Config::default();
        let Config {
            onboarding,
            theme,
            terminal,
            session,
            sessions,
            discovery,
            update,
            keys,
            ui,
            worktrees,
            advanced,
            experimental,
            remote,
            resources,
            connections,
        } = &config;
        let mut paths = Vec::new();
        let mut records = Vec::new();
        fixed(&mut paths, "onboarding", onboarding);

        let ThemeConfig {
            name,
            auto_switch,
            dark_name,
            light_name,
            custom,
        } = theme;
        fixed(&mut paths, "theme.name", name);
        fixed(&mut paths, "theme.auto_switch", auto_switch);
        fixed(&mut paths, "theme.dark_name", dark_name);
        fixed(&mut paths, "theme.light_name", light_name);
        let _ = custom;
        fixed_fields!(&mut paths, &CustomThemeColors::default(), CustomThemeColors {
            accent => "theme.custom.accent", panel_bg => "theme.custom.panel_bg",
            surface0 => "theme.custom.surface0", surface1 => "theme.custom.surface1",
            surface_dim => "theme.custom.surface_dim", overlay0 => "theme.custom.overlay0",
            overlay1 => "theme.custom.overlay1", text => "theme.custom.text",
            subtext0 => "theme.custom.subtext0", mauve => "theme.custom.mauve",
            green => "theme.custom.green", yellow => "theme.custom.yellow",
            red => "theme.custom.red", blue => "theme.custom.blue",
            teal => "theme.custom.teal", peach => "theme.custom.peach",
        });
        fixed_fields!(&mut paths, terminal, TerminalConfig {
            default_shell => "terminal.default_shell", shell_mode => "terminal.shell_mode",
            new_cwd => "terminal.new_cwd",
        });
        let SessionConfig {
            restore_on_start,
            resume_agents_on_restore,
        } = session;
        fixed(&mut paths, "session.restore_on_start", restore_on_start);
        fixed(
            &mut paths,
            "session.resume_agents_on_restore",
            resume_agents_on_restore,
        );
        record(
            &mut records,
            "sessions.*",
            "session record editor",
            sessions,
        );
        let configured_session = ConfiguredSessionConfig {
            root: String::new(),
            workspaces: None,
        };
        record_fields!(&mut records, "session record editor", &configured_session, ConfiguredSessionConfig {
            root => "sessions.*.root", workspaces => "sessions.*.workspaces",
        });
        record_fields!(&mut records, "session record editor", &WorkspaceDiscoveryConfig::default(), WorkspaceDiscoveryConfig {
            roots => "sessions.*.workspaces.roots", max_depth => "sessions.*.workspaces.max_depth",
        });
        let DiscoveryConfig {
            sessions: discovered_sessions,
            workspaces: discovered_workspaces,
        } = discovery;
        record_fields!(&mut records, "session roots editor", discovered_sessions, SessionDiscoveryConfig {
            roots => "discovery.sessions.roots", max_depth => "discovery.sessions.max_depth",
        });
        record_fields!(&mut records, "workspace roots editor", discovered_workspaces, WorkspaceDiscoveryConfig {
            roots => "discovery.workspaces.roots", max_depth => "discovery.workspaces.max_depth",
        });
        fixed_fields!(&mut paths, update, UpdateConfig {
            channel => "update.channel", version_check => "update.version_check",
            manifest_check => "update.manifest_check",
        });
        audit_keys(keys, &mut records);
        record_fields!(&mut records, "custom command editor", &CommandKeybindConfig::default(), CommandKeybindConfig {
            key => "keys.command[].key", command => "keys.command[].command",
            action_type => "keys.command[].type", description => "keys.command[].description",
        });
        record_fields!(&mut records, "indexed keybinding editor", &IndexedKeysConfig::default(), IndexedKeysConfig {
            tabs => "keys.indexed.tabs", workspaces => "keys.indexed.workspaces",
            agents => "keys.indexed.agents",
        });
        audit_ui(ui, &mut paths, &mut records);
        fixed_fields!(&mut paths, worktrees, WorktreesConfig { directory => "worktrees.directory" });
        fixed_fields!(&mut paths, advanced, AdvancedConfig { scrollback_limit_bytes => "advanced.scrollback_limit_bytes" });
        fixed_fields!(&mut paths, experimental, ExperimentalConfig {
            allow_nested => "experimental.allow_nested",
            kitty_graphics => "experimental.kitty_graphics",
            pane_history => "experimental.pane_history",
            reveal_hidden_cursor_for_cjk_ime => "experimental.reveal_hidden_cursor_for_cjk_ime",
            cjk_ime_agents => "experimental.cjk_ime_agents",
            cjk_ime_cursor_shape => "experimental.cjk_ime_cursor_shape",
            switch_ascii_input_source_in_prefix => "experimental.switch_ascii_input_source_in_prefix",
        });
        fixed_fields!(&mut paths, remote, RemoteConfig { manage_ssh_config => "remote.manage_ssh_config" });
        fixed_fields!(&mut paths, resources, ResourcePolicyConfig {
            enabled => "resources.enabled", memory_high => "resources.memory_high",
            memory_max => "resources.memory_max", cpu_quota => "resources.cpu_quota",
            tasks_max => "resources.tasks_max", idle_timeout => "resources.idle_timeout",
            grace => "resources.grace", pinning => "resources.pinning",
        });
        record(
            &mut records,
            "connections.*",
            "connection record editor",
            connections,
        );
        audit_connections(&mut records);

        let catalog_paths = CONFIG_SETTING_SPECS
            .iter()
            .map(|spec| spec.path)
            .collect::<HashSet<_>>();
        let classified_paths = paths.iter().copied().collect::<HashSet<_>>();
        assert_eq!(
            paths.len(),
            classified_paths.len(),
            "duplicate fixed-field classification"
        );
        assert_eq!(classified_paths, catalog_paths);
        assert_eq!(
            records,
            [
                ("sessions.*", "session record editor"),
                ("sessions.*.root", "session record editor"),
                ("sessions.*.workspaces", "session record editor"),
                ("sessions.*.workspaces.roots", "session record editor"),
                ("sessions.*.workspaces.max_depth", "session record editor"),
                ("discovery.sessions.roots", "session roots editor"),
                ("discovery.sessions.max_depth", "session roots editor"),
                ("discovery.workspaces.roots", "workspace roots editor"),
                ("discovery.workspaces.max_depth", "workspace roots editor"),
                ("keys.command_palette.*", "command palette binding compiler"),
                ("keys.indexed", "indexed keybinding editor"),
                ("keys.command[]", "custom command editor"),
                ("keys.<presence>", "keybinding deserializer"),
                ("keys.command_palette.<presence>", "keybinding deserializer"),
                ("keys.command[].key", "custom command editor"),
                ("keys.command[].command", "custom command editor"),
                ("keys.command[].type", "custom command editor"),
                ("keys.command[].description", "custom command editor"),
                ("keys.indexed.tabs", "indexed keybinding editor"),
                ("keys.indexed.workspaces", "indexed keybinding editor"),
                ("keys.indexed.agents", "indexed keybinding editor"),
                ("ui.preset", "preset resolver"),
                ("ui.command_palette.search_order", "search order editor"),
                ("ui.top_bar.<sizing>", "fixed bar defaults"),
                ("ui.top_bar.<primary_max_percent>", "fixed bar defaults"),
                ("ui.bottom_bar.<sizing>", "fixed bar defaults"),
                ("ui.bottom_bar.<primary_max_percent>", "fixed bar defaults"),
                ("ui.agent_panel_sort", "legacy compatibility"),
                ("connections.*", "connection record editor"),
                ("connections.*.keybindings", "connection record editor"),
                ("connections.*.default_session", "connection record editor"),
                ("connections.*.transport", "connection record editor"),
                ("connections.*.target", "connection record editor"),
                (
                    "connections.*.propagate_keybindings",
                    "connection record editor"
                ),
                (
                    "connections.*.auto_forward_ports",
                    "connection record editor"
                ),
                ("connections.*.default_session", "connection record editor"),
                ("connections.*.keybindings", "connection record editor"),
            ]
        );
    }
}
