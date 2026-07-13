#[cfg(not(test))]
use std::sync::{Mutex, OnceLock};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    process::Command,
};

use serde::{Deserialize, Serialize};

pub const MAX_TRACKED_WORKSPACES: usize = 1024;
pub const DEFAULT_IDLE_SECONDS: u64 = 24 * 60 * 60;
pub const DEFAULT_WARNING_SECONDS: u64 = 60 * 60;
pub const RETRY_SECONDS: u64 = 5 * 60;
pub const POPULATED_ORPHAN_PRESERVATION_REASON: &str =
    "populated orphan process group preserved; explicit validated stop required";

pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LifecyclePhase {
    Active,
    Idle,
    Warning,
    Eligible,
    Collecting,
    Stopped,
    PreservedOrphan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct LifecyclePolicy {
    pub idle_seconds: u64,
    pub warning_seconds: u64,
}
impl Default for LifecyclePolicy {
    fn default() -> Self {
        Self {
            idle_seconds: DEFAULT_IDLE_SECONDS,
            warning_seconds: DEFAULT_WARNING_SECONDS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkspaceLifecycle {
    pub phase: LifecyclePhase,
    pub last_activity_unix: u64,
    pub deadline_unix: Option<u64>,
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explicit_pin: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preservation_reason: Option<String>,
    #[serde(default)]
    pub retry_count: u32,
}
impl WorkspaceLifecycle {
    pub fn new(now: u64, policy: LifecyclePolicy) -> Self {
        Self::new_with_default_pin(now, policy, false)
    }
    fn new_with_default_pin(now: u64, policy: LifecyclePolicy, pinned: bool) -> Self {
        Self {
            phase: LifecyclePhase::Active,
            last_activity_unix: now,
            deadline_unix: (!pinned).then_some(now.saturating_add(policy.idle_seconds)),
            pinned,
            explicit_pin: None,
            preservation_reason: None,
            retry_count: 0,
        }
    }
    pub fn renew(&mut self, now: u64, policy: LifecyclePolicy) {
        if self.phase == LifecyclePhase::PreservedOrphan {
            return;
        }
        self.phase = LifecyclePhase::Active;
        self.last_activity_unix = now;
        self.deadline_unix = Some(now.saturating_add(policy.idle_seconds));
        self.preservation_reason = None;
        self.retry_count = 0;
    }
    pub fn pin(&mut self, value: bool, now: u64, policy: LifecyclePolicy) {
        if self.phase == LifecyclePhase::PreservedOrphan {
            return;
        }
        self.explicit_pin = Some(value);
        self.apply_pin(value, now, policy);
    }
    fn apply_pin(&mut self, value: bool, now: u64, policy: LifecyclePolicy) {
        self.pinned = value;
        if value {
            self.phase = LifecyclePhase::Active;
            self.deadline_unix = None;
        } else {
            self.renew(now, policy);
        }
    }
    pub fn extend(&mut self, now: u64, seconds: u64) {
        if self.phase == LifecyclePhase::PreservedOrphan {
            return;
        }
        self.phase = LifecyclePhase::Warning;
        self.deadline_unix = Some(now.saturating_add(seconds));
        self.preservation_reason = None;
    }
    pub fn reconcile(
        &mut self,
        now: u64,
        policy: LifecyclePolicy,
        authoritative_active: bool,
    ) -> Vec<WorkspaceLifecycle> {
        if self.phase == LifecyclePhase::PreservedOrphan {
            return Vec::new();
        }
        let before = self.clone();
        if self.pinned || authoritative_active {
            if authoritative_active {
                self.renew(now, policy);
            } else {
                self.deadline_unix = None;
            }
            return if before != *self {
                vec![self.clone()]
            } else {
                Vec::new()
            };
        }
        // There are only three deadline transitions. Return each snapshot so
        // restart catch-up remains bounded without hiding observable phases.
        let mut transitions = Vec::with_capacity(3);
        for _ in 0..3 {
            let Some(deadline) = self.deadline_unix.filter(|deadline| now >= *deadline) else {
                break;
            };
            match self.phase {
                LifecyclePhase::Active => {
                    self.phase = LifecyclePhase::Idle;
                    self.deadline_unix = Some(deadline);
                }
                LifecyclePhase::Idle => {
                    self.phase = LifecyclePhase::Warning;
                    self.deadline_unix = Some(deadline.saturating_add(policy.warning_seconds));
                }
                LifecyclePhase::Warning => {
                    self.phase = LifecyclePhase::Eligible;
                    self.deadline_unix = Some(deadline);
                }
                LifecyclePhase::Eligible
                | LifecyclePhase::Collecting
                | LifecyclePhase::Stopped
                | LifecyclePhase::PreservedOrphan => break,
            }
            transitions.push(self.clone());
        }
        transitions
    }
    pub fn preserve(&mut self, now: u64, reason: String) {
        self.phase = LifecyclePhase::Warning;
        self.preservation_reason = Some(reason);
        self.retry_count = self.retry_count.saturating_add(1);
        let shift = self.retry_count.min(6);
        self.deadline_unix = Some(now.saturating_add(RETRY_SECONDS.saturating_mul(1u64 << shift)));
    }
    pub fn preserve_populated_orphan(&mut self) {
        self.phase = LifecyclePhase::PreservedOrphan;
        self.deadline_unix = None;
        self.pinned = false;
        self.explicit_pin = None;
        self.preservation_reason = Some(POPULATED_ORPHAN_PRESERVATION_REASON.into());
        self.retry_count = 0;
    }
}

#[derive(Default)]
struct Registry {
    policy: LifecyclePolicy,
    default_pinning: bool,
    entries: HashMap<String, WorkspaceLifecycle>,
}
#[cfg(not(test))]
static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
#[cfg(not(test))]
fn with_registry<R>(f: impl FnOnce(&Registry) -> R) -> R {
    f(&REGISTRY
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner()))
}
#[cfg(not(test))]
fn with_registry_mut<R>(f: impl FnOnce(&mut Registry) -> R) -> R {
    f(&mut REGISTRY
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner()))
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

#[cfg(target_os = "linux")]
pub fn configure(policy: LifecyclePolicy, pinning: bool, now: u64) {
    with_registry_mut(|registry| {
        registry.policy = policy;
        registry.default_pinning = pinning;
        for state in registry.entries.values_mut() {
            if state.phase != LifecyclePhase::PreservedOrphan && state.explicit_pin.is_none() {
                state.apply_pin(pinning, now, policy);
            }
        }
    });
}

pub fn restore(id: &str, state: WorkspaceLifecycle) {
    with_registry_mut(|registry| {
        if registry.entries.contains_key(id) || registry.entries.len() < MAX_TRACKED_WORKSPACES {
            registry.entries.insert(id.into(), state);
        }
    });
}

pub fn remove(id: &str) {
    with_registry_mut(|registry| {
        registry.entries.remove(id);
    });
}

/// Keep lifecycle state exactly aligned with live workspaces. Sorted admission
/// makes an over-capacity restore deterministic and never creates hidden state.
pub fn synchronize_live(ids: impl IntoIterator<Item = String>, now: u64) {
    let mut ids = ids.into_iter().collect::<Vec<_>>();
    ids.sort();
    ids.dedup();
    ids.truncate(MAX_TRACKED_WORKSPACES);
    let admitted = ids.iter().cloned().collect::<HashSet<_>>();
    with_registry_mut(|registry| {
        registry.entries.retain(|id, _| admitted.contains(id));
        let policy = registry.policy;
        let default_pinning = registry.default_pinning;
        for id in ids {
            registry.entries.entry(id).or_insert_with(|| {
                WorkspaceLifecycle::new_with_default_pin(now, policy, default_pinning)
            });
        }
    });
}

pub fn state(id: &str, now: u64) -> WorkspaceLifecycle {
    with_registry_mut(|registry| {
        let policy = registry.policy;
        if !registry.entries.contains_key(id) && registry.entries.len() < MAX_TRACKED_WORKSPACES {
            registry.entries.insert(
                id.into(),
                WorkspaceLifecycle::new_with_default_pin(now, policy, registry.default_pinning),
            );
        }
        registry
            .entries
            .get(id)
            .cloned()
            .unwrap_or_else(|| WorkspaceLifecycle::new(now, policy))
    })
}
pub fn update(
    id: &str,
    f: impl FnOnce(&mut WorkspaceLifecycle, LifecyclePolicy),
) -> Option<WorkspaceLifecycle> {
    with_registry_mut(|registry| {
        let policy = registry.policy;
        let state = registry.entries.get_mut(id)?;
        f(state, policy);
        Some(state.clone())
    })
}
pub fn next_deadline() -> Option<u64> {
    with_registry(|registry| {
        registry
            .entries
            .values()
            .filter(|state| !state.pinned && state.phase != LifecyclePhase::PreservedOrphan)
            .filter_map(|s| s.deadline_unix)
            .min()
    })
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitPreservation {
    Clean,
    Preserve(String),
}
pub fn inspect_git_fresh(path: &Path) -> GitPreservation {
    let run = |args: &[&str]| Command::new("git").arg("-C").arg(path).args(args).output();
    let status = match run(&["status", "--porcelain=v1", "--untracked-files=normal"]) {
        Ok(v) if v.status.success() => v,
        Ok(v) if String::from_utf8_lossy(&v.stderr).contains("not a git repository") => {
            return GitPreservation::Clean
        }
        _ => return GitPreservation::Preserve("git status unknown; collection refused".into()),
    };
    if !status.stdout.is_empty() {
        return GitPreservation::Preserve("dirty or untracked files preserved".into());
    }
    let upstream = match run(&[
        "rev-parse",
        "--abbrev-ref",
        "--symbolic-full-name",
        "@{upstream}",
    ]) {
        Ok(v) if v.status.success() => v,
        Ok(_) => {
            return GitPreservation::Preserve(
                "upstream unknown; unpushed work cannot be excluded".into(),
            )
        }
        Err(_) => {
            return GitPreservation::Preserve("git status unknown; collection refused".into())
        }
    };
    let upstream = String::from_utf8_lossy(&upstream.stdout);
    let upstream = upstream.trim();
    match run(&["rev-list", "--count", &format!("{upstream}..HEAD")]) {
        Ok(v) if v.status.success() && String::from_utf8_lossy(&v.stdout).trim() == "0" => {
            GitPreservation::Clean
        }
        Ok(v) if v.status.success() => {
            GitPreservation::Preserve("unpushed commits preserved".into())
        }
        _ => GitPreservation::Preserve("ahead status unknown; collection refused".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn absolute_time_transition_and_renewal() {
        let p = LifecyclePolicy {
            idle_seconds: 10,
            warning_seconds: 5,
        };
        let mut s = WorkspaceLifecycle::new(100, p);
        assert_eq!(s.deadline_unix, Some(110));
        s.reconcile(110, p, false);
        assert_eq!(s.phase, LifecyclePhase::Warning);
        assert_eq!(s.deadline_unix, Some(115));
        s.reconcile(115, p, false);
        assert_eq!(s.phase, LifecyclePhase::Eligible);
        s.renew(200, p);
        assert_eq!(
            (s.phase, s.deadline_unix),
            (LifecyclePhase::Active, Some(210))
        );
    }
    #[test]
    fn restart_reconciles_all_overdue_transitions_once() {
        let p = LifecyclePolicy {
            idle_seconds: 10,
            warning_seconds: 5,
        };
        let mut s = WorkspaceLifecycle::new(100, p);
        assert_eq!(
            s.reconcile(999, p, false)
                .into_iter()
                .map(|state| state.phase)
                .collect::<Vec<_>>(),
            [
                LifecyclePhase::Idle,
                LifecyclePhase::Warning,
                LifecyclePhase::Eligible,
            ]
        );
        assert_eq!(s.deadline_unix, Some(115));
    }

    #[test]
    fn pin_extend_and_backoff_are_bounded() {
        let p = LifecyclePolicy {
            idle_seconds: 10,
            warning_seconds: 5,
        };
        let mut s = WorkspaceLifecycle::new(0, p);
        s.pin(true, 1, p);
        assert_eq!(s.deadline_unix, None);
        s.pin(false, 2, p);
        s.extend(3, 7);
        assert_eq!(s.deadline_unix, Some(10));
        for _ in 0..20 {
            s.preserve(10, "dirty".into())
        }
        assert_eq!(s.retry_count, 20);
        assert_eq!(s.deadline_unix, Some(10 + RETRY_SECONDS * 64));
    }
    #[test]
    fn config_default_never_overwrites_explicit_pins_and_applies_to_unset_records() {
        let policy = LifecyclePolicy::default();
        configure(policy, false, 1);
        restore("manual-pin", WorkspaceLifecycle::new(1, policy));
        update("manual-pin", |state, policy| state.pin(true, 2, policy));
        restore("manual-unpin", WorkspaceLifecycle::new(1, policy));
        update("manual-unpin", |state, policy| state.pin(false, 2, policy));
        restore("unset", WorkspaceLifecycle::new(1, policy));

        configure(policy, true, 3);
        assert!(state("manual-pin", 3).pinned);
        assert!(!state("manual-unpin", 3).pinned);
        assert!(state("unset", 3).pinned);

        configure(policy, false, 4);
        assert!(state("manual-pin", 4).pinned);
        assert!(!state("manual-unpin", 4).pinned);
        assert!(!state("unset", 4).pinned);
        for id in ["manual-pin", "manual-unpin", "unset"] {
            remove(id);
        }
    }

    #[test]
    fn explicit_pin_source_survives_persistence() {
        let policy = LifecyclePolicy::default();
        let mut lifecycle = WorkspaceLifecycle::new(1, policy);
        lifecycle.pin(true, 2, policy);
        let json = serde_json::to_string(&lifecycle).unwrap();
        let restored: WorkspaceLifecycle = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.explicit_pin, Some(true));
        assert!(restored.pinned);
    }

    #[test]
    fn registry_has_one_deadline_and_capacity_bound() {
        let mut registry = Registry::default();
        for n in 0..MAX_TRACKED_WORKSPACES + 10 {
            if registry.entries.len() < MAX_TRACKED_WORKSPACES {
                registry.entries.insert(
                    format!("bounded-{n}"),
                    WorkspaceLifecycle::new(n as u64, registry.policy),
                );
            }
        }
        assert_eq!(registry.entries.len(), MAX_TRACKED_WORKSPACES);
        assert!(registry
            .entries
            .values()
            .filter_map(|state| state.deadline_unix)
            .min()
            .is_some());
    }
    #[test]
    fn fresh_git_check_preserves_dirty_untracked_ahead_and_unknown() {
        let repo = std::env::temp_dir().join(format!("axis-lifecycle-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&repo);
        std::fs::create_dir(&repo).unwrap();
        let git = |args: &[&str]| {
            let status = Command::new("git")
                .arg("-C")
                .arg(&repo)
                .args(args)
                .status()
                .unwrap();
            assert!(status.success(), "{args:?}");
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "axis@example.invalid"]);
        git(&["config", "user.name", "Axis Test"]);
        std::fs::write(repo.join("tracked"), "one").unwrap();
        git(&["add", "tracked"]);
        git(&["commit", "-qm", "initial"]);
        assert!(
            matches!(inspect_git_fresh(&repo),GitPreservation::Preserve(reason) if reason.contains("upstream unknown"))
        );
        let remote = repo.with_extension("bare");
        let _ = std::fs::remove_dir_all(&remote);
        assert!(Command::new("git")
            .args(["init", "--bare", "-q"])
            .arg(&remote)
            .status()
            .unwrap()
            .success());
        git(&["remote", "add", "origin", remote.to_str().unwrap()]);
        git(&["push", "-qu", "origin", "HEAD"]);
        assert_eq!(inspect_git_fresh(&repo), GitPreservation::Clean);
        std::fs::write(repo.join("tracked"), "two").unwrap();
        git(&["commit", "-qam", "ahead"]);
        assert!(
            matches!(inspect_git_fresh(&repo), GitPreservation::Preserve(reason) if reason.contains("unpushed"))
        );
        git(&["reset", "--hard", "@{upstream}"]);
        std::fs::write(repo.join("untracked"), "sentinel").unwrap();
        assert!(
            matches!(inspect_git_fresh(&repo),GitPreservation::Preserve(reason) if reason.contains("dirty or untracked"))
        );
        assert_eq!(
            std::fs::read_to_string(repo.join("untracked")).unwrap(),
            "sentinel"
        );
        assert!(
            matches!(inspect_git_fresh(&repo.join("missing")),GitPreservation::Preserve(reason) if reason.contains("unknown"))
        );
        std::fs::remove_dir_all(repo).unwrap();
        std::fs::remove_dir_all(remote).unwrap();
    }
}
