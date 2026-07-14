use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crate::api::schema::{WorkspaceCandidate, WorkspaceCandidateSource, WorkspaceCandidatesParams};

pub const MAX_CANDIDATES: usize = 256;
pub const ZOXIDE_SUPPORTED: bool = cfg!(unix);
pub const MAX_ROOTS: usize = 32;
pub const MAX_DEPTH: usize = 4;
const MAX_DIRECTORY_ENTRIES: usize = 1_024;
const MAX_DISCOVERY_WORK: usize = 8_192;
const MAX_DISCOVERY_TIME: Duration = Duration::from_millis(250);
const MAX_ZOXIDE_OUTPUT_BYTES: usize = 64 * 1024;
const ZOXIDE_TIMEOUT: Duration = Duration::from_millis(500);
const ZOXIDE_CLEANUP_TIMEOUT: Duration = Duration::from_millis(250);

pub fn discover(params: WorkspaceCandidatesParams) -> Result<Vec<WorkspaceCandidate>, String> {
    discover_with_zoxide(params, |roots, limit, seen, out| {
        append_zoxide(
            Command::new("zoxide").args(["query", "-ls"]),
            roots,
            limit,
            seen,
            out,
        );
    })
}

fn discover_with_zoxide(
    params: WorkspaceCandidatesParams,
    run_zoxide: impl FnOnce(&[PathBuf], usize, &mut HashSet<PathBuf>, &mut Vec<WorkspaceCandidate>),
) -> Result<Vec<WorkspaceCandidate>, String> {
    let limit = params.limit.unwrap_or(100).min(MAX_CANDIDATES);
    let depth = params.max_depth.unwrap_or(2).min(MAX_DEPTH);
    if params.roots.len() > MAX_ROOTS {
        return Err(format!("at most {MAX_ROOTS} discovery roots are allowed"));
    }
    let roots = params
        .roots
        .iter()
        .map(|root| canonical_directory(root))
        .collect::<Result<Vec<_>, _>>()?;

    let mut candidates = Vec::new();
    let mut seen = HashSet::new();
    if ZOXIDE_SUPPORTED && params.zoxide && limit > 0 {
        run_zoxide(&roots, limit, &mut seen, &mut candidates);
    }
    for root in roots {
        walk_root(&root, depth, limit, &mut seen, &mut candidates);
        if candidates.len() == limit {
            break;
        }
    }
    Ok(candidates)
}

fn canonical_directory(raw: &str) -> Result<PathBuf, String> {
    let path = fs::canonicalize(raw).map_err(|err| format!("cannot resolve {raw:?}: {err}"))?;
    path.is_dir()
        .then_some(path)
        .ok_or_else(|| format!("discovery root {raw:?} is not a directory"))
}

fn walk_root(
    root: &Path,
    max_depth: usize,
    limit: usize,
    seen: &mut HashSet<PathBuf>,
    out: &mut Vec<WorkspaceCandidate>,
) {
    let mut queue = VecDeque::from([(root.to_path_buf(), 0usize)]);
    let started = Instant::now();
    let mut work = 0;
    while let Some((path, depth)) = queue.pop_front() {
        if out.len() == limit
            || work >= MAX_DISCOVERY_WORK
            || started.elapsed() >= MAX_DISCOVERY_TIME
        {
            return;
        }
        if seen.insert(path.clone()) {
            out.push(candidate(
                path.clone(),
                WorkspaceCandidateSource::Directory,
                None,
            ));
        }
        if depth == max_depth {
            continue;
        }
        let Ok(entries) = fs::read_dir(&path) else {
            continue;
        };
        // Read at most a fixed prefix, then sort that prefix for repeatable traversal.
        let mut children = Vec::new();
        for entry in entries.take(MAX_DIRECTORY_ENTRIES) {
            work += 1;
            if work > MAX_DISCOVERY_WORK || started.elapsed() >= MAX_DISCOVERY_TIME {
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

fn append_zoxide(
    command: &mut Command,
    roots: &[PathBuf],
    limit: usize,
    seen: &mut HashSet<PathBuf>,
    out: &mut Vec<WorkspaceCandidate>,
) {
    crate::platform::isolate_command_process_group(command);
    let Ok(mut child) = command.stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else {
        return;
    };
    let Some(mut stdout) = child.stdout.take() else {
        crate::platform::kill_command_process_group(&mut child);
        reap_until(&mut child, Instant::now() + ZOXIDE_CLEANUP_TIMEOUT);
        return;
    };
    let (sender, receiver) = mpsc::sync_channel(1);
    let reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = stdout
            .by_ref()
            .take((MAX_ZOXIDE_OUTPUT_BYTES + 1) as u64)
            .read_to_end(&mut bytes)
            .map(|_| bytes);
        let _ = sender.send(result);
    });
    let deadline = Instant::now() + ZOXIDE_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            _ => break None,
        }
    };
    let bytes = receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    if status.is_none() || bytes.is_err() {
        crate::platform::kill_command_process_group(&mut child);
        reap_until(&mut child, Instant::now() + ZOXIDE_CLEANUP_TIMEOUT);
    }
    let bytes = match bytes.or_else(|_| receiver.recv_timeout(ZOXIDE_CLEANUP_TIMEOUT)) {
        Ok(Ok(bytes)) => bytes,
        _ => return,
    };
    if reader.join().is_err()
        || !status.is_some_and(|status| status.success())
        || bytes.len() > MAX_ZOXIDE_OUTPUT_BYTES
    {
        return;
    }
    let text = String::from_utf8_lossy(&bytes);
    let mut ranked = text
        .lines()
        .filter_map(|line| {
            let (score, raw_path) = line.trim().split_once(char::is_whitespace)?;
            let score = score.parse::<f64>().ok()?;
            let path = fs::canonicalize(raw_path.trim()).ok()?;
            (score.is_finite() && path.is_dir() && roots.iter().any(|root| path.starts_with(root)))
                .then_some((score, path))
        })
        .collect::<Vec<_>>();
    ranked.sort_by(|(left, _), (right, _)| right.total_cmp(left));
    for (score, path) in ranked {
        if out.len() == limit {
            break;
        }
        if seen.insert(path.clone()) {
            out.push(candidate(
                path,
                WorkspaceCandidateSource::Zoxide,
                Some(score),
            ));
        }
    }
}

fn reap_until(child: &mut std::process::Child, deadline: Instant) {
    while Instant::now() < deadline {
        if child.try_wait().is_ok_and(|status| status.is_some()) {
            return;
        }
        thread::sleep(Duration::from_millis(10));
    }
}

fn candidate(
    path: PathBuf,
    source: WorkspaceCandidateSource,
    rank: Option<f64>,
) -> WorkspaceCandidate {
    WorkspaceCandidate {
        suggested_name: suggested_name(&path),
        path: path.to_string_lossy().into_owned(),
        source,
        rank,
    }
}

fn suggested_name(path: &Path) -> String {
    let fallback = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("workspace")
        .to_string();
    let dot_git = path.join(".git");
    if dot_git.is_dir() {
        return fallback;
    }
    let Ok(pointer) = fs::read_to_string(dot_git) else {
        return fallback;
    };
    let Some(git_dir) = pointer.trim().strip_prefix("gitdir:") else {
        return fallback;
    };
    let git_dir = Path::new(git_dir.trim());
    let git_dir = if git_dir.is_absolute() {
        git_dir.to_path_buf()
    } else {
        path.join(git_dir)
    };
    let components: Vec<_> = git_dir.components().collect();
    let Some(git_index) = components
        .iter()
        .position(|part| part.as_os_str() == ".git")
    else {
        return fallback;
    };
    let repo = components[..git_index]
        .iter()
        .collect::<PathBuf>()
        .file_name()
        .and_then(|name| name.to_str())
        .map(str::to_string);
    repo.map_or(fallback.clone(), |repo| format!("{repo}/{fallback}"))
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

    #[test]
    fn traversal_is_bounded_sorted_and_does_not_follow_symlinks() {
        let root = fixture();
        fs::create_dir_all(root.join("b/deep/hidden")).unwrap();
        fs::create_dir_all(root.join("a")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.join("b"), root.join("a/link")).unwrap();

        let found = discover(WorkspaceCandidatesParams {
            roots: vec![root.to_string_lossy().into_owned()],
            max_depth: Some(1),
            limit: None,
            zoxide: false,
        })
        .unwrap();
        let names: Vec<_> = found
            .iter()
            .map(|item| item.suggested_name.as_str())
            .collect();
        assert_eq!(
            names,
            vec![root.file_name().unwrap().to_str().unwrap(), "a", "b"]
        );
        assert!(found.iter().all(|item| !item.path.contains("link")));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn traversal_caps_entries_before_sorting() {
        let root = fixture();
        for index in 0..(MAX_DIRECTORY_ENTRIES + 100) {
            fs::create_dir(root.join(format!("child-{index:04}"))).unwrap();
        }
        let mut seen = HashSet::new();
        let mut found = Vec::new();
        walk_root(&root, 1, usize::MAX, &mut seen, &mut found);
        assert_eq!(found.len(), MAX_DIRECTORY_ENTRIES + 1);
        let mut paths: Vec<_> = found.into_iter().skip(1).map(|item| item.path).collect();
        let sorted = {
            let mut sorted = paths.clone();
            sorted.sort();
            sorted
        };
        assert_eq!(paths, sorted);
        paths.clear();
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_keeps_directory_discovery_but_never_spawns_zoxide() {
        let root = fixture();
        let found = discover_with_zoxide(
            WorkspaceCandidatesParams {
                roots: vec![root.to_string_lossy().into_owned()],
                max_depth: Some(0),
                limit: None,
                zoxide: true,
            },
            |_, _, _, _| panic!("zoxide must stay disabled without descendant containment"),
        )
        .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].source, WorkspaceCandidateSource::Directory);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn zoxide_failures_fall_back_and_hits_are_scoped_and_ranked() {
        let root = fixture();
        let spaced = root.join("spaced project");
        let other = root.join("other project");
        let outside = fixture();
        fs::create_dir_all(&spaced).unwrap();
        fs::create_dir_all(&other).unwrap();
        let params = || WorkspaceCandidatesParams {
            roots: vec![root.to_string_lossy().into_owned()],
            max_depth: Some(0),
            limit: None,
            zoxide: true,
        };

        for mut command in [Command::new(root.join("missing-zoxide")), {
            let mut command = Command::new("sh");
            command.args(["-c", "exit 1"]);
            command
        }] {
            let found = discover_with_zoxide(params(), |roots, limit, seen, out| {
                append_zoxide(&mut command, roots, limit, seen, out);
            })
            .unwrap();
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].source, WorkspaceCandidateSource::Directory);
        }

        let output = format!(
            "7 {}\n99 {}\n42.5  {}\n",
            other.display(),
            outside.display(),
            spaced.display()
        );
        let mut command = Command::new("printf");
        command.arg("%s").arg(output);
        let found = discover_with_zoxide(params(), |roots, limit, seen, out| {
            append_zoxide(&mut command, roots, limit, seen, out);
        })
        .unwrap();
        assert_eq!(found.len(), 3);
        assert_eq!(
            found[0].path,
            fs::canonicalize(&spaced).unwrap().to_string_lossy()
        );
        assert_eq!(found[0].rank, Some(42.5));
        assert_eq!(
            found[1].path,
            fs::canonicalize(&other).unwrap().to_string_lossy()
        );
        assert_eq!(found[1].rank, Some(7.0));
        assert_eq!(found[2].source, WorkspaceCandidateSource::Directory);
        assert!(found
            .iter()
            .all(|candidate| candidate.path != outside.to_string_lossy()));
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(outside).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn zoxide_output_and_runtime_are_bounded() {
        let root = fixture();
        let params = || WorkspaceCandidatesParams {
            roots: vec![root.to_string_lossy().into_owned()],
            max_depth: Some(0),
            limit: None,
            zoxide: true,
        };

        let mut oversized = Command::new("sh");
        oversized.args(["-c", "head -c 65537 /dev/zero"]);
        let found = discover_with_zoxide(params(), |roots, limit, seen, out| {
            append_zoxide(&mut oversized, roots, limit, seen, out);
        })
        .unwrap();
        assert_eq!(found.len(), 1);

        let mut hanging = Command::new("sh");
        hanging.args(["-c", "exec sleep 10"]);
        let started = Instant::now();
        let found = discover_with_zoxide(params(), |roots, limit, seen, out| {
            append_zoxide(&mut hanging, roots, limit, seen, out);
        })
        .unwrap();
        assert_eq!(found.len(), 1);
        assert!(started.elapsed() < Duration::from_secs(2));
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn zoxide_timeout_kills_descendants_holding_stdout() {
        let root = fixture();
        let pid_file = root.join("descendant.pid");
        let mut command = Command::new("sh");
        command.arg("-c").arg(format!(
            "sleep 10 & echo $! > '{}'",
            pid_file.to_string_lossy().replace('\'', "'\\''")
        ));

        let started = Instant::now();
        append_zoxide(
            &mut command,
            std::slice::from_ref(&root),
            1,
            &mut HashSet::new(),
            &mut Vec::new(),
        );
        assert!(started.elapsed() < Duration::from_secs(2));

        let pid: libc::pid_t = fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let gone = (0..50).any(|_| {
            if unsafe { libc::kill(pid, 0) } < 0
                && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
            {
                true
            } else {
                thread::sleep(Duration::from_millis(10));
                false
            }
        });
        assert!(gone, "zoxide descendant {pid} survived timeout cleanup");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn canonical_roots_deduplicate_and_linked_worktrees_get_repo_names() {
        let root = fixture();
        let repo = root.join("repo");
        let worktree = root.join("feature");
        fs::create_dir_all(repo.join(".git/worktrees/feature")).unwrap();
        fs::create_dir_all(&worktree).unwrap();
        fs::write(
            worktree.join(".git"),
            format!("gitdir: {}/.git/worktrees/feature\n", repo.display()),
        )
        .unwrap();

        let found = discover(WorkspaceCandidatesParams {
            roots: vec![
                worktree.to_string_lossy().into_owned(),
                worktree.to_string_lossy().into_owned(),
            ],
            max_depth: Some(0),
            limit: None,
            zoxide: false,
        })
        .unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].suggested_name, "repo/feature");
        fs::remove_dir_all(root).unwrap();
    }
}
