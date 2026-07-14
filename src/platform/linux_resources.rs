use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    path::{Component, Path, PathBuf},
    process::Command,
    sync::Mutex,
};

use sha2::{Digest, Sha256};

use crate::config::ResourcePolicyConfig;

const MAX_PANES_SAMPLED: usize = 256;
const MAX_OWNED_WORKSPACES: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceResourceUsage {
    pub supported: bool,
    pub measurement: bool,
    pub enforcement: bool,
    pub stop: bool,
    pub reason: Option<String>,
    pub placement_error: Option<String>,
    pub cgroup: Option<String>,
    pub cpu_usec: Option<u64>,
    pub memory_bytes: Option<u64>,
    pub process_count: Option<u64>,
    pub pane_count: usize,
    pub sample_truncated: bool,
    pub pinned: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResourceOwnership {
    pub owned: bool,
    pub unit: Option<String>,
    pub root: Option<PathBuf>,
}

#[derive(Clone, Default)]
struct Registry {
    policy: ResourcePolicyConfig,
    owned: HashSet<String>,
    preserved_orphans: HashSet<String>,
    pinned: HashSet<String>,
    placement_errors: HashMap<String, String>,
    applied_policies: HashMap<String, ResourcePolicyConfig>,
    unit: Option<String>,
    root: Option<PathBuf>,
}

trait Runner {
    fn run(&self, program: &OsStr, args: &[OsString]) -> Result<String, String>;
}

struct ProcessRunner;
impl Runner for ProcessRunner {
    fn run(&self, program: &OsStr, args: &[OsString]) -> Result<String, String> {
        let output = Command::new(program)
            .args(args)
            .output()
            .map_err(|error| format!("{} unavailable: {error}", program.to_string_lossy()))?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
        }
        String::from_utf8(output.stdout).map_err(|error| error.to_string())
    }
}

#[cfg(not(test))]
static REGISTRY: std::sync::OnceLock<Mutex<Registry>> = std::sync::OnceLock::new();

#[cfg(not(test))]
fn with_registry<R>(f: impl FnOnce(&Registry) -> R) -> R {
    f(&REGISTRY
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|error| error.into_inner()))
}

#[cfg(not(test))]
fn with_registry_mut<R>(f: impl FnOnce(&mut Registry) -> R) -> R {
    f(&mut REGISTRY
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|error| error.into_inner()))
}

#[cfg(test)]
thread_local! {
    static TEST_REGISTRY: std::cell::RefCell<Registry> = Default::default();
}

#[cfg(test)]
fn with_registry<R>(f: impl FnOnce(&Registry) -> R) -> R {
    TEST_REGISTRY.with(|registry| f(&registry.borrow()))
}

#[cfg(test)]
fn with_registry_mut<R>(f: impl FnOnce(&mut Registry) -> R) -> R {
    TEST_REGISTRY.with(|registry| f(&mut registry.borrow_mut()))
}

fn encode(value: &str) -> String {
    value.bytes().map(|byte| format!("{byte:02x}")).collect()
}

fn decode(value: &str) -> Option<String> {
    if value.is_empty() || !value.len().is_multiple_of(2) {
        return None;
    }
    let bytes = value
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| {
            let pair = std::str::from_utf8(pair).ok()?;
            u8::from_str_radix(pair, 16).ok()
        })
        .collect::<Option<Vec<_>>>()?;
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
thread_local! {
    static TEST_CGROUP_ROOT: std::cell::RefCell<Option<OsString>> = const { std::cell::RefCell::new(None) };
}

fn configured_cgroup_root() -> Option<OsString> {
    #[cfg(test)]
    if let Some(root) = TEST_CGROUP_ROOT.with(|root| root.borrow().clone()) {
        return Some(root);
    }
    std::env::var_os("AXIS_CGROUP_ROOT")
}

fn current_cgroup_root() -> Result<PathBuf, String> {
    if let Some(root) = configured_cgroup_root() {
        return Ok(PathBuf::from(root));
    }
    #[cfg(test)]
    if std::env::var_os("AXIS_LIVE_SYSTEMD_TEST").is_none() {
        return Err("live cgroup access is disabled in tests".into());
    }
    let cgroup = std::fs::read_to_string("/proc/self/cgroup").map_err(|e| e.to_string())?;
    let line = cgroup
        .lines()
        .find_map(|line| line.strip_prefix("0::"))
        .ok_or("unified cgroup v2 is unavailable")?;
    Ok(Path::new("/sys/fs/cgroup").join(line.trim_start_matches('/')))
}

fn usable_delegated_root(root: &Path) -> bool {
    root.join("cgroup.procs").exists()
        && root.join("cgroup.controllers").exists()
        && std::fs::metadata(root.join("cgroup.subtree_control"))
            .is_ok_and(|metadata| !metadata.permissions().readonly())
}

fn session_unit() -> String {
    let session = crate::session::active_name()
        .unwrap_or_else(|| crate::session::DEFAULT_SESSION_NAME.into());
    let digest = Sha256::digest(session.as_bytes());
    format!(
        "axis-session-{}-{:02x}{:02x}{:02x}{:02x}.service",
        unsafe { libc::geteuid() },
        digest[0],
        digest[1],
        digest[2],
        digest[3]
    )
}

fn validate_control_group(value: &str) -> Result<PathBuf, String> {
    let value = value.trim();
    if value.is_empty() || value.lines().count() != 1 {
        return Err("systemd returned an invalid ControlGroup".into());
    }
    let relative = Path::new(value);
    if !relative.is_absolute()
        || relative
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err("systemd returned an invalid ControlGroup".into());
    }
    let root = Path::new("/sys/fs/cgroup").join(relative.strip_prefix("/").unwrap_or(relative));
    root.starts_with("/sys/fs/cgroup")
        .then_some(root)
        .ok_or_else(|| "systemd ControlGroup escaped cgroup v2".into())
}

fn enable_delegated_controllers(root: &Path) -> Result<(), String> {
    let controllers = std::fs::read_to_string(root.join("cgroup.controllers"))
        .map_err(|error| format!("delegated controllers unavailable: {error}"))?;
    let enabled = controllers
        .split_whitespace()
        .filter(|name| matches!(*name, "cpu" | "memory" | "pids"))
        .map(|name| format!("+{name}"))
        .collect::<Vec<_>>()
        .join(" ");
    if enabled.is_empty() {
        return Err("systemd delegated no usable controllers".into());
    }
    let control = root.join("cgroup.subtree_control");
    if std::fs::write(&control, &enabled).is_ok() {
        return Ok(());
    }

    // A delegated service starts its harmless keeper in the root. Move only
    // processes already owned by that service before enabling child controllers.
    let keeper = root.join("keeper");
    std::fs::create_dir(&keeper)
        .map_err(|error| format!("failed to create keeper cgroup: {error}"))?;
    let pids = std::fs::read_to_string(root.join("cgroup.procs"))
        .map_err(|error| format!("failed to read keeper processes: {error}"))?;
    for pid in pids.lines().filter(|pid| !pid.is_empty()) {
        std::fs::write(keeper.join("cgroup.procs"), pid)
            .map_err(|error| format!("failed to place keeper: {error}"))?;
    }
    std::fs::write(control, enabled)
        .map_err(|error| format!("delegated controllers are not writable: {error}"))
}

fn systemd_control_group_with<R: Runner>(runner: &R, unit: &str) -> Result<PathBuf, String> {
    let show = [
        "--user".into(),
        "show".into(),
        "--property".into(),
        "ControlGroup".into(),
        "--value".into(),
        unit.into(),
    ];
    validate_control_group(&runner.run(OsStr::new("systemctl"), &show)?)
}

fn systemd_root_with<R: Runner>(runner: &R, unit: &str) -> Result<PathBuf, String> {
    let show = [
        "--user".into(),
        "show".into(),
        "--property".into(),
        "ControlGroup".into(),
        "--value".into(),
        unit.into(),
    ];
    let control_group = match runner.run(OsStr::new("systemctl"), &show) {
        Ok(value) if !value.trim().is_empty() => value,
        _ => {
            let args = [
                "--user".into(),
                "--unit".into(),
                unit.into(),
                "--property".into(),
                "Delegate=yes".into(),
                "--property".into(),
                "Type=simple".into(),
                "--".into(),
                "/usr/bin/sleep".into(),
                "infinity".into(),
            ];
            runner.run(OsStr::new("systemd-run"), &args)?;
            runner.run(OsStr::new("systemctl"), &show)?
        }
    };
    validate_control_group(&control_group)
}

fn delegated_root() -> Result<PathBuf, String> {
    let current = current_cgroup_root()?;
    if std::env::var_os("AXIS_FORCE_SYSTEMD_CGROUP").is_none() && usable_delegated_root(&current) {
        return Ok(current);
    }
    if configured_cgroup_root().is_some() {
        return Err("configured cgroup root is not writable or delegated".into());
    }
    let (saved_unit, saved_root) =
        { with_registry(|state| (state.unit.clone(), state.root.clone())) };
    if let (Some(unit), Some(root)) = (saved_unit, saved_root) {
        if usable_delegated_root(&root) {
            return Ok(root);
        }
        let root = systemd_root_with(&ProcessRunner, &unit)?;
        if usable_delegated_root(&root) {
            with_registry_mut(|state| state.root = Some(root.clone()));
            return Ok(root);
        }
    }
    let unit = session_unit();
    let root = systemd_root_with(&ProcessRunner, &unit)?;
    if !usable_delegated_root(&root) {
        return Err("systemd user service did not provide writable cgroup delegation".into());
    }
    enable_delegated_controllers(&root)?;
    with_registry_mut(|state| {
        state.unit = Some(unit);
        state.root = Some(root.clone());
    });
    Ok(root)
}

fn axis_root() -> Result<PathBuf, String> {
    let root = delegated_root()?.join(format!("axis-v1-{}", unsafe { libc::geteuid() }));
    std::fs::create_dir_all(&root).map_err(|e| format!("cgroup delegation unavailable: {e}"))?;
    Ok(root)
}

fn workspace_path(workspace_id: &str) -> Result<PathBuf, String> {
    Ok(axis_root()?.join(format!("workspace-{}", encode(workspace_id))))
}

pub(super) fn owned_pane_path(workspace_id: &str, pane_id: &str) -> Option<PathBuf> {
    if !with_registry(|state| state.owned.contains(workspace_id)) {
        return None;
    }
    let path = workspace_path(workspace_id)
        .ok()?
        .join(format!("pane-{}", encode(pane_id)));
    path.is_dir().then_some(path)
}

pub fn configure_workspace_resources(policy: ResourcePolicyConfig) {
    with_registry_mut(|state| state.policy = policy);
    crate::workspace_lifecycle::configure(
        crate::workspace_lifecycle::LifecyclePolicy {
            idle_seconds: policy.idle_timeout,
            warning_seconds: policy.grace,
        },
        policy.pinning,
        crate::workspace_lifecycle::unix_now(),
    );
    for id in owned_workspace_resources() {
        let pinned =
            crate::workspace_lifecycle::state(&id, crate::workspace_lifecycle::unix_now()).pinned;
        set_workspace_pinned(&id, pinned);
        match apply_workspace_policy(&id, policy) {
            Ok(_) => with_registry_mut(|state| {
                state.applied_policies.insert(id.clone(), policy);
                state.placement_errors.remove(&id);
            }),
            Err(error) => with_registry_mut(|state| {
                state.applied_policies.remove(&id);
                state.placement_errors.insert(id.clone(), error);
            }),
        }
    }
}

#[cfg(test)]
pub(crate) struct ResourcePolicyTestGuard {
    previous: ResourcePolicyConfig,
}

#[cfg(test)]
impl ResourcePolicyTestGuard {
    pub(crate) fn set(policy: ResourcePolicyConfig) -> Self {
        let previous = with_registry(|state| state.policy);
        configure_workspace_resources(policy);
        Self { previous }
    }
}

#[cfg(test)]
impl Drop for ResourcePolicyTestGuard {
    fn drop(&mut self) {
        with_registry_mut(|state| state.policy = self.previous);
    }
}

pub fn workspace_lifecycle_enabled() -> bool {
    with_registry(|state| state.policy.enabled)
}

fn apply_workspace_policy(
    workspace_id: &str,
    policy: ResourcePolicyConfig,
) -> Result<PathBuf, String> {
    let path = workspace_path(workspace_id)?;
    std::fs::create_dir_all(&path).map_err(|e| format!("workspace cgroup unavailable: {e}"))?;
    for (name, value) in [
        (
            "memory.high",
            policy
                .memory_high
                .map_or_else(|| "max".into(), |v| v.to_string()),
        ),
        (
            "memory.max",
            policy
                .memory_max
                .map_or_else(|| "max".into(), |v| v.to_string()),
        ),
        (
            "pids.max",
            policy
                .tasks_max
                .map_or_else(|| "max".into(), |v| v.to_string()),
        ),
        (
            "cpu.max",
            policy.cpu_quota.map_or_else(
                || "max 100000".into(),
                |v| format!("{} 100000", u64::from(v) * 1000),
            ),
        ),
    ] {
        std::fs::write(path.join(name), value)
            .map_err(|e| format!("failed to apply {name}: {e}"))?;
    }
    Ok(path)
}

pub(crate) fn prepare_pane(
    cmd: &mut portable_pty::CommandBuilder,
    workspace_id: &str,
    pane_id: &str,
) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |value| value.as_secs());
    let _ = crate::workspace_lifecycle::state(workspace_id, now);
    let policy = {
        with_registry_mut(|state| {
            if state.preserved_orphans.contains(workspace_id) {
                state.placement_errors.insert(
                    workspace_id.to_owned(),
                    "populated orphan is preserved; explicit stop/recreate required".into(),
                );
                None
            } else {
                Some(state.policy)
            }
        })
    };
    let Some(policy) = policy else { return };
    let result = apply_workspace_policy(workspace_id, policy).and_then(|workspace| {
        let pane = workspace.join(format!("pane-{}", encode(pane_id)));
        std::fs::create_dir_all(&pane).map_err(|e| format!("pane cgroup unavailable: {e}"))?;
        cmd.set_cgroup_procs_path(pane.join("cgroup.procs"));
        Ok(())
    });
    let pinned =
        crate::workspace_lifecycle::state(workspace_id, crate::workspace_lifecycle::unix_now())
            .pinned;
    with_registry_mut(|state| {
        if result.is_ok()
            && (state.owned.contains(workspace_id) || state.owned.len() < MAX_OWNED_WORKSPACES)
        {
            state.owned.insert(workspace_id.to_owned());
            if pinned {
                state.pinned.insert(workspace_id.to_owned());
            } else {
                state.pinned.remove(workspace_id);
            }
            state
                .applied_policies
                .insert(workspace_id.to_owned(), policy);
            state.placement_errors.remove(workspace_id);
        } else if let Err(error) = result {
            state.applied_policies.remove(workspace_id);
            state
                .placement_errors
                .insert(workspace_id.to_owned(), error);
        }
    });
}

pub fn set_workspace_pinned(workspace_id: &str, value: bool) {
    with_registry_mut(|state| {
        if value {
            state.pinned.insert(workspace_id.to_owned());
        } else {
            state.pinned.remove(workspace_id);
        }
    });
}

fn restored_ownership_with<R: Runner>(
    runner: &R,
    expected_unit: &str,
    ownership: ResourceOwnership,
) -> ResourceOwnership {
    if !ownership.owned || ownership.unit.as_deref() != Some(expected_unit) {
        return ResourceOwnership::default();
    }
    let Ok(root) = systemd_control_group_with(runner, expected_unit) else {
        return ResourceOwnership::default();
    };
    if ownership.root.as_deref() != Some(root.as_path()) {
        cleanup_empty_owned_unit_with(runner, expected_unit);
        return ResourceOwnership::default();
    }
    ResourceOwnership {
        owned: true,
        unit: Some(expected_unit.to_owned()),
        root: Some(root),
    }
}

fn cleanup_empty_owned_unit_with<R: Runner>(runner: &R, unit: &str) {
    let tasks = [
        "--user".into(),
        "show".into(),
        "--property".into(),
        "TasksCurrent".into(),
        "--value".into(),
        unit.into(),
    ];
    if runner
        .run(OsStr::new("systemctl"), &tasks)
        .is_ok_and(|value| value.trim() == "0")
    {
        let stop = ["--user".into(), "stop".into(), unit.into()];
        let _ = runner.run(OsStr::new("systemctl"), &stop);
    }
}

pub fn restore_workspace_resource_state(
    workspace_id: &str,
    pinned: bool,
    ownership: ResourceOwnership,
) {
    let expected_unit = session_unit();
    let validated = with_registry(|state| match (&state.unit, &state.root) {
        (Some(unit), Some(root)) => {
            if ownership.owned
                && ownership.unit.as_deref() == Some(unit)
                && ownership.root.as_deref() == Some(root.as_path())
            {
                ownership.clone()
            } else {
                ResourceOwnership::default()
            }
        }
        _ => restored_ownership_with(&ProcessRunner, &expected_unit, ownership),
    });
    with_registry_mut(|state| {
        if pinned {
            state.pinned.insert(workspace_id.to_owned());
        }
        if validated.owned
            && (state.owned.contains(workspace_id) || state.owned.len() < MAX_OWNED_WORKSPACES)
        {
            state.owned.insert(workspace_id.to_owned());
            if state.root.is_none() {
                state.unit = validated.unit;
                state.root = validated.root;
            }
        }
    });
}

pub fn workspace_resource_state(workspace_id: &str) -> (bool, ResourceOwnership) {
    with_registry(|state| {
        (
            state.pinned.contains(workspace_id),
            ResourceOwnership {
                owned: state.owned.contains(workspace_id),
                unit: state.unit.clone(),
                root: state.root.clone(),
            },
        )
    })
}

fn owned_workspace_resources() -> Vec<String> {
    with_registry(|state| state.owned.iter().cloned().collect())
}

pub fn reconcile_workspace_resources(live_workspace_ids: &[String]) -> Result<(), String> {
    let root = axis_root()?;
    let live = live_workspace_ids.iter().collect::<HashSet<_>>();
    for entry in std::fs::read_dir(root)
        .map_err(|e| e.to_string())?
        .take(MAX_OWNED_WORKSPACES + 1)
    {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(workspace_id) = name.strip_prefix("workspace-").and_then(decode) else {
            continue;
        };
        let populated = cgroup_populated(&entry.path());
        if !populated {
            remove_empty_tree(&entry.path())?;
            continue;
        }
        if !live.contains(&workspace_id) {
            tracing::warn!(
                %workspace_id,
                "leaving populated cgroup outside restored workspace set untouched"
            );
            continue;
        }
        let preserved = with_registry_mut(|state| {
            if state.owned.contains(&workspace_id) || state.owned.len() >= MAX_OWNED_WORKSPACES {
                return false;
            }
            // A live populated group without validated restored ownership is
            // preserved until an explicit operator stop/recreate.
            state.owned.insert(workspace_id.clone());
            state.preserved_orphans.insert(workspace_id.clone());
            state.placement_errors.insert(
                workspace_id.clone(),
                "populated orphan preserved after missing restored ownership; explicit stop/recreate required"
                    .into(),
            );
            true
        });
        if preserved {
            let now = crate::workspace_lifecycle::unix_now();
            let _ = crate::workspace_lifecycle::state(&workspace_id, now);
            let _ = crate::workspace_lifecycle::update(&workspace_id, |lifecycle, _| {
                lifecycle.preserve_populated_orphan();
            });
        }
    }
    Ok(())
}

fn cgroup_populated(path: &Path) -> bool {
    std::fs::read_to_string(path.join("cgroup.events"))
        .ok()
        .is_some_and(|value| value.lines().any(|line| line == "populated 1"))
}

fn remove_empty_tree(path: &Path) -> Result<(), String> {
    for entry in std::fs::read_dir(path).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            remove_empty_tree(&entry.path())?;
        }
    }
    if !cgroup_populated(path) {
        let _ = std::fs::remove_dir(path);
    }
    Ok(())
}

pub fn workspace_resources(workspace_id: &str) -> WorkspaceResourceUsage {
    let (pinned, placement_error, policy, applied_policy) = with_registry(|state| {
        (
            state.pinned.contains(workspace_id),
            state.placement_errors.get(workspace_id).cloned(),
            state.policy,
            state.applied_policies.get(workspace_id).copied(),
        )
    });
    let path = match workspace_path(workspace_id) {
        Ok(path) => path,
        Err(reason) => return unsupported(reason, pinned, placement_error),
    };
    let measurement = path.join("cpu.stat").exists();
    let stop = path.join("cgroup.kill").exists();
    let enforcement = policy.enabled && applied_policy == Some(policy);
    if !path.exists() {
        return unsupported(
            "workspace cgroup is not ready".into(),
            pinned,
            placement_error,
        );
    }
    let mut panes = std::fs::read_dir(&path)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("pane-"))
        .take(MAX_PANES_SAMPLED + 1)
        .collect::<Vec<_>>();
    panes.sort_by_key(|e| e.file_name());
    let truncated = panes.len() > MAX_PANES_SAMPLED;
    panes.truncate(MAX_PANES_SAMPLED);
    WorkspaceResourceUsage {
        supported: measurement || stop || enforcement,
        measurement,
        enforcement,
        stop,
        reason: (!measurement).then(|| "workspace measurement files are unavailable".into()),
        placement_error,
        cgroup: Some(path.display().to_string()),
        cpu_usec: read_key(&path.join("cpu.stat"), "usage_usec"),
        memory_bytes: read_u64(&path.join("memory.current")),
        process_count: read_u64(&path.join("pids.current")),
        pane_count: panes.len(),
        sample_truncated: truncated,
        pinned,
    }
}

fn unsupported(
    reason: String,
    pinned: bool,
    placement_error: Option<String>,
) -> WorkspaceResourceUsage {
    WorkspaceResourceUsage {
        supported: false,
        measurement: false,
        enforcement: false,
        stop: false,
        reason: Some(reason),
        placement_error,
        cgroup: None,
        cpu_usec: None,
        memory_bytes: None,
        process_count: None,
        pane_count: 0,
        sample_truncated: false,
        pinned,
    }
}

/// Explicit stop intentionally overrides pin; pin only protects future automatic collection.
pub fn stop_workspace(workspace_id: &str) -> Result<(), String> {
    if !with_registry(|state| state.owned.contains(workspace_id)) {
        return Err("workspace cgroup is not in Axis ownership registry".into());
    }
    let path = workspace_path(workspace_id)?;
    if !path.exists() {
        return Ok(());
    }
    let kill = path.join("cgroup.kill");
    if kill.exists() {
        std::fs::write(kill, b"1").map_err(|e| e.to_string())?;
        with_registry_mut(|state| {
            state.preserved_orphans.remove(workspace_id);
            state.placement_errors.remove(workspace_id);
        });
        return Ok(());
    }
    Err("cgroup.kill is unavailable; refusing process scan fallback".into())
}

fn read_u64(path: &Path) -> Option<u64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}
fn read_key(path: &Path, key: &str) -> Option<u64> {
    std::fs::read_to_string(path)
        .ok()?
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(' ')?;
            (name == key).then(|| value.parse().ok()).flatten()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    static CGROUP_ENV_LOCK: Mutex<()> = Mutex::new(());

    struct CgroupRootEnv {
        previous: Option<OsString>,
        registry: Registry,
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl CgroupRootEnv {
        fn set(value: impl AsRef<OsStr>) -> Self {
            let lock = CGROUP_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let previous = TEST_CGROUP_ROOT.with(|root| root.replace(Some(value.as_ref().into())));
            let registry = super::with_registry(Clone::clone);
            Self {
                previous,
                registry,
                _lock: lock,
            }
        }
    }

    impl Drop for CgroupRootEnv {
        fn drop(&mut self) {
            super::with_registry_mut(|registry| *registry = self.registry.clone());
            TEST_CGROUP_ROOT.with(|root| *root.borrow_mut() = self.previous.take());
        }
    }

    #[derive(Default)]
    struct FakeRunner {
        calls: Mutex<Vec<Vec<OsString>>>,
        results: Mutex<VecDeque<Result<String, String>>>,
    }
    impl FakeRunner {
        fn with(results: impl IntoIterator<Item = Result<String, String>>) -> Self {
            Self {
                results: Mutex::new(results.into_iter().collect()),
                ..Default::default()
            }
        }
    }
    impl Runner for FakeRunner {
        fn run(&self, program: &OsStr, args: &[OsString]) -> Result<String, String> {
            let mut call = vec![program.to_owned()];
            call.extend_from_slice(args);
            self.calls.lock().unwrap().push(call);
            self.results.lock().unwrap().pop_front().unwrap()
        }
    }

    #[test]
    fn systemd_adapter_reuses_unit_with_argv_only() {
        let runner = FakeRunner::with([Ok("/user.slice/axis.service\n".into())]);
        assert_eq!(
            systemd_root_with(&runner, "axis.service").unwrap(),
            PathBuf::from("/sys/fs/cgroup/user.slice/axis.service")
        );
        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0][0], "systemctl");
        assert!(!calls[0]
            .iter()
            .any(|arg| arg == OsStr::new("sh") || arg == OsStr::new("-c")));
    }

    #[test]
    fn systemd_adapter_creates_fixed_keeper_then_queries() {
        let runner = FakeRunner::with([
            Err("missing".into()),
            Ok(String::new()),
            Ok("/user.slice/axis.service".into()),
        ]);
        systemd_root_with(&runner, "axis.service").unwrap();
        let calls = runner.calls.lock().unwrap();
        assert_eq!(calls.len(), 3);
        assert_eq!(calls[1][0], "systemd-run");
        assert!(calls[1]
            .windows(2)
            .any(|args| args == [OsStr::new("Delegate=yes"), OsStr::new("--property")]));
        assert!(calls[1].ends_with(&[OsString::from("/usr/bin/sleep"), OsString::from("infinity")]));
    }

    #[test]
    fn systemd_adapter_rejects_invalid_path_and_propagates_failure() {
        let invalid = FakeRunner::with([Ok("../../tmp".into())]);
        assert!(systemd_root_with(&invalid, "axis.service").is_err());
        let failed = FakeRunner::with([Err("missing".into()), Err("auth denied".into())]);
        assert_eq!(
            systemd_root_with(&failed, "axis.service").unwrap_err(),
            "auth denied"
        );
    }

    #[test]
    fn names_are_strict_and_collision_free() {
        assert_eq!(encode("a/b"), "612f62");
        assert_eq!(decode("612f62").as_deref(), Some("a/b"));
        assert_eq!(decode("zz"), None);
        assert_ne!(encode("a/b"), encode("a-b"));
    }

    #[test]
    fn persisted_ownership_requires_current_unit_and_systemd_root() {
        let valid = ResourceOwnership {
            owned: true,
            unit: Some("axis-session-current.service".into()),
            root: Some("/sys/fs/cgroup/user.slice/axis-session-current.service".into()),
        };
        let runner = FakeRunner::with([Ok("/user.slice/axis-session-current.service\n".into())]);
        assert_eq!(
            restored_ownership_with(&runner, "axis-session-current.service", valid.clone()),
            valid
        );

        let foreign = ResourceOwnership {
            unit: Some("axis-session-tampered.service".into()),
            ..valid.clone()
        };
        assert_eq!(
            restored_ownership_with(
                &FakeRunner::default(),
                "axis-session-current.service",
                foreign
            ),
            ResourceOwnership::default()
        );

        let tampered_root = ResourceOwnership {
            root: Some("/sys/fs/cgroup/user.slice/foreign.service".into()),
            ..valid
        };
        let runner = FakeRunner::with([
            Ok("/user.slice/axis-session-current.service\n".into()),
            Ok("1\n".into()),
        ]);
        assert_eq!(
            restored_ownership_with(&runner, "axis-session-current.service", tampered_root),
            ResourceOwnership::default()
        );
        assert_eq!(runner.calls.lock().unwrap().len(), 2);
    }

    #[test]
    fn mixed_restore_order_never_erases_valid_shared_root() {
        let unit = session_unit();
        let root = PathBuf::from("/sys/fs/cgroup/validated-axis-test.service");
        with_registry_mut(|state| {
            state.unit = Some(unit.clone());
            state.root = Some(root.clone());
        });
        restore_workspace_resource_state("invalid", false, ResourceOwnership::default());
        restore_workspace_resource_state(
            "valid",
            false,
            ResourceOwnership {
                owned: true,
                unit: Some(unit.clone()),
                root: Some(root.clone()),
            },
        );
        let (_, restored) = workspace_resource_state("valid");
        assert!(restored.owned);
        assert_eq!(restored.unit, Some(unit));
        assert_eq!(restored.root, Some(root));
    }

    #[test]
    fn cleanup_stops_only_empty_current_owned_transient_unit() {
        let empty = FakeRunner::with([Ok("0\n".into()), Ok(String::new())]);
        cleanup_empty_owned_unit_with(&empty, "axis-session-current.service");
        let calls = empty.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[1][..3], ["systemctl", "--user", "stop"]);
        assert_eq!(calls[1][3], "axis-session-current.service");
        drop(calls);

        let nonempty = FakeRunner::with([Ok("1\n".into())]);
        cleanup_empty_owned_unit_with(&nonempty, "axis-session-current.service");
        assert_eq!(nonempty.calls.lock().unwrap().len(), 1);

        let foreign = ResourceOwnership {
            owned: true,
            unit: Some("foreign.service".into()),
            root: Some("/sys/fs/cgroup/user.slice/foreign.service".into()),
        };
        let runner = FakeRunner::default();
        assert_eq!(
            restored_ownership_with(&runner, "axis-session-current.service", foreign),
            ResourceOwnership::default()
        );
        assert!(runner.calls.lock().unwrap().is_empty());
    }
    #[test]
    fn policy_validation_is_enforced() {
        let policy = ResourcePolicyConfig {
            enabled: true,
            memory_high: Some(2),
            memory_max: Some(1),
            cpu_quota: None,
            tasks_max: None,
            ..Default::default()
        };
        assert!(policy.validate().is_err());
    }
    #[test]
    fn resource_restore_state_is_thread_local_under_parallel_repeats() {
        let threads = (0..8)
            .map(|index| {
                std::thread::spawn(move || {
                    for round in 0..64 {
                        let enabled = (index + round) % 2 == 0;
                        let workspace_id = format!("restore-{index}-{round}");
                        let _policy = ResourcePolicyTestGuard::set(ResourcePolicyConfig {
                            enabled,
                            ..Default::default()
                        });
                        restore_workspace_resource_state(
                            &workspace_id,
                            enabled,
                            ResourceOwnership::default(),
                        );
                        crate::workspace_lifecycle::restore(
                            &workspace_id,
                            crate::workspace_lifecycle::WorkspaceLifecycle::new(
                                round,
                                crate::workspace_lifecycle::LifecyclePolicy::default(),
                            ),
                        );
                        std::thread::yield_now();
                        assert_eq!(workspace_lifecycle_enabled(), enabled);
                        assert_eq!(workspace_resource_state(&workspace_id).0, enabled);
                        assert_eq!(
                            crate::workspace_lifecycle::state(&workspace_id, round)
                                .last_activity_unix,
                            round
                        );
                    }
                })
            })
            .collect::<Vec<_>>();
        for thread in threads {
            thread.join().unwrap();
        }
    }

    #[test]
    fn resource_policy_test_guard_restores_after_panic() {
        let original = workspace_lifecycle_enabled();
        let _ = std::panic::catch_unwind(|| {
            let _policy = ResourcePolicyTestGuard::set(ResourcePolicyConfig {
                enabled: !original,
                ..Default::default()
            });
            panic!("exercise panic restoration");
        });
        assert_eq!(workspace_lifecycle_enabled(), original);
    }

    #[test]
    fn two_panes_and_descendant_aggregate_and_stop_is_isolated() {
        if std::env::var_os("AXIS_LIVE_SYSTEMD_TEST").is_none() {
            eprintln!("skipped: set AXIS_LIVE_SYSTEMD_TEST=1 for live systemd cgroup integration");
            return;
        }
        axis_root().expect("AXIS_LIVE_SYSTEMD_TEST requires delegated systemd cgroup capabilities");
        let _policy = ResourcePolicyTestGuard::set(ResourcePolicyConfig {
            enabled: true,
            memory_high: Some(256 * 1024 * 1024),
            memory_max: Some(512 * 1024 * 1024),
            cpu_quota: Some(100),
            tasks_max: Some(64),
            ..Default::default()
        });
        use portable_pty::{native_pty_system, CommandBuilder, PtySize};
        let suffix = format!("resource-test-{}", std::process::id());
        let first = format!("{suffix}-first");
        let second = format!("{suffix}-second");
        let spawn = |workspace: &str, pane: &str| {
            let mut cmd = CommandBuilder::new("/bin/sh");
            cmd.args(["-c", "sleep 30 & wait"]);
            prepare_pane(&mut cmd, workspace, pane);
            let pair = native_pty_system()
                .openpty(PtySize {
                    rows: 2,
                    cols: 2,
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .expect("pty");
            let child = pair.slave.spawn_command(cmd).expect("spawn");
            (pair, child)
        };
        let sentinel_dir = std::env::temp_dir().join(&suffix);
        std::fs::create_dir_all(&sentinel_dir).unwrap();
        let owned_sentinel = sentinel_dir.join("owned-survives");
        let other_sentinel = sentinel_dir.join("other-survives");
        let foreign_sentinel = sentinel_dir.join("foreign-survives");
        std::fs::write(&owned_sentinel, "owned").unwrap();
        std::fs::write(&other_sentinel, "other").unwrap();
        std::fs::write(&foreign_sentinel, "foreign").unwrap();

        let (_a, mut a) = spawn(&first, "one");
        let (_b, mut b) = spawn(&first, "two");
        let (_other, mut other) = spawn(&second, "one");
        let mut foreign = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(50));
        let usage = workspace_resources(&first);
        assert!(
            usage.measurement && usage.enforcement && usage.stop,
            "AXIS_LIVE_SYSTEMD_TEST requires measurement, enforcement, and stop capabilities: {usage:?}"
        );
        assert_eq!(usage.pane_count, 2);
        assert!(usage.process_count.is_some_and(|count| count >= 4));
        assert_eq!(
            std::fs::read_to_string(workspace_path(&first).unwrap().join("memory.max"))
                .unwrap()
                .trim(),
            "536870912"
        );
        stop_workspace(&first).expect("owned stop");
        let _ = a.wait();
        let _ = b.wait();
        assert_eq!(
            unsafe { libc::kill(other.process_id().unwrap() as i32, 0) },
            0
        );
        assert!(foreign.try_wait().unwrap().is_none());
        assert_eq!(std::fs::read_to_string(&owned_sentinel).unwrap(), "owned");
        assert_eq!(std::fs::read_to_string(&other_sentinel).unwrap(), "other");
        assert_eq!(
            std::fs::read_to_string(&foreign_sentinel).unwrap(),
            "foreign"
        );
        let _ = other.kill();
        let _ = foreign.kill();
        let _ = other.wait();
        let _ = foreign.wait();
        std::fs::remove_dir_all(sentinel_dir).unwrap();
    }

    #[test]
    fn missing_live_config_restores_default_governance_and_clears_limits() {
        let _config_lock = crate::config::test_config_env_lock().lock().unwrap();
        let root =
            std::env::temp_dir().join(format!("axis-missing-config-cgroup-{}", std::process::id()));
        let config_path = root.join("config.toml");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for (name, value) in [
            ("cgroup.procs", ""),
            ("cgroup.controllers", "cpu memory pids"),
            ("cgroup.subtree_control", ""),
        ] {
            std::fs::write(root.join(name), value).unwrap();
        }
        let _env = CgroupRootEnv::set(&root);
        unsafe { std::env::set_var(crate::config::CONFIG_PATH_ENV_VAR, &config_path) };
        std::fs::write(
            &config_path,
            "[resources]\nenabled = true\nmemory_max = 4096\nidle_timeout = 10\ngrace = 20\n",
        )
        .unwrap();
        crate::config::load_live_config().unwrap();
        let mut command = portable_pty::CommandBuilder::new("/bin/true");
        prepare_pane(&mut command, "configured", "pane");
        let workspace = workspace_path("configured").unwrap();
        std::fs::write(workspace.join("cpu.stat"), "usage_usec 0").unwrap();
        assert_eq!(
            std::fs::read_to_string(workspace.join("memory.max")).unwrap(),
            "4096"
        );

        std::fs::remove_file(&config_path).unwrap();
        let loaded = crate::config::load_live_config().unwrap();
        assert_eq!(loaded.config.resources, ResourcePolicyConfig::default());
        assert!(!workspace_lifecycle_enabled());
        assert_eq!(
            std::fs::read_to_string(workspace.join("memory.max")).unwrap(),
            "max"
        );

        unsafe { std::env::remove_var(crate::config::CONFIG_PATH_ENV_VAR) };
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn fake_cgroup_stop_writes_only_owned_group_and_preserves_files() {
        let root = std::env::temp_dir().join(format!("axis-fake-cgroup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for (name, value) in [
            ("cgroup.procs", ""),
            ("cgroup.controllers", "cpu memory pids"),
            ("cgroup.subtree_control", ""),
        ] {
            std::fs::write(root.join(name), value).unwrap();
        }
        let _env = CgroupRootEnv::set(&root);
        let _policy = ResourcePolicyTestGuard::set(ResourcePolicyConfig::default());
        let mut command = portable_pty::CommandBuilder::new("/bin/true");
        prepare_pane(&mut command, "owned", "pane");
        let owned = workspace_path("owned").unwrap();
        std::fs::write(owned.join("cpu.stat"), "usage_usec 0").unwrap();
        let attributed = workspace_resources("owned");
        assert!(attributed.measurement);
        assert!(!attributed.enforcement);
        configure_workspace_resources(ResourcePolicyConfig {
            enabled: true,
            memory_max: Some(4096),
            ..Default::default()
        });
        assert!(workspace_resources("owned").enforcement);
        configure_workspace_resources(ResourcePolicyConfig {
            enabled: true,
            ..Default::default()
        });
        assert_eq!(
            std::fs::read_to_string(owned.join("memory.max")).unwrap(),
            "max"
        );
        assert!(workspace_resources("owned").enforcement);
        std::fs::remove_file(owned.join("memory.max")).unwrap();
        std::fs::create_dir(owned.join("memory.max")).unwrap();
        configure_workspace_resources(ResourcePolicyConfig {
            enabled: true,
            memory_max: Some(4096),
            ..Default::default()
        });
        let failed = workspace_resources("owned");
        assert!(!failed.enforcement);
        assert!(failed
            .placement_error
            .is_some_and(|error| error.contains("failed to apply memory.max")));
        std::fs::remove_dir(owned.join("memory.max")).unwrap();
        std::fs::write(owned.join("memory.max"), "max").unwrap();
        let other = workspace_path("other").unwrap();
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(owned.join("cgroup.kill"), "0").unwrap();
        std::fs::write(other.join("cgroup.kill"), "0").unwrap();

        let orphan_id = "restored-orphan".to_string();
        let orphan = workspace_path(&orphan_id).unwrap();
        std::fs::create_dir_all(&orphan).unwrap();
        std::fs::write(orphan.join("cgroup.events"), "populated 1\n").unwrap();
        std::fs::write(orphan.join("cgroup.kill"), "0").unwrap();
        let unknown = workspace_path("unknown-orphan").unwrap();
        std::fs::create_dir_all(&unknown).unwrap();
        std::fs::write(unknown.join("cgroup.events"), "populated 1\n").unwrap();
        std::fs::write(unknown.join("cgroup.kill"), "0").unwrap();
        let empty = workspace_path("empty-owned-orphan").unwrap();
        std::fs::create_dir_all(&empty).unwrap();

        // Model restore ordering: ownership metadata is absent, namespace
        // reconciliation runs, and only then does restore try to spawn a pane.
        restore_workspace_resource_state(&orphan_id, false, ResourceOwnership::default());
        reconcile_workspace_resources(std::slice::from_ref(&orphan_id)).unwrap();
        let mut restored_pane = portable_pty::CommandBuilder::new("/bin/true");
        prepare_pane(&mut restored_pane, &orphan_id, "restored-pane");

        assert!(!empty.exists());
        assert!(!orphan
            .join(format!("pane-{}", encode("restored-pane")))
            .exists());
        assert!(workspace_resources(&orphan_id)
            .placement_error
            .is_some_and(|error| error.contains("explicit stop/recreate")));
        let lifecycle = crate::workspace_lifecycle::state(
            &orphan_id,
            crate::workspace_lifecycle::unix_now().saturating_add(u64::MAX / 2),
        );
        assert_eq!(
            lifecycle.phase,
            crate::workspace_lifecycle::LifecyclePhase::PreservedOrphan
        );
        assert!(lifecycle
            .preservation_reason
            .is_some_and(|reason| reason.contains("orphan")));
        assert!(lifecycle.deadline_unix.is_none());
        stop_workspace(&orphan_id).unwrap();
        assert_eq!(
            std::fs::read_to_string(orphan.join("cgroup.kill")).unwrap(),
            "1"
        );
        assert!(stop_workspace("unknown-orphan")
            .unwrap_err()
            .contains("not in Axis ownership registry"));
        assert_eq!(
            std::fs::read_to_string(unknown.join("cgroup.kill")).unwrap(),
            "0"
        );

        let source_sentinel = root.join("source-sentinel");
        let other_sentinel = root.join("other-sentinel");
        std::fs::write(&source_sentinel, "source").unwrap();
        std::fs::write(&other_sentinel, "other").unwrap();

        stop_workspace("owned").unwrap();

        assert_eq!(
            std::fs::read_to_string(owned.join("cgroup.kill")).unwrap(),
            "1"
        );
        assert_eq!(
            std::fs::read_to_string(other.join("cgroup.kill")).unwrap(),
            "0"
        );
        assert_eq!(std::fs::read_to_string(source_sentinel).unwrap(), "source");
        assert_eq!(std::fs::read_to_string(other_sentinel).unwrap(), "other");
        crate::workspace_lifecycle::remove(&orphan_id);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unsupported_is_truthful() {
        let root = std::env::temp_dir().join(format!("axis-missing-cgroup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for (name, value) in [
            ("cgroup.procs", ""),
            ("cgroup.controllers", "cpu memory pids"),
            ("cgroup.subtree_control", ""),
        ] {
            std::fs::write(root.join(name), value).unwrap();
        }
        let _env = CgroupRootEnv::set(&root);
        let _policy = ResourcePolicyTestGuard::set(ResourcePolicyConfig {
            enabled: true,
            ..Default::default()
        });
        let usage = workspace_resources("w");
        assert!(!usage.supported);
        assert!(!usage.measurement && !usage.enforcement && !usage.stop);
        assert!(usage
            .reason
            .is_some_and(|reason| reason.contains("not ready")));
        assert!(usage.cpu_usec.is_none());
        std::fs::remove_dir_all(root).unwrap();
    }
}
