use crate::app::state::AppState;
use crate::protocol::axis_link_v1::generated::{self, delta, snapshot, Domain, Snapshot};
use crate::protocol::axis_link_v1::request::SystemClock;
use crate::protocol::axis_link_v1::runtime::{CanonicalRuntime, RuntimeError};
use crate::terminal::TerminalRuntimeRegistry;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

const MAX_EXPLICIT_PORTS: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
struct ExplicitPort {
    listener_id: [u8; 32],
    address: std::net::IpAddr,
    port: u16,
    family: generated::IpFamily,
    bind_scope: generated::BindScope,
    generation: u64,
}

#[derive(Default)]
struct PortState {
    explicit: BTreeMap<[u8; 32], ExplicitPort>,
    next_explicit_lifetime: u64,
    generations: BTreeMap<[u8; 32], u64>,
    active: BTreeMap<[u8; 32], Vec<u8>>,
    fingerprint: Vec<u8>,
    revision: u64,
    mappings: generated::PortMappingState,
}

static PORT_STATE: OnceLock<Mutex<BTreeMap<[u8; 16], PortState>>> = OnceLock::new();

fn port_state() -> &'static Mutex<BTreeMap<[u8; 16], PortState>> {
    PORT_STATE.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn with_port_state<T>(lineage: [u8; 16], f: impl FnOnce(&mut PortState) -> T) -> T {
    let mut states = port_state()
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    f(states.entry(lineage).or_default())
}

/// Narrow telemetry seam for the server's eventual stream-relay owner.
pub(crate) fn replace_port_mappings(
    server_lineage: [u8; 16],
    mappings: generated::PortMappingState,
) {
    with_port_state(server_lineage, |state| state.mappings = mappings);
}

pub(crate) fn port_mappings(server_lineage: [u8; 16]) -> generated::PortMappingState {
    with_port_state(server_lineage, |state| state.mappings.clone())
}

pub(crate) fn publish_port(
    server_lineage: [u8; 16],
    publish: &generated::PortPublish,
) -> Result<[u8; 32], generated::ErrorCode> {
    let address = publish
        .local_address
        .parse::<std::net::IpAddr>()
        .map_err(|_| generated::ErrorCode::InvalidArgument)?;
    let family = generated::IpFamily::try_from(publish.family)
        .map_err(|_| generated::ErrorCode::InvalidArgument)?;
    let bind_scope = generated::BindScope::try_from(publish.bind_scope)
        .map_err(|_| generated::ErrorCode::InvalidArgument)?;
    if publish.port == 0
        || publish.port > u16::MAX.into()
        || matches!(family, generated::IpFamily::Unspecified)
        || matches!(bind_scope, generated::BindScope::Unspecified)
        || matches!(
            (family, address),
            (generated::IpFamily::V4, std::net::IpAddr::V6(_))
                | (generated::IpFamily::V6, std::net::IpAddr::V4(_))
        )
        || !bind_matches(bind_scope, address)
    {
        return Err(generated::ErrorCode::InvalidArgument);
    }
    let port = publish.port as u16;
    with_port_state(server_lineage, |state| {
        if state.explicit.values().any(|listener| {
            listener.address == address
                && listener.port == port
                && listener.family == family
                && listener.bind_scope == bind_scope
        }) {
            return Err(generated::ErrorCode::Conflict);
        }
        if state.explicit.len() >= MAX_EXPLICIT_PORTS {
            return Err(generated::ErrorCode::ResourceExhausted);
        }
        let generation = state
            .next_explicit_lifetime
            .checked_add(1)
            .ok_or(generated::ErrorCode::ResourceExhausted)?;
        state.next_explicit_lifetime = generation;
        let mut digest = Sha256::new();
        digest.update(b"axis-link-explicit-tcp");
        digest.update(server_lineage);
        digest.update(generation.to_be_bytes());
        digest.update([family as u8, bind_scope as u8]);
        match address {
            std::net::IpAddr::V4(value) => digest.update(value.octets()),
            std::net::IpAddr::V6(value) => digest.update(value.octets()),
        }
        digest.update(port.to_be_bytes());
        let listener_id = digest.finalize().into();
        state.explicit.insert(
            listener_id,
            ExplicitPort {
                listener_id,
                address,
                port,
                family,
                bind_scope,
                generation,
            },
        );
        Ok(listener_id)
    })
}

pub(crate) fn unpublish_port(
    server_lineage: [u8; 16],
    listener_id: &[u8],
) -> Result<(), generated::ErrorCode> {
    let listener_id: [u8; 32] = listener_id
        .try_into()
        .map_err(|_| generated::ErrorCode::InvalidArgument)?;
    with_port_state(server_lineage, |state| {
        state
            .explicit
            .remove(&listener_id)
            .map(|_| {
                state.generations.remove(&listener_id);
            })
            .ok_or(generated::ErrorCode::NotFound)
    })
}

fn bind_matches(scope: generated::BindScope, address: std::net::IpAddr) -> bool {
    match scope {
        generated::BindScope::Loopback => address.is_loopback(),
        generated::BindScope::Wildcard => address.is_unspecified(),
        generated::BindScope::Interface => !address.is_loopback() && !address.is_unspecified(),
        generated::BindScope::Unspecified => false,
    }
}

fn dial_address(address: std::net::IpAddr) -> std::net::IpAddr {
    match address {
        std::net::IpAddr::V4(value) if value.is_unspecified() => {
            std::net::Ipv4Addr::LOCALHOST.into()
        }
        std::net::IpAddr::V6(value) if value.is_unspecified() => {
            std::net::Ipv6Addr::LOCALHOST.into()
        }
        value => value,
    }
}

struct MergedPortCatalog {
    revision: u64,
    authoritative: bool,
    complete: bool,
    listeners: Vec<crate::platform::PortCatalogListener>,
    explicit: Vec<ExplicitPort>,
    generations: BTreeMap<[u8; 32], u64>,
}

fn port_catalog(server_lineage: [u8; 16]) -> MergedPortCatalog {
    let automatic = crate::platform::port_catalog_snapshot(&server_lineage);
    let automatic_trusted = automatic.authoritative && automatic.complete;
    let automatic_listeners = if automatic_trusted {
        automatic.listeners
    } else {
        Vec::new()
    };
    with_port_state(server_lineage, |state| {
        let explicit = state.explicit.values().cloned().collect::<Vec<_>>();
        let mut evidence = automatic_listeners
            .iter()
            .map(|listener| (listener.listener_id, format!("{listener:?}").into_bytes()))
            .chain(
                explicit
                    .iter()
                    .map(|listener| (listener.listener_id, format!("{listener:?}").into_bytes())),
            )
            .collect::<BTreeMap<_, _>>();
        let fingerprint = evidence
            .iter()
            .flat_map(|(id, value)| id.iter().copied().chain(value.iter().copied()))
            .collect::<Vec<_>>();
        if state.revision == 0 || state.fingerprint != fingerprint {
            state.revision = state.revision.saturating_add(1).max(1);
            for (id, value) in &evidence {
                if state.active.get(id) != Some(value) {
                    if let Some(listener) =
                        explicit.iter().find(|listener| listener.listener_id == *id)
                    {
                        state.generations.insert(*id, listener.generation);
                    } else {
                        let generation = state.generations.entry(*id).or_default();
                        *generation = generation.saturating_add(1).max(1);
                    }
                }
            }
            state.active = std::mem::take(&mut evidence);
            state.fingerprint = fingerprint;
        }
        let explicit_trusted = !explicit.is_empty();
        MergedPortCatalog {
            revision: state.revision,
            authoritative: automatic_trusted || explicit_trusted,
            complete: automatic_trusted || explicit_trusted,
            listeners: automatic_listeners,
            explicit,
            generations: state.generations.clone(),
        }
    })
}

pub(crate) fn current_port_catalog(server_lineage: [u8; 16]) -> generated::PortCatalogState {
    let catalog = port_catalog(server_lineage);
    let mut listeners = catalog
        .listeners
        .iter()
        .map(|listener| generated::PortRecord {
            listener_id: listener.listener_id.to_vec(),
            port: u32::from(listener.port),
            family: match listener.family {
                crate::api::schema::TcpListenerFamily::Ipv4 => generated::IpFamily::V4 as i32,
                crate::api::schema::TcpListenerFamily::Ipv6 => generated::IpFamily::V6 as i32,
            },
            bind_scope: match listener.bind {
                crate::api::schema::TcpListenerBind::Loopback => {
                    generated::BindScope::Loopback as i32
                }
                crate::api::schema::TcpListenerBind::Wildcard => {
                    generated::BindScope::Wildcard as i32
                }
                crate::api::schema::TcpListenerBind::Other => {
                    generated::BindScope::Interface as i32
                }
            },
            protocol: generated::TransportProtocol::Tcp as i32,
            generation: catalog.generations[&listener.listener_id],
            available: true,
            local_address: listener.address.to_string(),
            pane_id: None,
            workspace_id: None,
            process_id: Some(u64::from(listener.pid)),
            process_start_time: Some(listener.process_start_time),
            socket_inode: Some(listener.socket_inode),
            network_namespace_id: Some(listener.network_namespace_id.clone()),
        })
        .chain(
            catalog
                .explicit
                .iter()
                .map(|listener| generated::PortRecord {
                    listener_id: listener.listener_id.to_vec(),
                    port: u32::from(listener.port),
                    family: listener.family as i32,
                    bind_scope: listener.bind_scope as i32,
                    protocol: generated::TransportProtocol::Tcp as i32,
                    generation: catalog.generations[&listener.listener_id],
                    available: true,
                    local_address: listener.address.to_string(),
                    pane_id: None,
                    workspace_id: None,
                    process_id: None,
                    process_start_time: None,
                    socket_inode: None,
                    network_namespace_id: None,
                }),
        )
        .collect::<Vec<_>>();
    listeners.sort_unstable_by(|left, right| left.listener_id.cmp(&right.listener_id));
    generated::PortCatalogState {
        catalog_revision: catalog.revision,
        authoritative: catalog.authoritative,
        complete: catalog.complete,
        listeners,
    }
}

/// Resolves only an explicitly loopback-scoped TCP listener for Link port relays.
pub(crate) fn resolve_loopback_port_listener(
    server_lineage: [u8; 16],
    listener_id: &[u8],
    expected_revision: u64,
    expected_generation: u64,
) -> Result<crate::platform::PaneTcpDialEndpoint, crate::platform::PaneTcpListenerResolveError> {
    let catalog = current_port_catalog(server_lineage);
    let listener = catalog
        .listeners
        .iter()
        .find(|listener| listener.listener_id == listener_id)
        .ok_or(crate::platform::PaneTcpListenerResolveError::NotFound)?;
    let address = listener.local_address.parse::<std::net::IpAddr>().ok();
    let loopback_record = catalog.catalog_revision == expected_revision
        && catalog.authoritative
        && catalog.complete
        && listener.generation == expected_generation
        && listener.available
        && listener.protocol == generated::TransportProtocol::Tcp as i32
        && listener.bind_scope == generated::BindScope::Loopback as i32
        && address.is_some_and(|address| {
            address.is_loopback()
                && matches!(
                    (generated::IpFamily::try_from(listener.family), address),
                    (Ok(generated::IpFamily::V4), std::net::IpAddr::V4(_))
                        | (Ok(generated::IpFamily::V6), std::net::IpAddr::V6(_))
                )
        });
    if !loopback_record {
        return Err(crate::platform::PaneTcpListenerResolveError::Incomplete);
    }
    let endpoint = resolve_port_listener(
        server_lineage,
        listener_id,
        expected_revision,
        expected_generation,
    )?;
    if !endpoint.address.is_loopback() {
        return Err(crate::platform::PaneTcpListenerResolveError::Incomplete);
    }
    Ok(endpoint)
}

pub(crate) fn resolve_current_port_listener(
    server_lineage: [u8; 16],
    listener_id: &[u8],
) -> Result<crate::platform::PaneTcpDialEndpoint, crate::platform::PaneTcpListenerResolveError> {
    let catalog = current_port_catalog(server_lineage);
    let listener = catalog
        .listeners
        .iter()
        .find(|listener| listener.listener_id == listener_id)
        .ok_or(crate::platform::PaneTcpListenerResolveError::NotFound)?;
    resolve_port_listener(
        server_lineage,
        listener_id,
        catalog.catalog_revision,
        listener.generation,
    )
}

/// Freshly resolves one catalog identity and rejects stale catalog or listener generations.
pub(crate) fn resolve_port_listener(
    server_lineage: [u8; 16],
    listener_id: &[u8],
    expected_revision: u64,
    expected_generation: u64,
) -> Result<crate::platform::PaneTcpDialEndpoint, crate::platform::PaneTcpListenerResolveError> {
    let listener_id: [u8; 32] = listener_id
        .try_into()
        .map_err(|_| crate::platform::PaneTcpListenerResolveError::NotFound)?;
    let catalog = port_catalog(server_lineage);
    if catalog.revision != expected_revision
        || catalog.generations.get(&listener_id).copied() != Some(expected_generation)
    {
        return Err(crate::platform::PaneTcpListenerResolveError::Incomplete);
    }
    if let Some(listener) = catalog
        .explicit
        .iter()
        .find(|item| item.listener_id == listener_id)
    {
        return Ok(crate::platform::PaneTcpDialEndpoint {
            address: dial_address(listener.address),
            port: listener.port,
        });
    }
    let expected = catalog
        .listeners
        .iter()
        .find(|item| item.listener_id == listener_id)
        .ok_or(crate::platform::PaneTcpListenerResolveError::NotFound)?;
    crate::platform::resolve_port_catalog_listener(&server_lineage, expected)
}

#[derive(Clone, Copy)]
pub(crate) struct Generations {
    pub(crate) session_ownership: u64,
    pub(crate) workspace_ownership: u64,
    pub(crate) pane_ownership: u64,
    pub(crate) layout_ownership: u64,
}

/// Pure projection of the currently approved AppState-backed Axis Link facts.
pub(crate) fn snapshots(
    state: &AppState,
    terminal_runtimes: &TerminalRuntimeRegistry,
    session_id: &str,
    session_name: &str,
    generations: Generations,
    server_lineage: [u8; 16],
) -> Vec<Snapshot> {
    let focused_workspace_id = state
        .active
        .and_then(|index| state.workspaces.get(index))
        .map(|workspace| workspace.id.clone());
    let mut workspaces = Vec::new();
    let mut tabs = Vec::new();
    let mut panes = Vec::new();
    let mut terminals = Vec::new();

    for (workspace_index, workspace) in state.workspaces.iter().enumerate() {
        let focused_tab_id = workspace
            .public_tab_number(workspace.active_tab)
            .map(|number| crate::workspace::public_tab_id_for_number(&workspace.id, number));
        workspaces.push(generated::WorkspaceState {
            workspace_id: workspace.id.clone(),
            name: workspace.display_name_from(&state.terminals, terminal_runtimes),
            pinned: false,
            focused_tab_id,
            lifecycle: "active".into(),
            ownership_generation: generations.workspace_ownership,
        });

        for (tab_index, tab) in workspace.tabs.iter().enumerate() {
            let Some(tab_number) = workspace.public_tab_number(tab_index) else {
                continue;
            };
            let tab_id = crate::workspace::public_tab_id_for_number(&workspace.id, tab_number);
            let focused_layout_pane_id = tab.layout.focused();
            let mut tab_panes = Vec::new();
            let mut tab_terminals = Vec::new();

            for layout_pane in tab.layout.panes(state.view.terminal_area) {
                let Some(pane_number) = workspace.public_pane_number(layout_pane.id) else {
                    continue;
                };
                let pane_id =
                    crate::workspace::public_pane_id_for_number(&workspace.id, pane_number);
                let Some(pane) = tab.panes.get(&layout_pane.id) else {
                    continue;
                };
                let terminal = state.terminals.get(&pane.attached_terminal_id);
                let runtime = terminal_runtimes
                    .get(&pane.attached_terminal_id)
                    .filter(|runtime| {
                        let (rows, columns) = runtime.current_size();
                        rows != 0
                            && columns != 0
                            && rows <= layout_pane.rect.height
                            && columns <= layout_pane.rect.width
                    });
                let (rows, columns) = runtime.map(|runtime| runtime.current_size()).unwrap_or((
                    layout_pane.rect.height.max(1),
                    layout_pane.rect.width.max(1),
                ));
                let dimensions = generated::Dimensions {
                    columns: columns.into(),
                    rows: rows.into(),
                    pixel_width: 0,
                    pixel_height: 0,
                };
                let outer_rectangle = generated::PaneRectangle {
                    x: layout_pane.rect.x.into(),
                    y: layout_pane.rect.y.into(),
                    width: layout_pane.rect.width.max(1).into(),
                    height: layout_pane.rect.height.max(1).into(),
                };
                let content_rectangle = generated::PaneRectangle {
                    x: layout_pane.rect.x.into(),
                    y: layout_pane.rect.y.into(),
                    width: columns.into(),
                    height: rows.into(),
                };
                tab_panes.push(generated::PaneState {
                    pane_id: pane_id.clone(),
                    tab_id: tab_id.clone(),
                    name: terminal
                        .and_then(|terminal| terminal.manual_label.clone())
                        .unwrap_or_else(|| pane_id.clone()),
                    dimensions: Some(dimensions),
                    status: terminal
                        .map(|terminal| format!("{:?}", terminal.state).to_ascii_lowercase())
                        .unwrap_or_else(|| "unknown".into()),
                    agent_id: None,
                    ownership_generation: generations.pane_ownership,
                    outer_rectangle: Some(outer_rectangle),
                    layout_order: tab_panes.len() as u32,
                    focused: focused_layout_pane_id == layout_pane.id,
                    workspace_id: workspace.id.clone(),
                    layout_ownership_generation: generations.layout_ownership,
                    content_rectangle: Some(content_rectangle),
                });
                if let Some(runtime) = runtime {
                    tab_terminals.push(generated::TerminalState {
                        pane_id,
                        dimensions: Some(dimensions),
                        model_revision: runtime.output_revision(),
                        alternate_screen: runtime
                            .input_state()
                            .is_some_and(|input| input.alternate_screen),
                    });
                }
            }

            if !tab_panes.iter().any(|pane| pane.focused) {
                if let Some(pane) = tab_panes.first_mut() {
                    pane.focused = true;
                }
            }
            let focused_pane_id = tab_panes
                .iter()
                .find(|pane| pane.focused)
                .map(|pane| pane.pane_id.clone());
            panes.extend(tab_panes);
            terminals.extend(tab_terminals);
            tabs.push(generated::TabState {
                tab_id,
                workspace_id: workspace.id.clone(),
                name: workspace.tab_display_name(tab_index).unwrap_or_default(),
                focused_pane_id,
                position: tab_index as i32,
            });
        }

        debug_assert_eq!(
            state.active == Some(workspace_index),
            focused_workspace_id.as_deref() == Some(workspace.id.as_str())
        );
    }

    let port_catalog = current_port_catalog(server_lineage);

    [
        (
            Domain::Session,
            snapshot::Value::Session(generated::SessionState {
                session_id: session_id.into(),
                name: session_name.into(),
                focused_workspace_id,
                ownership_generation: generations.session_ownership,
            }),
        ),
        (
            Domain::Workspaces,
            snapshot::Value::Workspaces(generated::WorkspaceCatalogState {
                workspaces,
                worktrees: Vec::new(),
            }),
        ),
        (
            Domain::Tabs,
            snapshot::Value::Tabs(generated::TabCatalogState { tabs }),
        ),
        (
            Domain::Panes,
            snapshot::Value::Panes(generated::PaneCatalogState { panes }),
        ),
        (
            Domain::Terminals,
            snapshot::Value::Terminals(generated::TerminalCatalogState { terminals }),
        ),
        (
            Domain::PortCatalog,
            snapshot::Value::PortCatalog(port_catalog),
        ),
    ]
    .into_iter()
    .map(|(domain, value)| Snapshot {
        domain: domain as i32,
        revision: 1,
        complete: true,
        value: Some(value),
    })
    .collect()
}

/// Reprojects the five AppState-backed domains and publishes complete replacement deltas only
/// where the authoritative value changed. The projection order is the Link dependency order.
pub(crate) fn reconcile(
    runtime: &mut CanonicalRuntime<SystemClock>,
    verified: &mut [Snapshot],
    state: &AppState,
    terminal_runtimes: &TerminalRuntimeRegistry,
    session_id: &str,
    session_name: &str,
    generations: Generations,
) -> Result<Vec<Domain>, RuntimeError> {
    reconcile_with_identity(
        runtime,
        verified,
        state,
        terminal_runtimes,
        session_id,
        session_name,
        generations,
        || crate::protocol::axis_link_v1::new_identity(),
    )
}

fn reconcile_with_identity(
    runtime: &mut CanonicalRuntime<SystemClock>,
    verified: &mut [Snapshot],
    state: &AppState,
    terminal_runtimes: &TerminalRuntimeRegistry,
    session_id: &str,
    session_name: &str,
    generations: Generations,
    mut identity: impl FnMut() -> std::io::Result<[u8; 16]>,
) -> Result<Vec<Domain>, RuntimeError> {
    let projected = snapshots(
        state,
        terminal_runtimes,
        session_id,
        session_name,
        generations,
        runtime.server_instance_id()?,
    );
    let mut pending = Vec::new();
    for next in projected {
        let domain = Domain::try_from(next.domain).map_err(|_| RuntimeError::InvalidArgument)?;
        let previous = verified
            .iter()
            .find(|snapshot| snapshot.domain == next.domain)
            .ok_or(RuntimeError::FailedPrecondition)?;
        if previous.value == next.value {
            continue;
        }
        let value = next.value.clone().ok_or(RuntimeError::InvalidArgument)?;
        let change = replacement_change(previous, &next)?;
        let change_id = identity().map_err(|_| RuntimeError::Unavailable)?;
        if change_id == [0; 16] {
            return Err(RuntimeError::Unavailable);
        }
        pending.push((domain, value, change, change_id));
    }
    let mut changed = Vec::with_capacity(pending.len());
    for (domain, value, change, change_id) in pending {
        runtime.publish_state(domain, value, change, change_id)?;
        *verified
            .iter_mut()
            .find(|snapshot| snapshot.domain == domain as i32)
            .ok_or(RuntimeError::FailedPrecondition)? = runtime.snapshot(domain)?;
        changed.push(domain);
    }
    Ok(changed)
}

fn replacement_change(previous: &Snapshot, next: &Snapshot) -> Result<delta::Change, RuntimeError> {
    use snapshot::Value;
    Ok(match (previous.value.as_ref(), next.value.as_ref()) {
        (_, Some(Value::Session(current))) => delta::Change::Session(generated::SessionDelta {
            current: Some(current.clone()),
        }),
        (Some(Value::Workspaces(old)), Some(Value::Workspaces(current))) => {
            delta::Change::Workspaces(generated::WorkspaceDelta {
                upserted: current.workspaces.clone(),
                removed_ids: old
                    .workspaces
                    .iter()
                    .filter(|old| {
                        !current
                            .workspaces
                            .iter()
                            .any(|new| new.workspace_id == old.workspace_id)
                    })
                    .map(|workspace| workspace.workspace_id.clone())
                    .collect(),
                worktrees_upserted: current.worktrees.clone(),
                removed_worktree_ids: old
                    .worktrees
                    .iter()
                    .filter(|old| {
                        !current
                            .worktrees
                            .iter()
                            .any(|new| new.worktree_id == old.worktree_id)
                    })
                    .map(|worktree| worktree.worktree_id.clone())
                    .collect(),
            })
        }
        (Some(Value::Tabs(old)), Some(Value::Tabs(current))) => {
            delta::Change::Tabs(generated::TabDelta {
                upserted: current.tabs.clone(),
                removed_ids: old
                    .tabs
                    .iter()
                    .filter(|old| !current.tabs.iter().any(|new| new.tab_id == old.tab_id))
                    .map(|tab| tab.tab_id.clone())
                    .collect(),
            })
        }
        (Some(Value::Panes(old)), Some(Value::Panes(current))) => {
            delta::Change::Panes(generated::PaneDelta {
                upserted: current.panes.clone(),
                removed_ids: old
                    .panes
                    .iter()
                    .filter(|old| !current.panes.iter().any(|new| new.pane_id == old.pane_id))
                    .map(|pane| pane.pane_id.clone())
                    .collect(),
            })
        }
        (Some(Value::Terminals(old)), Some(Value::Terminals(current))) => {
            delta::Change::Terminals(generated::TerminalDelta {
                upserted: current.terminals.clone(),
                removed_pane_ids: old
                    .terminals
                    .iter()
                    .filter(|old| {
                        !current
                            .terminals
                            .iter()
                            .any(|new| new.pane_id == old.pane_id)
                    })
                    .map(|terminal| terminal.pane_id.clone())
                    .collect(),
            })
        }
        (Some(Value::PortCatalog(old)), Some(Value::PortCatalog(current))) => {
            delta::Change::PortCatalog(generated::PortCatalogDelta {
                upserted: current.listeners.clone(),
                removed_listener_ids: old
                    .listeners
                    .iter()
                    .filter(|old| {
                        !current
                            .listeners
                            .iter()
                            .any(|new| new.listener_id == old.listener_id)
                    })
                    .map(|listener| listener.listener_id.clone())
                    .collect(),
                authoritative: current.authoritative,
                complete: current.complete,
            })
        }
        _ => return Err(RuntimeError::InvalidArgument),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::axis_link_v1::state::ClientProjection;

    fn test_runtimes(state: &AppState) -> TerminalRuntimeRegistry {
        let mut runtimes = TerminalRuntimeRegistry::new();
        for workspace in &state.workspaces {
            for tab in &workspace.tabs {
                for pane in tab.layout.panes(state.view.terminal_area) {
                    runtimes.insert(
                        tab.terminal_id(pane.id).unwrap().clone(),
                        crate::terminal::TerminalRuntime::test_with_screen_bytes(
                            pane.rect.width,
                            pane.rect.height,
                            b"axis",
                        ),
                    );
                }
            }
        }
        runtimes
    }

    fn explicit_publish(address: &str) -> generated::PortPublish {
        let address = address.parse::<std::net::IpAddr>().unwrap();
        generated::PortPublish {
            port: 43210,
            family: if address.is_ipv4() {
                generated::IpFamily::V4 as i32
            } else {
                generated::IpFamily::V6 as i32
            },
            bind_scope: generated::BindScope::Loopback as i32,
            local_address: address.to_string(),
        }
    }

    #[test]
    fn link_port_relay_backpressure_removal_revalidates_stale_listener_and_conflicts() {
        let lineage = [91; 16];
        let id = publish_port(lineage, &explicit_publish("127.0.0.1")).unwrap();
        let first = port_catalog(lineage);
        let second = port_catalog(lineage);
        assert_eq!(first.revision, second.revision);
        assert!(first.authoritative);
        assert!(first.complete);
        let generation = first.generations[&id];
        let endpoint = resolve_port_listener(lineage, &id, first.revision, generation).unwrap();
        assert_eq!(endpoint.address, std::net::Ipv4Addr::LOCALHOST);
        assert_eq!(endpoint.port, 43210);
        assert_eq!(
            publish_port(lineage, &explicit_publish("127.0.0.1")),
            Err(generated::ErrorCode::Conflict)
        );

        unpublish_port(lineage, &id).unwrap();
        let removed = port_catalog(lineage);
        assert!(removed.revision > first.revision);
        assert!(resolve_port_listener(lineage, &id, first.revision, generation).is_err());

        let reused = publish_port(lineage, &explicit_publish("127.0.0.1")).unwrap();
        let third = port_catalog(lineage);
        assert_ne!(reused, id);
        assert!(third.revision > removed.revision);
        assert!(third.generations[&reused] > generation);
        assert_eq!(
            unpublish_port(lineage, &id),
            Err(generated::ErrorCode::NotFound)
        );
        assert!(resolve_port_listener(lineage, &id, third.revision, generation).is_err());

        unpublish_port(lineage, &reused).unwrap();
        let mut ids = std::collections::BTreeSet::new();
        for _ in 0..32 {
            let current = publish_port(lineage, &explicit_publish("127.0.0.1")).unwrap();
            assert!(ids.insert(current));
            unpublish_port(lineage, &current).unwrap();
            let catalog = port_catalog(lineage);
            assert!(catalog.generations.len() <= catalog.listeners.len());
        }
    }

    #[test]
    fn link_port_relay_backpressure_removal_relay_resolver_rejects_non_loopback_records() {
        let lineage = [95; 16];
        for (address, scope) in [
            ("0.0.0.0", generated::BindScope::Wildcard),
            ("192.0.2.1", generated::BindScope::Interface),
        ] {
            let mut publish = explicit_publish(address);
            publish.bind_scope = scope as i32;
            let id = publish_port(lineage, &publish).unwrap();
            let catalog = current_port_catalog(lineage);
            let record = catalog
                .listeners
                .iter()
                .find(|record| record.listener_id == id)
                .unwrap();
            assert!(resolve_port_listener(
                lineage,
                &id,
                catalog.catalog_revision,
                record.generation
            )
            .is_ok());
            assert!(resolve_loopback_port_listener(
                lineage,
                &id,
                catalog.catalog_revision,
                record.generation,
            )
            .is_err());
            unpublish_port(lineage, &id).unwrap();
        }
    }

    #[test]
    fn explicit_lifetime_overflow_fails_closed() {
        let lineage = [94; 16];
        with_port_state(lineage, |state| state.next_explicit_lifetime = u64::MAX);
        assert_eq!(
            publish_port(lineage, &explicit_publish("127.0.0.1")),
            Err(generated::ErrorCode::ResourceExhausted)
        );
        assert!(with_port_state(lineage, |state| state.explicit.is_empty()));
    }

    #[test]
    fn explicit_ipv6_and_automatic_records_merge() {
        let lineage = [92; 16];
        let id = publish_port(lineage, &explicit_publish("::1")).unwrap();
        let catalog = port_catalog(lineage);
        assert!(catalog
            .explicit
            .iter()
            .any(|listener| listener.listener_id == id));
        let automatic = crate::platform::port_catalog_snapshot(&lineage);
        let expected = if automatic.authoritative && automatic.complete {
            automatic.listeners
        } else {
            Vec::new()
        };
        assert_eq!(catalog.listeners, expected);
        assert!(catalog.authoritative);
        assert!(catalog.complete);
        let endpoint =
            resolve_port_listener(lineage, &id, catalog.revision, catalog.generations[&id])
                .unwrap();
        assert_eq!(endpoint.address, std::net::Ipv6Addr::LOCALHOST);
    }

    #[test]
    fn explicit_publish_rejects_invalid_family_scope_and_port() {
        let lineage = [93; 16];
        let mut publish = explicit_publish("127.0.0.1");
        publish.port = 0;
        assert_eq!(
            publish_port(lineage, &publish),
            Err(generated::ErrorCode::InvalidArgument)
        );
        publish.port = 80;
        publish.family = generated::IpFamily::V6 as i32;
        assert_eq!(
            publish_port(lineage, &publish),
            Err(generated::ErrorCode::InvalidArgument)
        );
        publish.family = generated::IpFamily::V4 as i32;
        publish.bind_scope = generated::BindScope::Wildcard as i32;
        assert_eq!(
            publish_port(lineage, &publish),
            Err(generated::ErrorCode::InvalidArgument)
        );
    }

    fn project_changes(projection: &mut ClientProjection, before: &[Snapshot], after: &[Snapshot]) {
        for (old, new) in before.iter().zip(after) {
            if old.value != new.value {
                projection
                    .apply_delta(generated::Delta {
                        domain: new.domain,
                        revision: projection
                            .revision(Domain::try_from(new.domain).unwrap())
                            .unwrap()
                            + 1,
                        change: Some(replacement_change(old, new).unwrap()),
                    })
                    .unwrap();
            }
        }
    }

    #[tokio::test]
    async fn projects_adversarial_app_state_with_stable_link_identities_and_runtime_facts() {
        let mut state = AppState::test_with_adversarial_identity_state();
        state.view.terminal_area = ratatui::layout::Rect::new(0, 0, 120, 40);
        state
            .workspaces
            .push(crate::workspace::Workspace::test_new("second"));
        state.ensure_test_terminals();
        state.active = Some(1);
        let mut runtimes = TerminalRuntimeRegistry::new();
        let mut expected_model_revision = None;
        for workspace in &state.workspaces {
            for tab in &workspace.tabs {
                for layout_pane in tab.layout.panes(state.view.terminal_area) {
                    let terminal_id = tab.terminal_id(layout_pane.id).unwrap().clone();
                    let runtime = crate::terminal::TerminalRuntime::test_with_screen_bytes(
                        layout_pane.rect.width,
                        layout_pane.rect.height,
                        b"axis",
                    );
                    expected_model_revision = Some(runtime.output_revision());
                    runtimes.insert(terminal_id, runtime);
                }
            }
        }

        let projected = snapshots(
            &state,
            &runtimes,
            "session-1",
            "main",
            Generations {
                session_ownership: 11,
                workspace_ownership: 22,
                pane_ownership: 33,
                layout_ownership: 44,
            },
            [1; 16],
        );
        assert_eq!(projected.len(), 6);
        for snapshot in &projected {
            assert_eq!(
                crate::protocol::axis_link_v1::state::validate_snapshot(snapshot).unwrap(),
                Domain::try_from(snapshot.domain).unwrap()
            );
        }
        let snapshot::Value::Session(session) = projected[0].value.as_ref().unwrap() else {
            panic!()
        };
        assert_eq!(
            session.focused_workspace_id.as_deref(),
            Some(state.workspaces[1].id.as_str())
        );
        assert_eq!(session.ownership_generation, 11);
        let snapshot::Value::Workspaces(workspaces) = projected[1].value.as_ref().unwrap() else {
            panic!()
        };
        assert!(workspaces
            .workspaces
            .iter()
            .all(|workspace| workspace.ownership_generation == 22));
        let snapshot::Value::Tabs(tabs) = projected[2].value.as_ref().unwrap() else {
            panic!()
        };
        assert!(tabs
            .tabs
            .windows(2)
            .all(|tabs| tabs[0].workspace_id != tabs[1].workspace_id
                || tabs[0].position <= tabs[1].position));
        let snapshot::Value::Panes(panes) = projected[3].value.as_ref().unwrap() else {
            panic!()
        };
        assert!(panes.panes.iter().all(|pane| {
            pane.pane_id
                .starts_with(&format!("{}:p", pane.workspace_id))
                && pane.tab_id.starts_with(&format!("{}:t", pane.workspace_id))
                && pane.ownership_generation == 33
                && pane.layout_ownership_generation == 44
        }));
        assert_eq!(
            panes.panes.iter().filter(|pane| pane.focused).count(),
            tabs.tabs.len()
        );
        let snapshot::Value::Terminals(terminals) = projected[4].value.as_ref().unwrap() else {
            panic!()
        };
        assert!(terminals.terminals.iter().all(|terminal| {
            terminal
                .dimensions
                .as_ref()
                .is_some_and(|size| size.columns > 0 && size.rows > 0)
        }));
        assert!(terminals
            .terminals
            .iter()
            .all(|terminal| Some(terminal.model_revision) == expected_model_revision));
    }

    #[tokio::test]
    async fn reconciliation_publishes_only_changed_domains_in_dependency_order() {
        let mut state = AppState::test_new();
        state.view.terminal_area = ratatui::layout::Rect::new(0, 0, 120, 40);
        state
            .workspaces
            .push(crate::workspace::Workspace::test_new("first"));
        state.active = Some(0);
        state.ensure_test_terminals();
        let mut runtimes = test_runtimes(&state);
        let mut runtime =
            CanonicalRuntime::with_system_clock([1; 16], [2; 16], "main".into()).unwrap();
        let generations = Generations {
            session_ownership: 1,
            workspace_ownership: 1,
            pane_ownership: 1,
            layout_ownership: 1,
        };
        let mut verified = snapshots(&state, &runtimes, "main", "main", generations, [1; 16]);
        runtime.install_initial_snapshots(verified.clone()).unwrap();

        assert!(reconcile(
            &mut runtime,
            &mut verified,
            &state,
            &runtimes,
            "main",
            "main",
            generations,
        )
        .unwrap()
        .is_empty());
        assert!([
            Domain::Session,
            Domain::Workspaces,
            Domain::Tabs,
            Domain::Panes,
            Domain::Terminals,
            Domain::PortCatalog
        ]
        .into_iter()
        .all(|domain| runtime.snapshot(domain).unwrap().revision == 1));

        state
            .workspaces
            .push(crate::workspace::Workspace::test_new("second"));
        state.ensure_test_terminals();
        runtimes = test_runtimes(&state);
        let revisions_before_entropy_failure = verified
            .iter()
            .map(|snapshot| snapshot.revision)
            .collect::<Vec<_>>();
        assert_eq!(
            reconcile_with_identity(
                &mut runtime,
                &mut verified,
                &state,
                &runtimes,
                "main",
                "main",
                generations,
                || {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::NotFound,
                        "injected entropy failure",
                    ))
                },
            ),
            Err(RuntimeError::Unavailable)
        );
        assert_eq!(
            verified
                .iter()
                .map(|snapshot| snapshot.revision)
                .collect::<Vec<_>>(),
            revisions_before_entropy_failure
        );
        assert_eq!(
            reconcile_with_identity(
                &mut runtime,
                &mut verified,
                &state,
                &runtimes,
                "main",
                "main",
                generations,
                || Ok([0; 16]),
            ),
            Err(RuntimeError::Unavailable)
        );
        assert_eq!(
            reconcile(
                &mut runtime,
                &mut verified,
                &state,
                &runtimes,
                "main",
                "main",
                generations,
            )
            .unwrap(),
            vec![
                Domain::Workspaces,
                Domain::Tabs,
                Domain::Panes,
                Domain::Terminals
            ]
        );
        state.active = Some(1);
        assert_eq!(
            reconcile(
                &mut runtime,
                &mut verified,
                &state,
                &runtimes,
                "main",
                "main",
                generations,
            )
            .unwrap(),
            vec![Domain::Session]
        );
        state.workspaces[1].custom_name = Some("renamed".into());
        assert_eq!(
            reconcile(
                &mut runtime,
                &mut verified,
                &state,
                &runtimes,
                "main",
                "main",
                generations,
            )
            .unwrap(),
            vec![Domain::Workspaces]
        );

        let terminal_id = state.workspaces[1].tabs[0]
            .terminal_id(state.workspaces[1].tabs[0].layout.focused())
            .unwrap()
            .clone();
        let terminal_runtime = runtimes.get(&terminal_id).unwrap();
        terminal_runtime.test_process_pty_bytes(b"changed");
        terminal_runtime.resize(30, 100, 0, 0);
        assert_eq!(
            reconcile(
                &mut runtime,
                &mut verified,
                &state,
                &runtimes,
                "main",
                "main",
                generations,
            )
            .unwrap(),
            vec![Domain::Panes, Domain::Terminals]
        );
        for snapshot in &verified {
            let domain = Domain::try_from(snapshot.domain).unwrap();
            assert_eq!(
                snapshot.revision,
                runtime.snapshot(domain).unwrap().revision
            );
        }
        assert_eq!(runtime.snapshot(Domain::Panes).unwrap().revision, 3);
        let terminal_snapshot = runtime.snapshot(Domain::Terminals).unwrap();
        assert_eq!(terminal_snapshot.revision, 3);
        let Some(snapshot::Value::Terminals(terminals)) = terminal_snapshot.value else {
            panic!()
        };
        assert!(terminals.terminals.iter().any(|terminal| {
            terminal
                .dimensions
                .as_ref()
                .is_some_and(|dimensions| dimensions.columns == 100 && dimensions.rows == 30)
        }));
    }

    #[tokio::test]
    async fn replacement_deltas_cover_tab_pane_workspace_removals_and_converge() {
        let mut state = AppState::test_new();
        state.view.terminal_area = ratatui::layout::Rect::new(0, 0, 120, 40);
        state
            .workspaces
            .push(crate::workspace::Workspace::test_new("first"));
        state
            .workspaces
            .push(crate::workspace::Workspace::test_new("second"));
        state.workspaces[0].test_add_tab(Some("added"));
        state.workspaces[0].active_tab = 1;
        state.workspaces[0].test_split(ratatui::layout::Direction::Horizontal);
        state.active = Some(0);
        state.ensure_test_terminals();
        let generations = Generations {
            session_ownership: 1,
            workspace_ownership: 1,
            pane_ownership: 1,
            layout_ownership: 1,
        };
        let before = snapshots(
            &state,
            &test_runtimes(&state),
            "main",
            "main",
            generations,
            [1; 16],
        );
        let mut client = ClientProjection::default();
        for snapshot in &before {
            client.apply_snapshot([1; 16], snapshot.clone()).unwrap();
        }

        state.workspaces[0].tabs.pop();
        state.workspaces[0].active_tab = 0;
        state.workspaces.pop();
        state.active = Some(0);
        let after = snapshots(
            &state,
            &test_runtimes(&state),
            "main",
            "main",
            generations,
            [1; 16],
        );
        project_changes(&mut client, &before, &after);
        for fresh in &after {
            let domain = Domain::try_from(fresh.domain).unwrap();
            assert_eq!(client.value(domain), fresh.value.as_ref(), "{domain:?}");
        }
    }

    #[tokio::test]
    async fn projects_pane_without_runtime_and_omits_only_terminal_facts() {
        let mut state = AppState::test_new();
        state.view.terminal_area = ratatui::layout::Rect::new(0, 0, 120, 40);
        state
            .workspaces
            .push(crate::workspace::Workspace::test_new("test"));
        state.active = Some(0);
        state.workspaces[0].test_split(ratatui::layout::Direction::Horizontal);
        state.ensure_test_terminals();
        let workspace = &state.workspaces[0];
        let tab = &workspace.tabs[0];
        let focused_pane = tab.layout.focused();
        let focused_terminal_id = tab.terminal_id(focused_pane).unwrap().clone();
        let focused_pane_id = workspace
            .public_pane_number(focused_pane)
            .map(|number| crate::workspace::public_pane_id_for_number(&workspace.id, number))
            .unwrap();
        let mut runtimes = TerminalRuntimeRegistry::new();
        for layout_pane in tab.layout.panes(state.view.terminal_area) {
            let terminal_id = tab.terminal_id(layout_pane.id).unwrap().clone();
            let runtime = crate::terminal::TerminalRuntime::test_with_screen_bytes(
                layout_pane.rect.width,
                layout_pane.rect.height,
                b"axis",
            );
            runtimes.insert(terminal_id, runtime);
        }
        runtimes.remove(&focused_terminal_id);

        let projected = snapshots(
            &state,
            &runtimes,
            "session-1",
            "main",
            Generations {
                session_ownership: 11,
                workspace_ownership: 22,
                pane_ownership: 33,
                layout_ownership: 44,
            },
            [1; 16],
        );
        for snapshot in &projected {
            crate::protocol::axis_link_v1::state::validate_snapshot(snapshot).unwrap();
        }
        let snapshot::Value::Tabs(tabs) = projected[2].value.as_ref().unwrap() else {
            panic!()
        };
        assert_eq!(tabs.tabs.len(), 1);
        assert_eq!(tabs.tabs[0].workspace_id, workspace.id);
        assert_eq!(tabs.tabs[0].tab_id, format!("{}:t1", workspace.id));
        assert_eq!(
            tabs.tabs[0].focused_pane_id.as_deref(),
            Some(focused_pane_id.as_str())
        );
        let snapshot::Value::Panes(panes) = projected[3].value.as_ref().unwrap() else {
            panic!()
        };
        assert_eq!(panes.panes.len(), 2);
        let projected_pane = panes
            .panes
            .iter()
            .find(|pane| pane.pane_id == focused_pane_id)
            .unwrap();
        assert_eq!(projected_pane.workspace_id, workspace.id);
        assert_eq!(projected_pane.tab_id, tabs.tabs[0].tab_id);
        assert_eq!(projected_pane.ownership_generation, 33);
        assert_eq!(projected_pane.layout_ownership_generation, 44);
        assert!(projected_pane.focused);
        let snapshot::Value::Terminals(terminals) = projected[4].value.as_ref().unwrap() else {
            panic!()
        };
        assert_eq!(terminals.terminals.len(), 1);
        assert!(!terminals
            .terminals
            .iter()
            .any(|terminal| terminal.pane_id == focused_pane_id));
    }
}
