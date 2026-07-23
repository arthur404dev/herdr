use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::api::schema::{WorkspaceCandidate, WorkspaceCandidatesParams};

pub const MAX_CANDIDATES: usize = 256;
pub const MAX_ROOTS: usize = 32;
pub const MAX_DEPTH: usize = 4;
const MAX_DIRECTORY_ENTRIES: usize = 1_024;
const MAX_DISCOVERY_WORK: usize = 8_192;
const MAX_DISCOVERY_TIME: Duration = Duration::from_millis(250);

struct RankedCandidate {
    candidate: WorkspaceCandidate,
    root_index: usize,
    depth: usize,
    is_git: bool,
}

pub fn discover(params: WorkspaceCandidatesParams) -> Result<Vec<WorkspaceCandidate>, String> {
    let limit = params.limit.unwrap_or(100).min(MAX_CANDIDATES);
    let max_depth = params.max_depth.unwrap_or(2).min(MAX_DEPTH);
    if params.roots.len() > MAX_ROOTS {
        return Err(format!("at most {MAX_ROOTS} discovery roots are allowed"));
    }
    let roots = params
        .roots
        .iter()
        .map(|root| canonical_directory(root))
        .collect::<Result<Vec<_>, _>>()?;

    let started = Instant::now();
    let mut work = 0;
    let mut seen = HashSet::new();
    let mut candidates = Vec::new();
    for (root_index, root) in roots.iter().enumerate() {
        walk_root(
            root,
            root_index,
            max_depth,
            started,
            &mut work,
            &mut seen,
            &mut candidates,
        );
        if candidates.len() == MAX_CANDIDATES
            || work >= MAX_DISCOVERY_WORK
            || started.elapsed() >= MAX_DISCOVERY_TIME
        {
            break;
        }
    }
    candidates.sort_by(|left, right| {
        left.root_index
            .cmp(&right.root_index)
            .then_with(|| right.is_git.cmp(&left.is_git))
            .then_with(|| left.depth.cmp(&right.depth))
            .then_with(|| {
                left.candidate
                    .suggested_name
                    .to_lowercase()
                    .cmp(&right.candidate.suggested_name.to_lowercase())
            })
            .then_with(|| {
                left.candidate
                    .path
                    .to_lowercase()
                    .cmp(&right.candidate.path.to_lowercase())
            })
            .then_with(|| left.candidate.path.cmp(&right.candidate.path))
    });
    Ok(candidates
        .into_iter()
        .take(limit)
        .map(|ranked| ranked.candidate)
        .collect())
}

fn canonical_directory(raw: &str) -> Result<PathBuf, String> {
    let path = fs::canonicalize(raw).map_err(|err| format!("cannot resolve {raw:?}: {err}"))?;
    path.is_dir()
        .then_some(path)
        .ok_or_else(|| format!("discovery root {raw:?} is not a directory"))
}

#[allow(clippy::too_many_arguments)] // The traversal budget stays explicit and local.
fn walk_root(
    root: &Path,
    root_index: usize,
    max_depth: usize,
    started: Instant,
    work: &mut usize,
    seen: &mut HashSet<PathBuf>,
    out: &mut Vec<RankedCandidate>,
) {
    let mut queue = VecDeque::from([(root.to_path_buf(), 0usize)]);
    while let Some((path, depth)) = queue.pop_front() {
        if out.len() == MAX_CANDIDATES
            || *work >= MAX_DISCOVERY_WORK
            || started.elapsed() >= MAX_DISCOVERY_TIME
        {
            return;
        }
        if seen.insert(path.clone()) {
            out.push(ranked_candidate(path.clone(), root_index, depth));
        }
        if depth == max_depth {
            continue;
        }
        let Ok(entries) = fs::read_dir(&path) else {
            continue;
        };
        let mut children = Vec::new();
        for entry in entries.take(MAX_DIRECTORY_ENTRIES) {
            *work += 1;
            if *work > MAX_DISCOVERY_WORK || started.elapsed() >= MAX_DISCOVERY_TIME {
                return;
            }
            let Ok(entry) = entry else { continue };
            if !entry.file_name().to_string_lossy().starts_with('.')
                && entry
                    .file_type()
                    .is_ok_and(|kind| kind.is_dir() && !kind.is_symlink())
            {
                children.push(entry.path());
            }
        }
        children.sort();
        queue.extend(children.into_iter().map(|child| (child, depth + 1)));
    }
}

fn ranked_candidate(path: PathBuf, root_index: usize, depth: usize) -> RankedCandidate {
    let (suggested_name, is_git) = suggested_name_and_git(&path);
    RankedCandidate {
        candidate: WorkspaceCandidate {
            suggested_name,
            path: path.to_string_lossy().into_owned(),
        },
        root_index,
        depth,
        is_git,
    }
}

fn suggested_name_and_git(path: &Path) -> (String, bool) {
    let fallback = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("workspace")
        .to_string();
    let dot_git = path.join(".git");
    if dot_git.is_dir() {
        return (fallback, true);
    }
    let Ok(pointer) = fs::read_to_string(dot_git) else {
        return (fallback, false);
    };
    let Some(git_dir) = pointer.trim().strip_prefix("gitdir:") else {
        return (fallback, false);
    };
    let git_dir = Path::new(git_dir.trim());
    let git_dir = if git_dir.is_absolute() {
        git_dir.to_path_buf()
    } else {
        path.join(git_dir)
    };
    if !git_dir.is_dir() {
        return (fallback, false);
    }
    let components: Vec<_> = git_dir.components().collect();
    let Some(git_index) = components
        .iter()
        .position(|part| part.as_os_str() == ".git")
    else {
        return (fallback, true);
    };
    let repo = components[..git_index]
        .iter()
        .collect::<PathBuf>()
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_string);
    (
        repo.map_or(fallback.clone(), |repo| format!("{repo}/{fallback}")),
        true,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "axis-candidates-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn params(
        roots: &[&Path],
        max_depth: usize,
        limit: Option<usize>,
    ) -> WorkspaceCandidatesParams {
        WorkspaceCandidatesParams {
            roots: roots
                .iter()
                .map(|root| root.to_string_lossy().into_owned())
                .collect(),
            max_depth: Some(max_depth),
            limit,
        }
    }

    #[test]
    fn root_order_is_authoritative_and_overlapping_roots_deduplicate() {
        let fixture = fixture();
        let first = fixture.join("z-first");
        let second = fixture.join("a-second");
        fs::create_dir_all(first.join("child")).unwrap();
        fs::create_dir_all(second.join(".git")).unwrap();

        let found = discover(params(&[&first, &second, &first], 1, None)).unwrap();
        let paths: Vec<_> = found.iter().map(|item| item.path.as_str()).collect();
        assert_eq!(paths.len(), 3);
        assert!(paths[0].starts_with(first.to_str().unwrap()));
        assert!(paths[1].starts_with(first.to_str().unwrap()));
        assert!(paths[2].starts_with(second.to_str().unwrap()));
        fs::remove_dir_all(fixture).unwrap();
    }

    #[test]
    fn git_and_worktree_candidates_precede_ordinary_directories() {
        let root = fixture();
        let repo = root.join("repo");
        let worktree = root.join("feature");
        fs::create_dir_all(repo.join(".git/worktrees/feature")).unwrap();
        fs::create_dir_all(&worktree).unwrap();
        fs::create_dir_all(root.join("ordinary")).unwrap();
        fs::write(
            worktree.join(".git"),
            format!("gitdir: {}/.git/worktrees/feature\n", repo.display()),
        )
        .unwrap();

        let found = discover(params(&[&root], 1, None)).unwrap();
        assert_eq!(found[0].suggested_name, "repo");
        assert_eq!(found[1].suggested_name, "repo/feature");
        assert_eq!(
            found[2].suggested_name,
            root.file_name().unwrap().to_str().unwrap()
        );
        assert_eq!(found[3].suggested_name, "ordinary");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn depth_then_folded_name_and_canonical_path_break_ties() {
        let root = fixture();
        fs::create_dir_all(root.join("b/deeper")).unwrap();
        fs::create_dir_all(root.join("A")).unwrap();
        fs::create_dir_all(root.join("a")).unwrap();

        let found = discover(params(&[&root], 2, None)).unwrap();
        let names: Vec<_> = found
            .iter()
            .map(|item| item.suggested_name.as_str())
            .collect();
        assert_eq!(names[0], root.file_name().unwrap().to_str().unwrap());
        assert_eq!(&names[1..4], &["A", "a", "b"]);
        assert_eq!(names[4], "deeper");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn requested_limit_is_applied_after_ranking() {
        let root = fixture();
        fs::create_dir_all(root.join("a-ordinary")).unwrap();
        fs::create_dir_all(root.join("z-repo/.git")).unwrap();

        let found = discover(params(&[&root], 1, Some(1))).unwrap();
        assert_eq!(found[0].suggested_name, "z-repo");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn traversal_is_bounded_and_does_not_follow_symlinks() {
        let root = fixture();
        fs::create_dir_all(root.join("b/deep/hidden")).unwrap();
        fs::create_dir_all(root.join("a")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("b"), root.join("a/link")).unwrap();

        let found = discover(params(&[&root], 1, None)).unwrap();
        assert_eq!(found.len(), 3);
        assert!(found.iter().all(|item| !item.path.contains("link")));
        assert!(found.iter().all(|item| !item.path.contains("deep")));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn traversal_caps_entries_and_candidates() {
        let root = fixture();
        for index in 0..(MAX_DIRECTORY_ENTRIES + 100) {
            fs::create_dir(root.join(format!("child-{index:04}"))).unwrap();
        }
        let found = discover(params(&[&root], 1, Some(MAX_CANDIDATES))).unwrap();
        assert_eq!(found.len(), MAX_CANDIDATES.min(MAX_DIRECTORY_ENTRIES + 1));
        fs::remove_dir_all(root).unwrap();
    }
}
