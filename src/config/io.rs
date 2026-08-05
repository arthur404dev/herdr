use std::path::{Path, PathBuf};

use tracing::warn;

use super::{model::LoadedConfig, Config, CONFIG_PATH_ENV_VAR};

const KNOWN_TOP_LEVEL_CONFIG_KEYS: &[&str] = &[
    "advanced",
    "connections",
    "development",
    "discovery",
    "experimental",
    "keys",
    "onboarding",
    "remote",
    "resources",
    "session",
    "sessions",
    "terminal",
    "theme",
    "ui",
    "update",
    "worktrees",
];

pub fn app_dir_name() -> &'static str {
    app_dir_name_for_development_mode(is_development_mode())
}

fn app_dir_name_for_development_mode(development_mode: bool) -> &'static str {
    if development_mode {
        "axis-dev"
    } else {
        "axis"
    }
}

pub fn is_development_mode() -> bool {
    development_mode_for_program(
        std::env::args_os().next().as_deref(),
        cfg!(debug_assertions),
    )
}

fn development_mode_for_program(program: Option<&std::ffi::OsStr>, debug: bool) -> bool {
    program
        .and_then(|program| std::path::Path::new(program).file_name())
        .is_some_and(|name| name == "axis-dev")
        || debug
}

pub fn config_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_CONFIG_HOME") {
        return PathBuf::from(dir).join(app_dir_name());
    }
    platform_config_dir()
}

pub fn state_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("XDG_STATE_HOME") {
        return PathBuf::from(dir).join(app_dir_name());
    }
    platform_state_dir()
}

#[cfg(windows)]
fn platform_config_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("APPDATA") {
        return PathBuf::from(dir).join(app_dir_name());
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        return PathBuf::from(profile)
            .join("AppData")
            .join("Roaming")
            .join(app_dir_name());
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(format!(".config/{}", app_dir_name()));
    }
    std::env::temp_dir().join(app_dir_name())
}

#[cfg(not(windows))]
fn platform_config_dir() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home).join(format!(".config/{}", app_dir_name()))
    } else {
        std::env::temp_dir().join(app_dir_name())
    }
}

#[cfg(windows)]
fn platform_state_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(dir).join(app_dir_name());
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        return PathBuf::from(profile)
            .join("AppData")
            .join("Local")
            .join(app_dir_name());
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home).join(format!(".local/state/{}", app_dir_name()));
    }
    std::env::temp_dir().join(format!("{}-state", app_dir_name()))
}

#[cfg(not(windows))]
fn platform_state_dir() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home).join(format!(".local/state/{}", app_dir_name()))
    } else {
        std::env::temp_dir().join(format!("{}-state", app_dir_name()))
    }
}

impl Config {
    pub fn load() -> LoadedConfig {
        let path = config_path();
        if path.exists() {
            match std::fs::read_to_string(&path) {
                Ok(content) => match toml::from_str::<Config>(&content) {
                    Ok(mut config) => {
                        let mut diagnostics =
                            unknown_top_level_section_diagnostics_from_str(&content);
                        let mut invalid_sections = Vec::new();
                        if let Err(error) =
                            crate::control_plane::validate_connections_detailed(&config.connections)
                        {
                            config.connections.clear();
                            diagnostics.push(format!("invalid connection config: {error}"));
                            invalid_sections.push("connections".to_string());
                        }
                        if let Err(error) = config.resources.validate() {
                            config.resources = Default::default();
                            diagnostics.push(format!("invalid resource policy: {error}"));
                            invalid_sections.push("resources".to_string());
                        }
                        if let Err(error) = config.validate_configured_sessions() {
                            config.sessions.clear();
                            diagnostics.push(format!("invalid configured sessions: {error}"));
                            invalid_sections.push("sessions".to_string());
                        }
                        if let Err(error) = config.validate_discovery() {
                            config.discovery = Default::default();
                            diagnostics
                                .push(format!("invalid directory discovery config: {error}"));
                            invalid_sections.push("discovery".to_string());
                        }
                        crate::platform::configure_workspace_resources(config.resources);
                        diagnostics.extend(config.collect_diagnostics());
                        return LoadedConfig {
                            config,
                            diagnostics,
                            invalid_sections,
                        };
                    }
                    Err(err) => {
                        warn!(err = %err, "config parse error, using defaults");
                        let invalid_sections = invalid_development_section(&content)
                            .then(|| "development".to_string())
                            .into_iter()
                            .collect();
                        return LoadedConfig {
                            config: Self::default(),
                            diagnostics: vec![format!("config parse error: {err}; using defaults")],
                            invalid_sections,
                        };
                    }
                },
                Err(err) => {
                    warn!(err = %err, "config read error, using defaults");
                    return LoadedConfig {
                        config: Self::default(),
                        diagnostics: vec![format!("config read error: {err}; using defaults")],
                        invalid_sections: Vec::new(),
                    };
                }
            }
        }
        let config = Self::default();
        crate::platform::configure_workspace_resources(config.resources);
        LoadedConfig {
            config,
            diagnostics: Vec::new(),
            invalid_sections: Vec::new(),
        }
    }
}

fn invalid_development_section(content: &str) -> bool {
    content
        .parse::<toml::Value>()
        .ok()
        .and_then(|value| value.get("development").cloned())
        .is_some_and(|value| value.try_into::<super::model::DevelopmentConfig>().is_err())
}

pub(super) fn resolve_config_relative_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return path.to_path_buf();
    }

    config_path()
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(path)
}

pub fn config_path() -> PathBuf {
    if let Ok(path) = std::env::var(CONFIG_PATH_ENV_VAR) {
        return PathBuf::from(path);
    }
    config_path_for_mode(config_dir(), is_development_mode())
}

fn config_path_for_mode(runtime_config_dir: PathBuf, development_mode: bool) -> PathBuf {
    if development_mode {
        runtime_config_dir
            .with_file_name("axis")
            .join("config.toml")
    } else {
        runtime_config_dir.join("config.toml")
    }
}

struct ConfigWriteLock(PathBuf);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConfigChange {
    Setting {
        id: super::ConfigSettingId,
        value: super::ConfigSettingValue,
    },
    DiscoverySessionRoots(Vec<String>),
    DiscoverySessionMaxDepth(usize),
    DiscoveryWorkspaceRoots(Vec<String>),
    DiscoveryWorkspaceMaxDepth(usize),
    CommandPaletteSearchOrder(Vec<super::CommandPaletteSearchGroup>),
    CommandPaletteBinding {
        original_query: Option<String>,
        query: String,
        value: Option<super::BindingConfig>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConfigMutationError {
    Lock(String),
    Read(String),
    Transform(String),
    InvalidCandidate(String),
    Conflict,
    Write(String),
}

impl std::fmt::Display for ConfigMutationError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Lock(error)
            | Self::Read(error)
            | Self::Transform(error)
            | Self::InvalidCandidate(error)
            | Self::Write(error) => formatter.write_str(error),
            Self::Conflict => formatter
                .write_str("config changed while it was being updated; retry with the latest file"),
        }
    }
}

impl Drop for ConfigWriteLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn acquire_config_write_lock(path: &Path) -> Result<ConfigWriteLock, String> {
    let lock_path = path.with_extension("toml.lock");
    for attempt in 0..2 {
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(_) => return Ok(ConfigWriteLock(lock_path)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && attempt == 0 => {
                let stale = std::fs::metadata(&lock_path)
                    .and_then(|metadata| metadata.modified())
                    .ok()
                    .and_then(|modified| modified.elapsed().ok())
                    .is_some_and(|age| age >= std::time::Duration::from_secs(30));
                if stale {
                    let _ = std::fs::remove_file(&lock_path);
                    continue;
                }
                return Err("config is being updated by another process; retry shortly".into());
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                return Err("config is being updated by another process; retry shortly".into());
            }
            Err(error) => return Err(format!("failed to lock {}: {error}", path.display())),
        }
    }
    Err("failed to acquire config write lock".into())
}

fn validate_config_candidate(content: &str) -> Result<(), ConfigMutationError> {
    let config = toml::from_str::<Config>(content).map_err(|error| {
        ConfigMutationError::InvalidCandidate(format!("invalid config candidate: {error}"))
    })?;
    config.resources.validate().map_err(|error| {
        ConfigMutationError::InvalidCandidate(format!("invalid resource policy: {error}"))
    })?;
    config.validate_configured_sessions().map_err(|error| {
        ConfigMutationError::InvalidCandidate(format!("invalid configured sessions: {error}"))
    })?;
    config.validate_discovery().map_err(|error| {
        ConfigMutationError::InvalidCandidate(format!("invalid directory discovery: {error}"))
    })?;
    config.ui.command_palette.validate().map_err(|error| {
        ConfigMutationError::InvalidCandidate(format!("invalid command palette config: {error}"))
    })?;
    super::settings::validate_slice_settings(&config).map_err(|error| {
        ConfigMutationError::InvalidCandidate(format!("invalid settings config: {error}"))
    })?;
    crate::control_plane::validate_connections_detailed(&config.connections).map_err(|error| {
        ConfigMutationError::InvalidCandidate(format!("invalid connection config: {error}"))
    })
}

struct TemporaryConfig(PathBuf);

impl Drop for TemporaryConfig {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn write_config_candidate(
    path: &Path,
    original: &[u8],
    candidate: &str,
) -> Result<(), ConfigMutationError> {
    let parent = path.parent().ok_or_else(|| {
        ConfigMutationError::Write(format!("config path {} has no parent", path.display()))
    })?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temporary =
        TemporaryConfig(parent.join(format!(".config.toml.{}.{nonce}.tmp", std::process::id())));
    use std::io::Write as _;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary.0)
        .map_err(|error| ConfigMutationError::Write(error.to_string()))?;
    if let Ok(metadata) = std::fs::metadata(path) {
        file.set_permissions(metadata.permissions())
            .map_err(|error| ConfigMutationError::Write(error.to_string()))?;
    }
    file.write_all(candidate.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(|error| ConfigMutationError::Write(error.to_string()))?;
    drop(file);

    let current = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(ConfigMutationError::Read(error.to_string())),
    };
    if current != original {
        return Err(ConfigMutationError::Conflict);
    }
    crate::platform::replace_file(&temporary.0, path)
        .map_err(|error| ConfigMutationError::Write(error.to_string()))
}

pub(crate) fn mutate_config_file<F>(update: F) -> Result<(), ConfigMutationError>
where
    F: FnOnce(&str) -> Result<String, String>,
{
    let path = config_path();
    let parent = path.parent().ok_or_else(|| {
        ConfigMutationError::Write(format!("config path {} has no parent", path.display()))
    })?;
    std::fs::create_dir_all(parent)
        .map_err(|error| ConfigMutationError::Write(error.to_string()))?;
    let _lock = acquire_config_write_lock(&path).map_err(ConfigMutationError::Lock)?;
    let original = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(ConfigMutationError::Read(error.to_string())),
    };
    let content = String::from_utf8(original.clone()).map_err(|error| {
        ConfigMutationError::Read(format!("config is not valid UTF-8: {error}"))
    })?;
    let candidate = update(&content).map_err(ConfigMutationError::Transform)?;
    validate_config_candidate(&candidate)?;
    write_config_candidate(&path, &original, &candidate)
}

pub(crate) fn apply_config_change(content: &str, change: &ConfigChange) -> Result<String, String> {
    if let ConfigChange::Setting { id, value } = change {
        return super::settings::apply_setting(content, *id, value);
    }
    if let ConfigChange::CommandPaletteBinding {
        original_query,
        query,
        value,
    } = change
    {
        super::validate_command_palette_query(query)?;
        let current = toml::from_str::<Config>(content).map_err(|error| error.to_string())?;
        let renamed = original_query
            .as_deref()
            .is_some_and(|original| original != query);
        if renamed && current.keys.command_palette.contains_key(query) {
            return Err(format!(
                "{} already exists",
                super::command_palette_binding_path(query)
            ));
        }

        let section = "keys.command_palette";
        let mut candidate = content.to_string();
        let mut next_value = value.clone();
        if let Some(original) = original_query {
            let user_configured = current
                .keys
                .command_palette_query_is_user_configured(original);
            if renamed && next_value.is_none() && !user_configured {
                next_value = current.keys.command_palette.get(original).cloned();
            }
            let original_key = toml::Value::String(original.clone()).to_string();
            if renamed && user_configured {
                candidate = rename_section_key(
                    &candidate,
                    section,
                    &original_key,
                    &toml::Value::String(query.clone()).to_string(),
                );
            } else {
                candidate = remove_section_key(&candidate, section, &original_key);
            }
            if renamed
                && Config::default()
                    .keys
                    .command_palette
                    .contains_key(original)
            {
                candidate = upsert_section_raw(&candidate, section, &original_key, "\"\"");
            }
        }

        if let Some(value) = &next_value {
            for binding in super::binding_config_values(value) {
                if !binding.trim().is_empty() {
                    super::validate_action_binding(&binding).map_err(|error| {
                        format!("{}: {error}", super::command_palette_binding_path(query))
                    })?;
                }
            }
            let raw = match value {
                super::BindingConfig::One(value) => toml::Value::String(value.clone()).to_string(),
                super::BindingConfig::Many(values) => {
                    toml::Value::Array(values.iter().cloned().map(toml::Value::String).collect())
                        .to_string()
                }
            };
            let unchanged_renamed_value = original_query.as_deref().is_some_and(|original| {
                renamed
                    && current
                        .keys
                        .command_palette_query_is_user_configured(original)
                    && current.keys.command_palette.get(original) == Some(value)
            });
            if !unchanged_renamed_value {
                candidate = upsert_section_raw(
                    &candidate,
                    section,
                    &toml::Value::String(query.clone()).to_string(),
                    &raw,
                );
            }
        }

        let parsed = toml::from_str::<Config>(&candidate).map_err(|error| error.to_string())?;
        let paths = [
            original_query
                .as_deref()
                .map(super::command_palette_binding_path),
            Some(super::command_palette_binding_path(query)),
        ];
        if let Some(diagnostic) = parsed
            .collect_diagnostics()
            .into_iter()
            .find(|diagnostic| paths.iter().flatten().any(|path| diagnostic.contains(path)))
        {
            return Err(diagnostic);
        }
        return Ok(candidate);
    }

    let (section, key, value) = match change {
        ConfigChange::DiscoverySessionRoots(roots) => (
            "discovery.sessions",
            "roots",
            toml::Value::Array(roots.iter().cloned().map(toml::Value::String).collect())
                .to_string(),
        ),
        ConfigChange::DiscoverySessionMaxDepth(depth) => {
            ("discovery.sessions", "max_depth", depth.to_string())
        }
        ConfigChange::DiscoveryWorkspaceRoots(roots) => (
            "discovery.workspaces",
            "roots",
            toml::Value::Array(roots.iter().cloned().map(toml::Value::String).collect())
                .to_string(),
        ),
        ConfigChange::DiscoveryWorkspaceMaxDepth(depth) => {
            ("discovery.workspaces", "max_depth", depth.to_string())
        }
        ConfigChange::Setting { .. } | ConfigChange::CommandPaletteBinding { .. } => unreachable!(),
        ConfigChange::CommandPaletteSearchOrder(groups) => {
            let values = groups
                .iter()
                .map(|group| {
                    toml::Value::String(
                        match group {
                            super::CommandPaletteSearchGroup::Workspaces => "workspaces",
                            super::CommandPaletteSearchGroup::LiveActivity => "live_activity",
                            super::CommandPaletteSearchGroup::Sessions => "sessions",
                            super::CommandPaletteSearchGroup::Connections => "connections",
                            super::CommandPaletteSearchGroup::Commands => "commands",
                            super::CommandPaletteSearchGroup::Axis => "axis",
                        }
                        .into(),
                    )
                })
                .collect();
            (
                "ui.command_palette",
                "search_order",
                toml::Value::Array(values).to_string(),
            )
        }
    };
    Ok(upsert_section_raw(content, section, key, &value))
}

pub(crate) fn save_config_change(change: ConfigChange) -> Result<(), ConfigMutationError> {
    mutate_config_file(|content| apply_config_change(content, &change))
}

pub fn create_remote_connection(
    name: &str,
    transport: crate::control_plane::RemoteTransport,
    target: &str,
    propagate_keybindings: bool,
    reserved_auto_forward_ports: bool,
) -> Result<(), String> {
    if reserved_auto_forward_ports {
        return Err("auto_forward_ports is no longer supported".into());
    }
    let path = config_path();
    let parent = path
        .parent()
        .ok_or_else(|| format!("config path {} has no parent", path.display()))?;
    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let _lock = acquire_config_write_lock(&path)?;
    let content = match std::fs::read_to_string(&path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(format!("failed to read {}: {error}", path.display())),
    };
    let loaded = load_live_config_from_str(&content).map_err(|errors| errors.join("; "))?;
    if loaded
        .invalid_sections
        .iter()
        .any(|section| section == "connections")
    {
        return Err(loaded.diagnostics.join("; "));
    }
    let mut connections = loaded.config.connections;
    if name == "local" || connections.contains_key(name) {
        return Err(format!("connection {name:?} already exists"));
    }
    connections.insert(
        name.into(),
        crate::control_plane::ConnectionConfig::Remote {
            transport,
            target: target.into(),
            propagate_keybindings,
            default_session: None,
            keybindings: Default::default(),
        },
    );
    crate::control_plane::validate_connections_detailed(&connections)?;

    let original_content = content.clone();
    let section = format!("connections.{}", toml::Value::String(name.into()));
    let content = upsert_section_value(&content, &section, "type", "\"remote\"");
    let transport = match transport {
        crate::control_plane::RemoteTransport::Openssh => "openssh",
        crate::control_plane::RemoteTransport::Netbird => "netbird",
    };
    let content = upsert_section_value(
        &content,
        &section,
        "transport",
        &toml::Value::String(transport.into()).to_string(),
    );
    let content = upsert_section_value(
        &content,
        &section,
        "target",
        &toml::Value::String(target.into()).to_string(),
    );
    let content = upsert_section_bool(
        &content,
        &section,
        "propagate_keybindings",
        propagate_keybindings,
    );
    let temporary = parent.join(format!(
        ".config.toml.{}.{}.tmp",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let result = (|| {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)
            .map_err(|error| error.to_string())?;
        if let Ok(metadata) = std::fs::metadata(&path) {
            file.set_permissions(metadata.permissions())
                .map_err(|error| error.to_string())?;
        }
        file.write_all(content.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|error| error.to_string())?;
        let current = match std::fs::read_to_string(&path) {
            Ok(current) => current,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error.to_string()),
        };
        if current != original_content {
            return Err(
                "config changed while adding the connection; retry with the latest file".into(),
            );
        }
        crate::platform::replace_file(&temporary, &path).map_err(|error| error.to_string())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result
}

pub fn delete_remote_connection(name: &str) -> Result<(), String> {
    if name == "local" {
        return Err("the local connection cannot be deleted".into());
    }
    let path = config_path();
    let _lock = acquire_config_write_lock(&path)?;
    let content = std::fs::read_to_string(&path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    let sections = [
        format!("connections.{name}"),
        format!("connections.{}", toml::Value::String(name.into())),
    ];
    let mut found = false;
    let mut skipping = false;
    let mut lines = Vec::new();
    for line in content.lines() {
        if let Some(table) = toml_table_header_name(line.trim()) {
            skipping = sections
                .iter()
                .any(|section| table == section || table.starts_with(&format!("{section}.")));
            found |= skipping;
        }
        if !skipping {
            lines.push(line);
        }
    }
    if !found {
        return Err(format!("connection {name:?} does not exist"));
    }
    let mut updated = lines.join("\n");
    if content.ends_with('\n') || !updated.is_empty() {
        updated.push('\n');
    }
    load_live_config_from_str(&updated).map_err(|errors| errors.join("; "))?;
    let temporary = path.with_extension(format!("toml.{}.tmp", std::process::id()));
    let result = (|| {
        use std::io::Write as _;
        let mut file = std::fs::File::create(&temporary).map_err(|error| error.to_string())?;
        if let Ok(metadata) = std::fs::metadata(&path) {
            file.set_permissions(metadata.permissions())
                .map_err(|error| error.to_string())?;
        }
        file.write_all(updated.as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|error| error.to_string())?;
        crate::platform::replace_file(&temporary, &path).map_err(|error| error.to_string())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    result
}

pub fn config_diagnostic_summary(diagnostics: &[String]) -> Option<String> {
    const MAX_VISIBLE_DIAGNOSTICS: usize = 4;

    if diagnostics.is_empty() {
        return None;
    }

    let mut lines: Vec<String> = diagnostics
        .iter()
        .take(MAX_VISIBLE_DIAGNOSTICS)
        .map(|diagnostic| diagnostic.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    let hidden = diagnostics.len().saturating_sub(MAX_VISIBLE_DIAGNOSTICS);
    if hidden > 0 {
        lines.push(format!("and {hidden} more config warnings"));
    }
    Some(lines.join("\n"))
}

pub fn load_live_config() -> Result<LoadedConfig, Vec<String>> {
    let path = config_path();
    if !path.exists() {
        let config = Config::default();
        crate::platform::configure_workspace_resources(config.resources);
        return Ok(LoadedConfig {
            config,
            diagnostics: Vec::new(),
            invalid_sections: Vec::new(),
        });
    }

    let content = std::fs::read_to_string(&path)
        .map_err(|err| vec![format!("config read error: {err}; keeping current config")])?;
    load_live_config_from_str(&content)
}

fn load_live_config_from_str(content: &str) -> Result<LoadedConfig, Vec<String>> {
    let value = content
        .parse::<toml::Value>()
        .map_err(|err| vec![format!("config parse error: {err}; keeping current config")])?;
    let table = value.as_table().ok_or_else(|| {
        vec![
            "config parse error: top-level config must be a table; keeping current config"
                .to_string(),
        ]
    })?;

    let mut config = Config::default();
    let mut diagnostics = unknown_top_level_section_diagnostics(table);
    let mut invalid_sections = Vec::new();

    if let Some(value) = table.get("onboarding") {
        match value.clone().try_into::<Option<bool>>() {
            Ok(onboarding) => config.onboarding = onboarding,
            Err(err) => diagnostics.push(format!(
                "invalid onboarding setting: {err}; keeping current onboarding state"
            )),
        }
    }

    load_live_section(
        table,
        "theme",
        "theme config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.theme = section,
    );
    load_live_section(
        table,
        "keys",
        "keybinding config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.keys = section,
    );
    load_live_section(
        table,
        "terminal",
        "terminal config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.terminal = section,
    );
    load_live_section(
        table,
        "session",
        "session config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.session = section,
    );
    load_live_section(
        table,
        "sessions",
        "configured sessions",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.sessions = section,
    );
    load_live_section(
        table,
        "discovery",
        "directory discovery config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.discovery = section,
    );
    load_live_section(
        table,
        "update",
        "update config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.update = section,
    );
    load_live_section(
        table,
        "ui",
        "ui config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.ui = section,
    );
    load_live_section(
        table,
        "advanced",
        "advanced config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.advanced = section,
    );
    load_live_section(
        table,
        "worktrees",
        "worktree config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.worktrees = section,
    );
    load_live_section(
        table,
        "experimental",
        "experimental config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.experimental = section,
    );
    load_live_section(
        table,
        "remote",
        "remote config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.remote = section,
    );
    load_live_section(
        table,
        "resources",
        "resource policy",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.resources = section,
    );
    if let Err(error) = config.resources.validate() {
        config.resources = Default::default();
        diagnostics.push(format!(
            "invalid resource policy: {error}; resource policy disabled"
        ));
        invalid_sections.push("resources".to_string());
    }
    if let Err(error) = config.validate_configured_sessions() {
        config.sessions.clear();
        diagnostics.push(format!(
            "invalid configured sessions: {error}; keeping current sessions settings"
        ));
        invalid_sections.push("sessions".to_string());
    }
    if let Err(error) = config.validate_discovery() {
        config.discovery = Default::default();
        diagnostics.push(format!(
            "invalid directory discovery config: {error}; keeping current discovery settings"
        ));
        invalid_sections.push("discovery".to_string());
    }
    if let Err(error) = config.ui.command_palette.validate() {
        diagnostics.push(format!(
            "invalid ui config: {error}; keeping current ui settings"
        ));
        invalid_sections.push("ui".to_string());
    }
    load_live_section(
        table,
        "connections",
        "connection config",
        &mut diagnostics,
        &mut invalid_sections,
        |section| config.connections = section,
    );
    if let Err(error) = crate::control_plane::validate_connections_detailed(&config.connections) {
        config.connections.clear();
        diagnostics.push(format!("invalid connection config: {error}"));
        invalid_sections.push("connections".to_string());
    }

    crate::platform::configure_workspace_resources(config.resources);
    Ok(LoadedConfig {
        config,
        diagnostics,
        invalid_sections,
    })
}

fn unknown_top_level_section_diagnostics_from_str(content: &str) -> Vec<String> {
    content
        .parse::<toml::Value>()
        .ok()
        .and_then(|value| value.as_table().map(unknown_top_level_section_diagnostics))
        .unwrap_or_default()
}

fn unknown_top_level_section_diagnostics(
    table: &toml::map::Map<String, toml::Value>,
) -> Vec<String> {
    table
        .iter()
        .filter_map(|(key, value)| unknown_top_level_section_diagnostic(key, value))
        .collect()
}

fn unknown_top_level_section_diagnostic(key: &str, value: &toml::Value) -> Option<String> {
    if KNOWN_TOP_LEVEL_CONFIG_KEYS.contains(&key) {
        return None;
    }

    let header = if value.is_table() {
        format!("[{key}]")
    } else if value
        .as_array()
        .is_some_and(|items| !items.is_empty() && items.iter().all(toml::Value::is_table))
    {
        format!("[[{key}]]")
    } else {
        return None;
    };

    if key == "toast" {
        Some(format!(
            "unknown config section {header}; did you mean [ui.toast]? ignoring section"
        ))
    } else {
        Some(format!("unknown config section {header}; ignoring section"))
    }
}

fn load_live_section<T>(
    table: &toml::map::Map<String, toml::Value>,
    section: &'static str,
    label: &str,
    diagnostics: &mut Vec<String>,
    invalid_sections: &mut Vec<String>,
    apply: impl FnOnce(T),
) where
    T: serde::de::DeserializeOwned,
{
    let Some(value) = table.get(section) else {
        return;
    };

    match value.clone().try_into::<T>() {
        Ok(section_config) => apply(section_config),
        Err(err) => {
            diagnostics.push(format!(
                "invalid {label}: {err}; keeping current {section} settings"
            ));
            invalid_sections.push(section.to_string());
        }
    }
}

pub(crate) fn upsert_top_level_bool(content: &str, key: &str, value: bool) -> String {
    let replacement = format!("{key} = {value}");
    let mut lines: Vec<String> = content.lines().map(|line| line.to_string()).collect();
    let mut in_section = false;

    for line in &mut lines {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_section = true;
            continue;
        }
        if in_section {
            continue;
        }
        if trimmed.starts_with(&format!("{key} ")) || trimmed.starts_with(&format!("{key}=")) {
            *line = replacement.clone();
            return lines.join("\n") + "\n";
        }
    }

    if lines.is_empty() {
        format!("{replacement}\n")
    } else {
        format!("{replacement}\n{}\n", lines.join("\n").trim_end())
    }
}

/// Write a key = value pair in a TOML section (creates section if missing).
pub fn upsert_section_value(content: &str, section: &str, key: &str, value: &str) -> String {
    upsert_section_raw(content, section, key, value)
}

pub fn upsert_section_bool(content: &str, section: &str, key: &str, value: bool) -> String {
    upsert_section_raw(content, section, key, &value.to_string())
}

fn rename_section_key(content: &str, section: &str, old_key: &str, new_key: &str) -> String {
    let mut in_section = section.is_empty();
    let mut lines = content.lines().map(str::to_owned).collect::<Vec<_>>();
    for line in &mut lines {
        let trimmed = line.trim();
        if toml_table_header_name(trimmed).is_some() {
            in_section = toml_table_header_name(trimmed) == Some(section);
        } else if in_section
            && (trimmed.starts_with(&format!("{old_key} "))
                || trimmed.starts_with(&format!("{old_key}=")))
        {
            let key_start = line.len() - line.trim_start().len();
            line.replace_range(key_start..key_start + old_key.len(), new_key);
            break;
        }
    }
    let mut result = lines.join("\n");
    if content.ends_with('\n') {
        result.push('\n');
    }
    result
}

pub fn remove_section_key(content: &str, section: &str, key: &str) -> String {
    let header = format!("[{section}]");
    let lines: Vec<&str> = content.lines().collect();
    let mut result = Vec::new();
    let mut i = 0;
    let mut in_section = false;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_section = trimmed == header;
            result.push(line.to_string());
            i += 1;
            continue;
        }

        if in_section
            && (trimmed.starts_with(&format!("{key} ")) || trimmed.starts_with(&format!("{key}=")))
        {
            i += 1;
            continue;
        }

        result.push(line.to_string());
        i += 1;
    }

    result.join("\n") + "\n"
}

pub fn remove_keybinding_config_sections(content: &str) -> (String, bool) {
    let mut result = Vec::new();
    let mut removed = false;
    let mut skipping_key_section = false;
    let mut in_table = false;

    for line in content.lines() {
        let trimmed = line.trim();

        if let Some(table_name) = toml_table_header_name(trimmed) {
            in_table = true;
            skipping_key_section = is_keys_table_name(table_name);
            if skipping_key_section {
                removed = true;
                continue;
            }
        } else if skipping_key_section || (!in_table && is_top_level_keys_assignment(trimmed)) {
            removed = true;
            continue;
        }

        result.push(line.to_string());
    }

    let mut updated = result.join("\n");
    if content.ends_with('\n') || !updated.is_empty() {
        updated.push('\n');
    }
    (updated, removed)
}

fn toml_table_header_name(trimmed: &str) -> Option<&str> {
    if let Some(name) = trimmed
        .strip_prefix("[[")
        .and_then(|value| value.strip_suffix("]]"))
    {
        return Some(name.trim());
    }
    trimmed
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .map(str::trim)
}

fn is_keys_table_name(name: &str) -> bool {
    name == "keys" || name.starts_with("keys.")
}

fn is_top_level_keys_assignment(trimmed: &str) -> bool {
    trimmed.starts_with("keys ") || trimmed.starts_with("keys=") || trimmed.starts_with("keys.")
}

fn upsert_section_raw(content: &str, section: &str, key: &str, value: &str) -> String {
    let assignment = format!("{key} = {value}");
    let lines: Vec<&str> = content.lines().collect();
    let mut result = Vec::new();
    let mut i = 0;
    let mut found_section = false;
    let mut inserted = false;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if toml_table_header_name(trimmed) == Some(section) {
            found_section = true;
            result.push(line.to_string());
            i += 1;

            while i < lines.len() {
                let current = lines[i];
                let current_trimmed = current.trim();
                if toml_table_header_name(current_trimmed).is_some() {
                    if !inserted {
                        result.push(assignment.clone());
                        inserted = true;
                    }
                    break;
                }

                if current_trimmed.starts_with(&format!("{key} "))
                    || current_trimmed.starts_with(&format!("{key}="))
                {
                    inserted = true;
                    let assignment_start = i;
                    i += 1;
                    while i < lines.len() && assignment_continues(&lines[assignment_start..i]) {
                        i += 1;
                    }
                    let indent = &current[..current.len() - current.trim_start().len()];
                    let suffix = assignment_trailing_comment(&lines[assignment_start..i]);
                    result.push(format!("{indent}{assignment}{suffix}"));
                } else {
                    result.push(current.to_string());
                    i += 1;
                }
            }

            continue;
        }

        result.push(line.to_string());
        i += 1;
    }

    if !found_section {
        if !result.is_empty() && !result.last().is_some_and(|line| line.trim().is_empty()) {
            result.push(String::new());
        }
        result.push(format!("[{section}]"));
        result.push(assignment);
    } else if !inserted {
        result.push(assignment);
    }

    result.join("\n") + "\n"
}

fn assignment_trailing_comment(lines: &[&str]) -> String {
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    for line in lines {
        for (index, character) in line.char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            match character {
                '\\' if double => escaped = true,
                '\'' if !double => single = !single,
                '"' if !single => double = !double,
                '#' if !single && !double => {
                    let spacing_start = line[..index].trim_end().len();
                    return line[spacing_start..].to_string();
                }
                _ => {}
            }
        }
    }
    String::new()
}

fn assignment_continues(lines: &[&str]) -> bool {
    let mut square = 0isize;
    let mut curly = 0isize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    for line in lines {
        for character in line.chars() {
            if escaped {
                escaped = false;
                continue;
            }
            match character {
                '\\' if double => escaped = true,
                '\'' if !double => single = !single,
                '"' if !single => double = !double,
                '#' if !single && !double => break,
                '[' if !single && !double => square += 1,
                ']' if !single && !double => square -= 1,
                '{' if !single && !double => curly += 1,
                '}' if !single && !double => curly -= 1,
                _ => {}
            }
        }
    }
    square > 0 || curly > 0 || single || double
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_palette_binding_crud_is_atomic_and_preserves_comments() {
        let content = "# heading\n[keys.command_palette]\n\"\" = \"prefix+alt+f\" # built-in\n\":work\"   = [\"prefix+alt+w\", \"ctrl+alt+w\"] # inline\n\":other\" = \"prefix+alt+o\" # sibling\n";
        let added = apply_config_change(
            content,
            &ConfigChange::CommandPaletteBinding {
                original_query: None,
                query: "@".into(),
                value: Some(super::super::BindingConfig::one("prefix+alt+a")),
            },
        )
        .unwrap();
        assert!(added.contains("\"@\" = \"prefix+alt+a\""));

        let edited = apply_config_change(
            &added,
            &ConfigChange::CommandPaletteBinding {
                original_query: Some("@".into()),
                query: "@".into(),
                value: Some(super::super::BindingConfig::one("ctrl+alt+a")),
            },
        )
        .unwrap();
        assert!(edited.contains("\"@\" = \"ctrl+alt+a\""));

        let renamed = apply_config_change(
            &edited,
            &ConfigChange::CommandPaletteBinding {
                original_query: Some(":work".into()),
                query: ":team".into(),
                value: Some(super::super::BindingConfig::Many(vec![
                    "prefix+alt+w".into(),
                    "ctrl+alt+w".into(),
                ])),
            },
        )
        .unwrap();
        assert!(renamed.contains("# heading"));
        assert!(renamed.contains("\":team\"   = [\"prefix+alt+w\", \"ctrl+alt+w\"] # inline"));
        assert!(renamed.contains("\":other\" = \"prefix+alt+o\" # sibling"));
        assert!(!renamed.contains(":work"));

        let deleted = apply_config_change(
            &renamed,
            &ConfigChange::CommandPaletteBinding {
                original_query: Some(":team".into()),
                query: ":team".into(),
                value: None,
            },
        )
        .unwrap();
        assert!(!deleted.contains(":team"));

        let reset = apply_config_change(
            &deleted,
            &ConfigChange::CommandPaletteBinding {
                original_query: Some(String::new()),
                query: String::new(),
                value: None,
            },
        )
        .unwrap();
        assert!(!reset.contains("# built-in"));
        assert!(reset.contains("# sibling"));
    }

    #[test]
    fn command_palette_binding_rejects_duplicate_invalid_and_conflicting_changes() {
        let content =
            "[keys.command_palette]\n\":work\" = \"prefix+alt+w\"\n\":other\" = \"prefix+alt+o\"\n";
        let duplicate = ConfigChange::CommandPaletteBinding {
            original_query: Some(":work".into()),
            query: ":other".into(),
            value: None,
        };
        assert!(apply_config_change(content, &duplicate)
            .unwrap_err()
            .contains("already exists"));
        assert!(apply_config_change(
            content,
            &ConfigChange::CommandPaletteBinding {
                original_query: None,
                query: "\n".into(),
                value: Some(super::super::BindingConfig::one("prefix+x")),
            },
        )
        .is_err());
        assert!(apply_config_change(
            content,
            &ConfigChange::CommandPaletteBinding {
                original_query: None,
                query: "api".into(),
                value: Some(super::super::BindingConfig::one("not-a-key")),
            },
        )
        .is_err());
        assert!(apply_config_change(
            content,
            &ConfigChange::CommandPaletteBinding {
                original_query: None,
                query: "api".into(),
                value: Some(super::super::BindingConfig::one("prefix+alt+w")),
            },
        )
        .unwrap_err()
        .contains("keys.command_palette.\"api\""));
    }

    #[test]
    fn built_in_palette_rename_copies_effective_binding_and_disables_old_query() {
        let renamed = apply_config_change(
            "# keep\n",
            &ConfigChange::CommandPaletteBinding {
                original_query: Some(String::new()),
                query: "api".into(),
                value: None,
            },
        )
        .unwrap();
        assert!(renamed.contains("\"\" = \"\""), "{renamed}");
        assert!(renamed.contains("\"api\" = \"prefix+f\""), "{renamed}");
        let reloaded: Config = toml::from_str(&renamed).unwrap();
        assert!(
            super::super::binding_config_values(&reloaded.keys.command_palette[""])
                .iter()
                .all(String::is_empty)
        );
        assert_eq!(
            reloaded.keys.command_palette["api"],
            super::super::BindingConfig::one("prefix+f")
        );
    }

    #[test]
    fn typed_search_order_requires_exact_membership() {
        let missing = ConfigChange::CommandPaletteSearchOrder(vec![
            super::super::CommandPaletteSearchGroup::Axis,
        ]);
        let candidate = apply_config_change("", &missing).unwrap();
        assert!(validate_config_candidate(&candidate).is_err());

        let complete = ConfigChange::CommandPaletteSearchOrder(
            super::super::CommandPaletteSearchGroup::ALL.to_vec(),
        );
        assert!(validate_config_candidate(&apply_config_change("", &complete).unwrap()).is_ok());
    }

    #[test]
    fn scalar_setting_mutation_enforces_sidebar_cross_field_validation() {
        let content = "[ui]\nsidebar_min_width = 18\nsidebar_max_width = 36\n";
        let invalid = apply_config_change(
            content,
            &ConfigChange::Setting {
                id: super::super::ConfigSettingId::SidebarMinWidth,
                value: super::super::ConfigSettingValue::Integer(40),
            },
        )
        .unwrap();
        assert!(validate_config_candidate(&invalid).is_err());

        let valid = apply_config_change(
            content,
            &ConfigChange::Setting {
                id: super::super::ConfigSettingId::SidebarMaxWidth,
                value: super::super::ConfigSettingValue::Integer(40),
            },
        )
        .unwrap();
        assert!(validate_config_candidate(&valid).is_ok());
    }

    #[test]
    fn component_candidate_validation_rejects_duplicates_and_bad_placement() {
        for content in [
            "[ui.left_sidebar]\ncomponents = [\"attention\", \"attention\"]\n",
            "[ui.top_bar]\ncomponents = [\"attention\"]\n",
        ] {
            assert!(validate_config_candidate(content)
                .unwrap_err()
                .to_string()
                .contains("invalid settings config"));
        }
    }

    #[test]
    fn typed_change_preserves_comments_and_unrelated_config() {
        let content = "# heading\n[discovery.sessions]\n# priority\nroots = [\n  \"~/one\",\n  \"~/two\",\n] # old roots\nmax_depth = 2 # keep depth\n\n[ui]\nconfirm_close = true\n";
        let updated = apply_config_change(
            content,
            &ConfigChange::DiscoverySessionRoots(vec!["~/three".into()]),
        )
        .unwrap();

        assert!(updated.starts_with("# heading\n"));
        assert!(updated.contains("roots = [\"~/three\"] # old roots"));
        assert!(updated.contains("max_depth = 2 # keep depth"));
        assert!(updated.contains("confirm_close = true"));
    }

    #[test]
    fn upsert_top_level_bool_replaces_existing_value() {
        let content = "onboarding = true\n[keys]\nprefix = \"ctrl+b\"\n";
        let updated = upsert_top_level_bool(content, "onboarding", false);
        assert!(updated.contains("onboarding = false"));
        assert!(!updated.contains("onboarding = true"));
    }

    #[test]
    fn upsert_section_bool_adds_missing_section() {
        let updated = upsert_section_bool("", "ui.toast", "enabled", true);
        assert!(updated.contains("[ui.toast]"));
        assert!(updated.contains("enabled = true"));
    }

    #[test]
    fn remove_section_key_removes_matching_key_from_section() {
        let content =
            "[ui.toast]\nenabled = true\ndelivery = \"axis\"\n[ui.sound]\nenabled = true\n";
        let updated = remove_section_key(content, "ui.toast", "enabled");
        assert!(!updated.contains("[ui.toast]\nenabled = true"));
        assert!(updated.contains("delivery = \"axis\""));
        assert!(updated.contains("[ui.sound]\nenabled = true"));
    }

    #[test]
    fn config_diagnostic_summary_keeps_multiple_warnings_visible() {
        let diagnostics = vec![
            "one".to_string(),
            "two".to_string(),
            "three".to_string(),
            "four".to_string(),
            "five".to_string(),
        ];

        assert_eq!(
            config_diagnostic_summary(&diagnostics).as_deref(),
            Some("one\ntwo\nthree\nfour\nand 1 more config warnings")
        );
    }

    #[test]
    fn axis_dev_invalid_development_section_is_recorded_at_startup() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let path = std::env::temp_dir().join(format!(
            "axis-dev-invalid-development-{}.toml",
            std::process::id()
        ));
        std::fs::write(&path, "[development]\ndefault_conection = \"dev\"\n").unwrap();
        std::env::set_var(CONFIG_PATH_ENV_VAR, &path);

        let loaded = Config::load();

        std::env::remove_var(CONFIG_PATH_ENV_VAR);
        let _ = std::fs::remove_file(path);
        assert!(loaded
            .invalid_sections
            .iter()
            .any(|section| section == "development"));
        assert!(loaded
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.contains("unknown field")));
    }

    #[test]
    fn axis_dev_mode_uses_artifact_basename_before_debug_fallback() {
        assert!(development_mode_for_program(
            Some(std::ffi::OsStr::new("/tmp/axis-dev")),
            false
        ));
        assert!(!development_mode_for_program(
            Some(std::ffi::OsStr::new("/tmp/axis")),
            false
        ));
        assert!(development_mode_for_program(
            Some(std::ffi::OsStr::new("axis")),
            true
        ));
        assert_eq!(app_dir_name_for_development_mode(false), "axis");
        assert_eq!(app_dir_name_for_development_mode(true), "axis-dev");
    }

    #[test]
    fn axis_dev_mode_shares_axis_config_file() {
        let root = PathBuf::from("config-home");
        assert_eq!(
            config_path_for_mode(root.join("axis-dev"), true),
            root.join("axis/config.toml")
        );
        assert_eq!(
            config_path_for_mode(root.join("axis"), false),
            root.join("axis/config.toml")
        );
    }

    #[test]
    fn load_live_config_parses_session_section() {
        let loaded = load_live_config_from_str(
            r#"
[session]
restore_on_start = false
resume_agents_on_restore = true
"#,
        )
        .unwrap();

        assert!(!loaded.config.session.restore_on_start);
        assert!(loaded.config.session.resume_agents_on_restore);
        assert!(loaded.diagnostics.is_empty());
        assert!(loaded.invalid_sections.is_empty());
    }

    #[test]
    fn connection_diagnostics_name_connection_and_field() {
        let loaded = load_live_config_from_str(
            "[connections.prod]\ntype = \"remote\"\ntransport = \"openssh\"\ntarget = \"\"\n",
        )
        .unwrap();
        assert!(loaded.diagnostics.iter().any(|message| {
            message.contains("connection \"prod\"") && message.contains("field target")
        }));

        let unknown = load_live_config_from_str(
            "[connections.prod]\ntype = \"local\"\ncommand = \"unsafe\"\n",
        )
        .unwrap();
        assert!(unknown
            .diagnostics
            .iter()
            .any(|message| { message.contains("unknown field") && message.contains("command") }));

        let duplicate =
            load_live_config_from_str("[connections.prod]\ntype = \"local\"\ntype = \"remote\"\n")
                .unwrap_err();
        assert!(duplicate[0].contains("duplicate key"));
        assert!(duplicate[0].contains("type"));
    }

    #[test]
    fn startup_and_live_connection_config_are_consistent() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let path = std::env::temp_dir().join(format!(
            "axis-connection-config-resolution-{}.toml",
            std::process::id()
        ));
        for (content, expected_len, invalid) in [
            (
                r#"
[connections.local]
type = "local"
default_session = "main"
[connections.remote]
type = "remote"
transport = "openssh"
target = "dev@example"
"#,
                2,
                false,
            ),
            (
                "[connections.bad]\ntype = \"remote\"\ntransport = \"netbird\"\ntarget = \"\"\n",
                0,
                true,
            ),
        ] {
            std::fs::write(&path, content).unwrap();
            std::env::set_var(CONFIG_PATH_ENV_VAR, &path);
            let startup = Config::load();
            let live = load_live_config().unwrap();
            assert_eq!(startup.config.connections, live.config.connections);
            assert_eq!(startup.config.connections.len(), expected_len);
            assert_eq!(
                startup
                    .invalid_sections
                    .contains(&"connections".to_string()),
                invalid
            );
            assert_eq!(startup.invalid_sections, live.invalid_sections);
        }
        std::env::remove_var(CONFIG_PATH_ENV_VAR);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn delete_remote_connection_removes_only_selected_table() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let path = std::env::temp_dir().join(format!(
            "axis-delete-connection-{}.toml",
            std::process::id()
        ));
        std::fs::write(
            &path,
            "[connections.keep]\ntype = \"remote\"\ntransport = \"openssh\"\ntarget = \"keep\"\n\n[connections.drop]\ntype = \"remote\"\ntransport = \"openssh\"\ntarget = \"drop\"\n",
        )
        .unwrap();
        std::env::set_var(CONFIG_PATH_ENV_VAR, &path);

        delete_remote_connection("drop").unwrap();
        let updated = std::fs::read_to_string(&path).unwrap();
        assert!(updated.contains("[connections.keep]"));
        assert!(!updated.contains("[connections.drop]"));

        std::env::remove_var(CONFIG_PATH_ENV_VAR);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn startup_and_live_config_resolve_workbench_identically() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let path = std::env::temp_dir().join(format!(
            "axis-config-workbench-resolution-{}.toml",
            std::process::id()
        ));
        let content = r#"
[ui]
preset = "workbench"
sidebar_width = 31

[ui.left_sidebar]
components = ["attention"]
primary_max_percent = 40

[ui.components.workspaces]
title = "projects"

[ui.components.attention]
density = "detailed"
sort = "spaces"
"#;
        std::fs::write(&path, content).unwrap();
        std::env::set_var(CONFIG_PATH_ENV_VAR, &path);

        let startup = Config::load();
        let live = load_live_config().unwrap();

        assert!(startup.diagnostics.is_empty());
        assert!(live.diagnostics.is_empty());
        assert_eq!(startup.config.ui.preset, live.config.ui.preset);
        assert_eq!(
            startup.config.ui.sidebar_width,
            live.config.ui.sidebar_width
        );
        assert_eq!(startup.config.ui.left_sidebar, live.config.ui.left_sidebar);
        assert_eq!(startup.config.ui.components, live.config.ui.components);

        std::env::remove_var(CONFIG_PATH_ENV_VAR);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn unknown_workbench_preset_uses_existing_safe_diagnostics() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let path = std::env::temp_dir().join(format!(
            "axis-config-unknown-preset-{}.toml",
            std::process::id()
        ));
        std::fs::write(&path, "[ui]\npreset = \"unknown\"\n").unwrap();
        std::env::set_var(CONFIG_PATH_ENV_VAR, &path);

        let startup = Config::load();
        let live = load_live_config().unwrap();

        assert_eq!(startup.config.ui.preset, super::super::UiPreset::Workbench);
        assert_eq!(startup.diagnostics.len(), 1);
        assert!(startup.diagnostics[0].starts_with("config parse error:"));
        assert!(startup.diagnostics[0].contains("unknown variant `unknown`"));
        assert!(startup.diagnostics[0].ends_with("using defaults"));
        assert_eq!(live.config.ui.preset, super::super::UiPreset::Workbench);
        assert_eq!(live.invalid_sections, vec!["ui"]);
        assert_eq!(live.diagnostics.len(), 1);
        assert!(live.diagnostics[0].starts_with("invalid ui config:"));
        assert!(live.diagnostics[0].contains("unknown variant `unknown`"));
        assert!(live.diagnostics[0].ends_with("keeping current ui settings"));

        std::env::remove_var(CONFIG_PATH_ENV_VAR);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn load_live_config_recognizes_resources_section() {
        let loaded = load_live_config_from_str(
            r#"
[resources]
enabled = true
memory_max = 1024
"#,
        )
        .unwrap();

        assert!(loaded.diagnostics.is_empty());
        assert!(loaded.invalid_sections.is_empty());
        assert!(loaded.config.resources.enabled);
        assert_eq!(loaded.config.resources.memory_max, Some(1024));
    }

    #[test]
    fn load_live_config_warns_about_unknown_top_level_sections() {
        let loaded = load_live_config_from_str(
            r#"
[toast]
delivery = "system"

[ui.toast]
delivery = "axis"
"#,
        )
        .unwrap();

        assert_eq!(
            loaded.diagnostics,
            vec!["unknown config section [toast]; did you mean [ui.toast]? ignoring section"]
        );
        assert!(loaded.invalid_sections.is_empty());
        assert_eq!(
            loaded.config.ui.toast.delivery,
            super::super::ToastDelivery::Axis
        );
    }

    #[test]
    fn load_live_config_does_not_warn_about_unknown_top_level_scalar_values() {
        let loaded = load_live_config_from_str(
            r#"
plugin = []

[ui.toast]
delivery = "axis"
"#,
        )
        .unwrap();

        assert!(loaded.diagnostics.is_empty());
        assert_eq!(
            loaded.config.ui.toast.delivery,
            super::super::ToastDelivery::Axis
        );
    }

    #[test]
    fn startup_config_load_warns_about_unknown_top_level_sections() {
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        let path = std::env::temp_dir().join(format!(
            "axis-config-unknown-section-{}.toml",
            std::process::id()
        ));
        std::fs::write(
            &path,
            r#"
[[plugin]]
id = "example"

[ui.toast]
delivery = "system"
"#,
        )
        .unwrap();
        std::env::set_var(CONFIG_PATH_ENV_VAR, &path);

        let loaded = Config::load();

        assert_eq!(
            loaded.diagnostics,
            vec!["unknown config section [[plugin]]; ignoring section"]
        );
        assert_eq!(
            loaded.config.ui.toast.delivery,
            super::super::ToastDelivery::System
        );

        std::env::remove_var(CONFIG_PATH_ENV_VAR);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn remove_keybinding_config_sections_removes_keys_tables_only() {
        let content = r#"onboarding = false

[theme]
name = "catppuccin"

[keys]
prefix = "ctrl+a"
new_tab = "c"

[[keys.command]]
key = "g"
command = "lazygit"

[keys.indexed]
tabs = "ctrl"

[ui]
mouse_capture = false
"#;

        let (updated, removed) = remove_keybinding_config_sections(content);

        assert!(removed);
        assert!(updated.contains("onboarding = false"));
        assert!(updated.contains("[theme]\nname = \"catppuccin\""));
        assert!(updated.contains("[ui]\nmouse_capture = false"));
        assert!(!updated.contains("[keys]"));
        assert!(!updated.contains("[[keys.command]]"));
        assert!(!updated.contains("[keys.indexed]"));
        assert!(toml::from_str::<toml::Value>(&updated).is_ok());
    }

    #[test]
    fn remove_keybinding_config_sections_reports_noop_without_keys() {
        let content = "[ui]\nmouse_capture = true\n";
        let (updated, removed) = remove_keybinding_config_sections(content);
        assert!(!removed);
        assert_eq!(updated, content);
    }
}
