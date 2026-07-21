use std::path::{Path, PathBuf};

use tracing::warn;

use super::{model::LoadedConfig, Config, CONFIG_PATH_ENV_VAR};

const KNOWN_TOP_LEVEL_CONFIG_KEYS: &[&str] = &[
    "advanced",
    "connections",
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
    if cfg!(debug_assertions) {
        "axis-dev"
    } else {
        "axis"
    }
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
                        return LoadedConfig {
                            config: Self::default(),
                            diagnostics: vec![format!("config parse error: {err}; using defaults")],
                            invalid_sections: Vec::new(),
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
    config_dir().join("config.toml")
}

struct ConfigWriteLock(PathBuf);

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

pub fn create_remote_connection(
    name: &str,
    transport: crate::control_plane::RemoteTransport,
    target: &str,
    propagate_keybindings: bool,
    auto_forward_ports: bool,
) -> Result<(), String> {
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
            auto_forward_ports,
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
    let content = if auto_forward_ports {
        upsert_section_bool(&content, &section, "auto_forward_ports", true)
    } else {
        content
    };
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
    let header = format!("[{section}]");
    let assignment = format!("{key} = {value}");
    let lines: Vec<&str> = content.lines().collect();
    let mut result = Vec::new();
    let mut i = 0;
    let mut found_section = false;
    let mut inserted = false;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if trimmed == header {
            found_section = true;
            result.push(line.to_string());
            i += 1;

            while i < lines.len() {
                let current = lines[i];
                let current_trimmed = current.trim();
                if current_trimmed.starts_with('[') && current_trimmed.ends_with(']') {
                    if !inserted {
                        result.push(assignment.clone());
                        inserted = true;
                    }
                    break;
                }

                if current_trimmed.starts_with(&format!("{key} "))
                    || current_trimmed.starts_with(&format!("{key}="))
                {
                    result.push(assignment.clone());
                    inserted = true;
                } else {
                    result.push(current.to_string());
                }
                i += 1;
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
        result.push(header);
        result.push(assignment);
    } else if !inserted {
        result.push(assignment);
    }

    result.join("\n") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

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
