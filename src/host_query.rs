//! Host-local session queries shared by local callers and Axis Link adapters.

use crate::control_plane::{HostRequest, HostResult, SessionCandidate, SessionRecord, SessionRef};

const LOCAL_CONNECTION: &str = "local";

pub(crate) fn session_catalog() -> Result<(Vec<SessionRecord>, Vec<SessionCandidate>), String> {
    let mut records = crate::session::list_sessions()
        .map_err(|error| error.to_string())?
        .into_iter()
        .map(record)
        .map(|record| (record.reference.session.clone(), record))
        .collect::<std::collections::BTreeMap<_, _>>();
    let loaded = crate::config::Config::load();
    if loaded
        .invalid_sections
        .iter()
        .any(|section| matches!(section.as_str(), "sessions" | "discovery"))
    {
        return Err(loaded.diagnostics.join("; "));
    }
    let config = loaded.config;
    let mut configured_roots = std::collections::HashSet::new();
    for (name, configured) in config.sessions {
        if crate::session::validate_name(&name).is_err() {
            continue;
        }
        let root = crate::session::resolve_root(&configured.root)
            .unwrap_or_else(|_| crate::worktree::expand_tilde_absolute_path(&configured.root));
        configured_roots.insert(root.clone());
        let root = root.to_string_lossy().into_owned();
        records
            .entry(name.clone())
            .and_modify(|record| {
                record.configured = true;
                if let Some(stored) = &record.root {
                    record.root_conflict =
                        crate::worktree::canonical_or_original(std::path::Path::new(stored))
                            != crate::worktree::canonical_or_original(std::path::Path::new(&root));
                } else {
                    record.root = Some(root.clone());
                }
            })
            .or_insert_with(|| SessionRecord {
                reference: reference(&name),
                running: false,
                root: Some(root),
                configured: true,
                root_conflict: false,
            });
    }
    let mut sessions = records.into_values().collect::<Vec<_>>();
    sessions.truncate(crate::control_plane::MAX_CATALOG_SESSIONS);
    let mut known_roots = sessions
        .iter()
        .filter_map(|session| session.root.as_deref())
        .filter_map(|root| std::fs::canonicalize(root).ok())
        .collect::<std::collections::HashSet<_>>();
    known_roots.extend(configured_roots);
    let discovery = config.discovery.sessions;
    let roots = discovery
        .roots
        .iter()
        .map(|root| crate::worktree::expand_tilde_absolute_path(root))
        .filter(|root| root.is_dir())
        .collect::<Vec<_>>();
    let root_set = roots
        .iter()
        .filter_map(|root| std::fs::canonicalize(root).ok())
        .collect::<std::collections::HashSet<_>>();
    let mut candidates = if roots.is_empty() {
        Vec::new()
    } else {
        crate::workspace_discovery::discover(crate::api::schema::WorkspaceCandidatesParams {
            roots: roots
                .iter()
                .map(|root| root.to_string_lossy().into_owned())
                .collect(),
            max_depth: Some(discovery.max_depth),
            limit: Some(crate::workspace_discovery::MAX_CANDIDATES),
        })
        .unwrap_or_default()
        .into_iter()
        .filter(|candidate| {
            let path = std::path::PathBuf::from(&candidate.path);
            !root_set.contains(&path) && !known_roots.contains(&path)
        })
        .map(|candidate| SessionCandidate {
            suggested_name: candidate.suggested_name,
            root: candidate.path,
        })
        .collect()
    };
    candidates.truncate(crate::control_plane::MAX_CATALOG_SESSIONS);
    Ok((sessions, candidates))
}

pub(crate) fn inspect(session: &str) -> Result<SessionRecord, String> {
    let target = crate::session::parse_target_name(session)?;
    if !crate::session::session_exists(target.as_deref()) {
        return Err(format!("session {session} was not found"));
    }
    Ok(record(crate::session::session_info(target.as_deref())))
}

pub(crate) fn execute(action: HostRequest) -> Result<HostResult, String> {
    let session = match &action {
        HostRequest::SessionCreate { session, .. }
        | HostRequest::SessionStart { session }
        | HostRequest::SessionInspect { session }
        | HostRequest::SessionStop { session }
        | HostRequest::SessionReset { session }
        | HostRequest::SessionDelete { session } => session,
        _ => return Err("request is not a session action".into()),
    };
    let target = crate::session::parse_target_name(session)?;
    match action {
        HostRequest::SessionCreate { session, root } => {
            let configured = crate::config::Config::load()
                .config
                .sessions
                .get(&session)
                .map(|value| value.root.clone());
            let root = root
                .as_deref()
                .or(configured.as_deref())
                .map(crate::session::resolve_root)
                .transpose()?;
            crate::session::create_session(target.as_deref(), root.as_deref())
                .map(record)
                .map(|session| HostResult::SessionCreated { session })
                .map_err(|error| error.to_string())
        }
        HostRequest::SessionStart { session: _ } => {
            crate::session::start_existing_session(target.as_deref())
                .map(record)
                .map(|session| HostResult::SessionStarted { session })
                .map_err(|error| error.to_string())
        }
        HostRequest::SessionInspect { session } => {
            inspect(&session).map(|session| HostResult::SessionInspected { session })
        }
        HostRequest::SessionStop { session } => {
            if !crate::session::session_exists(target.as_deref()) {
                return Err(format!("session {session} was not found"));
            }
            let already_stopped = !crate::session::session_info(target.as_deref()).running;
            if !already_stopped {
                crate::session::stop_session(target.as_deref())
                    .map_err(|error| error.to_string())?;
            }
            Ok(HostResult::SessionStopped {
                session: reference(&session),
                already_stopped,
            })
        }
        HostRequest::SessionReset { session } => {
            if !crate::session::session_exists(target.as_deref()) {
                return Err(format!("session {session} was not found"));
            }
            let already_stopped = !crate::session::session_info(target.as_deref()).running;
            if !already_stopped {
                crate::session::stop_session(target.as_deref())
                    .map_err(|error| error.to_string())?;
            }
            crate::persist::clear_for(target.as_deref()).map_err(|error| error.to_string())?;
            Ok(HostResult::SessionReset {
                session: reference(&session),
                already_stopped,
            })
        }
        HostRequest::SessionDelete { session } => {
            if target.is_none() {
                return Err("default session metadata cannot be deleted".into());
            }
            let already_absent = !crate::session::session_exists(target.as_deref());
            if !already_absent {
                crate::session::delete_session(&session)?;
            }
            Ok(HostResult::SessionDeleted {
                session: reference(&session),
                already_absent,
            })
        }
        _ => unreachable!(),
    }
}

pub(crate) fn reference(session: &str) -> SessionRef {
    SessionRef {
        connection: LOCAL_CONNECTION.into(),
        session: session.into(),
    }
}

pub(crate) fn record(info: crate::session::SessionInfo) -> SessionRecord {
    let target = crate::session::parse_target_name(&info.name).ok().flatten();
    SessionRecord {
        reference: reference(&info.name),
        running: info.running,
        root: crate::session::stored_root(target.as_deref())
            .map(|root| root.to_string_lossy().into_owned()),
        configured: false,
        root_conflict: false,
    }
}
