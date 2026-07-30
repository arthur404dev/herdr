//! Pure authoritative revisioned state and pure client-side projection.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use prost::Message;

use super::attachment::VerifiedPrincipal;
use super::core::MAX_FRAME_BYTES;
use super::generated::{self, delta, snapshot, Delta, Domain, ResyncRequired, Snapshot};

pub const DOMAIN_COUNT: usize = 16;
pub const DELTA_RETENTION: usize = 512;
pub const MAX_DELTA_BYTES_PER_DOMAIN: usize = DELTA_RETENTION * MAX_FRAME_BYTES;
const MAX_STATE_ITEMS: usize = 64;
const MAX_STATE_STRING_BYTES: usize = 4_096;

pub const DOMAINS: [Domain; DOMAIN_COUNT] = [
    Domain::Session,
    Domain::Workspaces,
    Domain::Tabs,
    Domain::Panes,
    Domain::Terminals,
    Domain::Processes,
    Domain::Resources,
    Domain::Lifecycle,
    Domain::Attention,
    Domain::PeerCatalog,
    Domain::UpdateStatus,
    Domain::PortCatalog,
    Domain::Integrations,
    Domain::Plugins,
    Domain::Agents,
    Domain::PresentationEffects,
];

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StateError {
    InvalidDomain,
    PayloadMismatch,
    InvalidRevision,
    DeltaTooLarge,
    RevisionOverflow,
    Poisoned,
}

#[derive(Clone)]
struct DomainState {
    snapshot: Snapshot,
    deltas: VecDeque<Delta>,
    delta_bytes: usize,
}

/// Pure authoritative shared data. It has no PTYs, timers, queues, handles, or presentation state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TargetOwnership {
    pub workspace_id: String,
    pub pane_id: String,
    pub generation: u64,
    pub principal: VerifiedPrincipal,
    pub active_attachment_id: [u8; 16],
    pub foreground: bool,
}

#[derive(Clone)]
pub struct RuntimeState {
    server_instance_id: [u8; 16],
    domains: BTreeMap<Domain, DomainState>,
    target_ownership: BTreeMap<(String, String), TargetOwnership>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Resume {
    Current,
    Deltas(Vec<Delta>),
    Resync(ResyncRequired),
}

#[derive(Clone, Debug, PartialEq)]
pub enum PublishOutcome {
    Delta(Box<Delta>),
    InstanceRotated { server_instance_id: [u8; 16] },
}

impl RuntimeState {
    pub fn empty(server_instance_id: [u8; 16], session_id: &str) -> Self {
        let domains = DOMAINS
            .into_iter()
            .map(|domain| {
                (
                    domain,
                    DomainState {
                        snapshot: Snapshot {
                            domain: domain as i32,
                            revision: 1,
                            complete: true,
                            value: Some(empty_snapshot_value(domain, session_id)),
                        },
                        deltas: VecDeque::new(),
                        delta_bytes: 0,
                    },
                )
            })
            .collect();
        Self {
            server_instance_id,
            domains,
            target_ownership: BTreeMap::new(),
        }
    }

    pub fn set_target_ownership(&mut self, ownership: TargetOwnership) -> Result<(), StateError> {
        if ownership.workspace_id.is_empty()
            || ownership.pane_id.is_empty()
            || ownership.generation == 0
            || ownership.active_attachment_id == [0; 16]
        {
            return Err(StateError::PayloadMismatch);
        }
        let key = (ownership.workspace_id.clone(), ownership.pane_id.clone());
        if self
            .target_ownership
            .get(&key)
            .is_some_and(|current| ownership.generation <= current.generation)
        {
            return Err(StateError::InvalidRevision);
        }
        self.target_ownership.insert(key, ownership);
        Ok(())
    }

    pub fn target_ownership(&self, workspace_id: &str, pane_id: &str) -> Option<&TargetOwnership> {
        self.target_ownership
            .get(&(workspace_id.to_owned(), pane_id.to_owned()))
    }

    pub fn target_ownership_for_pane(&self, pane_id: &str) -> Option<&TargetOwnership> {
        let mut matches = self
            .target_ownership
            .values()
            .filter(|ownership| ownership.pane_id == pane_id);
        let ownership = matches.next()?;
        matches.next().is_none().then_some(ownership)
    }

    pub fn pane_state(&self, pane_id: &str) -> Option<&generated::PaneState> {
        let domain = self.domains.get(&Domain::Panes)?;
        let Some(snapshot::Value::Panes(panes)) = domain.snapshot.value.as_ref() else {
            return None;
        };
        panes.panes.iter().find(|pane| pane.pane_id == pane_id)
    }

    pub fn release_attachment_ownership(&mut self, attachment_id: [u8; 16]) -> usize {
        let mut released = 0;
        for ownership in self.target_ownership.values_mut() {
            if ownership.active_attachment_id == attachment_id {
                ownership.active_attachment_id = [0; 16];
                ownership.foreground = false;
                ownership.generation = ownership.generation.saturating_add(1);
                released += 1;
            }
        }
        released
    }

    pub fn transfer_attachment_ownership(
        &mut self,
        predecessors: &[[u8; 16]],
        attachment_id: [u8; 16],
        principal: VerifiedPrincipal,
    ) -> usize {
        let mut transferred = 0;
        for ownership in self.target_ownership.values_mut() {
            if predecessors.contains(&ownership.active_attachment_id) {
                ownership.active_attachment_id = attachment_id;
                ownership.principal = principal.clone();
                ownership.generation = ownership.generation.saturating_add(1);
                transferred += 1;
            }
        }
        transferred
    }

    pub fn from_snapshots(
        server_instance_id: [u8; 16],
        snapshots: impl IntoIterator<Item = Snapshot>,
    ) -> Result<Self, StateError> {
        let snapshots: Vec<_> = snapshots.into_iter().collect();
        let session_id = snapshots
            .iter()
            .find_map(|snapshot| match snapshot.value.as_ref() {
                Some(snapshot::Value::Session(session)) if valid_id(&session.session_id) => {
                    Some(session.session_id.as_str())
                }
                _ => None,
            })
            .ok_or(StateError::PayloadMismatch)?;
        let mut state = Self::empty(server_instance_id, session_id);
        let mut seen = BTreeSet::new();
        for snapshot in snapshots {
            let domain = validate_snapshot(&snapshot)?;
            if !seen.insert(domain) {
                return Err(StateError::InvalidDomain);
            }
            state
                .domains
                .get_mut(&domain)
                .expect("closed domain")
                .snapshot = snapshot;
        }
        Ok(state)
    }

    pub fn server_instance_id(&self) -> [u8; 16] {
        self.server_instance_id
    }

    pub fn snapshot(&self, domain: Domain) -> Result<Snapshot, StateError> {
        self.domains
            .get(&domain)
            .map(|state| state.snapshot.clone())
            .ok_or(StateError::InvalidDomain)
    }

    pub fn revision(&self, domain: Domain) -> Result<u64, StateError> {
        Ok(self
            .domains
            .get(&domain)
            .ok_or(StateError::InvalidDomain)?
            .snapshot
            .revision)
    }

    pub fn retained_len(&self, domain: Domain) -> Result<usize, StateError> {
        Ok(self
            .domains
            .get(&domain)
            .ok_or(StateError::InvalidDomain)?
            .deltas
            .len())
    }

    pub fn retained_bytes(&self, domain: Domain) -> Result<usize, StateError> {
        Ok(self
            .domains
            .get(&domain)
            .ok_or(StateError::InvalidDomain)?
            .delta_bytes)
    }

    /// Publishes a typed authoritative value and its matching typed delta at one checked revision.
    /// On overflow the caller-supplied fresh identity becomes authoritative and every domain resets
    /// to revision 1, forcing complete snapshots rather than wrapping.
    pub(super) fn publish(
        &mut self,
        domain: Domain,
        value: snapshot::Value,
        change: delta::Change,
        fresh_server_instance_id: [u8; 16],
    ) -> Result<PublishOutcome, StateError> {
        if domain == Domain::Unspecified
            || !snapshot_matches(domain, Some(&value))
            || !delta_matches(domain, Some(&change))
            || !snapshot_semantics(&value)
            || !delta_semantics(&change)
        {
            return Err(StateError::PayloadMismatch);
        }
        let candidate_snapshot = Snapshot {
            domain: domain as i32,
            revision: 1,
            complete: true,
            value: Some(value.clone()),
        };
        if candidate_snapshot.encoded_len() > MAX_FRAME_BYTES {
            return Err(StateError::PayloadMismatch);
        }
        let current = self
            .domains
            .get(&domain)
            .ok_or(StateError::InvalidDomain)?
            .snapshot
            .revision;
        let Some(revision) = current.checked_add(1) else {
            if fresh_server_instance_id == self.server_instance_id
                || fresh_server_instance_id == [0; 16]
            {
                return Err(StateError::RevisionOverflow);
            }
            let preserved = self
                .domains
                .iter()
                .map(|(domain, state)| {
                    state
                        .snapshot
                        .value
                        .clone()
                        .map(|value| (*domain, value))
                        .ok_or(StateError::PayloadMismatch)
                })
                .collect::<Result<BTreeMap<_, _>, _>>()?;
            self.server_instance_id = fresh_server_instance_id;
            for (reset_domain, state) in &mut self.domains {
                state.snapshot = Snapshot {
                    domain: *reset_domain as i32,
                    revision: 1,
                    complete: true,
                    value: preserved.get(reset_domain).cloned(),
                };
                state.deltas.clear();
                state.delta_bytes = 0;
            }
            self.domains
                .get_mut(&domain)
                .ok_or(StateError::InvalidDomain)?
                .snapshot
                .value = Some(value);
            return Ok(PublishOutcome::InstanceRotated {
                server_instance_id: fresh_server_instance_id,
            });
        };
        let delta = Delta {
            domain: domain as i32,
            revision,
            change: Some(change),
        };
        let bytes = delta.encoded_len();
        if bytes > MAX_FRAME_BYTES {
            return Err(StateError::DeltaTooLarge);
        }
        let state = self.domains.get_mut(&domain).expect("checked above");
        state.snapshot = Snapshot {
            domain: domain as i32,
            revision,
            complete: true,
            value: Some(value),
        };
        state.deltas.push_back(delta.clone());
        state.delta_bytes = state
            .delta_bytes
            .checked_add(bytes)
            .ok_or(StateError::DeltaTooLarge)?;
        while state.deltas.len() > DELTA_RETENTION || state.delta_bytes > MAX_DELTA_BYTES_PER_DOMAIN
        {
            let removed = state.deltas.pop_front().expect("retention nonempty");
            state.delta_bytes -= removed.encoded_len();
        }
        Ok(PublishOutcome::Delta(Box::new(delta)))
    }

    pub fn resume(&self, domain: Domain, after_revision: u64) -> Result<Resume, StateError> {
        let state = self.domains.get(&domain).ok_or(StateError::InvalidDomain)?;
        let current = state.snapshot.revision;
        if after_revision > current {
            return Err(StateError::InvalidRevision);
        }
        if after_revision == current {
            return Ok(Resume::Current);
        }
        let oldest = state
            .deltas
            .front()
            .map_or(current.saturating_add(1), |delta| delta.revision);
        if after_revision
            .checked_add(1)
            .is_none_or(|next| next < oldest)
        {
            return Ok(Resume::Resync(ResyncRequired {
                domain: domain as i32,
                oldest_available_revision: oldest,
                current_revision: current,
            }));
        }
        Ok(Resume::Deltas(
            state
                .deltas
                .iter()
                .filter(|delta| delta.revision > after_revision)
                .cloned()
                .collect(),
        ))
    }

    #[cfg(test)]
    pub fn set_revision_for_test(&mut self, domain: Domain, revision: u64) {
        self.domains
            .get_mut(&domain)
            .expect("domain")
            .snapshot
            .revision = revision;
    }
}

#[derive(Clone, Debug, PartialEq)]
struct ProjectedDomain {
    snapshot: Snapshot,
    deltas: VecDeque<Delta>,
}

/// Per-client pure projection. Applying it cannot mutate RuntimeState or any server service.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClientProjection {
    server_instance_id: Option<[u8; 16]>,
    domains: BTreeMap<Domain, ProjectedDomain>,
    resync_requested: BTreeSet<Domain>,
}

impl ClientProjection {
    pub fn apply_snapshot(
        &mut self,
        server_instance_id: [u8; 16],
        snapshot: Snapshot,
    ) -> Result<(), StateError> {
        let domain = validate_snapshot(&snapshot)?;
        if self.server_instance_id != Some(server_instance_id) {
            self.domains.clear();
            self.resync_requested.clear();
            self.server_instance_id = Some(server_instance_id);
        }
        self.domains.insert(
            domain,
            ProjectedDomain {
                snapshot,
                deltas: VecDeque::new(),
            },
        );
        self.resync_requested.remove(&domain);
        Ok(())
    }

    /// Gap rejection is atomic: neither revision nor payload log changes before resync is marked.
    pub fn apply_delta(&mut self, delta: Delta) -> Result<(), StateError> {
        let domain = validate_delta(&delta)?;
        let projected = self
            .domains
            .get(&domain)
            .ok_or(StateError::InvalidRevision)?;
        let current = projected
            .deltas
            .back()
            .map_or(projected.snapshot.revision, |delta| delta.revision);
        if current.checked_add(1) != Some(delta.revision) {
            self.resync_requested.insert(domain);
            return Err(StateError::InvalidRevision);
        }
        if projected.deltas.len() == DELTA_RETENTION {
            self.resync_requested.insert(domain);
            return Err(StateError::InvalidRevision);
        }
        let projected = self.domains.get_mut(&domain).expect("checked above");
        let change = delta.change.as_ref().ok_or(StateError::PayloadMismatch)?;
        apply_change(
            projected
                .snapshot
                .value
                .as_mut()
                .ok_or(StateError::PayloadMismatch)?,
            change,
        )?;
        projected.snapshot.revision = delta.revision;
        projected.deltas.push_back(delta);
        Ok(())
    }

    pub fn revision(&self, domain: Domain) -> Option<u64> {
        self.domains.get(&domain).map(|projected| {
            projected
                .deltas
                .back()
                .map_or(projected.snapshot.revision, |delta| delta.revision)
        })
    }

    pub fn needs_resync(&self, domain: Domain) -> bool {
        self.resync_requested.contains(&domain)
    }

    pub fn value(&self, domain: Domain) -> Option<&snapshot::Value> {
        self.domains
            .get(&domain)
            .and_then(|projected| projected.snapshot.value.as_ref())
    }
}

pub fn validate_snapshot(snapshot: &Snapshot) -> Result<Domain, StateError> {
    let domain = Domain::try_from(snapshot.domain).map_err(|_| StateError::InvalidDomain)?;
    if domain == Domain::Unspecified
        || !snapshot.complete
        || snapshot.revision == 0
        || !snapshot_matches(domain, snapshot.value.as_ref())
        || snapshot
            .value
            .as_ref()
            .is_none_or(|value| !snapshot_semantics(value))
        || snapshot.encoded_len() > MAX_FRAME_BYTES
    {
        return Err(StateError::PayloadMismatch);
    }
    Ok(domain)
}

pub fn validate_delta(delta: &Delta) -> Result<Domain, StateError> {
    let domain = Domain::try_from(delta.domain).map_err(|_| StateError::InvalidDomain)?;
    if domain == Domain::Unspecified
        || delta.revision == 0
        || !delta_matches(domain, delta.change.as_ref())
        || delta
            .change
            .as_ref()
            .is_none_or(|change| !delta_semantics(change))
        || delta.encoded_len() > MAX_FRAME_BYTES
    {
        return Err(StateError::PayloadMismatch);
    }
    Ok(domain)
}

pub fn snapshot_matches(domain: Domain, value: Option<&snapshot::Value>) -> bool {
    matches!(
        (domain, value),
        (Domain::Session, Some(snapshot::Value::Session(_)))
            | (Domain::Workspaces, Some(snapshot::Value::Workspaces(_)))
            | (Domain::Tabs, Some(snapshot::Value::Tabs(_)))
            | (Domain::Panes, Some(snapshot::Value::Panes(_)))
            | (Domain::Terminals, Some(snapshot::Value::Terminals(_)))
            | (Domain::Processes, Some(snapshot::Value::Processes(_)))
            | (Domain::Resources, Some(snapshot::Value::Resources(_)))
            | (Domain::Lifecycle, Some(snapshot::Value::Lifecycle(_)))
            | (Domain::Attention, Some(snapshot::Value::Attention(_)))
            | (Domain::PeerCatalog, Some(snapshot::Value::PeerCatalog(_)))
            | (Domain::UpdateStatus, Some(snapshot::Value::UpdateStatus(_)))
            | (Domain::PortCatalog, Some(snapshot::Value::PortCatalog(_)))
            | (Domain::Integrations, Some(snapshot::Value::Integrations(_)))
            | (Domain::Plugins, Some(snapshot::Value::Plugins(_)))
            | (Domain::Agents, Some(snapshot::Value::Agents(_)))
            | (
                Domain::PresentationEffects,
                Some(snapshot::Value::PresentationEffects(_))
            )
    )
}

pub fn delta_matches(domain: Domain, change: Option<&delta::Change>) -> bool {
    matches!(
        (domain, change),
        (Domain::Session, Some(delta::Change::Session(_)))
            | (Domain::Workspaces, Some(delta::Change::Workspaces(_)))
            | (Domain::Tabs, Some(delta::Change::Tabs(_)))
            | (Domain::Panes, Some(delta::Change::Panes(_)))
            | (Domain::Terminals, Some(delta::Change::Terminals(_)))
            | (Domain::Processes, Some(delta::Change::Processes(_)))
            | (Domain::Resources, Some(delta::Change::Resources(_)))
            | (Domain::Lifecycle, Some(delta::Change::Lifecycle(_)))
            | (Domain::Attention, Some(delta::Change::Attention(_)))
            | (Domain::PeerCatalog, Some(delta::Change::PeerCatalog(_)))
            | (Domain::UpdateStatus, Some(delta::Change::UpdateStatus(_)))
            | (Domain::PortCatalog, Some(delta::Change::PortCatalog(_)))
            | (Domain::Integrations, Some(delta::Change::Integrations(_)))
            | (Domain::Plugins, Some(delta::Change::Plugins(_)))
            | (Domain::Agents, Some(delta::Change::Agents(_)))
            | (
                Domain::PresentationEffects,
                Some(delta::Change::PresentationEffects(_))
            )
    )
}

fn strings_fit<'a>(values: impl IntoIterator<Item = &'a str>) -> bool {
    values
        .into_iter()
        .all(|value| value.len() <= MAX_STATE_STRING_BYTES)
}

fn list_fit<T>(values: &[T], valid: impl Fn(&T) -> bool) -> bool {
    values.len() <= MAX_STATE_ITEMS && values.iter().all(valid)
}

fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_STATE_STRING_BYTES
}

fn exact_id(value: &[u8], bytes: usize) -> bool {
    value.len() == bytes && value.iter().any(|byte| *byte != 0)
}

fn unique_by<T, K: Eq + ?Sized>(values: &[T], key: impl Fn(&T) -> &K) -> bool {
    // ponytail: protocol lists are capped at 64, so the direct check is smaller than owning a set.
    values
        .iter()
        .enumerate()
        .all(|(index, value)| values[..index].iter().all(|old| key(old) != key(value)))
}

fn string_ids_fit(values: &[String]) -> bool {
    list_fit(values, |value| valid_id(value)) && unique_by(values, String::as_str)
}

fn byte_ids_fit(values: &[Vec<u8>], bytes: usize) -> bool {
    list_fit(values, |value| exact_id(value, bytes)) && unique_by(values, Vec::as_slice)
}

fn workspace_valid(value: &generated::WorkspaceState) -> bool {
    valid_id(&value.workspace_id)
        && strings_fit([value.name.as_str(), value.lifecycle.as_str()])
        && value.focused_tab_id.as_deref().is_none_or(valid_id)
}

fn worktree_valid(value: &generated::WorktreeState) -> bool {
    valid_id(&value.worktree_id)
        && valid_id(&value.workspace_id)
        && valid_id(&value.repository_id)
        && strings_fit([
            value.name.as_str(),
            value.branch.as_str(),
            value.status.as_str(),
        ])
}

fn pane_rectangle_valid(value: &generated::PaneRectangle) -> bool {
    value.width != 0
        && value.height != 0
        && value.x.checked_add(value.width).is_some()
        && value.y.checked_add(value.height).is_some()
}

fn pane_rectangle_contains(
    outer: &generated::PaneRectangle,
    inner: &generated::PaneRectangle,
) -> bool {
    pane_rectangle_valid(outer)
        && pane_rectangle_valid(inner)
        && inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x.checked_add(inner.width) <= outer.x.checked_add(outer.width)
        && inner.y.checked_add(inner.height) <= outer.y.checked_add(outer.height)
}

fn pane_state_valid(value: &generated::PaneState) -> bool {
    let (Some(dimensions), Some(outer), Some(content)) = (
        value.dimensions.as_ref(),
        value.outer_rectangle.as_ref(),
        value.content_rectangle.as_ref(),
    ) else {
        return false;
    };
    valid_id(&value.pane_id)
        && valid_id(&value.tab_id)
        && valid_id(&value.workspace_id)
        && strings_fit([value.name.as_str(), value.status.as_str()])
        && value.agent_id.as_deref().is_none_or(valid_id)
        && value.ownership_generation != 0
        && value.layout_ownership_generation != 0
        && dimensions.columns != 0
        && dimensions.rows != 0
        && dimensions.columns == content.width
        && dimensions.rows == content.height
        && pane_rectangle_contains(outer, content)
}

fn pane_catalog_valid(value: &generated::PaneCatalogState) -> bool {
    if !list_fit(&value.panes, pane_state_valid)
        || !unique_by(&value.panes, |pane| pane.pane_id.as_str())
    {
        return false;
    }
    value.panes.iter().all(|pane| {
        if value
            .panes
            .iter()
            .any(|other| other.tab_id == pane.tab_id && other.workspace_id != pane.workspace_id)
        {
            return false;
        }
        let peers: Vec<_> = value
            .panes
            .iter()
            .filter(|other| other.tab_id == pane.tab_id)
            .collect();
        let mut orders: Vec<_> = peers.iter().map(|other| other.layout_order).collect();
        orders.sort_unstable();
        peers
            .iter()
            .all(|other| other.layout_ownership_generation == pane.layout_ownership_generation)
            && peers.iter().filter(|other| other.focused).count() == 1
            && orders
                .iter()
                .enumerate()
                .all(|(order, actual)| *actual as usize == order)
    })
}

fn snapshot_semantics(value: &snapshot::Value) -> bool {
    use snapshot::Value;
    match value {
        Value::Session(value) => valid_id(&value.session_id) && strings_fit([value.name.as_str()]),
        Value::Workspaces(value) => {
            list_fit(&value.workspaces, workspace_valid)
                && unique_by(&value.workspaces, |value| value.workspace_id.as_str())
                && list_fit(&value.worktrees, worktree_valid)
                && unique_by(&value.worktrees, |value| value.worktree_id.as_str())
        }
        Value::Tabs(value) => {
            list_fit(&value.tabs, |value| {
                valid_id(&value.tab_id)
                    && valid_id(&value.workspace_id)
                    && strings_fit([value.name.as_str()])
                    && value.focused_pane_id.as_deref().is_none_or(valid_id)
            }) && unique_by(&value.tabs, |value| value.tab_id.as_str())
        }
        Value::Panes(value) => pane_catalog_valid(value),
        Value::Terminals(value) => {
            list_fit(&value.terminals, |value| valid_id(&value.pane_id))
                && unique_by(&value.terminals, |value| value.pane_id.as_str())
        }
        Value::Processes(value) => {
            list_fit(&value.processes, |value| {
                valid_id(&value.pane_id)
                    && strings_fit([value.executable.as_str(), value.status.as_str()])
            }) && unique_by(&value.processes, |value| value.pane_id.as_str())
        }
        Value::Resources(value) => {
            list_fit(&value.workspaces, |value| valid_id(&value.workspace_id))
                && unique_by(&value.workspaces, |value| value.workspace_id.as_str())
        }
        Value::Lifecycle(value) => value.owner_process_epoch.len() <= MAX_STATE_STRING_BYTES,
        Value::Attention(value) => {
            list_fit(&value.items, |value| {
                valid_id(&value.attention_id)
                    && valid_id(&value.workspace_id)
                    && value.pane_id.as_deref().is_none_or(valid_id)
                    && strings_fit([value.level.as_str(), value.summary.as_str()])
            }) && unique_by(&value.items, |value| value.attention_id.as_str())
        }
        Value::PeerCatalog(value) => {
            list_fit(&value.peers, |value| {
                exact_id(&value.attachment_id, 16)
                    && exact_id(&value.client_instance_id, 16)
                    && value.capabilities.len() <= MAX_STATE_ITEMS
            }) && unique_by(&value.peers, |value| value.attachment_id.as_slice())
                && unique_by(&value.peers, |value| value.client_instance_id.as_slice())
        }
        Value::UpdateStatus(value) => list_fit(&value.activated_sequences, |value| {
            value.channel.len() <= MAX_STATE_STRING_BYTES
        }),
        Value::PortCatalog(value) => {
            list_fit(&value.listeners, |value| {
                exact_id(&value.listener_id, 32)
                    && !value.local_address.is_empty()
                    && strings_fit([value.local_address.as_str()])
                    && value.pane_id.as_deref().is_none_or(valid_id)
                    && value.workspace_id.as_deref().is_none_or(valid_id)
                    && value.network_namespace_id.as_deref().is_none_or(valid_id)
            }) && unique_by(&value.listeners, |value| value.listener_id.as_slice())
        }
        Value::Integrations(value) => {
            list_fit(&value.integrations, |value| {
                valid_id(&value.integration_id) && strings_fit([value.version.as_str()])
            }) && unique_by(&value.integrations, |value| value.integration_id.as_str())
        }
        Value::Plugins(value) => {
            list_fit(&value.plugins, |value| {
                valid_id(&value.plugin_id)
                    && strings_fit([value.version.as_str(), value.status.as_str()])
            }) && unique_by(&value.plugins, |value| value.plugin_id.as_str())
        }
        Value::Agents(value) => {
            list_fit(&value.agents, |value| {
                valid_id(&value.agent_id)
                    && valid_id(&value.pane_id)
                    && strings_fit([value.name.as_str(), value.status.as_str()])
                    && value.session_id.as_deref().is_none_or(valid_id)
            }) && unique_by(&value.agents, |value| value.agent_id.as_str())
        }
        Value::PresentationEffects(value) => {
            value
                .window_title
                .as_deref()
                .is_none_or(|title| title.len() <= MAX_STATE_STRING_BYTES)
                && strings_fit([
                    value.prefix_input_source.as_str(),
                    value.sound_config_revision.as_str(),
                ])
                && list_fit(&value.notifications, |notification| {
                    strings_fit([
                        notification.title.as_str(),
                        notification.body.as_str(),
                        notification.level.as_str(),
                    ])
                })
        }
    }
}

fn delta_semantics(change: &delta::Change) -> bool {
    use delta::Change;
    match change {
        Change::Session(value) => value
            .current
            .as_ref()
            .is_some_and(|value| snapshot_semantics(&snapshot::Value::Session(value.clone()))),
        Change::Workspaces(value) => {
            snapshot_semantics(&snapshot::Value::Workspaces(
                generated::WorkspaceCatalogState {
                    workspaces: value.upserted.clone(),
                    worktrees: value.worktrees_upserted.clone(),
                },
            )) && string_ids_fit(&value.removed_ids)
                && string_ids_fit(&value.removed_worktree_ids)
        }
        Change::Tabs(value) => {
            snapshot_semantics(&snapshot::Value::Tabs(generated::TabCatalogState {
                tabs: value.upserted.clone(),
            })) && string_ids_fit(&value.removed_ids)
        }
        Change::Panes(value) => {
            snapshot_semantics(&snapshot::Value::Panes(generated::PaneCatalogState {
                panes: value.upserted.clone(),
            })) && string_ids_fit(&value.removed_ids)
        }
        Change::Terminals(value) => {
            snapshot_semantics(&snapshot::Value::Terminals(
                generated::TerminalCatalogState {
                    terminals: value.upserted.clone(),
                },
            )) && string_ids_fit(&value.removed_pane_ids)
        }
        Change::Processes(value) => {
            snapshot_semantics(&snapshot::Value::Processes(
                generated::ProcessCatalogState {
                    processes: value.upserted.clone(),
                },
            )) && string_ids_fit(&value.removed_pane_ids)
        }
        Change::Resources(value) => {
            snapshot_semantics(&snapshot::Value::Resources(
                generated::ResourceCatalogState {
                    workspaces: value.upserted.clone(),
                },
            )) && string_ids_fit(&value.removed_workspace_ids)
        }
        Change::Lifecycle(value) => value
            .current
            .as_ref()
            .is_some_and(|value| snapshot_semantics(&snapshot::Value::Lifecycle(value.clone()))),
        Change::Attention(value) => {
            snapshot_semantics(&snapshot::Value::Attention(generated::AttentionState {
                items: value.upserted.clone(),
            })) && string_ids_fit(&value.removed_ids)
        }
        Change::PeerCatalog(value) => {
            snapshot_semantics(&snapshot::Value::PeerCatalog(generated::PeerCatalogState {
                peers: value.upserted.clone(),
            })) && byte_ids_fit(&value.removed_attachment_ids, 16)
        }
        Change::UpdateStatus(value) => value
            .current
            .as_ref()
            .is_some_and(|value| snapshot_semantics(&snapshot::Value::UpdateStatus(value.clone()))),
        Change::PortCatalog(value) => {
            snapshot_semantics(&snapshot::Value::PortCatalog(generated::PortCatalogState {
                listeners: value.upserted.clone(),
                ..Default::default()
            })) && byte_ids_fit(&value.removed_listener_ids, 32)
        }
        Change::Integrations(value) => {
            snapshot_semantics(&snapshot::Value::Integrations(
                generated::IntegrationCatalogState {
                    integrations: value.upserted.clone(),
                },
            )) && string_ids_fit(&value.removed_ids)
        }
        Change::Plugins(value) => {
            snapshot_semantics(&snapshot::Value::Plugins(generated::PluginCatalogState {
                plugins: value.upserted.clone(),
            })) && string_ids_fit(&value.removed_ids)
        }
        Change::Agents(value) => {
            snapshot_semantics(&snapshot::Value::Agents(generated::AgentCatalogState {
                agents: value.upserted.clone(),
            })) && string_ids_fit(&value.removed_ids)
        }
        Change::PresentationEffects(value) => value.current.as_ref().is_some_and(|value| {
            snapshot_semantics(&snapshot::Value::PresentationEffects(value.clone()))
        }),
    }
}

fn apply_change(value: &mut snapshot::Value, change: &delta::Change) -> Result<(), StateError> {
    use delta::Change;
    use snapshot::Value;
    match (value, change) {
        (Value::Session(value), Change::Session(change)) => {
            *value = change.current.clone().ok_or(StateError::PayloadMismatch)?;
        }
        (Value::Workspaces(value), Change::Workspaces(change)) => {
            apply_list(
                &mut value.workspaces,
                &change.upserted,
                &change.removed_ids,
                |item| item.workspace_id.as_str(),
            );
            apply_list(
                &mut value.worktrees,
                &change.worktrees_upserted,
                &change.removed_worktree_ids,
                |item| item.worktree_id.as_str(),
            );
        }
        (Value::Tabs(value), Change::Tabs(change)) => apply_list(
            &mut value.tabs,
            &change.upserted,
            &change.removed_ids,
            |item| item.tab_id.as_str(),
        ),
        (Value::Panes(value), Change::Panes(change)) => apply_list(
            &mut value.panes,
            &change.upserted,
            &change.removed_ids,
            |item| item.pane_id.as_str(),
        ),
        (Value::Terminals(value), Change::Terminals(change)) => apply_list(
            &mut value.terminals,
            &change.upserted,
            &change.removed_pane_ids,
            |item| item.pane_id.as_str(),
        ),
        (Value::Processes(value), Change::Processes(change)) => apply_list(
            &mut value.processes,
            &change.upserted,
            &change.removed_pane_ids,
            |item| item.pane_id.as_str(),
        ),
        (Value::Resources(value), Change::Resources(change)) => apply_list(
            &mut value.workspaces,
            &change.upserted,
            &change.removed_workspace_ids,
            |item| item.workspace_id.as_str(),
        ),
        (Value::Lifecycle(value), Change::Lifecycle(change)) => {
            *value = change.current.clone().ok_or(StateError::PayloadMismatch)?;
        }
        (Value::Attention(value), Change::Attention(change)) => apply_list(
            &mut value.items,
            &change.upserted,
            &change.removed_ids,
            |item| item.attention_id.as_str(),
        ),
        (Value::PeerCatalog(value), Change::PeerCatalog(change)) => apply_list(
            &mut value.peers,
            &change.upserted,
            &change.removed_attachment_ids,
            |item| item.attachment_id.as_slice(),
        ),
        (Value::UpdateStatus(value), Change::UpdateStatus(change)) => {
            *value = change.current.clone().ok_or(StateError::PayloadMismatch)?;
        }
        (Value::PortCatalog(value), Change::PortCatalog(change)) => {
            apply_list(
                &mut value.listeners,
                &change.upserted,
                &change.removed_listener_ids,
                |item| item.listener_id.as_slice(),
            );
            value.authoritative = change.authoritative;
            value.complete = change.complete;
            value.catalog_revision = value.catalog_revision.saturating_add(1);
        }
        (Value::Integrations(value), Change::Integrations(change)) => apply_list(
            &mut value.integrations,
            &change.upserted,
            &change.removed_ids,
            |item| item.integration_id.as_str(),
        ),
        (Value::Plugins(value), Change::Plugins(change)) => apply_list(
            &mut value.plugins,
            &change.upserted,
            &change.removed_ids,
            |item| item.plugin_id.as_str(),
        ),
        (Value::Agents(value), Change::Agents(change)) => apply_list(
            &mut value.agents,
            &change.upserted,
            &change.removed_ids,
            |item| item.agent_id.as_str(),
        ),
        (Value::PresentationEffects(value), Change::PresentationEffects(change)) => {
            *value = change.current.clone().ok_or(StateError::PayloadMismatch)?;
        }
        _ => return Err(StateError::PayloadMismatch),
    }
    Ok(())
}

fn apply_list<T: Clone, K: Eq + ?Sized>(
    current: &mut Vec<T>,
    upserted: &[T],
    removed: &[impl AsRef<K>],
    key: impl Fn(&T) -> &K,
) {
    current.retain(|item| !removed.iter().any(|removed| removed.as_ref() == key(item)));
    for item in upserted {
        if let Some(existing) = current
            .iter_mut()
            .find(|existing| key(existing) == key(item))
        {
            *existing = item.clone();
        } else {
            current.push(item.clone());
        }
    }
}

fn empty_snapshot_value(domain: Domain, session_id: &str) -> snapshot::Value {
    match domain {
        Domain::Session => snapshot::Value::Session(generated::SessionState {
            session_id: session_id.into(),
            ..Default::default()
        }),
        Domain::Workspaces => {
            snapshot::Value::Workspaces(generated::WorkspaceCatalogState::default())
        }
        Domain::Tabs => snapshot::Value::Tabs(generated::TabCatalogState::default()),
        Domain::Panes => snapshot::Value::Panes(generated::PaneCatalogState::default()),
        Domain::Terminals => snapshot::Value::Terminals(generated::TerminalCatalogState::default()),
        Domain::Processes => snapshot::Value::Processes(generated::ProcessCatalogState::default()),
        Domain::Resources => snapshot::Value::Resources(generated::ResourceCatalogState::default()),
        Domain::Lifecycle => snapshot::Value::Lifecycle(generated::LifecycleState::default()),
        Domain::Attention => snapshot::Value::Attention(generated::AttentionState::default()),
        Domain::PeerCatalog => snapshot::Value::PeerCatalog(generated::PeerCatalogState::default()),
        Domain::UpdateStatus => {
            snapshot::Value::UpdateStatus(generated::UpdateStatusState::default())
        }
        Domain::PortCatalog => snapshot::Value::PortCatalog(generated::PortCatalogState::default()),
        Domain::Integrations => {
            snapshot::Value::Integrations(generated::IntegrationCatalogState::default())
        }
        Domain::Plugins => snapshot::Value::Plugins(generated::PluginCatalogState::default()),
        Domain::Agents => snapshot::Value::Agents(generated::AgentCatalogState::default()),
        Domain::PresentationEffects => {
            snapshot::Value::PresentationEffects(generated::PresentationEffectsState::default())
        }
        Domain::Unspecified => unreachable!("unspecified is not a runtime domain"),
    }
}

#[cfg(test)]
mod validation_tests {
    use super::*;

    fn pane(id: &str, order: u32, focused: bool) -> generated::PaneState {
        generated::PaneState {
            pane_id: id.into(),
            tab_id: "tab".into(),
            workspace_id: "workspace".into(),
            dimensions: Some(generated::Dimensions {
                columns: 80,
                rows: 24,
                ..Default::default()
            }),
            ownership_generation: 1,
            layout_ownership_generation: 2,
            outer_rectangle: Some(generated::PaneRectangle {
                width: 80,
                height: 25,
                ..Default::default()
            }),
            content_rectangle: Some(generated::PaneRectangle {
                y: 1,
                width: 80,
                height: 24,
                ..Default::default()
            }),
            layout_order: order,
            focused,
            ..Default::default()
        }
    }

    #[test]
    fn pane_state_rejects_every_identity_lineage_geometry_and_order_predicate() {
        let valid = generated::PaneCatalogState {
            panes: vec![pane("pane", 0, true)],
        };
        assert!(pane_catalog_valid(&valid));

        for invalid in [
            {
                let mut value = valid.clone();
                value.panes[0].pane_id.clear();
                value
            },
            {
                let mut value = valid.clone();
                value.panes[0].workspace_id.clear();
                value
            },
            {
                let mut value = valid.clone();
                value.panes[0].ownership_generation = 0;
                value
            },
            {
                let mut value = valid.clone();
                value.panes[0].layout_ownership_generation = 0;
                value
            },
            {
                let mut value = valid.clone();
                value.panes[0].dimensions.as_mut().unwrap().columns = 79;
                value
            },
            {
                let mut value = valid.clone();
                value.panes[0].outer_rectangle.as_mut().unwrap().x = u32::MAX;
                value
            },
            {
                let mut value = valid.clone();
                value.panes[0].content_rectangle.as_mut().unwrap().y = 2;
                value
            },
            {
                let mut value = valid.clone();
                value.panes[0].layout_order = 1;
                value
            },
            {
                let mut value = valid.clone();
                value.panes[0].focused = false;
                value
            },
        ] {
            assert!(!pane_catalog_valid(&invalid));
        }

        let mut bad_lineage = valid;
        let mut second = pane("second", 1, false);
        second.workspace_id = "other".into();
        bad_lineage.panes.push(second);
        assert!(!pane_catalog_valid(&bad_lineage));
    }

    #[test]
    fn textual_and_fixed_id_helpers_reject_empty_and_zero() {
        assert!(!valid_id(""));
        assert!(!exact_id(&[0; 16], 16));
        assert!(exact_id(&[1; 16], 16));
    }
}
