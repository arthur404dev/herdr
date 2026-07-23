use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::{
    fuzzy_matches, AxisChildState, ControlPlaneRequest, ControlPlaneRow, ControlPlaneRowKind,
    ControlPlaneState, ControlPlaneTarget,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AxisSettingCategory {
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

impl AxisSettingCategory {
    pub(crate) const ALL: [Self; 9] = [
        Self::Appearance,
        Self::Workbench,
        Self::InputAndKeybindings,
        Self::Notifications,
        Self::Terminal,
        Self::SessionsAndDiscovery,
        Self::WorktreesAndResources,
        Self::RemoteAndUpdates,
        Self::AdvancedAndExperiments,
    ];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Appearance => "Appearance",
            Self::Workbench => "Workbench",
            Self::InputAndKeybindings => "Input & Keybindings",
            Self::Notifications => "Notifications",
            Self::Terminal => "Terminal",
            Self::SessionsAndDiscovery => "Sessions & Discovery",
            Self::WorktreesAndResources => "Worktrees & Resources",
            Self::RemoteAndUpdates => "Remote & Updates",
            Self::AdvancedAndExperiments => "Advanced & Experiments",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsPage {
    Root,
    Category(AxisSettingCategory),
    Roots(SettingsKey),
    SearchOrder,
    CommandPaletteBindings,
    CommandPaletteBinding,
    Components(crate::config::UiSectionId),
    Setting(crate::config::ConfigSettingId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsKey {
    SessionRoots,
    SessionMaxDepth,
    WorkspaceRoots,
    WorkspaceMaxDepth,
    SearchOrder,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SettingsTarget {
    Category(AxisSettingCategory),
    Leaf(SettingsKey),
    CommandPaletteBindings,
    AddCommandPaletteBinding,
    EditCommandPaletteBinding(String),
    EditCommandPaletteQuery,
    CaptureCommandPaletteBinding(bool),
    RemoveCommandPaletteBinding(usize),
    DisableCommandPaletteBinding,
    ResetCommandPaletteBinding,
    DeleteCommandPaletteBinding,
    ApplyCommandPaletteBinding,
    Config(crate::config::ConfigSettingId),
    Value(
        crate::config::ConfigSettingId,
        crate::config::ConfigSettingValue,
    ),
    Edit(crate::config::ConfigSettingId),
    Unset(crate::config::ConfigSettingId),
    Root(usize),
    Component(usize),
    Add,
    AddComponent(crate::config::UiComponentId),
    MoveUp,
    MoveDown,
    Remove,
    Apply,
    Cancel,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SettingsDraft {
    Roots {
        key: SettingsKey,
        values: Vec<String>,
    },
    SearchOrder(Vec<crate::config::CommandPaletteSearchGroup>),
    Components {
        section: crate::config::UiSectionId,
        values: Vec<crate::config::UiComponentId>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SettingsInputKind {
    AddRoot(SettingsKey),
    EditRoot(SettingsKey, usize),
    MaxDepth(SettingsKey),
    CommandPaletteQuery,
    Config(crate::config::ConfigSettingId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SettingsInput {
    pub kind: SettingsInputKind,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SettingsNavSnapshot {
    pub page: SettingsPage,
    pub query: String,
    pub selected: usize,
    pub scroll: usize,
}

impl ControlPlaneState {
    pub(crate) fn settings_breadcrumb(&self) -> Option<String> {
        let AxisChildState::Settings(page) = self.axis_child? else {
            return None;
        };
        let leaf = match page {
            SettingsPage::Root => None,
            SettingsPage::Category(category) => Some(category.label().to_string()),
            SettingsPage::Roots(SettingsKey::SessionRoots) => {
                Some("Session discovery roots".into())
            }
            SettingsPage::Roots(SettingsKey::WorkspaceRoots) => {
                Some("Workspace priority roots".into())
            }
            SettingsPage::SearchOrder => Some("All search group order".into()),
            SettingsPage::CommandPaletteBindings => Some("Command palette bindings".into()),
            SettingsPage::CommandPaletteBinding => Some("Command palette binding".into()),
            SettingsPage::Components(_) => Some("Component order".into()),
            SettingsPage::Setting(id) => Some(id.spec().label.into()),
            SettingsPage::Roots(_) => None,
        };
        Some(leaf.map_or_else(|| "Settings".into(), |leaf| format!("Settings › {leaf}")))
    }

    pub(crate) fn setting_value(
        &self,
        id: crate::config::ConfigSettingId,
    ) -> (
        Option<&crate::config::ConfigSettingValue>,
        Option<&crate::config::ConfigSettingValue>,
    ) {
        (
            self.current_settings
                .iter()
                .find_map(|(key, value)| (*key == id).then_some(value)),
            self.effective_settings
                .iter()
                .find_map(|(key, value)| (*key == id).then_some(value)),
        )
    }

    pub(crate) fn settings_rows(&self, page: SettingsPage, query: &str) -> Vec<ControlPlaneRow> {
        match page {
            SettingsPage::Root if query.is_empty() => AxisSettingCategory::ALL
                .into_iter()
                .map(|category| {
                    setting_row(
                        SettingsTarget::Category(category),
                        category.label(),
                        "settings category",
                        "open",
                    )
                })
                .collect(),
            SettingsPage::Root => self.settings_leaf_rows(None, query),
            SettingsPage::Category(category) => self.settings_leaf_rows(Some(category), query),
            SettingsPage::Roots(key) => self.root_editor_rows(key),
            SettingsPage::SearchOrder => self.search_order_rows(),
            SettingsPage::CommandPaletteBindings => self.command_palette_binding_rows(),
            SettingsPage::CommandPaletteBinding => self.command_palette_binding_editor_rows(),
            SettingsPage::Components(section) => self.component_rows(section),
            SettingsPage::Setting(id) => self.settings_value_rows(id),
        }
    }

    pub(super) fn settings_leaf_rows(
        &self,
        category: Option<AxisSettingCategory>,
        query: &str,
    ) -> Vec<ControlPlaneRow> {
        let mut rows = Vec::new();
        let session_scope = self.current_session.as_ref().map_or_else(
            || "session · default · current Axis config".to_string(),
            |value| format!("session · {} · current Axis config", value.session),
        );
        let fixed = [
            (
                AxisSettingCategory::SessionsAndDiscovery,
                SettingsKey::SessionRoots,
                "Session discovery roots",
                "discovery.sessions.roots",
                self.settings_host_scope(),
                format!(
                    "current {} · default none · effective {}",
                    self.current_session_roots.len(),
                    self.current_session_roots.len()
                ),
            ),
            (
                AxisSettingCategory::SessionsAndDiscovery,
                SettingsKey::SessionMaxDepth,
                "Session discovery depth",
                "discovery.sessions.max_depth",
                self.settings_host_scope(),
                format!(
                    "current {} · default 1 · effective {}",
                    self.current_session_max_depth, self.current_session_max_depth
                ),
            ),
            (
                AxisSettingCategory::SessionsAndDiscovery,
                SettingsKey::WorkspaceRoots,
                "Workspace priority roots",
                "discovery.workspaces.roots",
                session_scope.clone(),
                format!(
                    "current {} · default . · effective {}",
                    self.current_workspace_roots.len(),
                    self.effective_workspace_roots
                        .as_ref()
                        .map_or(self.current_workspace_roots.len(), Vec::len)
                ),
            ),
            (
                AxisSettingCategory::SessionsAndDiscovery,
                SettingsKey::WorkspaceMaxDepth,
                "Workspace discovery depth",
                "discovery.workspaces.max_depth",
                session_scope,
                format!(
                    "current {} · default {} · effective {}",
                    self.current_workspace_max_depth,
                    crate::workspace_discovery::MAX_DEPTH,
                    self.effective_workspace_max_depth
                        .unwrap_or(self.current_workspace_max_depth)
                ),
            ),
            (
                AxisSettingCategory::Workbench,
                SettingsKey::SearchOrder,
                "All search group order",
                "ui.command_palette.search_order",
                self.settings_host_scope(),
                format!(
                    "current {} · default workspaces first · effective {}",
                    search_order_summary(&self.search_order),
                    search_order_summary(&self.search_order)
                ),
            ),
        ];
        if category.is_none() || category == Some(AxisSettingCategory::InputAndKeybindings) {
            let label = "Command palette bindings";
            let status = format!("{} query bindings", self.command_palette_bindings.len());
            let metadata = format!("{label} keys.command_palette {status}").to_lowercase();
            if let Some(rank) = settings_leaf_match_rank(query, label, &metadata) {
                rows.push((
                    rank,
                    0,
                    setting_row(
                        SettingsTarget::CommandPaletteBindings,
                        label,
                        "keys.command_palette · current Axis config · live",
                        &status,
                    ),
                ));
            }
        }
        let fixed_count = fixed.len() + 1;
        for (index, (item_category, key, label, path, scope, status)) in
            fixed.into_iter().enumerate()
        {
            if category.is_some_and(|wanted| wanted != item_category) {
                continue;
            }
            let metadata = format!("{label} {path} {scope} {status}").to_lowercase();
            if let Some(rank) = settings_leaf_match_rank(query, label, &metadata) {
                rows.push((
                    rank,
                    index,
                    setting_row(
                        SettingsTarget::Leaf(key),
                        label,
                        &format!("{path} · {scope} · immediate"),
                        &status,
                    ),
                ));
            }
        }
        for (index, spec) in crate::config::CONFIG_SETTING_SPECS.iter().enumerate() {
            let item_category = config_category(spec.category);
            if category.is_some_and(|wanted| wanted != item_category) {
                continue;
            }
            let current = self.current_setting_value(spec.id);
            let default = spec.id.value(&crate::config::Config::default());
            let effective = self.effective_setting_value(spec.id);
            let current = spec.display(&current);
            let default = spec.display(&default);
            let effective = spec.display(&effective);
            let scope = self.settings_host_scope();
            let effect = setting_effect(spec.effect);
            let metadata = format!(
                "{} {} {scope} {effect} {current} {default} {effective}",
                spec.label, spec.path
            )
            .to_lowercase();
            if let Some(rank) = settings_leaf_match_rank(query, spec.label, &metadata) {
                let mut row = setting_row(
                    SettingsTarget::Config(spec.id),
                    spec.label,
                    &format!("{} · {scope} · {effect}", spec.path),
                    &format!("current {current} · default {default} · effective {effective}"),
                );
                if matches!(
                    spec.editor,
                    crate::config::ConfigSettingEditor::Unsupported(_)
                ) {
                    row.can_focus = false;
                }
                rows.push((rank, fixed_count + index, row));
            }
        }
        rows.sort_by_key(|(rank, index, _)| (*rank, *index));
        rows.into_iter().map(|(_, _, row)| row).collect()
    }

    fn command_palette_binding_rows(&self) -> Vec<ControlPlaneRow> {
        let defaults = crate::config::Config::default();
        let mut rows = self
            .command_palette_bindings
            .iter()
            .map(|binding| {
                let label = if binding.query.is_empty() {
                    "All"
                } else {
                    &binding.query
                };
                setting_row(
                    SettingsTarget::EditCommandPaletteBinding(binding.query.clone()),
                    label,
                    &crate::config::command_palette_binding_path(&binding.query),
                    &command_palette_binding_status(binding, &defaults),
                )
            })
            .collect::<Vec<_>>();
        rows.push(setting_row(
            SettingsTarget::AddCommandPaletteBinding,
            "+ New command palette binding",
            "exact initial query · one or more chords",
            "create",
        ));
        rows
    }

    fn command_palette_binding_editor_rows(&self) -> Vec<ControlPlaneRow> {
        let Some(draft) = &self.command_palette_binding_draft else {
            return Vec::new();
        };
        let mut rows = vec![setting_row(
            SettingsTarget::EditCommandPaletteQuery,
            &format!(
                "Initial query · {}",
                if draft.query.is_empty() {
                    "All"
                } else {
                    &draft.query
                }
            ),
            "exact initial query · empty opens All",
            "edit",
        )];
        if let Some(binding) = draft.original_query.as_ref().and_then(|query| {
            self.command_palette_bindings
                .iter()
                .find(|binding| &binding.query == query)
        }) {
            rows.push(setting_row(
                SettingsTarget::EditCommandPaletteQuery,
                "Binding state",
                &command_palette_binding_status(binding, &crate::config::Config::default()),
                "edit query",
            ));
        }
        if let super::BindingDraftValue::Bindings(values) = &draft.value {
            rows.extend(values.iter().enumerate().map(|(index, value)| {
                setting_row(
                    SettingsTarget::RemoveCommandPaletteBinding(index),
                    value,
                    "captured binding · enter to remove",
                    "remove",
                )
            }));
        }
        rows.push(setting_row(
            SettingsTarget::CaptureCommandPaletteBinding(true),
            "+ Capture prefix binding",
            "physical chord after the configured prefix",
            "",
        ));
        rows.push(setting_row(
            SettingsTarget::CaptureCommandPaletteBinding(false),
            "+ Capture direct binding",
            "press one physical chord",
            "",
        ));
        rows.push(setting_row(
            SettingsTarget::DisableCommandPaletteBinding,
            "Disable binding",
            "explicit empty value",
            "",
        ));
        if crate::config::Config::default()
            .keys
            .command_palette
            .contains_key(&draft.query)
        {
            rows.push(setting_row(
                SettingsTarget::ResetCommandPaletteBinding,
                "Reset to default",
                "remove this query override",
                "",
            ));
        } else if draft.original_query.is_some() {
            rows.push(setting_row(
                SettingsTarget::DeleteCommandPaletteBinding,
                "Delete binding",
                "remove this query",
                "destructive",
            ));
        }
        rows.push(setting_row(
            SettingsTarget::ApplyCommandPaletteBinding,
            "Apply binding",
            "atomic query update · live keymap reload",
            "",
        ));
        rows.push(setting_row(
            SettingsTarget::Cancel,
            "Cancel changes",
            "discard draft",
            "",
        ));
        rows
    }

    pub(super) fn settings_host_scope(&self) -> String {
        "current Axis config".into()
    }

    fn current_setting_value(
        &self,
        id: crate::config::ConfigSettingId,
    ) -> crate::config::ConfigSettingValue {
        self.setting_value(id)
            .0
            .cloned()
            .unwrap_or_else(|| id.value(&crate::config::Config::default()))
    }

    fn effective_setting_value(
        &self,
        id: crate::config::ConfigSettingId,
    ) -> crate::config::ConfigSettingValue {
        self.effective_settings
            .iter()
            .find_map(|(current_id, value)| (*current_id == id).then(|| value.clone()))
            .unwrap_or_else(|| self.current_setting_value(id))
    }

    pub(crate) fn enter_settings_page(&mut self, page: SettingsPage) {
        if let Some(AxisChildState::Settings(current)) = self.axis_child {
            self.settings_nav.push(SettingsNavSnapshot {
                page: current,
                query: self.query.clone(),
                selected: self.selected,
                scroll: self.scroll,
            });
        }
        self.axis_child = Some(AxisChildState::Settings(page));
        self.query.clear();
        self.selected = 0;
        self.scroll = 0;
        self.settings_item_selected = 0;
    }

    pub(crate) fn restore_settings_parent(&mut self) {
        self.settings_input = None;
        self.settings_input_error = None;
        self.settings_draft = None;
        self.command_palette_binding_draft = None;
        self.command_palette_binding_capture_prefix = None;
        if let Some(parent) = self.settings_nav.pop() {
            self.axis_child = Some(AxisChildState::Settings(parent.page));
            self.query = parent.query;
            self.selected = parent.selected;
            self.scroll = parent.scroll;
            self.clamp();
        } else {
            self.restore_axis_parent();
        }
    }

    pub(crate) fn activate_setting(&mut self, target: SettingsTarget) {
        use crate::config::{ConfigSettingEditor as Editor, ConfigSettingValue as Value};
        match target {
            SettingsTarget::Category(category) => {
                self.enter_settings_page(SettingsPage::Category(category));
            }
            SettingsTarget::Leaf(SettingsKey::SessionRoots) => {
                self.settings_draft = Some(SettingsDraft::Roots {
                    key: SettingsKey::SessionRoots,
                    values: self.current_session_roots.clone(),
                });
                self.enter_settings_page(SettingsPage::Roots(SettingsKey::SessionRoots));
            }
            SettingsTarget::Leaf(SettingsKey::WorkspaceRoots) => {
                self.settings_draft = Some(SettingsDraft::Roots {
                    key: SettingsKey::WorkspaceRoots,
                    values: self.current_workspace_roots.clone(),
                });
                self.enter_settings_page(SettingsPage::Roots(SettingsKey::WorkspaceRoots));
            }
            SettingsTarget::Leaf(SettingsKey::SessionMaxDepth) => {
                self.settings_input = Some(SettingsInput {
                    kind: SettingsInputKind::MaxDepth(SettingsKey::SessionMaxDepth),
                    value: self.current_session_max_depth.to_string(),
                });
            }
            SettingsTarget::Leaf(SettingsKey::WorkspaceMaxDepth) => {
                self.settings_input = Some(SettingsInput {
                    kind: SettingsInputKind::MaxDepth(SettingsKey::WorkspaceMaxDepth),
                    value: self.current_workspace_max_depth.to_string(),
                });
            }
            SettingsTarget::Leaf(SettingsKey::SearchOrder) => {
                self.settings_draft = Some(SettingsDraft::SearchOrder(self.search_order.clone()));
                self.enter_settings_page(SettingsPage::SearchOrder);
            }
            SettingsTarget::CommandPaletteBindings => {
                self.enter_settings_page(SettingsPage::CommandPaletteBindings);
            }
            SettingsTarget::AddCommandPaletteBinding => {
                self.command_palette_binding_draft = Some(super::CommandPaletteBindingDraft {
                    original_query: None,
                    query: String::new(),
                    value: super::BindingDraftValue::Disabled,
                });
                self.enter_settings_page(SettingsPage::CommandPaletteBinding);
                self.settings_input = Some(SettingsInput {
                    kind: SettingsInputKind::CommandPaletteQuery,
                    value: String::new(),
                });
            }
            SettingsTarget::EditCommandPaletteBinding(query) => {
                let Some(binding) = self
                    .command_palette_bindings
                    .iter()
                    .find(|binding| binding.query == query)
                else {
                    return;
                };
                let values = crate::config::binding_config_values(&binding.current);
                self.command_palette_binding_draft = Some(super::CommandPaletteBindingDraft {
                    original_query: Some(query.clone()),
                    query,
                    value: if binding.user_configured {
                        if values.is_empty() {
                            super::BindingDraftValue::Disabled
                        } else {
                            super::BindingDraftValue::Bindings(values)
                        }
                    } else {
                        super::BindingDraftValue::Default
                    },
                });
                self.enter_settings_page(SettingsPage::CommandPaletteBinding);
            }
            SettingsTarget::EditCommandPaletteQuery => {
                if let Some(draft) = &self.command_palette_binding_draft {
                    self.settings_input = Some(SettingsInput {
                        kind: SettingsInputKind::CommandPaletteQuery,
                        value: draft.query.clone(),
                    });
                    self.settings_input_error = None;
                }
            }
            SettingsTarget::CaptureCommandPaletteBinding(prefix) => {
                self.command_palette_binding_capture_prefix = Some(prefix);
                self.settings_input_error = None;
            }
            SettingsTarget::RemoveCommandPaletteBinding(index) => {
                if let Some(draft) = &mut self.command_palette_binding_draft {
                    if let super::BindingDraftValue::Bindings(values) = &mut draft.value {
                        if index < values.len() {
                            values.remove(index);
                        }
                        if values.is_empty() {
                            draft.value = super::BindingDraftValue::Disabled;
                        }
                    }
                }
            }
            SettingsTarget::DisableCommandPaletteBinding => {
                if let Some(draft) = &mut self.command_palette_binding_draft {
                    draft.value = super::BindingDraftValue::Disabled;
                }
            }
            SettingsTarget::ResetCommandPaletteBinding => {
                if let Some(draft) = &mut self.command_palette_binding_draft {
                    draft.value = super::BindingDraftValue::Default;
                }
            }
            SettingsTarget::DeleteCommandPaletteBinding => {
                if let Some(original_query) = self
                    .command_palette_binding_draft
                    .as_ref()
                    .and_then(|draft| draft.original_query.clone())
                {
                    self.request = Some(ControlPlaneRequest::SaveConfigChange(
                        crate::config::ConfigChange::CommandPaletteBinding {
                            original_query: Some(original_query.clone()),
                            query: original_query,
                            value: None,
                        },
                    ));
                }
            }
            SettingsTarget::ApplyCommandPaletteBinding => {
                let Some(draft) = &self.command_palette_binding_draft else {
                    return;
                };
                if let Err(error) = crate::config::validate_command_palette_query(&draft.query) {
                    self.settings_input_error = Some(error);
                    return;
                }
                if self.command_palette_bindings.iter().any(|binding| {
                    binding.query == draft.query
                        && draft.original_query.as_ref() != Some(&binding.query)
                }) {
                    self.settings_input_error = Some(format!(
                        "Command palette query {:?} already exists",
                        draft.query
                    ));
                    return;
                }
                let value = match &draft.value {
                    super::BindingDraftValue::Default => None,
                    super::BindingDraftValue::Disabled => {
                        Some(crate::config::BindingConfig::empty())
                    }
                    super::BindingDraftValue::Bindings(values) => Some(if values.len() == 1 {
                        crate::config::BindingConfig::one(values[0].clone())
                    } else {
                        crate::config::BindingConfig::Many(values.clone())
                    }),
                };
                self.request = Some(ControlPlaneRequest::SaveConfigChange(
                    crate::config::ConfigChange::CommandPaletteBinding {
                        original_query: draft.original_query.clone(),
                        query: draft.query.clone(),
                        value,
                    },
                ));
            }
            SettingsTarget::Config(id) => match id.spec().editor {
                Editor::Boolean => {
                    let Value::Bool(current) = self.current_setting_value(id) else {
                        return;
                    };
                    self.request = Some(ControlPlaneRequest::SaveConfigChange(
                        crate::config::ConfigChange::Setting {
                            id,
                            value: Value::Bool(!current),
                        },
                    ));
                }
                Editor::ComponentList(section) => {
                    let Value::Components(values) = self.current_setting_value(id) else {
                        return;
                    };
                    self.settings_draft = Some(SettingsDraft::Components { section, values });
                    self.enter_settings_page(SettingsPage::Components(section));
                }
                Editor::Integer { .. }
                | Editor::Duration { .. }
                | Editor::ByteSize {
                    optional: false, ..
                }
                | Editor::Text
                | Editor::Path
                | Editor::Color { optional: false } => self.open_config_setting_input(id),
                Editor::Unsupported(_) => {}
                _ => self.enter_settings_page(SettingsPage::Setting(id)),
            },
            SettingsTarget::Value(id, value) => {
                self.request = Some(ControlPlaneRequest::SaveConfigChange(
                    crate::config::ConfigChange::Setting { id, value },
                ));
            }
            SettingsTarget::Edit(id) => self.open_config_setting_input(id),
            SettingsTarget::Unset(id) => {
                let value = match self.current_setting_value(id) {
                    Value::OptionalInteger(_) => Value::OptionalInteger(None),
                    _ => Value::OptionalText(None),
                };
                self.request = Some(ControlPlaneRequest::SaveConfigChange(
                    crate::config::ConfigChange::Setting { id, value },
                ));
            }
            SettingsTarget::Root(index) => {
                self.settings_item_selected = index;
                if let Some(SettingsDraft::Roots { key, values }) = &self.settings_draft {
                    if let Some(value) = values.get(index) {
                        self.settings_input = Some(SettingsInput {
                            kind: SettingsInputKind::EditRoot(*key, index),
                            value: value.clone(),
                        });
                    }
                }
            }
            SettingsTarget::Component(index) => {
                self.settings_item_selected = index;
                self.selected = index;
            }
            SettingsTarget::Add => {
                if let Some(SettingsDraft::Roots { key, .. }) = self.settings_draft {
                    self.settings_input = Some(SettingsInput {
                        kind: SettingsInputKind::AddRoot(key),
                        value: String::new(),
                    });
                }
            }
            SettingsTarget::AddComponent(component) => {
                if let Some(SettingsDraft::Components { section, values }) =
                    &mut self.settings_draft
                {
                    if values.contains(&component) {
                        self.settings_input_error = Some(format!(
                            "{} is already in the section",
                            crate::config::ui_component_label(component)
                        ));
                    } else if !crate::config::ui_component_allowed(*section, component) {
                        self.settings_input_error = Some(format!(
                            "{} cannot be placed in {}",
                            crate::config::ui_component_label(component),
                            crate::config::ui_section_label(*section).to_lowercase()
                        ));
                    } else {
                        values.push(component);
                        self.settings_item_selected = values.len() - 1;
                        self.selected = self.settings_item_selected;
                    }
                }
            }
            SettingsTarget::MoveUp => self.move_settings_draft(-1),
            SettingsTarget::MoveDown => self.move_settings_draft(1),
            SettingsTarget::Remove => {
                let index = self.settings_item_selected;
                let len = match &mut self.settings_draft {
                    Some(SettingsDraft::Roots { values, .. }) if index < values.len() => {
                        values.remove(index);
                        values.len()
                    }
                    Some(SettingsDraft::Components { values, .. }) if index < values.len() => {
                        values.remove(index);
                        values.len()
                    }
                    _ => return,
                };
                self.settings_item_selected = index.min(len.saturating_sub(1));
            }
            SettingsTarget::Apply => {
                self.request = match &self.settings_draft {
                    Some(SettingsDraft::Roots {
                        key: SettingsKey::SessionRoots,
                        values,
                    }) => Some(ControlPlaneRequest::SaveConfigChange(
                        crate::config::ConfigChange::DiscoverySessionRoots(values.clone()),
                    )),
                    Some(SettingsDraft::Roots {
                        key: SettingsKey::WorkspaceRoots,
                        values,
                    }) => Some(ControlPlaneRequest::SaveConfigChange(
                        crate::config::ConfigChange::DiscoveryWorkspaceRoots(values.clone()),
                    )),
                    Some(SettingsDraft::SearchOrder(groups)) => {
                        Some(ControlPlaneRequest::SaveConfigChange(
                            crate::config::ConfigChange::CommandPaletteSearchOrder(groups.clone()),
                        ))
                    }
                    Some(SettingsDraft::Components { section, values }) => {
                        if let Err(error) =
                            crate::config::validate_ui_section_components(*section, values)
                        {
                            self.settings_input_error = Some(error);
                            return;
                        }
                        Some(ControlPlaneRequest::SaveConfigChange(
                            crate::config::ConfigChange::Setting {
                                id: crate::config::ConfigSettingId::UiSection(
                                    *section,
                                    crate::config::UiSectionField::Components,
                                ),
                                value: Value::Components(values.clone()),
                            },
                        ))
                    }
                    _ => None,
                };
            }
            SettingsTarget::Cancel => self.restore_settings_parent(),
        }
    }

    fn open_config_setting_input(&mut self, id: crate::config::ConfigSettingId) {
        use crate::config::ConfigSettingValue as Value;
        let current = self.current_setting_value(id);
        let value = match (&id.spec().editor, current) {
            (crate::config::ConfigSettingEditor::Duration { .. }, Value::Integer(value))
            | (
                crate::config::ConfigSettingEditor::ByteSize {
                    optional: false, ..
                },
                Value::Integer(value),
            ) => id.spec().display(&Value::Integer(value)),
            (
                crate::config::ConfigSettingEditor::ByteSize { optional: true, .. },
                Value::OptionalInteger(Some(value)),
            ) => id.spec().display(&Value::OptionalInteger(Some(value))),
            (_, Value::Integer(value)) => value.to_string(),
            (_, Value::OptionalInteger(value)) => {
                value.map_or_else(String::new, |value| value.to_string())
            }
            (crate::config::ConfigSettingEditor::NewCwd, Value::Text(value))
                if ["follow", "home", "current"].contains(&value.as_str()) =>
            {
                String::new()
            }
            (_, Value::Text(value) | Value::Choice(value)) => value,
            (_, Value::OptionalText(value)) => value.unwrap_or_default(),
            (_, Value::Bool(_) | Value::List(_) | Value::Components(_)) => return,
        };
        if matches!(
            id.spec().editor,
            crate::config::ConfigSettingEditor::Color { .. }
        ) {
            self.axis_original_palette = self.current_palette.clone();
            self.axis_original_theme = self.current_theme.clone();
        }
        self.settings_input = Some(SettingsInput {
            kind: SettingsInputKind::Config(id),
            value,
        });
    }

    pub(crate) fn submit_settings_input(&mut self) {
        let Some(input) = self.settings_input.clone() else {
            return;
        };
        let value = input.value.trim();
        match input.kind {
            SettingsInputKind::CommandPaletteQuery => {
                if let Err(error) = crate::config::validate_command_palette_query(&input.value) {
                    self.settings_input_error = Some(error);
                    return;
                }
                if self.command_palette_bindings.iter().any(|binding| {
                    binding.query == input.value
                        && self
                            .command_palette_binding_draft
                            .as_ref()
                            .and_then(|draft| draft.original_query.as_ref())
                            != Some(&binding.query)
                }) {
                    self.settings_input_error = Some(format!(
                        "Command palette query {:?} already exists",
                        input.value
                    ));
                    return;
                }
                if let Some(draft) = &mut self.command_palette_binding_draft {
                    draft.query = input.value;
                }
                self.settings_input = None;
                self.settings_input_error = None;
            }
            SettingsInputKind::AddRoot(key) | SettingsInputKind::EditRoot(key, _) => {
                if value.is_empty() {
                    self.settings_input_error = Some("discovery root cannot be empty".into());
                    return;
                }
                if let Err(error) = self.resolve_root(key, value) {
                    self.settings_input_error = Some(error);
                    return;
                }
                let Some(SettingsDraft::Roots { values, .. }) = &mut self.settings_draft else {
                    return;
                };
                match input.kind {
                    SettingsInputKind::AddRoot(_) => {
                        if values.len() >= crate::workspace_discovery::MAX_ROOTS {
                            self.settings_input_error = Some(format!(
                                "at most {} discovery roots are allowed",
                                crate::workspace_discovery::MAX_ROOTS
                            ));
                            return;
                        }
                        values.push(value.into());
                    }
                    SettingsInputKind::EditRoot(_, index) => {
                        if let Some(root) = values.get_mut(index) {
                            *root = value.into();
                        }
                    }
                    _ => unreachable!(),
                }
                self.settings_input = None;
                self.settings_input_error = None;
            }
            SettingsInputKind::Config(id) => {
                use crate::config::{ConfigSettingEditor as Editor, ConfigSettingValue as Value};
                let spec = id.spec();
                let parsed = match spec.editor {
                    Editor::Integer { min, max } | Editor::OptionalInteger { min, max } => {
                        let Ok(number) = value.parse::<u64>() else {
                            self.settings_input_error =
                                Some(format!("{} must be an integer", spec.label));
                            return;
                        };
                        if !(min..=max).contains(&number) {
                            self.settings_input_error =
                                Some(format!("{} must be between {min} and {max}", spec.label));
                            return;
                        }
                        if matches!(spec.editor, Editor::OptionalInteger { .. }) {
                            Value::OptionalInteger(Some(number))
                        } else {
                            Value::Integer(number)
                        }
                    }
                    Editor::Duration { min, max } => {
                        let Ok(number) = crate::config::parse_duration(value) else {
                            self.settings_input_error = Some(format!(
                                "{} must be a duration such as 30s, 5m, 2h, or 1d",
                                spec.label
                            ));
                            return;
                        };
                        if !(min..=max).contains(&number) {
                            self.settings_input_error =
                                Some(format!("{} must be between {min}s and {max}s", spec.label));
                            return;
                        }
                        Value::Integer(number)
                    }
                    Editor::ByteSize { optional, min, max } => {
                        if value.is_empty() && optional {
                            Value::OptionalInteger(None)
                        } else {
                            let Ok(number) = crate::config::parse_byte_size(value) else {
                                self.settings_input_error = Some(format!(
                                    "{} must be a byte size such as 512 MiB or 2 GB",
                                    spec.label
                                ));
                                return;
                            };
                            if !(min..=max).contains(&number) {
                                self.settings_input_error = Some(format!(
                                    "{} must be between {min} and {max} bytes",
                                    spec.label
                                ));
                                return;
                            }
                            if optional {
                                Value::OptionalInteger(Some(number))
                            } else {
                                Value::Integer(number)
                            }
                        }
                    }
                    Editor::Text => Value::Text(value.into()),
                    Editor::Path | Editor::NewCwd => {
                        if value.is_empty() {
                            self.settings_input_error =
                                Some(format!("{} cannot be empty", spec.label));
                            return;
                        }
                        Value::Text(value.into())
                    }
                    Editor::OptionalPath => {
                        Value::OptionalText((!value.is_empty()).then(|| value.into()))
                    }
                    Editor::Color { optional } => {
                        if value.is_empty() && optional {
                            Value::OptionalText(None)
                        } else if !crate::config::valid_color(value) {
                            self.settings_input_error =
                                Some(format!("{} is not a valid color", spec.label));
                            return;
                        } else if optional {
                            Value::OptionalText(Some(value.into()))
                        } else {
                            Value::Text(value.into())
                        }
                    }
                    _ => return,
                };
                self.settings_input_error = None;
                self.request = Some(ControlPlaneRequest::SaveConfigChange(
                    crate::config::ConfigChange::Setting { id, value: parsed },
                ));
            }
            SettingsInputKind::MaxDepth(key) => {
                let Ok(depth) = value.parse::<usize>() else {
                    self.settings_input_error = Some("max depth must be an integer".into());
                    return;
                };
                let minimum = if key == SettingsKey::WorkspaceMaxDepth {
                    0
                } else {
                    1
                };
                if !(minimum..=crate::workspace_discovery::MAX_DEPTH).contains(&depth) {
                    self.settings_input_error = Some(format!(
                        "max depth must be between {minimum} and {}",
                        crate::workspace_discovery::MAX_DEPTH
                    ));
                    return;
                }
                self.settings_input_error = None;
                self.request = Some(ControlPlaneRequest::SaveConfigChange(match key {
                    SettingsKey::SessionMaxDepth => {
                        crate::config::ConfigChange::DiscoverySessionMaxDepth(depth)
                    }
                    SettingsKey::WorkspaceMaxDepth => {
                        crate::config::ConfigChange::DiscoveryWorkspaceMaxDepth(depth)
                    }
                    _ => return,
                }));
            }
        }
    }

    pub(crate) fn preview_settings_input(&mut self) {
        let Some(SettingsInput {
            kind: SettingsInputKind::Config(id),
            value,
        }) = &self.settings_input
        else {
            return;
        };
        if matches!(
            id.spec().editor,
            crate::config::ConfigSettingEditor::Color { .. }
        ) && !value.is_empty()
            && crate::config::valid_color(value)
        {
            self.request = Some(ControlPlaneRequest::PreviewColor(*id, value.clone()));
        }
    }

    pub(crate) fn cancel_settings_input(&mut self) {
        if matches!(self.settings_input.as_ref().map(|input| input.kind), Some(SettingsInputKind::Config(id)) if matches!(id.spec().editor, crate::config::ConfigSettingEditor::Color { .. }))
        {
            if let (Some(theme), Some(palette)) = (
                self.axis_original_theme.clone(),
                self.axis_original_palette.clone(),
            ) {
                self.request = Some(ControlPlaneRequest::RestoreThemePreview { theme, palette });
            }
        }
        self.settings_input = None;
        self.settings_input_error = None;
        self.axis_original_theme = None;
        self.axis_original_palette = None;
        self.error = None;
    }

    fn resolve_root(&self, key: SettingsKey, raw: &str) -> Result<std::path::PathBuf, String> {
        let path = match key {
            SettingsKey::SessionRoots => crate::session::resolve_root(raw)?,
            SettingsKey::WorkspaceRoots => {
                let path = if raw.starts_with('~') || std::path::Path::new(raw).is_absolute() {
                    crate::worktree::expand_tilde_absolute_path(raw)
                } else {
                    std::path::Path::new(&self.session_root).join(raw)
                };
                let path = std::fs::canonicalize(&path)
                    .map_err(|error| format!("cannot resolve {raw:?}: {error}"))?;
                let base = std::fs::canonicalize(&self.session_root)
                    .map_err(|error| format!("cannot resolve session root: {error}"))?;
                if !path.starts_with(base) {
                    return Err("workspace discovery root must be inside the session root".into());
                }
                path
            }
            _ => return Err("not a root setting".into()),
        };
        path.is_dir()
            .then_some(path)
            .ok_or_else(|| format!("{raw:?} is not a directory"))
    }

    pub(crate) fn move_settings_draft(&mut self, delta: isize) {
        let index = self.settings_item_selected;
        let new_index = match &mut self.settings_draft {
            Some(SettingsDraft::Roots { values, .. }) => move_draft_item(values, index, delta),
            Some(SettingsDraft::SearchOrder(values)) => move_draft_item(values, index, delta),
            Some(SettingsDraft::Components { values, .. }) => move_draft_item(values, index, delta),
            None => None,
        };
        if let Some(index) = new_index {
            self.settings_item_selected = index;
            self.selected = index;
        }
    }

    fn settings_value_rows(&self, id: crate::config::ConfigSettingId) -> Vec<ControlPlaneRow> {
        use crate::config::{ConfigSettingEditor as Editor, ConfigSettingValue as Value};
        let spec = id.spec();
        let current = self.current_setting_value(id);
        let mut rows = Vec::new();
        match spec.editor {
            Editor::Boolean => {
                for (label, value) in [("On", true), ("Off", false)] {
                    rows.push(setting_row(
                        SettingsTarget::Value(id, Value::Bool(value)),
                        label,
                        spec.path,
                        if current == Value::Bool(value) {
                            "current"
                        } else {
                            ""
                        },
                    ));
                }
            }
            Editor::Choice(choices) => rows.extend(choices.iter().map(|choice| {
                setting_row(
                    SettingsTarget::Value(id, Value::Choice((*choice).into())),
                    choice,
                    spec.path,
                    if current == Value::Choice((*choice).into()) {
                        "current"
                    } else {
                        ""
                    },
                )
            })),
            Editor::OptionalTheme => {
                rows.push(setting_row(
                    SettingsTarget::Unset(id),
                    "Unset (use default)",
                    spec.path,
                    if current == Value::OptionalText(None) {
                        "current"
                    } else {
                        ""
                    },
                ));
                rows.extend(crate::app::state::THEME_NAMES.iter().map(|name| {
                    setting_row(
                        SettingsTarget::Value(id, Value::OptionalText(Some((*name).into()))),
                        name,
                        spec.path,
                        if current == Value::OptionalText(Some((*name).into())) {
                            "current"
                        } else {
                            ""
                        },
                    )
                }));
            }
            Editor::OptionalPath | Editor::Color { optional: true } => {
                rows.push(setting_row(
                    SettingsTarget::Edit(id),
                    "Edit value…",
                    spec.path,
                    "",
                ));
                rows.push(setting_row(
                    SettingsTarget::Unset(id),
                    "Unset (use default)",
                    spec.path,
                    if current == Value::OptionalText(None) {
                        "current"
                    } else {
                        ""
                    },
                ));
            }
            Editor::OptionalInteger { .. } | Editor::ByteSize { optional: true, .. } => {
                rows.push(setting_row(
                    SettingsTarget::Edit(id),
                    "Edit value…",
                    spec.path,
                    "",
                ));
                rows.push(setting_row(
                    SettingsTarget::Unset(id),
                    "Unset (use default)",
                    spec.path,
                    if current == Value::OptionalInteger(None) {
                        "current"
                    } else {
                        ""
                    },
                ));
            }
            Editor::NewCwd => {
                for choice in ["follow", "home", "current"] {
                    rows.push(setting_row(
                        SettingsTarget::Value(id, Value::Text(choice.into())),
                        choice,
                        spec.path,
                        if current == Value::Text(choice.into()) {
                            "current"
                        } else {
                            ""
                        },
                    ));
                }
                rows.push(setting_row(SettingsTarget::Edit(id), "Custom path…", spec.path,
                    if matches!(&current, Value::Text(value) if !["follow", "home", "current"].contains(&value.as_str())) { "current" } else { "" }));
            }
            Editor::KnownAgentList => {
                let selected = match &current {
                    Value::List(values) => values.clone(),
                    _ => Vec::new(),
                };
                for agent in crate::config::CJK_IME_AGENTS {
                    let mut next = selected.clone();
                    if let Some(index) = next.iter().position(|value| value == agent) {
                        next.remove(index);
                    } else {
                        next.push((*agent).into());
                    }
                    rows.push(setting_row(
                        SettingsTarget::Value(id, Value::List(next)),
                        agent,
                        spec.path,
                        if selected.iter().any(|value| value == agent) {
                            "selected"
                        } else {
                            ""
                        },
                    ));
                }
            }
            Editor::ComponentList(section) => rows.push(setting_row(
                SettingsTarget::Config(id),
                "Edit component order…",
                spec.path,
                &format!(
                    "{} · {}",
                    crate::config::ui_section_label(section),
                    current.display()
                ),
            )),
            Editor::Unsupported(reason) => {
                let mut row = setting_row(
                    SettingsTarget::Config(id),
                    spec.label,
                    reason,
                    &current.display(),
                );
                row.can_focus = false;
                rows.push(row);
            }
            Editor::Theme
            | Editor::Integer { .. }
            | Editor::Duration { .. }
            | Editor::ByteSize {
                optional: false, ..
            }
            | Editor::Text
            | Editor::Path
            | Editor::Color { optional: false } => {
                rows.push(setting_row(
                    SettingsTarget::Edit(id),
                    "Edit value…",
                    spec.path,
                    &format!("current {}", current.display()),
                ));
            }
        }
        rows
    }

    fn root_editor_rows(&self, key: SettingsKey) -> Vec<ControlPlaneRow> {
        let Some(SettingsDraft::Roots {
            key: draft_key,
            values,
        }) = &self.settings_draft
        else {
            return Vec::new();
        };
        if *draft_key != key {
            return vec![settings_error_row(
                "settings draft does not match this roots page",
            )];
        }
        let mut rows = values
            .iter()
            .enumerate()
            .map(|(index, value)| {
                setting_row(
                    SettingsTarget::Root(index),
                    value,
                    "staged discovery root",
                    &format!("priority {}", index + 1),
                )
            })
            .collect::<Vec<_>>();
        for (target, label) in [
            (SettingsTarget::Add, "+ Add root"),
            (SettingsTarget::MoveUp, "↑ Move selected root"),
            (SettingsTarget::MoveDown, "↓ Move selected root"),
            (SettingsTarget::Remove, "Remove selected root"),
            (SettingsTarget::Apply, "Apply staged roots"),
            (SettingsTarget::Cancel, "Cancel changes"),
        ] {
            rows.push(setting_row(target, label, "workspace priority order", ""));
        }
        rows
    }

    fn search_order_rows(&self) -> Vec<ControlPlaneRow> {
        let Some(SettingsDraft::SearchOrder(groups)) = &self.settings_draft else {
            return Vec::new();
        };
        let mut rows = groups
            .iter()
            .enumerate()
            .map(|(index, group)| {
                setting_row(
                    SettingsTarget::Root(index),
                    search_group_label(*group),
                    "All search group priority",
                    &format!("priority {}", index + 1),
                )
            })
            .collect::<Vec<_>>();
        let valid = groups.len() == crate::config::CommandPaletteSearchGroup::ALL.len()
            && crate::config::CommandPaletteSearchGroup::ALL
                .iter()
                .all(|group| {
                    groups
                        .iter()
                        .filter(|candidate| *candidate == group)
                        .count()
                        == 1
                });
        for (target, label) in [
            (SettingsTarget::MoveUp, "↑ Move selected group"),
            (SettingsTarget::MoveDown, "↓ Move selected group"),
            (SettingsTarget::Apply, "Apply search order"),
            (SettingsTarget::Cancel, "Cancel changes"),
        ] {
            let is_apply = target == SettingsTarget::Apply;
            let mut row = setting_row(
                target,
                label,
                if valid {
                    "every group appears exactly once"
                } else {
                    "invalid: every search group must appear exactly once"
                },
                "",
            );
            if !valid && is_apply {
                row.can_focus = false;
            }
            rows.push(row);
        }
        rows
    }

    fn component_rows(&self, section: crate::config::UiSectionId) -> Vec<ControlPlaneRow> {
        let Some(SettingsDraft::Components {
            section: draft_section,
            values,
        }) = &self.settings_draft
        else {
            return Vec::new();
        };
        if *draft_section != section {
            return vec![settings_error_row(
                "settings draft does not match this component page",
            )];
        }
        let order = component_order_summary(values);
        let mut rows = values
            .iter()
            .enumerate()
            .map(|(index, component)| {
                setting_row(
                    SettingsTarget::Component(index),
                    crate::config::ui_component_label(*component),
                    &format!("result: {order}"),
                    &format!("position {}", index + 1),
                )
            })
            .collect::<Vec<_>>();
        for component in crate::config::UI_COMPONENTS {
            let duplicate = values.contains(&component);
            let allowed = crate::config::ui_component_allowed(section, component);
            let mut row = setting_row(
                SettingsTarget::AddComponent(component),
                &format!("+ Add {}", crate::config::ui_component_label(component)),
                if allowed {
                    "built-in component"
                } else {
                    "not available in this section"
                },
                if duplicate { "already added" } else { "" },
            );
            row.can_focus = allowed && !duplicate;
            rows.push(row);
        }
        for (target, label) in [
            (SettingsTarget::MoveUp, "↑ Move selected component"),
            (SettingsTarget::MoveDown, "↓ Move selected component"),
            (SettingsTarget::Remove, "Remove selected component"),
            (SettingsTarget::Apply, "Apply component order"),
            (SettingsTarget::Cancel, "Cancel changes"),
        ] {
            rows.push(setting_row(target, label, "staged section layout", &order));
        }
        rows
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KeyHandling {
    Handled,
    Unhandled,
}

pub(super) fn handle_settings_key(state: &mut ControlPlaneState, key: KeyEvent) -> KeyHandling {
    if let Some(prefix) = state.command_palette_binding_capture_prefix {
        if key.code == KeyCode::Esc {
            state.command_palette_binding_capture_prefix = None;
            state.settings_input_error = None;
            return KeyHandling::Handled;
        }
        let mut value = crate::config::format_key_combo((key.code, key.modifiers));
        if prefix {
            value = format!("prefix+{value}");
        }
        match crate::config::validate_action_binding(&value) {
            Ok(()) => {
                if let Some(draft) = &mut state.command_palette_binding_draft {
                    match &mut draft.value {
                        super::BindingDraftValue::Bindings(values) if !values.contains(&value) => {
                            values.push(value)
                        }
                        super::BindingDraftValue::Bindings(_) => {}
                        current => *current = super::BindingDraftValue::Bindings(vec![value]),
                    }
                }
                state.command_palette_binding_capture_prefix = None;
                state.settings_input_error = None;
            }
            Err(error) => state.settings_input_error = Some(error),
        }
        return KeyHandling::Handled;
    }
    if state.show_help || state.error.is_some() {
        return KeyHandling::Unhandled;
    }
    if state.settings_input.is_some() {
        match key.code {
            KeyCode::Esc => state.cancel_settings_input(),
            KeyCode::Enter => state.submit_settings_input(),
            KeyCode::Backspace => {
                if let Some(input) = &mut state.settings_input {
                    input.value.pop();
                }
                state.preview_settings_input();
            }
            KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                if let Some(input) = &mut state.settings_input {
                    input.value.push(c);
                }
                state.preview_settings_input();
            }
            _ => {}
        }
        return KeyHandling::Handled;
    }
    if !matches!(state.axis_child, Some(AxisChildState::Settings(_))) {
        return KeyHandling::Unhandled;
    }
    match key.code {
        KeyCode::Esc => state.restore_settings_parent(),
        KeyCode::Char('?') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            state.show_help = true
        }
        KeyCode::Up if key.modifiers.contains(KeyModifiers::CONTROL) => {
            state.move_settings_draft(-1)
        }
        KeyCode::Down if key.modifiers.contains(KeyModifiers::CONTROL) => {
            state.move_settings_draft(1)
        }
        KeyCode::Delete
            if matches!(
                state.axis_child,
                Some(AxisChildState::Settings(
                    SettingsPage::Roots(_) | SettingsPage::Components(_)
                ))
            ) =>
        {
            state.activate_setting(SettingsTarget::Remove)
        }
        KeyCode::Up => state.move_selection(-1),
        KeyCode::Down => state.move_selection(1),
        KeyCode::Enter => state.activate(),
        KeyCode::Backspace => {
            state.query.pop();
            state.clamp_axis_selection();
        }
        KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
            state.query.push(c);
            state.clamp_axis_selection();
        }
        _ => {}
    }
    KeyHandling::Handled
}

fn config_category(category: crate::config::ConfigSettingCategory) -> AxisSettingCategory {
    use crate::config::ConfigSettingCategory as Category;
    match category {
        Category::Appearance => AxisSettingCategory::Appearance,
        Category::Workbench => AxisSettingCategory::Workbench,
        Category::InputAndKeybindings => AxisSettingCategory::InputAndKeybindings,
        Category::Notifications => AxisSettingCategory::Notifications,
        Category::Terminal => AxisSettingCategory::Terminal,
        Category::SessionsAndDiscovery => AxisSettingCategory::SessionsAndDiscovery,
        Category::WorktreesAndResources => AxisSettingCategory::WorktreesAndResources,
        Category::RemoteAndUpdates => AxisSettingCategory::RemoteAndUpdates,
        Category::AdvancedAndExperiments => AxisSettingCategory::AdvancedAndExperiments,
    }
}

fn command_palette_binding_status(
    binding: &super::CommandPaletteBinding,
    defaults: &crate::config::Config,
) -> String {
    let conflict = (binding.current != binding.effective).then_some(" · conflict disabled");
    format!(
        "current {} · default {} · effective {} · {}{}",
        binding_label(&binding.current),
        defaults
            .keys
            .command_palette
            .get(&binding.query)
            .map_or_else(|| "none".into(), binding_label),
        binding_label(&binding.effective),
        if binding.user_configured {
            "custom"
        } else {
            "default"
        },
        conflict.unwrap_or_default(),
    )
}

fn binding_label(value: &crate::config::BindingConfig) -> String {
    let values = crate::config::binding_config_values(value)
        .into_iter()
        .filter(|value| !value.trim().is_empty())
        .collect::<Vec<_>>();
    if values.is_empty() {
        "disabled".into()
    } else {
        values.join(", ")
    }
}

fn setting_effect(effect: crate::config::ConfigSettingEffect) -> &'static str {
    use crate::config::ConfigSettingEffect as Effect;
    match effect {
        Effect::Immediate => "live",
        Effect::ClientReload => "client reload",
        Effect::NewPanes => "new panes",
        Effect::NewWorkspaces => "new workspaces",
        Effect::NextStart => "next start",
        Effect::Reconnect => "reconnect",
        Effect::LiveExperimental => "live · experimental",
    }
}

fn move_draft_item<T>(values: &mut [T], index: usize, delta: isize) -> Option<usize> {
    if index >= values.len() {
        return None;
    }
    let next = index.saturating_add_signed(delta).min(values.len() - 1);
    values.swap(index, next);
    Some(next)
}

fn setting_row(
    target: SettingsTarget,
    label: &str,
    subtitle: &str,
    status: &str,
) -> ControlPlaneRow {
    ControlPlaneRow {
        kind: ControlPlaneRowKind::Axis,
        target: ControlPlaneTarget::Setting(target),
        label: label.into(),
        subtitle: subtitle.into(),
        status: status.into(),
        current: false,
        can_focus: true,
        can_stop: false,
    }
}

fn settings_error_row(message: &str) -> ControlPlaneRow {
    let mut row = setting_row(
        SettingsTarget::Cancel,
        "Settings unavailable",
        message,
        "error",
    );
    row.can_focus = false;
    row
}

fn search_group_label(group: crate::config::CommandPaletteSearchGroup) -> &'static str {
    match group {
        crate::config::CommandPaletteSearchGroup::Workspaces => "Workspaces",
        crate::config::CommandPaletteSearchGroup::LiveActivity => "Live Activity",
        crate::config::CommandPaletteSearchGroup::Sessions => "Sessions",
        crate::config::CommandPaletteSearchGroup::Connections => "Connections",
        crate::config::CommandPaletteSearchGroup::Commands => "Commands",
        crate::config::CommandPaletteSearchGroup::Axis => "Axis",
    }
}

fn component_order_summary(components: &[crate::config::UiComponentId]) -> String {
    if components.is_empty() {
        return "empty".into();
    }
    components
        .iter()
        .map(|component| crate::config::ui_component_label(*component))
        .collect::<Vec<_>>()
        .join(" › ")
}

fn search_order_summary(groups: &[crate::config::CommandPaletteSearchGroup]) -> String {
    groups
        .iter()
        .map(|group| search_group_label(*group))
        .collect::<Vec<_>>()
        .join(" › ")
}

fn settings_leaf_match_rank(query: &str, label: &str, metadata: &str) -> Option<u8> {
    if !fuzzy_matches(query, metadata) {
        return None;
    }
    if query.is_empty() {
        return Some(0);
    }
    let query_words = query.split_whitespace().collect::<Vec<_>>();
    if query_words.is_empty() {
        return Some(3);
    }
    let query = query_words.join(" ");
    let label = label.to_lowercase();
    let label = label.split_whitespace().collect::<Vec<_>>().join(" ");
    let label_words = label.split_whitespace().collect::<Vec<_>>();
    if label == query {
        Some(0)
    } else if label.starts_with(&query)
        || label_words.windows(query_words.len()).any(|words| {
            words
                .iter()
                .zip(&query_words)
                .all(|(word, query)| word.starts_with(query))
        })
    {
        Some(1)
    } else if label_words
        .iter()
        .any(|word| query_words.iter().any(|query| word.starts_with(query)))
    {
        Some(2)
    } else {
        Some(3)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_breadcrumb_tracks_nested_pages() {
        let mut state = ControlPlaneState {
            axis_child: Some(AxisChildState::Settings(SettingsPage::Root)),
            ..ControlPlaneState::default()
        };
        assert_eq!(state.settings_breadcrumb().as_deref(), Some("Settings"));
        state.axis_child = Some(AxisChildState::Settings(SettingsPage::Category(
            AxisSettingCategory::Terminal,
        )));
        assert_eq!(
            state.settings_breadcrumb().as_deref(),
            Some("Settings › Terminal")
        );
        state.axis_child = Some(AxisChildState::Settings(SettingsPage::SearchOrder));
        assert_eq!(
            state.settings_breadcrumb().as_deref(),
            Some("Settings › All search group order")
        );
        state.axis_child = Some(AxisChildState::Settings(SettingsPage::Components(
            crate::config::UiSectionId::Left,
        )));
        assert_eq!(
            state.settings_breadcrumb().as_deref(),
            Some("Settings › Component order")
        );
        state.axis_child = Some(AxisChildState::Settings(SettingsPage::Setting(
            crate::config::ConfigSettingId::ThemeName,
        )));
        assert_eq!(
            state.settings_breadcrumb().as_deref(),
            Some("Settings › Theme")
        );
    }

    #[test]
    fn current_and_effective_values_are_distinct() {
        let mut state = ControlPlaneState::default();
        let id = crate::config::ConfigSettingId::ThemeName;
        state
            .current_settings
            .push((id, crate::config::ConfigSettingValue::Text("local".into())));
        state.effective_settings.push((
            id,
            crate::config::ConfigSettingValue::Text("effective".into()),
        ));
        let (current, effective) = state.setting_value(id);
        assert_ne!(current, effective);
    }

    #[test]
    fn settings_root_lists_categories_only() {
        let state = ControlPlaneState {
            axis_child: Some(AxisChildState::Settings(SettingsPage::Root)),
            ..Default::default()
        };
        let rows = state.settings_rows(SettingsPage::Root, "");
        assert_eq!(rows.len(), AxisSettingCategory::ALL.len());
        assert!(rows.iter().all(|row| matches!(
            row.target,
            ControlPlaneTarget::Setting(SettingsTarget::Category(_))
        )));
    }

    #[test]
    fn settings_category_is_truthfully_scoped() {
        let state = ControlPlaneState::default();
        let rows = state.settings_rows(
            SettingsPage::Category(AxisSettingCategory::SessionsAndDiscovery),
            "",
        );
        assert!(rows
            .iter()
            .any(|row| row.label == "Session discovery roots"));
        assert!(rows.iter().all(|row| {
            row.label == "Session discovery roots"
                || row.label == "Session discovery depth"
                || row.label == "Workspace priority roots"
                || row.label == "Workspace discovery depth"
                || crate::config::CONFIG_SETTING_SPECS.iter().any(|spec| {
                    spec.label == row.label
                        && spec.category
                            == crate::config::ConfigSettingCategory::SessionsAndDiscovery
                })
        }));
    }

    #[test]
    fn settings_global_search_matches_metadata() {
        let state = ControlPlaneState::default();
        let rows = state.settings_rows(SettingsPage::Root, "new panes");
        assert!(rows
            .iter()
            .any(|row| row.subtitle.to_lowercase().contains("new panes")));
    }

    #[test]
    fn settings_value_search_reports_current_default_and_effective() {
        let id = crate::config::ConfigSettingId::ThemeName;
        let mut state = ControlPlaneState::default();
        state.current_settings.push((
            id,
            crate::config::ConfigSettingValue::Text("current-theme".into()),
        ));
        state.effective_settings.push((
            id,
            crate::config::ConfigSettingValue::Text("effective-theme".into()),
        ));
        let rows = state.settings_rows(SettingsPage::Root, "effective-theme");
        let row = rows
            .iter()
            .find(|row| row.label == id.spec().label)
            .unwrap();
        assert!(row.subtitle.contains("current Axis config"));
        assert!(row.status.contains("current current-theme"));
        assert!(row.status.contains("default"));
        assert!(row.status.contains("effective effective-theme"));
    }

    #[test]
    fn editor_rows_keep_fixed_search_members_and_depth_bounds_visible() {
        let mut state = ControlPlaneState {
            settings_draft: Some(SettingsDraft::SearchOrder(
                crate::config::CommandPaletteSearchGroup::ALL.to_vec(),
            )),
            current_session_max_depth: 1,
            current_workspace_max_depth: crate::workspace_discovery::MAX_DEPTH,
            ..Default::default()
        };
        let rows = state.settings_rows(SettingsPage::SearchOrder, "");
        assert_eq!(
            rows.iter()
                .filter(|row| matches!(
                    row.target,
                    ControlPlaneTarget::Setting(SettingsTarget::Root(_))
                ))
                .count(),
            crate::config::CommandPaletteSearchGroup::ALL.len()
        );
        assert!(rows.iter().any(|row| row.subtitle.contains("exactly once")));
        let depth_rows = state.settings_rows(
            SettingsPage::Category(AxisSettingCategory::SessionsAndDiscovery),
            "",
        );
        assert!(depth_rows
            .iter()
            .any(|row| row.label == "Session discovery depth" && row.status.contains("current 1")));
        assert!(depth_rows
            .iter()
            .any(|row| row.label == "Workspace discovery depth"
                && row.status.contains(&format!(
                    "current {}",
                    crate::workspace_discovery::MAX_DEPTH
                ))));
        state.settings_draft = None;
    }

    #[test]
    fn invalid_search_order_is_truthful_and_cannot_apply() {
        let state = ControlPlaneState {
            settings_draft: Some(SettingsDraft::SearchOrder(vec![
                crate::config::CommandPaletteSearchGroup::Commands,
                crate::config::CommandPaletteSearchGroup::Commands,
            ])),
            ..Default::default()
        };
        let rows = state.settings_rows(SettingsPage::SearchOrder, "");
        let apply = rows
            .iter()
            .find(|row| row.label == "Apply search order")
            .unwrap();
        assert!(apply.subtitle.contains("invalid"));
        assert!(!apply.can_focus);
        assert!(rows
            .iter()
            .all(|row| !row.subtitle.contains("appears exactly once")
                || row.subtitle.contains("must appear")));
    }

    #[test]
    fn mismatched_editor_drafts_render_only_an_explicit_error() {
        let roots = ControlPlaneState {
            settings_draft: Some(SettingsDraft::Roots {
                key: SettingsKey::SessionRoots,
                values: vec!["~/src".into()],
            }),
            ..Default::default()
        };
        let rows = roots.settings_rows(SettingsPage::Roots(SettingsKey::WorkspaceRoots), "");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status, "error");
        assert!(!rows[0].can_focus);

        let components = ControlPlaneState {
            settings_draft: Some(SettingsDraft::Components {
                section: crate::config::UiSectionId::Left,
                values: vec![crate::config::UiComponentId::Explorer],
            }),
            ..Default::default()
        };
        let rows = components.settings_rows(
            SettingsPage::Components(crate::config::UiSectionId::Right),
            "",
        );
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].status, "error");
        assert!(!rows[0].can_focus);
    }

    #[test]
    fn component_draft_rows_report_order_and_disable_duplicates() {
        let state = ControlPlaneState {
            settings_draft: Some(SettingsDraft::Components {
                section: crate::config::UiSectionId::Left,
                values: vec![
                    crate::config::UiComponentId::Workspaces,
                    crate::config::UiComponentId::Explorer,
                ],
            }),
            ..Default::default()
        };
        let rows = state.settings_rows(
            SettingsPage::Components(crate::config::UiSectionId::Left),
            "",
        );
        assert!(rows
            .iter()
            .any(|row| row.subtitle.contains("Workspaces › Explorer")));
        assert!(rows
            .iter()
            .any(|row| row.status == "already added" && !row.can_focus));
    }

    #[test]
    fn setting_editor_rows_truthfully_mark_current_values() {
        let id = crate::config::ConfigSettingId::ConfirmClose;
        let state = ControlPlaneState {
            current_settings: vec![(id, crate::config::ConfigSettingValue::Bool(false))],
            ..Default::default()
        };
        let rows = state.settings_rows(SettingsPage::Setting(id), "");
        assert_eq!(rows.iter().filter(|row| row.status == "current").count(), 1);
        assert_eq!(
            rows.iter()
                .find(|row| row.status == "current")
                .map(|row| row.label.as_str()),
            Some("Off")
        );
        assert!(rows.iter().all(|row| row.subtitle == id.spec().path));
    }

    #[test]
    fn settings_navigation_restores_each_parent_snapshot() {
        let mut state = ControlPlaneState {
            axis_child: Some(AxisChildState::Settings(SettingsPage::Root)),
            query: String::new(),
            selected: 2,
            scroll: 1,
            ..Default::default()
        };
        state.enter_settings_page(SettingsPage::Category(AxisSettingCategory::Terminal));
        assert_eq!(state.query, "");
        state.restore_settings_parent();
        assert_eq!(
            state.axis_child,
            Some(AxisChildState::Settings(SettingsPage::Root))
        );
        assert_eq!(
            (state.query.as_str(), state.selected, state.scroll),
            ("", 2, 1)
        );
    }

    #[test]
    fn draft_actions_reorder_add_remove_and_apply() {
        let mut state = ControlPlaneState {
            axis_child: Some(AxisChildState::Settings(SettingsPage::SearchOrder)),
            settings_draft: Some(SettingsDraft::SearchOrder(vec![
                crate::config::CommandPaletteSearchGroup::Commands,
                crate::config::CommandPaletteSearchGroup::Connections,
            ])),
            ..Default::default()
        };
        state.activate_setting(SettingsTarget::Root(1));
        state.activate_setting(SettingsTarget::MoveUp);
        assert!(matches!(
            state.settings_draft,
            Some(SettingsDraft::SearchOrder(ref groups))
                if groups[0] == crate::config::CommandPaletteSearchGroup::Connections
        ));
        state.settings_draft = Some(SettingsDraft::SearchOrder(
            crate::config::CommandPaletteSearchGroup::ALL.to_vec(),
        ));
        state.activate_setting(SettingsTarget::Apply);
        assert!(matches!(
            state.request,
            Some(ControlPlaneRequest::SaveConfigChange(
                crate::config::ConfigChange::CommandPaletteSearchOrder(_)
            ))
        ));
        assert!(
            state
                .settings_rows(SettingsPage::SearchOrder, "")
                .iter()
                .find(|row| row.label == "Apply search order")
                .unwrap()
                .can_focus
        );
    }

    #[test]
    fn persistence_targets_are_focusable() {
        let state = ControlPlaneState::default();
        let rows = state.settings_rows(
            SettingsPage::Setting(crate::config::ConfigSettingId::ConfirmClose),
            "",
        );
        assert!(rows.iter().all(|row| row.can_focus));
    }

    #[test]
    fn settings_keys_navigate_edit_drafts_and_defer_persistence() {
        let mut state = ControlPlaneState {
            section: crate::app::control_plane::ControlPlaneSection::Axis,
            axis_child: Some(AxisChildState::Settings(SettingsPage::Root)),
            ..Default::default()
        };
        handle_settings_key(&mut state, KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(state.selected, 1);
        state.selected = 0;
        handle_settings_key(
            &mut state,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        );
        assert!(matches!(
            state.axis_child,
            Some(AxisChildState::Settings(SettingsPage::Category(_)))
        ));
        handle_settings_key(&mut state, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(
            state.axis_child,
            Some(AxisChildState::Settings(SettingsPage::Root))
        );

        state.axis_child = Some(AxisChildState::Settings(SettingsPage::Roots(
            SettingsKey::SessionRoots,
        )));
        state.settings_draft = Some(SettingsDraft::Roots {
            key: SettingsKey::SessionRoots,
            values: vec!["one".into(), "two".into()],
        });
        state.settings_item_selected = 1;
        state.selected = 1;
        handle_settings_key(
            &mut state,
            KeyEvent::new(KeyCode::Up, KeyModifiers::CONTROL),
        );
        assert!(
            matches!(&state.settings_draft, Some(SettingsDraft::Roots { values, .. }) if values == &["two", "one"])
        );
        handle_settings_key(
            &mut state,
            KeyEvent::new(KeyCode::Delete, KeyModifiers::NONE),
        );
        assert!(
            matches!(&state.settings_draft, Some(SettingsDraft::Roots { values, .. }) if values == &["one"])
        );
        assert!(state.request.is_none());
    }

    #[test]
    fn settings_input_enter_submits_and_escape_cancels() {
        let id = crate::config::ConfigSettingId::SidebarWidth;
        let mut state = ControlPlaneState {
            axis_child: Some(AxisChildState::Settings(SettingsPage::Setting(id))),
            settings_input: Some(SettingsInput {
                kind: SettingsInputKind::Config(id),
                value: "100".into(),
            }),
            ..Default::default()
        };
        handle_settings_key(
            &mut state,
            KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE),
        );
        assert!(
            matches!(state.request, Some(ControlPlaneRequest::SaveConfigChange(
            crate::config::ConfigChange::Setting { id: saved, .. }
        )) if saved == id)
        );
        state.request = None;
        handle_settings_key(&mut state, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(state.settings_input.is_none());
    }

    #[test]
    fn settings_help_precedes_navigation() {
        let mut state = ControlPlaneState {
            axis_child: Some(AxisChildState::Settings(SettingsPage::Root)),
            ..Default::default()
        };
        handle_settings_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('?'), KeyModifiers::CONTROL),
        );
        assert!(state.show_help);
        assert_eq!(
            state.axis_child,
            Some(AxisChildState::Settings(SettingsPage::Root))
        );
    }

    #[test]
    fn command_palette_binding_editor_crud_capture_apply_and_cancel() {
        let mut state = ControlPlaneState {
            axis_child: Some(AxisChildState::Settings(
                SettingsPage::CommandPaletteBindings,
            )),
            command_palette_bindings: vec![
                super::super::CommandPaletteBinding {
                    query: String::new(),
                    user_configured: false,
                    current: crate::config::BindingConfig::one("prefix+p"),
                    effective: crate::config::BindingConfig::one("prefix+p"),
                },
                super::super::CommandPaletteBinding {
                    query: ":work".into(),
                    user_configured: true,
                    current: crate::config::BindingConfig::one("ctrl+w"),
                    effective: crate::config::BindingConfig::one("ctrl+w"),
                },
            ],
            ..Default::default()
        };
        assert_eq!(state.command_palette_binding_rows().len(), 3);
        state.command_palette_bindings[1].effective = crate::config::BindingConfig::empty();
        let rows = state.command_palette_binding_rows();
        assert!(rows.iter().any(|row| row.status.contains("default")));
        let custom = rows.iter().find(|row| row.label == ":work").unwrap();
        assert!(custom.status.contains("current ctrl+w"));
        assert!(custom.status.contains("effective disabled"));
        assert!(custom.status.contains("conflict disabled"));

        state.activate_setting(SettingsTarget::AddCommandPaletteBinding);
        state.settings_input.as_mut().unwrap().value = ":work".into();
        state.submit_settings_input();
        assert!(state.settings_input.is_some());
        assert!(state.settings_input_error.is_some());
        state.settings_input.as_mut().unwrap().value = ":new".into();
        state.submit_settings_input();
        assert_eq!(
            state.command_palette_binding_draft.as_ref().unwrap().query,
            ":new"
        );

        state.activate_setting(SettingsTarget::CaptureCommandPaletteBinding(false));
        handle_settings_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('k'), KeyModifiers::CONTROL),
        );
        state.activate_setting(SettingsTarget::CaptureCommandPaletteBinding(true));
        handle_settings_key(
            &mut state,
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::ALT),
        );
        let super::super::BindingDraftValue::Bindings(values) =
            &state.command_palette_binding_draft.as_ref().unwrap().value
        else {
            panic!("bindings")
        };
        assert_eq!(values, &["ctrl+k", "prefix+alt+x"]);
        state.activate_setting(SettingsTarget::RemoveCommandPaletteBinding(0));
        state.activate_setting(SettingsTarget::DisableCommandPaletteBinding);
        assert_eq!(
            state.command_palette_binding_draft.as_ref().unwrap().value,
            super::super::BindingDraftValue::Disabled
        );
        state.activate_setting(SettingsTarget::ApplyCommandPaletteBinding);
        assert!(
            matches!(state.request, Some(ControlPlaneRequest::SaveConfigChange(crate::config::ConfigChange::CommandPaletteBinding { ref query, value: Some(_), .. })) if query == ":new")
        );

        state.request = None;
        state.command_palette_binding_draft = None;
        state.activate_setting(SettingsTarget::EditCommandPaletteBinding(":work".into()));
        state.activate_setting(SettingsTarget::DeleteCommandPaletteBinding);
        assert!(matches!(
            state.request,
            Some(ControlPlaneRequest::SaveConfigChange(
                crate::config::ConfigChange::CommandPaletteBinding { value: None, .. }
            ))
        ));
        state.request = None;
        state.activate_setting(SettingsTarget::ResetCommandPaletteBinding);
        state.activate_setting(SettingsTarget::Cancel);
        assert!(state.command_palette_binding_draft.is_none());

        state.activate_setting(SettingsTarget::AddCommandPaletteBinding);
        state.activate_setting(SettingsTarget::CaptureCommandPaletteBinding(false));
        handle_settings_key(&mut state, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(state.command_palette_binding_capture_prefix.is_none());
        assert!(state.command_palette_binding_draft.is_some());
    }

    #[test]
    fn drafts_cover_roots_search_and_component_editors() {
        let roots = SettingsDraft::Roots {
            key: SettingsKey::SessionRoots,
            values: vec!["~/src".into()],
        };
        let search =
            SettingsDraft::SearchOrder(vec![crate::config::CommandPaletteSearchGroup::Commands]);
        let components = SettingsDraft::Components {
            section: crate::config::UiSectionId::Left,
            values: vec![crate::config::UiComponentId::Explorer],
        };
        assert!(matches!(roots, SettingsDraft::Roots { .. }));
        assert!(matches!(search, SettingsDraft::SearchOrder(_)));
        assert!(matches!(
            components,
            SettingsDraft::Components {
                section: crate::config::UiSectionId::Left,
                values,
            } if values == [crate::config::UiComponentId::Explorer]
        ));
    }
}
